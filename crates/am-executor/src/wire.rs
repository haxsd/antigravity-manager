//! Gemini REST wire 协议编解码与结构归一化。
//!
//! 关键不变量：
//! - 发往客户端的 `thoughtSignature` 永远只写标准 base64 占位符 `PLACEHOLDER_THOUGHT_SIGNATURE`；
//! - 解析请求时同时兼容 `role: "user"` 与 `role: "model"` 中的 `functionResponse`
//!   （Antigravity Desktop 会把工具执行结果回放成相邻的 `role: "model"` content）；
//! - 严格校验工具调用与结果的紧邻配对，孤立调用/结果转为纯文本摘要以保留上下文且避免上游 400；
//! - 截断或非法工具调用参数绝不下发给客户端。

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use am_core::config::ExecutorConfig;

use crate::state::ExecutorError;
use crate::translate::{
    FinishReason, InternalMessage, InternalPart, InternalRequest, InternalTool, InternalToolCall,
    InternalToolChoice, StreamEvent, TokenUsage, TranslateFailure,
};

/// 官方客户端可接受的标准 base64 占位签名（`base64("skip_thought_signature_validator")`）
pub const PLACEHOLDER_THOUGHT_SIGNATURE: &str = "c2tpcF90aG91Z2h0X3NpZ25hdHVyZV92YWxpZGF0b3I=";

const MAX_TOOL_RESPONSE_DEPTH: usize = 4;
const ORPHAN_CALL_ARGS_MAX_CHARS: usize = 300;
const ORPHAN_RESULT_MAX_CHARS: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeminiAction {
    Stream,
    Generate,
    CountTokens,
}

/// 解析 `/v1beta/models/<id>:action`、`/v1/models/<id>:action` 或 `/models/<id>:action`
pub fn parse_action_path(path: &str) -> Option<(String, GeminiAction)> {
    let trimmed = path.trim_start_matches('/');
    let rest = if let Some(idx) = trimmed.find("v1beta/models/") {
        &trimmed[idx + "v1beta/models/".len()..]
    } else if let Some(idx) = trimmed.find("v1/models/") {
        &trimmed[idx + "v1/models/".len()..]
    } else if let Some(after) = trimmed.strip_prefix("models/") {
        after
    } else {
        let idx = trimmed.find("models/")?;
        &trimmed[idx + "models/".len()..]
    };

    let (raw_model, raw_action) = rest.rsplit_once(':')?;
    let model = raw_model.trim();
    if model.is_empty() {
        return None;
    }
    let action = match raw_action.trim() {
        "streamGenerateContent" => GeminiAction::Stream,
        "generateContent" => GeminiAction::Generate,
        "countTokens" => GeminiAction::CountTokens,
        _ => return None,
    };
    Some((model.to_string(), action))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiGenerateRequest {
    #[serde(default, alias = "system_instruction")]
    pub system_instruction: Option<Value>,
    #[serde(default)]
    pub contents: Vec<Value>,
    #[serde(default)]
    pub tools: Vec<Value>,
    #[serde(default, alias = "tool_config")]
    pub tool_config: Option<Value>,
    #[serde(default, alias = "generation_config")]
    pub generation_config: Option<Value>,
}

/// 解析并归一化 Gemini 请求体（含工具 Schema、toolConfig、stopSequences、多模态图片与 `role: "model"` 工具结果回放）
pub fn parse_gemini_request(
    raw: &[u8],
    cfg: &ExecutorConfig,
) -> Result<InternalRequest, ExecutorError> {
    let req: GeminiGenerateRequest = serde_json::from_slice(raw)
        .map_err(|e| ExecutorError::Invalid(format!("Invalid Gemini JSON payload: {e}")))?;

    let system = req
        .system_instruction
        .as_ref()
        .map(extract_plain_text)
        .filter(|s| !s.trim().is_empty());

    let tools = parse_tools(&req.tools);
    let tool_choice = req.tool_config.as_ref().and_then(parse_tool_choice);

    let mut temperature = None;
    let mut top_p = None;
    let mut max_output_tokens = cfg.max_output_tokens.clamp(256, 262_144) as u32;
    let mut stop_sequences = Vec::new();
    if let Some(gen_cfg) = req.generation_config.as_ref().and_then(Value::as_object) {
        if let Some(t) = gen_cfg.get("temperature").and_then(Value::as_f64) {
            temperature = Some(t as f32);
        }
        if let Some(p) = gen_cfg
            .get("topP")
            .or_else(|| gen_cfg.get("top_p"))
            .and_then(Value::as_f64)
        {
            top_p = Some(p as f32);
        }
        if let Some(m) = gen_cfg
            .get("maxOutputTokens")
            .or_else(|| gen_cfg.get("max_output_tokens"))
            .and_then(Value::as_u64)
        {
            if m >= 256 {
                max_output_tokens = (m.min(cfg.max_output_tokens.max(256))) as u32;
            }
        }
        if let Some(stops) = gen_cfg
            .get("stopSequences")
            .or_else(|| gen_cfg.get("stop_sequences"))
            .and_then(Value::as_array)
        {
            for s in stops {
                if let Some(text) = s.as_str() {
                    if !text.is_empty() {
                        stop_sequences.push(text.to_string());
                    }
                }
            }
        }
    }

    let messages = parse_contents(&req.contents, cfg.supports_images);
    Ok(InternalRequest {
        system,
        messages,
        tools,
        tool_choice,
        stop_sequences,
        temperature,
        top_p,
        max_output_tokens,
    })
}

fn parse_tool_choice(val: &Value) -> Option<InternalToolChoice> {
    let fcc = val
        .get("functionCallingConfig")
        .or_else(|| val.get("function_calling_config"))
        .and_then(Value::as_object)?;
    let mode = fcc
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    match mode.as_str() {
        "NONE" => Some(InternalToolChoice::None),
        "AUTO" => Some(InternalToolChoice::Auto),
        "ANY" => {
            let allowed = fcc
                .get("allowedFunctionNames")
                .or_else(|| fcc.get("allowed_function_names"))
                .and_then(Value::as_array);
            if let Some(list) = allowed {
                if list.len() == 1 {
                    if let Some(name) = list[0].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        return Some(InternalToolChoice::Specific(name.to_string()));
                    }
                }
            }
            Some(InternalToolChoice::Required)
        }
        _ => None,
    }
}

