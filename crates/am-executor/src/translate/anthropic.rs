//! Anthropic Messages 协议转换器（支持 `thinking.signature` 内存回放、Prompt Cache 断点与严格轮次排序）。

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::mpsc;

use am_core::config::ExecutorConfig;

use crate::replay_cache::{ReplayCache, ReplayEntry};
use crate::translate::{
    assistant_tool_tuples, map_upstream_error, transport_failure, FinishReason, InternalMessage,
    InternalPart, InternalRequest, InternalToolChoice, SseReader, StreamEvent, TokenUsage,
    TranslateFailure,
};

pub fn build_messages_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/messages") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/messages")
    } else {
        format!("{trimmed}/v1/messages")
    }
}

pub fn build_messages_body(
    cfg: &ExecutorConfig,
    req: &InternalRequest,
    replay_cache: &ReplayCache,
    stream: bool,
) -> Value {
    let mut messages = Vec::<Value>::new();

    for msg in &req.messages {
        match msg {
            InternalMessage::User(parts) => {
                let blocks: Vec<Value> = parts
                    .iter()
                    .map(|p| match p {
                        InternalPart::Text(t) => json!({ "type": "text", "text": t }),
                        InternalPart::Image {
                            mime_type,
                            data_base64,
                        } => json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": mime_type,
                                "data": data_base64,
                            }
                        }),
                    })
                    .collect();
                push_role_blocks(&mut messages, "user", blocks);
            }
            InternalMessage::ToolResult {
                call_id, output, ..
            } => {
                push_role_blocks(
                    &mut messages,
                    "user",
                    vec![json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "content": output,
                    })],
                );
            }
            InternalMessage::Assistant {
                text, tool_calls, ..
            } => {
                let mut blocks = Vec::<Value>::new();
                let tuples = assistant_tool_tuples(tool_calls);
                if let Some(ReplayEntry::AnthropicThinkingBlocks(thinking_blocks)) =
                    replay_cache.lookup(text, &tuples)
                {
                    blocks.extend(thinking_blocks);
                }
                if !text.is_empty() {
                    blocks.push(json!({ "type": "text", "text": text }));
                }
                for tc in tool_calls {
                    let input: Value = serde_json::from_str(&tc.arguments_json)
                        .ok()
                        .filter(Value::is_object)
                        .unwrap_or_else(|| json!({}));
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": tc.call_id,
                        "name": tc.name,
                        "input": input,
                    }));
                }
                if blocks.is_empty() {
                    blocks.push(json!({ "type": "text", "text": "" }));
                }
                push_role_blocks(&mut messages, "assistant", blocks);
            }
        }
    }

    if messages.is_empty()
        || messages
            .first()
            .and_then(|m| m.get("role"))
            .and_then(Value::as_str)
            == Some("assistant")
    {
        messages.insert(
            0,
            json!({
                "role": "user",
                "content": [{ "type": "text", "text": "Continue." }],
            }),
        );
    }

    attach_tail_cache_control(&mut messages);

    let max_tokens = req.max_output_tokens.max(256);
    let mut body = json!({
        "model": cfg.model_id.trim(),
        "max_tokens": max_tokens,
        "messages": messages,
        "stream": stream,
    });
    if let Some(sys) = &req.system {
        if !sys.trim().is_empty() {
            body["system"] = json!([{
                "type": "text",
                "text": sys,
                "cache_control": { "type": "ephemeral" }
            }]);
        }
    }
    if !req.stop_sequences.is_empty() {
        body["stop_sequences"] = json!(req.stop_sequences);
    }
    if cfg.supports_thinking && max_tokens > 1024 {
        let desired_budget: u32 = match cfg.reasoning_effort.trim().to_ascii_lowercase().as_str() {
            "low" => 4_096,
            "medium" => 8_192,
            "high" => 16_384,
            "max" => 32_768,
            _ => 8_192,
        };
        let budget = desired_budget
            .min(max_tokens.saturating_sub(512))
            .max(1_024);
        body["thinking"] = json!({
            "type": "enabled",
            "budget_tokens": budget,
        });
    } else {
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t.clamp(0.0, 1.0));
        }
        if let Some(p) = req.top_p {
            body["top_p"] = json!(p.clamp(0.0, 1.0));
        }
    }
    let suppress_tools = matches!(req.tool_choice, Some(InternalToolChoice::None));
    if !req.tools.is_empty() && !suppress_tools {
        let mut tool_defs: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
        if let Some(last) = tool_defs.last_mut().and_then(Value::as_object_mut) {
            last.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
        }
        body["tools"] = Value::Array(tool_defs);
        let thinking_enabled = body.get("thinking").is_some();
        if let Some(choice) = &req.tool_choice {
            body["tool_choice"] = match choice {
                InternalToolChoice::Auto => json!({ "type": "auto" }),
                InternalToolChoice::None => json!({ "type": "none" }),
                InternalToolChoice::Required => {
                    if thinking_enabled {
                        json!({ "type": "auto" })
                    } else {
                        json!({ "type": "any" })
                    }
                }
                InternalToolChoice::Specific(name) => {
                    let exists = req.tools.iter().any(|t| t.name == *name);
                    if thinking_enabled || !exists {
                        json!({ "type": "auto" })
                    } else {
                        json!({ "type": "tool", "name": name })
                    }
                }
            };
        }
    }
    body
}