/// 本地估算 Token 数（不转发外部服务）
pub fn estimate_tokens(raw: &[u8]) -> u64 {
    let chars = std::str::from_utf8(raw).map_or(raw.len(), |s| s.chars().count());
    ((chars as u64) / 4).max(1)
}

fn extract_plain_text(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    let Some(parts) = val.get("parts").and_then(Value::as_array) else {
        return String::new();
    };
    let mut out = String::new();
    for part in parts {
        if let Some(t) = part.get("text").and_then(Value::as_str) {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(t);
        }
    }
    out
}

fn parse_tools(raw_tools: &[Value]) -> Vec<InternalTool> {
    let mut tools = Vec::new();
    for tool in raw_tools {
        let Some(decls) = tool
            .get("functionDeclarations")
            .or_else(|| tool.get("function_declarations"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for decl in decls {
            let Some(name) = decl.get("name").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let description = decl
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let raw_schema = decl
                .get("parametersJsonSchema")
                .or_else(|| decl.get("parameters_json_schema"))
                .or_else(|| decl.get("parameters"))
                .cloned()
                .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
            let mut parameters = normalize_json_schema(raw_schema);
            if let Some(obj) = parameters.as_object_mut() {
                obj.entry("type".to_string())
                    .or_insert_with(|| json!("object"));
                if obj.get("type").and_then(Value::as_str) == Some("object")
                    && !obj.contains_key("properties")
                {
                    obj.insert("properties".to_string(), json!({}));
                }
            } else {
                parameters = json!({ "type": "object", "properties": {} });
            }
            tools.push(InternalTool {
                name: name.to_string(),
                description,
                parameters,
            });
        }
    }
    tools
}

fn normalize_json_schema(val: Value) -> Value {
    match val {
        Value::Object(mut map) => {
            for kw in [
                "$schema",
                "$id",
                "propertyOrdering",
                "nullable",
                "example",
                "examples",
            ] {
                map.remove(kw);
            }

            if let Some(Value::String(fmt)) = map.get("format") {
                if matches!(
                    fmt.trim().to_ascii_lowercase().as_str(),
                    "enum" | "int32" | "int64" | "float" | "double"
                ) {
                    map.remove("format");
                }
            }

            if let Some(t_val) = map.get("type").cloned() {
                match t_val {
                    Value::String(s) => {
                        let lower = s.trim().to_ascii_lowercase();
                        let resolved = if lower.is_empty() || lower == "type_unspecified" {
                            "string".to_string()
                        } else {
                            lower
                        };
                        map.insert("type".to_string(), Value::String(resolved));
                    }
                    Value::Array(arr) => {
                        let picked = arr
                            .iter()
                            .filter_map(Value::as_str)
                            .map(|s| s.trim().to_ascii_lowercase())
                            .find(|s| !s.is_empty() && s != "null" && s != "type_unspecified")
                            .unwrap_or_else(|| "string".to_string());
                        map.insert("type".to_string(), Value::String(picked));
                    }
                    _ => {}
                }
            }

            for key in [
                "minItems",
                "maxItems",
                "minLength",
                "maxLength",
                "minProperties",
                "maxProperties",
            ] {
                if let Some(Value::String(s)) = map.get(key) {
                    if let Ok(n) = s.parse::<u64>() {
                        map.insert(key.to_string(), json!(n));
                    }
                }
            }

            let keys: Vec<String> = map.keys().cloned().collect();
            for k in keys {
                if let Some(child) = map.remove(&k) {
                    let normalized = if k == "properties" {
                        normalize_properties_map(child)
                    } else {
                        normalize_json_schema(child)
                    };
                    map.insert(k, normalized);
                }
            }

            let schema_type = map.get("type").and_then(Value::as_str).map(str::to_string);
            if schema_type.as_deref() == Some("array") && !map.contains_key("items") {
                map.insert("items".to_string(), json!({ "type": "string" }));
            }
            if schema_type.as_deref() == Some("object")
                && !map.contains_key("properties")
                && !map.contains_key("additionalProperties")
            {
                map.insert("properties".to_string(), json!({}));
            }

            if let Some(Value::Array(req_arr)) = map.remove("required") {
                let prop_keys: Option<HashSet<String>> = map
                    .get("properties")
                    .and_then(Value::as_object)
                    .filter(|p| !p.is_empty())
                    .map(|p| p.keys().cloned().collect());
                let mut seen = HashSet::new();
                let mut cleaned = Vec::new();
                for item in req_arr {
                    if let Some(name) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        let allowed = prop_keys.as_ref().is_none_or(|keys| keys.contains(name));
                        if allowed && seen.insert(name.to_string()) {
                            cleaned.push(Value::String(name.to_string()));
                        }
                    }
                }
                if !cleaned.is_empty() {
                    map.insert("required".to_string(), Value::Array(cleaned));
                }
            }

            Value::Object(map)
        }
        Value::Array(arr) => Value::Array(arr.into_iter().map(normalize_json_schema).collect()),
        other => other,
    }
}

fn normalize_properties_map(val: Value) -> Value {
    let Value::Object(props) = val else {
        return normalize_json_schema(val);
    };
    let mut out = serde_json::Map::with_capacity(props.len());
    for (prop_name, prop_schema) in props {
        let mut normalized = normalize_json_schema(prop_schema);
        if let Some(obj) = normalized.as_object_mut() {
            let has_type_or_combinator = obj.contains_key("type")
                || obj.contains_key("anyOf")
                || obj.contains_key("oneOf")
                || obj.contains_key("allOf")
                || obj.contains_key("enum")
                || obj.contains_key("$ref")
                || obj.contains_key("properties")
                || obj.contains_key("items");
            if !has_type_or_combinator {
                obj.insert("type".to_string(), json!("string"));
            }
        }
        out.insert(prop_name, normalized);
    }
    Value::Object(out)
}

fn is_valid_tool_call_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn normalize_tool_call_id(raw: &str, map: &mut HashMap<String, String>, seq: &mut usize) -> String {
    let trimmed = raw.trim();
    if is_valid_tool_call_id(trimmed) {
        return trimmed.to_string();
    }
    if let Some(existing) = map.get(trimmed) {
        return existing.clone();
    }
    *seq += 1;
    let mut hasher = Sha256::new();
    hasher.update(trimmed.as_bytes());
    let digest = hex::encode(&hasher.finalize()[..4]);
    let normalized = format!("tc_{}_{}", *seq, digest);
    map.insert(trimmed.to_string(), normalized.clone());
    normalized
}

fn canonical_image_mime(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/webp" => Some("image/webp"),
        "image/gif" => Some("image/gif"),
        _ => None,
    }
}

fn sanitize_function_call_args(args: Option<&Value>) -> String {
    match args {
        Some(Value::Object(obj)) => serde_json::to_string(obj).unwrap_or_else(|_| "{}".to_string()),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                "{}".to_string()
            } else if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) {
                serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_string())
            } else {
                "{}".to_string()
            }
        }
        _ => "{}".to_string(),
    }
}

fn parse_contents(contents: &[Value], allow_images: bool) -> Vec<InternalMessage> {
    let mut raw_messages = Vec::new();
    let mut pending_call_ids: VecDeque<(String, String)> = VecDeque::new();
    let mut call_id_map: HashMap<String, String> = HashMap::new();
    let mut generated_id_seq = 0usize;
    let mut orphan_resp_seq = 0usize;
    let mut normalized_id_seq = 0usize;

    for item in contents {
        let role = item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_ascii_lowercase();
        let Some(parts) = item.get("parts").and_then(Value::as_array) else {
            continue;
        };

        let mut user_parts = Vec::new();
        let mut assistant_text = String::new();
        let mut assistant_thinking = String::new();
        let mut assistant_calls = Vec::new();
        let mut tool_results = Vec::new();

        for part in parts {
            if let Some(resp) = part
                .get("functionResponse")
                .or_else(|| part.get("function_response"))
            {
                let name = resp
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let explicit_id = resp
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|raw| {
                        normalize_tool_call_id(raw, &mut call_id_map, &mut normalized_id_seq)
                    });
                let call_id = if let Some(id) = explicit_id {
                    if let Some(pos) = pending_call_ids.iter().position(|(cid, _)| cid == &id) {
                        pending_call_ids.remove(pos);
                    }
                    id
                } else if let Some(pos) = pending_call_ids.iter().position(|(_, n)| n == &name) {
                    pending_call_ids
                        .remove(pos)
                        .map(|(cid, _)| cid)
                        .unwrap_or_default()
                } else if let Some((cid, _)) = pending_call_ids.pop_front() {
                    cid
                } else {
                    // 无匹配时不要静默丢弃，付与占位 ID 交给 sanitize_tool_history 转成可读文本
                    orphan_resp_seq += 1;
                    format!("orphan_resp_{orphan_resp_seq}")
                };
                let output = extract_tool_response_text(resp, 0);
                tool_results.push(InternalMessage::ToolResult {
                    call_id,
                    name,
                    output,
                });
                continue;
            }

            if let Some(call) = part
                .get("functionCall")
                .or_else(|| part.get("function_call"))
            {
                let name = call
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let raw_call_id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        generated_id_seq += 1;
                        format!("call_{generated_id_seq}")
                    });
                let call_id =
                    normalize_tool_call_id(&raw_call_id, &mut call_id_map, &mut normalized_id_seq);
                let arguments_json = sanitize_function_call_args(call.get("args"));
                pending_call_ids.push_back((call_id.clone(), name.clone()));
                assistant_calls.push(InternalToolCall {
                    call_id,
                    name,
                    arguments_json,
                });
                continue;
            }

            if part.get("thought").and_then(Value::as_bool) == Some(true) {
                if role == "model" {
                    if let Some(thought_text) = part.get("text").and_then(Value::as_str) {
                        if !thought_text.trim().is_empty() {
                            if !assistant_thinking.is_empty() && !assistant_thinking.ends_with('\n')
                            {
                                assistant_thinking.push('\n');
                            }
                            assistant_thinking.push_str(thought_text);
                        }
                    }
                }
                continue;
            }

            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if role == "model" {
                    assistant_text.push_str(text);
                } else if !text.is_empty() {
                    user_parts.push(InternalPart::Text(text.to_string()));
                }
                continue;
            }

            if let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data")) {
                let mime = inline
                    .get("mimeType")
                    .or_else(|| inline.get("mime_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                let cleaned_b64: String = inline
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                if let Some(canon_mime) = canonical_image_mime(mime).filter(|_| allow_images) {
                    if !cleaned_b64.is_empty() {
                        user_parts.push(InternalPart::Image {
                            mime_type: canon_mime.to_string(),
                            data_base64: cleaned_b64,
                        });
                    }
                } else if !cleaned_b64.is_empty() {
                    user_parts.push(InternalPart::Text(format!(
                        "[Attachment {mime} omitted by executor policy]"
                    )));
                }
                continue;
            }

            if let Some(file_data) = part.get("fileData").or_else(|| part.get("file_data")) {
                let mime = file_data
                    .get("mimeType")
                    .or_else(|| file_data.get("mime_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream");
                user_parts.push(InternalPart::Text(format!(
                    "[Attachment {mime} omitted by executor policy]"
                )));
            }
        }

        if role == "model" {
            if !assistant_text.is_empty() || !assistant_calls.is_empty() {
                raw_messages.push(InternalMessage::Assistant {
                    text: assistant_text,
                    thinking: assistant_thinking,
                    tool_calls: assistant_calls,
                });
            }
            raw_messages.extend(tool_results);
        } else {
            raw_messages.extend(tool_results);
            if !user_parts.is_empty() {
                raw_messages.push(InternalMessage::User(user_parts));
            }
        }
    }

    sanitize_tool_history(raw_messages)
}