fn push_role_blocks(messages: &mut Vec<Value>, role: &str, mut blocks: Vec<Value>) {
    if let Some(last) = messages.last_mut().and_then(Value::as_object_mut) {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            if let Some(arr) = last.get_mut("content").and_then(Value::as_array_mut) {
                arr.append(&mut blocks);
                if role == "user" {
                    reorder_user_tool_results_first(arr);
                }
                return;
            }
        }
    }
    if role == "user" {
        reorder_user_tool_results_first(&mut blocks);
    }
    messages.push(json!({
        "role": role,
        "content": blocks,
    }));
}

/// Anthropic 要求 `user` 消息的 `tool_result` 块必须排在所有普通内容块之前
fn reorder_user_tool_results_first(blocks: &mut Vec<Value>) {
    let mut results = Vec::new();
    let mut others = Vec::new();
    for b in blocks.drain(..) {
        if b.get("type").and_then(Value::as_str) == Some("tool_result") {
            results.push(b);
        } else {
            others.push(b);
        }
    }
    blocks.extend(results);
    blocks.extend(others);
}

/// 给最后两条消息中末尾非思考块打上 `ephemeral` 断点（加上 system 与 tools 合计 <= 4 个）
fn attach_tail_cache_control(messages: &mut [Value]) {
    let mut attached = 0usize;
    for msg in messages.iter_mut().rev() {
        let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        if let Some(block) = content.iter_mut().rev().find(|b| {
            let kind = b.get("type").and_then(Value::as_str).unwrap_or("");
            kind != "thinking" && kind != "redacted_thinking"
        }) {
            if let Some(obj) = block.as_object_mut() {
                obj.insert("cache_control".to_string(), json!({ "type": "ephemeral" }));
                attached += 1;
                if attached >= 2 {
                    break;
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
enum BlockAcc {
    Text,
    Thinking { thinking: String, signature: String },
    RedactedThinking(Value),
    ToolUse { args: String },
}

pub async fn execute_stream(
    client: reqwest::Client,
    cfg: ExecutorConfig,
    req: InternalRequest,
    replay_cache: Arc<ReplayCache>,
    tx: mpsc::Sender<Result<StreamEvent, TranslateFailure>>,
) {
    let url = build_messages_url(&cfg.base_url);
    let body = build_messages_body(&cfg, &req, &replay_cache, true);
    let mut request = client
        .post(&url)
        .header("content-type", "application/json")
        .header("anthropic-version", "2023-06-01")
        .json(&body);
    if !cfg.api_key.trim().is_empty() {
        request = request.header("x-api-key", cfg.api_key.trim());
    }

    let response = match request.send().await {
        Ok(resp) => resp,
        Err(e) => {
            let _ = tx
                .send(Err(transport_failure(&format!(
                    "Failed to connect to Anthropic upstream: {e}"
                ))))
                .await;
            return;
        }
    };

    let status = response.status();
    if !status.is_success() {
        let err_body = response.text().await.unwrap_or_default();
        let _ = tx
            .send(Err(map_upstream_error(status.as_u16(), &err_body)))
            .await;
        return;
    }

    let mut reader = SseReader::new(response);
    let mut started = false;
    let mut text_acc = String::new();
    let mut blocks: BTreeMap<usize, BlockAcc> = BTreeMap::new();
    let mut signed_thinking_blocks = Vec::<Value>::new();
    let mut tool_index_counter = 0usize;
    let mut block_to_tool_index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut tools_recorded: Vec<(String, String, String)> = Vec::new();
    let mut input_tokens: Option<u64> = None;
    let mut cached_tokens: Option<u64> = None;
    let mut finish = FinishReason::Stop;
    let mut saw_terminal = false;

    loop {
        let (event_name, data) = match reader.next_event().await {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(err) => {
                let _ = tx.send(Err(transport_failure(&err))).await;
                return;
            }
        };
        let payload = match serde_json::from_str::<Value>(data.trim()) {
            Ok(payload) => payload,
            Err(err) => {
                tracing::warn!(
                    raw_len = data.trim().len(),
                    error = %err,
                    "Skipped malformed JSON SSE event from Anthropic upstream"
                );
                continue;
            }
        };
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or(&event_name);

        match kind {
            "message_start" => {
                let msg = payload.get("message");
                if !started {
                    started = true;
                    let id = msg
                        .and_then(|m| m.get("id"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if tx
                        .send(Ok(StreamEvent::Start { response_id: id }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                if let Some(usage) = msg.and_then(|m| m.get("usage")).and_then(Value::as_object) {
                    input_tokens = usage.get("input_tokens").and_then(Value::as_u64);
                    cached_tokens = usage.get("cache_read_input_tokens").and_then(Value::as_u64);
                }
            }
            "content_block_start" => {
                let idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let Some(cb) = payload.get("content_block").and_then(Value::as_object) else {
                    continue;
                };
                match cb.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text" => {
                        blocks.insert(idx, BlockAcc::Text);
                    }
                    "thinking" => {
                        blocks.insert(
                            idx,
                            BlockAcc::Thinking {
                                thinking: cb
                                    .get("thinking")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                signature: cb
                                    .get("signature")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                            },
                        );
                    }
                    "redacted_thinking" => {
                        blocks.insert(idx, BlockAcc::RedactedThinking(Value::Object(cb.clone())));
                    }
                    "tool_use" => {
                        let call_id = cb
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let name = cb
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let t_idx = tool_index_counter;
                        tool_index_counter += 1;
                        block_to_tool_index.insert(idx, t_idx);
                        tools_recorded.push((call_id.clone(), name.clone(), String::new()));
                        blocks.insert(
                            idx,
                            BlockAcc::ToolUse {
                                args: String::new(),
                            },
                        );
                        if tx
                            .send(Ok(StreamEvent::ToolCallStart {
                                index: t_idx,
                                call_id,
                                name,
                            }))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                let Some(delta) = payload.get("delta").and_then(Value::as_object) else {
                    continue;
                };
                match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                    "text_delta" => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str) {
                            if !t.is_empty() {
                                text_acc.push_str(t);
                                if tx
                                    .send(Ok(StreamEvent::TextDelta(t.to_string())))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    "thinking_delta" => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str) {
                            if !t.is_empty() {
                                if let Some(BlockAcc::Thinking { thinking, .. }) =
                                    blocks.get_mut(&idx)
                                {
                                    thinking.push_str(t);
                                }
                                if tx
                                    .send(Ok(StreamEvent::ThinkingDelta(t.to_string())))
                                    .await
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    "signature_delta" => {
                        if let Some(sig) = delta.get("signature").and_then(Value::as_str) {
                            if let Some(BlockAcc::Thinking { signature, .. }) = blocks.get_mut(&idx)
                            {
                                signature.push_str(sig);
                            }
                        }
                    }
                    "input_json_delta" => {
                        if let Some(part) = delta.get("partial_json").and_then(Value::as_str) {
                            if let Some(BlockAcc::ToolUse { args, .. }) = blocks.get_mut(&idx) {
                                args.push_str(part);
                            }
                            if let Some(&t_idx) = block_to_tool_index.get(&idx) {
                                if let Some(rec) = tools_recorded.get_mut(t_idx) {
                                    rec.2.push_str(part);
                                }
                                if !part.is_empty()
                                    && tx
                                        .send(Ok(StreamEvent::ToolCallDelta {
                                            index: t_idx,
                                            delta: part.to_string(),
                                        }))
                                        .await
                                        .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let idx = payload.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(acc) = blocks.remove(&idx) {
                    match acc {
                        BlockAcc::Thinking {
                            thinking,
                            signature,
                        } if !signature.is_empty() => {
                            signed_thinking_blocks.push(json!({
                                "type": "thinking",
                                "thinking": thinking,
                                "signature": signature,
                            }));
                        }
                        BlockAcc::RedactedThinking(raw) => {
                            signed_thinking_blocks.push(raw);
                        }
                        BlockAcc::ToolUse { args, .. } => {
                            if let Some(&t_idx) = block_to_tool_index.get(&idx) {
                                if let Some(rec) = tools_recorded.get_mut(t_idx) {
                                    if rec.2.is_empty() && !args.is_empty() {
                                        rec.2 = args;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                if let Some(reason) = payload
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                {
                    if !reason.is_empty() {
                        saw_terminal = true;
                    }
                    finish = match reason {
                        "max_tokens" => FinishReason::Length,
                        "tool_use" => FinishReason::ToolUse,
                        _ => FinishReason::Stop,
                    };
                }
                if let Some(output_tokens) = payload
                    .get("usage")
                    .and_then(|u| u.get("output_tokens"))
                    .and_then(Value::as_u64)
                {
                    if tx
                        .send(Ok(StreamEvent::Usage(TokenUsage {
                            input_tokens,
                            output_tokens: Some(output_tokens),
                            total_tokens: input_tokens.map(|i| i.saturating_add(output_tokens)),
                            cached_tokens,
                            reasoning_tokens: None,
                        })))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            "message_stop" => {
                saw_terminal = true;
                break;
            }
            "error" => {
                let raw_msg = payload
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Anthropic stream failed");
                let _ = tx.send(Err(map_upstream_error(502, raw_msg))).await;
                return;
            }
            _ => {}
        }
    }

    if !saw_terminal {
        tracing::warn!(
            text_len = text_acc.len(),
            tool_count = tools_recorded.len(),
            "Anthropic stream ended unexpectedly before completion"
        );
        let _ = tx
            .send(Err(transport_failure(
                "Anthropic stream ended unexpectedly before completion",
            )))
            .await;
        return;
    }
    if !tools_recorded.is_empty() && finish == FinishReason::Stop {
        finish = FinishReason::ToolUse;
    }
    if !signed_thinking_blocks.is_empty() {
        replay_cache.insert(
            &text_acc,
            &tools_recorded,
            ReplayEntry::AnthropicThinkingBlocks(signed_thinking_blocks),
        );
    }
    let _ = tx.send(Ok(StreamEvent::Done(finish))).await;
}

pub async fn probe(client: &reqwest::Client, cfg: &ExecutorConfig) -> (bool, Option<u16>, String) {
    let url = build_messages_url(&cfg.base_url);
    let body = json!({
        "model": cfg.model_id.trim(),
        "max_tokens": 16,
        "messages": [{ "role": "user", "content": "ping" }],
        "stream": false,
    });
    let mut request = client
        .post(&url)
        .header("content-type", "application/json")
        .header("anthropic-version", "2023-06-01")
        .json(&body);
    if !cfg.api_key.trim().is_empty() {
        request = request.header("x-api-key", cfg.api_key.trim());
    }
    match request.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if resp.status().is_success() {
                (
                    true,
                    Some(status),
                    "Connected (Anthropic Messages)".to_string(),
                )
            } else {
                let raw = resp.text().await.unwrap_or_default();
                let mapped = map_upstream_error(status, &raw);
                (false, Some(status), mapped.message)
            }
        }
        Err(e) => (false, None, format!("Connection failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::InternalTool;
    use crate::wire::GeminiStreamBuilder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn streams_signed_thinking_adds_ephemeral_cache_and_puts_tool_result_first() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"usage\":{\"input_tokens\":12}}}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"deep\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_abc_123\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"read\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"p\\\":\\\"x\\\"}\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":9}}\n\n",
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                sse.len(),
                sse
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let cfg = ExecutorConfig {
            enabled: true,
            protocol: "anthropic".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-ant".into(),
            model_id: "claude-sonnet".into(),
            supports_thinking: true,
            reasoning_effort: "high".into(),
            ..Default::default()
        };
        let req = InternalRequest {
            messages: vec![InternalMessage::User(vec![InternalPart::Text("hi".into())])],
            max_output_tokens: 4096,
            ..Default::default()
        };
        let cache = Arc::new(ReplayCache::new());
        let (tx, mut rx) = mpsc::channel(32);
        let cfg_clone = cfg.clone();
        let cache_clone = cache.clone();
        tokio::spawn(async move {
            execute_stream(reqwest::Client::new(), cfg_clone, req, cache_clone, tx).await;
        });

        let mut builder = GeminiStreamBuilder::new();
        while let Some(ev) = rx.recv().await {
            builder.apply(ev.unwrap());
        }
        let wire_done = builder.finish();
        assert!(!serde_json::to_string(&wire_done)
            .unwrap()
            .contains("sig_abc_123"));
        assert_eq!(
            wire_done.candidates[0].content.parts[0]
                .thought_signature
                .as_deref(),
            Some(crate::wire::PLACEHOLDER_THOUGHT_SIGNATURE)
        );

        let follow_up = InternalRequest {
            system: Some("You are executor.".into()),
            messages: vec![
                InternalMessage::Assistant {
                    text: String::new(),
                    thinking: String::new(),
                    tool_calls: vec![crate::translate::InternalToolCall {
                        call_id: "toolu_1".into(),
                        name: "read".into(),
                        arguments_json: r#"{"p":"x"}"#.into(),
                    }],
                },
                // 故意先 User 后 ToolResult，验证合并为同条 user 且 tool_result 排在最前面
                InternalMessage::User(vec![InternalPart::Text("next".into())]),
                InternalMessage::ToolResult {
                    call_id: "toolu_1".into(),
                    name: "read".into(),
                    output: "ok".into(),
                },
            ],
            tools: vec![InternalTool {
                name: "read".into(),
                description: "read".into(),
                parameters: json!({"type":"object","properties":{}}),
            }],
            max_output_tokens: 4096,
            ..Default::default()
        };
        let body = build_messages_body(&cfg, &follow_up, &cache, true);
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["tools"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["content"][0]["type"], "thinking");
        assert_eq!(
            body["messages"][1]["content"][0]["signature"],
            "sig_abc_123"
        );
        assert_eq!(body["messages"][2]["role"], "user");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][2]["content"][1]["type"], "text");
        assert_eq!(
            body["messages"][2]["content"][1]["cache_control"]["type"],
            "ephemeral"
        );
    }
}