fn extract_tool_response_text(resp: &Value, depth: usize) -> String {
    let mut chunks = Vec::new();
    let main = unwrap_tool_response(resp.get("response"));
    if !main.is_empty() {
        chunks.push(main);
    }
    if depth < MAX_TOOL_RESPONSE_DEPTH {
        if let Some(nested_parts) = resp.get("parts").and_then(Value::as_array) {
            for np in nested_parts {
                if let Some(t) = np.get("text").and_then(Value::as_str) {
                    if !t.is_empty() {
                        chunks.push(t.to_string());
                    }
                } else if let Some(inline) = np.get("inlineData").or_else(|| np.get("inline_data"))
                {
                    let mime = inline
                        .get("mimeType")
                        .or_else(|| inline.get("mime_type"))
                        .and_then(Value::as_str)
                        .unwrap_or("application/octet-stream");
                    chunks.push(format!("[Nested attachment {mime}]"));
                } else if let Some(nested_resp) = np
                    .get("functionResponse")
                    .or_else(|| np.get("function_response"))
                {
                    let sub = extract_tool_response_text(nested_resp, depth + 1);
                    if !sub.is_empty() {
                        chunks.push(sub);
                    }
                }
            }
        }
    }
    chunks.join("\n")
}

fn unwrap_tool_response(response: Option<&Value>) -> String {
    let Some(val) = response else {
        return String::new();
    };
    if let Some(obj) = val.as_object() {
        if obj.len() == 1 {
            if let Some(Value::String(output)) = obj.get("output") {
                return output.clone();
            }
            if let Some(Value::String(result)) = obj.get("result") {
                return result.clone();
            }
        }
    }
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    serde_json::to_string(val).unwrap_or_default()
}

fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn tool_result_to_user_text(name: &str, output: &str) -> InternalMessage {
    let snippet = truncate_chars(output.trim(), ORPHAN_RESULT_MAX_CHARS);
    InternalMessage::User(vec![InternalPart::Text(format!(
        "[Earlier tool result ({name}): {snippet}]"
    ))])
}

/// 保证每个 `Assistant.tool_calls` 与紧随其后的 `ToolResult` 严格一一紧邻配对；
/// 孤立的工具调用与孤立的工具结果一律转为可读纯文本（不丢上下文、不触发上游 HTTP 400）。
fn sanitize_tool_history(messages: Vec<InternalMessage>) -> Vec<InternalMessage> {
    let mut out = Vec::with_capacity(messages.len());
    let mut i = 0;

    while i < messages.len() {
        match &messages[i] {
            InternalMessage::Assistant {
                text,
                thinking,
                tool_calls,
            } if !tool_calls.is_empty() => {
                let mut adj_end = i + 1;
                while adj_end < messages.len()
                    && matches!(messages[adj_end], InternalMessage::ToolResult { .. })
                {
                    adj_end += 1;
                }

                // 收集紧邻区间的工具结果（允许按 call_id 一一消耗）
                let mut adj_results_by_id: HashMap<String, VecDeque<(String, String)>> =
                    HashMap::new();
                let mut adj_order: Vec<(String, String, String)> = Vec::new();
                for msg in &messages[i + 1..adj_end] {
                    if let InternalMessage::ToolResult {
                        call_id,
                        name,
                        output,
                    } = msg
                    {
                        adj_results_by_id
                            .entry(call_id.clone())
                            .or_default()
                            .push_back((name.clone(), output.clone()));
                        adj_order.push((call_id.clone(), name.clone(), output.clone()));
                    }
                }

                let mut matched_calls = Vec::new();
                let mut matched_results = Vec::new();
                let mut next_text = text.clone();
                let mut consumed_counts: HashMap<String, usize> = HashMap::new();

                for tc in tool_calls {
                    if let Some(queue) = adj_results_by_id.get_mut(&tc.call_id) {
                        if let Some((res_name, res_output)) = queue.pop_front() {
                            *consumed_counts.entry(tc.call_id.clone()).or_insert(0) += 1;
                            matched_calls.push(tc.clone());
                            matched_results.push(InternalMessage::ToolResult {
                                call_id: tc.call_id.clone(),
                                name: res_name,
                                output: res_output,
                            });
                            continue;
                        }
                    }
                    // 该调用紧邻后无结果 → 降级为文本摘要留在 Assistant 中
                    if !next_text.is_empty() && !next_text.ends_with('\n') {
                        next_text.push('\n');
                    }
                    next_text.push_str(&format!(
                        "[Earlier tool call {}({})]",
                        tc.name,
                        truncate_chars(&tc.arguments_json, ORPHAN_CALL_ARGS_MAX_CHARS)
                    ));
                }

                if !next_text.is_empty() || !matched_calls.is_empty() {
                    out.push(InternalMessage::Assistant {
                        text: next_text,
                        thinking: thinking.clone(),
                        tool_calls: matched_calls,
                    });
                }
                out.extend(matched_results);

                // 紧邻区间里剩余未匹配的多余 ToolResult → 转纯文本 User 消息
                let mut skipped_so_far: HashMap<String, usize> = HashMap::new();
                for (cid, r_name, r_output) in adj_order {
                    let target_skip = consumed_counts.get(&cid).copied().unwrap_or(0);
                    let seen = skipped_so_far.entry(cid).or_insert(0);
                    if *seen < target_skip {
                        *seen += 1;
                    } else {
                        out.push(tool_result_to_user_text(&r_name, &r_output));
                    }
                }

                i = adj_end;
            }
            InternalMessage::Assistant { text, thinking, .. } => {
                if !text.is_empty() {
                    out.push(InternalMessage::Assistant {
                        text: text.clone(),
                        thinking: thinking.clone(),
                        tool_calls: Vec::new(),
                    });
                }
                i += 1;
            }
            InternalMessage::ToolResult { name, output, .. } => {
                // 非紧邻孤立结果 → 转为纯文本保留语义
                out.push(tool_result_to_user_text(name, output));
                i += 1;
            }
            user @ InternalMessage::User(_) => {
                out.push(user.clone());
                i += 1;
            }
        }
    }

    out
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiPartOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_call: Option<GeminiFunctionCallOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct GeminiFunctionCallOut {
    pub name: String,
    pub args: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiContentOut {
    pub role: &'static str,
    pub parts: Vec<GeminiPartOut>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiCandidateOut {
    pub content: GeminiContentOut,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finish_reason: Option<&'static str>,
    pub index: u32,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiUsageOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_token_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidates_token_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_token_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached_content_token_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thoughts_token_count: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiResponseOut {
    pub candidates: Vec<GeminiCandidateOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_metadata: Option<GeminiUsageOut>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_id: Option<String>,
}

#[derive(Default)]
struct PendingTool {
    call_id: String,
    name: String,
    arguments: String,
}

pub struct GeminiStreamBuilder {
    text: String,
    thinking: String,
    tools: BTreeMap<usize, PendingTool>,
    usage: Option<TokenUsage>,
    finish: FinishReason,
    response_id: Option<String>,
}

impl Default for GeminiStreamBuilder {
    fn default() -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            tools: BTreeMap::new(),
            usage: None,
            finish: FinishReason::Stop,
            response_id: None,
        }
    }
}

impl GeminiStreamBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, event: StreamEvent) -> Vec<GeminiResponseOut> {
        match event {
            StreamEvent::Start { response_id } => {
                if !response_id.is_empty() {
                    self.response_id = Some(response_id);
                }
                Vec::new()
            }
            StreamEvent::TextDelta(text) if !text.is_empty() => {
                self.text.push_str(&text);
                vec![self.chunk(vec![GeminiPartOut {
                    text: Some(text),
                    ..Default::default()
                }])]
            }
            StreamEvent::ThinkingDelta(text) if !text.is_empty() => {
                self.thinking.push_str(&text);
                vec![self.chunk(vec![GeminiPartOut {
                    text: Some(text),
                    thought: Some(true),
                    ..Default::default()
                }])]
            }
            StreamEvent::ToolCallStart {
                index,
                call_id,
                name,
            } => {
                // 增量合并元数据（允许 id / name 分批到达，绝不覆盖已有 arguments）
                let entry = self.tools.entry(index).or_default();
                let placeholder_id = format!("call_{index}");
                if !call_id.is_empty()
                    && (entry.call_id.is_empty() || entry.call_id == placeholder_id)
                {
                    entry.call_id = call_id;
                }
                if !name.is_empty() && entry.name.is_empty() {
                    entry.name = name;
                }
                Vec::new()
            }
            StreamEvent::ToolCallDelta { index, delta } => {
                let entry = self.tools.entry(index).or_default();
                entry.arguments.push_str(&delta);
                Vec::new()
            }
            StreamEvent::Usage(usage) => {
                self.usage = Some(usage);
                Vec::new()
            }
            StreamEvent::Done(reason) => {
                self.finish = reason;
                Vec::new()
            }
            StreamEvent::TextDelta(_) | StreamEvent::ThinkingDelta(_) => Vec::new(),
        }
    }

    pub fn try_finish(&self) -> Result<GeminiResponseOut, TranslateFailure> {
        let outcome = self.collect_tool_parts();
        if outcome.parts.is_empty() && !outcome.dropped.is_empty() {
            return Err(malformed_tool_calls_failure(&outcome.dropped));
        }
        Ok(GeminiResponseOut {
            candidates: vec![GeminiCandidateOut {
                content: GeminiContentOut {
                    role: "model",
                    parts: outcome.parts,
                },
                finish_reason: Some(map_finish_reason(self.finish)),
                index: 0,
            }],
            usage_metadata: self.usage.as_ref().map(map_usage),
            response_id: self.response_id.clone(),
        })
    }

    pub fn try_into_non_streaming(self) -> Result<GeminiResponseOut, TranslateFailure> {
        let outcome = self.collect_tool_parts();
        if outcome.parts.is_empty() && !outcome.dropped.is_empty() {
            return Err(malformed_tool_calls_failure(&outcome.dropped));
        }
        let mut parts = Vec::new();
        if !self.thinking.trim().is_empty() {
            parts.push(GeminiPartOut {
                text: Some(self.thinking),
                thought: Some(true),
                ..Default::default()
            });
        }
        if !self.text.is_empty() {
            parts.push(GeminiPartOut {
                text: Some(self.text),
                ..Default::default()
            });
        }
        parts.extend(outcome.parts);
        Ok(GeminiResponseOut {
            candidates: vec![GeminiCandidateOut {
                content: GeminiContentOut {
                    role: "model",
                    parts,
                },
                finish_reason: Some(map_finish_reason(self.finish)),
                index: 0,
            }],
            usage_metadata: self.usage.as_ref().map(map_usage),
            response_id: self.response_id,
        })
    }

    #[cfg(test)]
    pub fn finish(&self) -> GeminiResponseOut {
        let outcome = self.collect_tool_parts();
        GeminiResponseOut {
            candidates: vec![GeminiCandidateOut {
                content: GeminiContentOut {
                    role: "model",
                    parts: outcome.parts,
                },
                finish_reason: Some(map_finish_reason(self.finish)),
                index: 0,
            }],
            usage_metadata: self.usage.as_ref().map(map_usage),
            response_id: self.response_id.clone(),
        }
    }

    fn chunk(&self, parts: Vec<GeminiPartOut>) -> GeminiResponseOut {
        GeminiResponseOut {
            candidates: vec![GeminiCandidateOut {
                content: GeminiContentOut {
                    role: "model",
                    parts,
                },
                finish_reason: None,
                index: 0,
            }],
            usage_metadata: None,
            response_id: self.response_id.clone(),
        }
    }

    fn collect_tool_parts(&self) -> ToolPartsOutcome {
        if self.finish == FinishReason::Length {
            if !self.tools.is_empty() {
                tracing::warn!(
                    dropped_count = self.tools.len(),
                    "Dropped incomplete executor tool calls due to MAX_TOKENS truncation"
                );
            }
            return ToolPartsOutcome {
                parts: Vec::new(),
                dropped: Vec::new(),
            };
        }
        let mut parts = Vec::new();
        let mut dropped = Vec::new();
        for t in self.tools.values() {
            if t.name.trim().is_empty() {
                if !t.call_id.trim().is_empty() || !t.arguments.trim().is_empty() {
                    tracing::warn!(
                        call_id = %t.call_id,
                        raw_args_len = t.arguments.len(),
                        "Dropped executor tool call with empty function name"
                    );
                    dropped.push(DroppedToolCall {
                        name: "<unnamed>".to_string(),
                        raw_len: t.arguments.len(),
                        error: "missing function name".to_string(),
                    });
                }
                continue;
            }
            match parse_tool_arguments(&t.arguments) {
                Ok(args) => parts.push(GeminiPartOut {
                    function_call: Some(GeminiFunctionCallOut {
                        name: t.name.clone(),
                        args,
                        id: (!t.call_id.is_empty()).then(|| t.call_id.clone()),
                    }),
                    thought_signature: Some(PLACEHOLDER_THOUGHT_SIGNATURE.to_string()),
                    ..Default::default()
                }),
                Err(err) => {
                    tracing::warn!(
                        tool_name = %t.name,
                        call_id = %t.call_id,
                        raw_args_len = t.arguments.len(),
                        error = %err,
                        "Dropped executor tool call with malformed JSON arguments"
                    );
                    dropped.push(DroppedToolCall {
                        name: t.name.clone(),
                        raw_len: t.arguments.len(),
                        error: err,
                    });
                }
            }
        }
        ToolPartsOutcome { parts, dropped }
    }
}

struct DroppedToolCall {
    name: String,
    raw_len: usize,
    error: String,
}

struct ToolPartsOutcome {
    parts: Vec<GeminiPartOut>,
    dropped: Vec<DroppedToolCall>,
}

fn malformed_tool_calls_failure(dropped: &[DroppedToolCall]) -> TranslateFailure {
    let first = &dropped[0];
    let detail = truncate_chars(&first.error, 160);
    let message = if dropped.len() == 1 {
        format!(
            "Executor model produced malformed tool call arguments for '{}' ({} bytes): {detail}",
            first.name, first.raw_len
        )
    } else {
        format!(
            "Executor model produced malformed tool call arguments for {} tool call(s) (first: '{}', {} bytes): {detail}",
            dropped.len(),
            first.name,
            first.raw_len
        )
    };
    TranslateFailure {
        status: StatusCode::BAD_GATEWAY,
        gemini_status: "UNAVAILABLE",
        message,
    }
}

fn json_type_name(val: &Value) -> &'static str {
    match val {
        Value::Array(_) => "array",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Object(_) => "object",
        Value::String(_) => "string",
        Value::Null => "null",
    }
}

fn parse_tool_arguments(raw: &str) -> Result<Value, String> {
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => Ok(Value::Object(map)),
        Ok(Value::Null) => Ok(json!({})),
        Ok(Value::String(inner)) => {
            let trimmed = inner.trim();
            if trimmed.is_empty() {
                return Ok(json!({}));
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(Value::Object(map)) => Ok(Value::Object(map)),
                Ok(Value::Null) => Ok(json!({})),
                Ok(_) | Err(_) => Err(
                    "double-encoded tool arguments string did not decode to a JSON object"
                        .to_string(),
                ),
            }
        }
        Ok(other) => Err(format!(
            "expected JSON object for tool arguments, got {}",
            json_type_name(&other)
        )),
        Err(err) => Err(err.to_string()),
    }
}

fn map_finish_reason(reason: FinishReason) -> &'static str {
    match reason {
        FinishReason::Stop | FinishReason::ToolUse => "STOP",
        FinishReason::Length => "MAX_TOKENS",
    }
}

fn map_usage(u: &TokenUsage) -> GeminiUsageOut {
    let prompt = u.input_tokens;
    let total = u.total_tokens.or_else(|| {
        Some(
            prompt
                .unwrap_or_default()
                .saturating_add(u.output_tokens.unwrap_or_default()),
        )
    });
    GeminiUsageOut {
        prompt_token_count: prompt,
        candidates_token_count: u.output_tokens,
        total_token_count: total,
        cached_content_token_count: u.cached_tokens,
        thoughts_token_count: u.reasoning_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_model_role_function_responses_tool_config_and_stops() {
        let cfg = ExecutorConfig {
            enabled: true,
            model_id: "deepseek-chat".into(),
            ..Default::default()
        };
        let payload = serde_json::to_vec(&json!({
            "systemInstruction": { "parts": [{ "text": "You are an executor." }] },
            "tools": [{
                "functionDeclarations": [{
                    "name": "read_file",
                    "description": "Read a file",
                    "parameters": {
                        "$schema": "http://json-schema.org/draft-07/schema#",
                        "type": "OBJECT",
                        "propertyOrdering": ["path"],
                        "properties": {
                            "path": { "type": "STRING" },
                            "lines": { "type": "ARRAY", "minItems": "1", "items": { "type": "INTEGER" } }
                        },
                        "required": ["path"]
                    }
                }]
            }],
            "toolConfig": {
                "functionCallingConfig": {
                    "mode": "ANY",
                    "allowedFunctionNames": ["read_file"]
                }
            },
            "generationConfig": {
                "stopSequences": ["END_MARKER"]
            },
            "contents": [
                { "role": "user", "parts": [{ "text": "Read foo.rs" }] },
                { "role": "model", "parts": [
                    { "text": "thinking...", "thought": true },
                    { "functionCall": { "name": "read_file", "args": { "path": "foo.rs" }, "id": "c1" }, "thoughtSignature": PLACEHOLDER_THOUGHT_SIGNATURE }
                ]},
                { "role": "model", "parts": [
                    { "functionResponse": { "name": "read_file", "id": "c1", "response": { "output": "fn main() {}" } } }
                ]}
            ]
        }))
        .unwrap();

        let req = parse_gemini_request(&payload, &cfg).unwrap();
        assert_eq!(req.system.as_deref(), Some("You are an executor."));
        assert_eq!(
            req.tool_choice,
            Some(InternalToolChoice::Specific("read_file".to_string()))
        );
        assert_eq!(req.stop_sequences, vec!["END_MARKER".to_string()]);
        assert_eq!(req.tools.len(), 1);
        assert_eq!(req.tools[0].parameters["type"], "object");
        assert!(req.tools[0].parameters.get("$schema").is_none());
        assert!(req.tools[0].parameters.get("propertyOrdering").is_none());
        assert_eq!(
            req.tools[0].parameters["properties"]["path"]["type"],
            "string"
        );
        assert_eq!(
            req.tools[0].parameters["properties"]["lines"]["minItems"],
            1
        );

        assert_eq!(req.messages.len(), 3);
        match &req.messages[2] {
            InternalMessage::ToolResult {
                call_id,
                name,
                output,
            } => {
                assert_eq!(call_id, "c1");
                assert_eq!(name, "read_file");
                assert_eq!(output, "fn main() {}");
            }
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }

    #[test]
    fn converts_non_adjacent_orphan_tool_calls_and_results_to_plain_text() {
        let messages = vec![
            InternalMessage::Assistant {
                text: "calling".into(),
                thinking: String::new(),
                tool_calls: vec![InternalToolCall {
                    call_id: "c_lost".into(),
                    name: "grep".into(),
                    arguments_json: r#"{"q":"x"}"#.into(),
                }],
            },
            InternalMessage::User(vec![InternalPart::Text("interrupted".into())]),
            InternalMessage::ToolResult {
                call_id: "c_lost".into(),
                name: "grep".into(),
                output: "some output".into(),
            },
        ];

        let sanitized = sanitize_tool_history(messages);
        assert_eq!(sanitized.len(), 3);
        match &sanitized[0] {
            InternalMessage::Assistant {
                text, tool_calls, ..
            } => {
                assert!(tool_calls.is_empty());
                assert!(text.contains("[Earlier tool call grep"));
            }
            other => panic!("expected Assistant text fallback, got {other:?}"),
        }
        match &sanitized[2] {
            InternalMessage::User(parts) => {
                let joined = match &parts[0] {
                    InternalPart::Text(t) => t.as_str(),
                    _ => "",
                };
                assert!(joined.contains("[Earlier tool result (grep): some output]"));
            }
            other => panic!("expected User text fallback, got {other:?}"),
        }
    }

    #[test]
    fn builder_merges_split_tool_metadata_and_emits_placeholder_signature_only() {
        let mut builder = GeminiStreamBuilder::new();
        builder.apply(StreamEvent::ThinkingDelta("plan".into()));
        // 先到 id，名称为空
        builder.apply(StreamEvent::ToolCallStart {
            index: 0,
            call_id: "call_0".into(),
            name: String::new(),
        });
        builder.apply(StreamEvent::ToolCallDelta {
            index: 0,
            delta: r#"{"path":"#.into(),
        });
        // 后续 chunk 补齐真实 call_id 与 name，不能丢掉已积累的 arguments
        builder.apply(StreamEvent::ToolCallStart {
            index: 0,
            call_id: "c_real".into(),
            name: "read".into(),
        });
        builder.apply(StreamEvent::ToolCallDelta {
            index: 0,
            delta: r#""a.txt"}"#.into(),
        });
        builder.apply(StreamEvent::ToolCallStart {
            index: 1,
            call_id: "c2".into(),
            name: "broken".into(),
        });
        builder.apply(StreamEvent::ToolCallDelta {
            index: 1,
            delta: r#"{"half"#.into(),
        });
        builder.apply(StreamEvent::Done(FinishReason::ToolUse));

        let done = builder.finish();
        let parts = &done.candidates[0].content.parts;
        assert_eq!(parts.len(), 1);
        let fc = parts[0].function_call.as_ref().unwrap();
        assert_eq!(fc.name, "read");
        assert_eq!(fc.id.as_deref(), Some("c_real"));
        assert_eq!(fc.args["path"], "a.txt");
        assert_eq!(
            parts[0].thought_signature.as_deref(),
            Some(PLACEHOLDER_THOUGHT_SIGNATURE)
        );
    }

    #[test]
    fn preserves_planner_thinking_normalizes_call_ids_images_and_mcp_schemas() {
        let cfg = ExecutorConfig {
            enabled: true,
            model_id: "deepseek-flash".into(),
            supports_images: true,
            ..Default::default()
        };
        let long_call_id = "very/long:mcp.call#id_exceeding_forty_characters_1234567890";
        let payload = serde_json::to_vec(&json!({
            "tools": [{
                "functionDeclarations": [{
                    "name": "mcp_memweave",
                    "description": "mcp tool with edge schemas",
                    "parameters": {
                        "type": "OBJECT",
                        "nullable": true,
                        "properties": {
                            "action": {},
                            "tags": { "type": "ARRAY" },
                            "count": { "type": "INTEGER", "format": "int64" },
                            "nested": { "type": "OBJECT" },
                            "opt": { "type": ["STRING", "null"] }
                        },
                        "required": ["action", "ghost_field"]
                    }
                }]
            }],
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        { "text": "check screenshot" },
                        { "inlineData": { "mimeType": "image/jpg", "data": "abc\ndef\n" } },
                        { "inlineData": { "mimeType": "application/pdf", "data": "JVBERi0x" } }
                    ]
                },
                {
                    "role": "model",
                    "parts": [
                        { "text": "Planner step 1.", "thought": true },
                        { "text": "Planner step 2.", "thought": true },
                        { "functionCall": { "name": "mcp_memweave", "args": "{\"action\":\"list\"}", "id": long_call_id } }
                    ]
                },
                {
                    "role": "model",
                    "parts": [
                        { "functionResponse": { "name": "mcp_memweave", "id": long_call_id, "response": { "output": "ok" } } }
                    ]
                }
            ]
        }))
        .unwrap();

        let req = parse_gemini_request(&payload, &cfg).unwrap();
        let params = &req.tools[0].parameters;
        assert_eq!(params["type"], "object");
        assert!(params.get("nullable").is_none());
        assert_eq!(params["properties"]["action"]["type"], "string");
        assert_eq!(params["properties"]["tags"]["type"], "array");
        assert_eq!(params["properties"]["tags"]["items"]["type"], "string");
        assert!(params["properties"]["count"].get("format").is_none());
        assert!(params["properties"]["nested"]["properties"].is_object());
        assert_eq!(params["properties"]["opt"]["type"], "string");
        assert_eq!(params["required"], json!(["action"]));

        match &req.messages[0] {
            InternalMessage::User(parts) => {
                assert_eq!(parts.len(), 3);
                assert_eq!(
                    parts[1],
                    InternalPart::Image {
                        mime_type: "image/jpeg".to_string(),
                        data_base64: "abcdef".to_string(),
                    }
                );
                assert!(
                    matches!(&parts[2], InternalPart::Text(t) if t.contains("application/pdf"))
                );
            }
            other => panic!("expected User, got {other:?}"),
        }

        let normalized_id = match &req.messages[1] {
            InternalMessage::Assistant {
                thinking,
                tool_calls,
                ..
            } => {
                assert_eq!(thinking, "Planner step 1.\nPlanner step 2.");
                assert_eq!(tool_calls.len(), 1);
                let cid = &tool_calls[0].call_id;
                assert!(cid.len() <= 40);
                assert!(cid
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')));
                assert_eq!(tool_calls[0].arguments_json, r#"{"action":"list"}"#);
                cid.clone()
            }
            other => panic!("expected Assistant, got {other:?}"),
        };

        match &req.messages[2] {
            InternalMessage::ToolResult { call_id, .. } => {
                assert_eq!(call_id, &normalized_id);
            }
            other => panic!("expected ToolResult, got {other:?}"),
        }
    }
}
