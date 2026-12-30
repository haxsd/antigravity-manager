//! OpenAI Chat Completions 协议转换器（支持 DeepSeek `reasoning_content`、内存回放与无损背压流）。

use std::collections::{BTreeMap, HashMap};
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

pub fn build_chat_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// 判断是否指向 DeepSeek API 或 DeepSeek 系列模型
pub fn is_deepseek_target(base_url: &str, model_id: &str) -> bool {
    let url_is_deepseek = url::Url::parse(base_url.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .is_some_and(|host| host.contains("deepseek"));
    if url_is_deepseek {
        return true;
    }
    let tail = model_id
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    tail.starts_with("deepseek")
}

/// OpenAI o1/o3/o4 与 GPT-5 系列要求传 `max_completion_tokens` 而非 `max_tokens`
pub fn uses_max_completion_tokens(model_id: &str) -> bool {
    let tail = model_id
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    tail.starts_with("o1")
        || tail.starts_with("o3")
        || tail.starts_with("o4")
        || tail.starts_with("gpt-5")
}

fn coalesce_messages(raw: &[InternalMessage]) -> Vec<InternalMessage> {
    let mut out: Vec<InternalMessage> = Vec::with_capacity(raw.len());
    for msg in raw {
        match (out.last_mut(), msg) {
            (Some(InternalMessage::User(prev_parts)), InternalMessage::User(cur_parts)) => {
                prev_parts.extend(cur_parts.iter().cloned());
            }
            (
                Some(InternalMessage::Assistant {
                    text: prev_text,
                    thinking: prev_thinking,
                    tool_calls: prev_calls,
                }),
                InternalMessage::Assistant {
                    text: cur_text,
                    thinking: cur_thinking,
                    tool_calls: cur_calls,
                },
            ) if prev_calls.is_empty() && cur_calls.is_empty() => {
                if !cur_thinking.is_empty() {
                    if !prev_thinking.is_empty() && !prev_thinking.ends_with('\n') {
                        prev_thinking.push('\n');
                    }
                    prev_thinking.push_str(cur_thinking);
                }
                if !cur_text.is_empty() {
                    if !prev_text.is_empty() && !prev_text.ends_with('\n') {
                        prev_text.push('\n');
                    }
                    prev_text.push_str(cur_text);
                }
            }
            _ => out.push(msg.clone()),
        }
    }
    out
}

pub fn build_chat_body(
    cfg: &ExecutorConfig,
    req: &InternalRequest,
    replay_cache: &ReplayCache,
    stream: bool,
) -> Value {
    let mut messages = Vec::<Value>::new();
    if let Some(sys) = &req.system {
        if !sys.trim().is_empty() {
            messages.push(json!({
                "role": "system",
                "content": sys,
            }));
        }
    }

    let is_max_comp = uses_max_completion_tokens(&cfg.model_id);
    let is_deepseek = is_deepseek_target(&cfg.base_url, &cfg.model_id);
    let mut coalesced = coalesce_messages(&req.messages);
    if coalesced.is_empty() || matches!(coalesced.first(), Some(InternalMessage::Assistant { .. }))
    {
        coalesced.insert(
            0,
            InternalMessage::User(vec![InternalPart::Text("Continue.".to_string())]),
        );
    }

    for msg in &coalesced {
        match msg {
            InternalMessage::User(parts) => {
                let has_images = parts
                    .iter()
                    .any(|p| matches!(p, InternalPart::Image { .. }));
                if has_images {
                    let content_arr: Vec<Value> = parts
                        .iter()
                        .map(|p| match p {
                            InternalPart::Text(t) => json!({ "type": "text", "text": t }),
                            InternalPart::Image {
                                mime_type,
                                data_base64,
                            } => json!({
                                "type": "image_url",
                                "image_url": {
                                    "url": format!("data:{mime_type};base64,{data_base64}")
                                }
                            }),
                        })
                        .collect();
                    messages.push(json!({ "role": "user", "content": content_arr }));
                } else {
                    let joined: String = parts
                        .iter()
                        .filter_map(|p| match p {
                            InternalPart::Text(t) => Some(t.as_str()),
                            InternalPart::Image { .. } => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    messages.push(json!({ "role": "user", "content": joined }));
                }
            }
            InternalMessage::Assistant {
                text,
                thinking,
                tool_calls,
            } => {
                let mut obj = serde_json::Map::new();
                obj.insert("role".to_string(), json!("assistant"));
                obj.insert("content".to_string(), json!(text));

                let tuples = assistant_tool_tuples(tool_calls);
                if let Some(ReplayEntry::OpenAiReasoningContent(reasoning)) =
                    replay_cache.lookup(text, &tuples)
                {
                    obj.insert("reasoning_content".to_string(), json!(reasoning));
                } else if !is_max_comp && (cfg.supports_thinking || is_deepseek) {
                    if !thinking.trim().is_empty() {
                        obj.insert("reasoning_content".to_string(), json!(thinking));
                    } else if !tool_calls.is_empty() {
                        // 规划器/外部工具调用历史未携带思考文本时，DeepSeek 思考模式要求非空占位防 400
                        obj.insert("reasoning_content".to_string(), json!("(continuing)"));
                    }
                }

                if !tool_calls.is_empty() {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.call_id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments_json,
                                }
                            })
                        })
                        .collect();
                    obj.insert("tool_calls".to_string(), Value::Array(calls));
                }
                messages.push(Value::Object(obj));
            }
            InternalMessage::ToolResult {
                call_id, output, ..
            } => {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": output,
                }));
            }
        }
    }

    let mut body = json!({
        "model": cfg.model_id.trim(),
        "messages": messages,
        "stream": stream,
    });
    if is_max_comp {
        body["max_completion_tokens"] = json!(req.max_output_tokens);
    } else {
        body["max_tokens"] = json!(req.max_output_tokens);
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(p) = req.top_p {
            body["top_p"] = json!(p);
        }
    }
    if stream {
        body["stream_options"] = json!({ "include_usage": true });
    }
    if !req.stop_sequences.is_empty() {
        let stops: Vec<String> = req.stop_sequences.iter().take(4).cloned().collect();
        body["stop"] = json!(stops);
    }
    if cfg.supports_thinking && !cfg.reasoning_effort.trim().is_empty() {
        let effort_raw = cfg.reasoning_effort.trim().to_ascii_lowercase();
        let effort = if is_deepseek {
            effort_raw.as_str()
        } else if effort_raw == "max" {
            "high"
        } else {
            effort_raw.as_str()
        };
        body["reasoning_effort"] = json!(effort);
    } else if !cfg.supports_thinking
        && is_deepseek
        && cfg.model_id.trim().to_ascii_lowercase().contains("flash")
    {
        body["reasoning_effort"] = json!("none");
    }

    let suppress_tools = matches!(req.tool_choice, Some(InternalToolChoice::None));
    if !req.tools.is_empty() && !suppress_tools {
        let tool_defs: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        body["tools"] = Value::Array(tool_defs);
        if let Some(choice) = &req.tool_choice {
            body["tool_choice"] = match choice {
                InternalToolChoice::Auto => json!("auto"),
                InternalToolChoice::None => json!("none"),
                InternalToolChoice::Required => {
                    if cfg.supports_thinking {
                        json!("auto")
                    } else {
                        json!("required")
                    }
                }
                InternalToolChoice::Specific(name) => {
                    let exists = req.tools.iter().any(|t| t.name == *name);
                    if cfg.supports_thinking || !exists {
                        json!("auto")
                    } else {
                        json!({ "type": "function", "function": { "name": name } })
                    }
                }
            };
        }
    }
    body
}

pub async fn execute_stream(
    client: reqwest::Client,
    cfg: ExecutorConfig,
    req: InternalRequest,
    replay_cache: Arc<ReplayCache>,
    tx: mpsc::Sender<Result<StreamEvent, TranslateFailure>>,
) {
    let url = build_chat_url(&cfg.base_url);
    let body = build_chat_body(&cfg, &req, &replay_cache, true);
    let mut request = client
        .post(&url)
        .header("content-type", "application/json")
        .json(&body);
    if !cfg.api_key.trim().is_empty() {
        request = request.bearer_auth(cfg.api_key.trim());
    }

    let response = match request.send().await {
        Ok(resp) => resp,
        Err(e) => {
            let _ = tx
                .send(Err(transport_failure(&format!(
                    "Failed to connect to OpenAI Chat upstream: {e}"
                ))))
                .await;
            return;
        }
    };

    let status = response.status();
    if !status.is_success() {
        let err_body = response.text().await.unwrap_or_default();
        let mapped = map_upstream_error(status.as_u16(), &err_body);
        tracing::warn!(
            status = status.as_u16(),
            detail = %mapped.message,
            "OpenAI Chat executor upstream returned non-success status"
        );
        let _ = tx.send(Err(mapped)).await;
        return;
    }

    let mut reader = SseReader::new(response);
    let mut started = false;
    let mut text_acc = String::new();
    let mut reasoning_acc = String::new();
    let mut tools_acc: BTreeMap<usize, (String, String, String)> = BTreeMap::new();
    let mut finish = FinishReason::Stop;
    let mut saw_done = false;
    let mut saw_finish_reason = false;
    let mut active_index_map: HashMap<usize, usize> = HashMap::new();

    loop {
        let event = match reader.next_event().await {
            Ok(Some(ev)) => ev,
            Ok(None) => break,
            Err(err) => {
                let _ = tx.send(Err(transport_failure(&err))).await;
                return;
            }
        };
        let trimmed = event.1.trim();
        if trimmed == "[DONE]" {
            saw_done = true;
            break;
        }
        let chunk = match serde_json::from_str::<Value>(trimmed) {
            Ok(chunk) => chunk,
            Err(err) => {
                tracing::warn!(
                    raw_len = trimmed.len(),
                    error = %err,
                    "Skipped malformed JSON SSE chunk from OpenAI Chat upstream"
                );
                continue;
            }
        };

        if let Some(err_val) = chunk.get("error").filter(|v| !v.is_null()) {
            let err_msg = err_val
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| err_val.to_string());
            let _ = tx.send(Err(map_upstream_error(502, &err_msg))).await;
            return;
        }

        if !started {
            started = true;
            let id = chunk
                .get("id")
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
        if let Some(usage) = chunk.get("usage").and_then(Value::as_object) {
            let prompt = usage.get("prompt_tokens").and_then(Value::as_u64);
            let output = usage.get("completion_tokens").and_then(Value::as_u64);
            let total = usage.get("total_tokens").and_then(Value::as_u64);
            let cached = usage
                .get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .and_then(Value::as_u64)
                .or_else(|| usage.get("prompt_cache_hit_tokens").and_then(Value::as_u64));
            let reasoning_tokens = usage
                .get("completion_tokens_details")
                .and_then(|d| d.get("reasoning_tokens"))
                .and_then(Value::as_u64);
            if tx
                .send(Ok(StreamEvent::Usage(TokenUsage {
                    input_tokens: prompt,
                    output_tokens: output,
                    total_tokens: total,
                    cached_tokens: cached,
                    reasoning_tokens,
                })))
                .await
                .is_err()
            {
                return;
            }
        }

        if let Some(choices) = chunk.get("choices").and_then(Value::as_array) {
            for choice in choices {
                if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
                    if !reason.is_empty() {
                        saw_finish_reason = true;
                    }
                    finish = match reason {
                        "length" => FinishReason::Length,
                        "tool_calls" => FinishReason::ToolUse,
                        _ => FinishReason::Stop,
                    };
                }
                let Some(delta) = choice.get("delta").and_then(Value::as_object) else {
                    continue;
                };
                if let Some(r) = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(Value::as_str)
                {
                    if !r.is_empty() {
                        reasoning_acc.push_str(r);
                        if tx
                            .send(Ok(StreamEvent::ThinkingDelta(r.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if let Some(c) = delta.get("content").and_then(Value::as_str) {
                    if !c.is_empty() {
                        text_acc.push_str(c);
                        if tx
                            .send(Ok(StreamEvent::TextDelta(c.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if let Some(tcalls) = delta.get("tool_calls").and_then(Value::as_array) {
                    for tc in tcalls {
                        let raw_idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                        let id = tc.get("id").and_then(Value::as_str).unwrap_or("");
                        let func = tc.get("function").and_then(Value::as_object);
                        let name = func
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let args_delta = func
                            .and_then(|f| f.get("arguments"))
                            .and_then(Value::as_str)
                            .unwrap_or("");

                        let mut idx = active_index_map.get(&raw_idx).copied().unwrap_or(raw_idx);
                        if let Some(existing) = tools_acc.get(&idx) {
                            if !id.is_empty()
                                && existing.0 != format!("call_{idx}")
                                && existing.0 != id
                            {
                                let new_idx = tools_acc.keys().next_back().map_or(0, |k| k + 1);
                                active_index_map.insert(raw_idx, new_idx);
                                idx = new_idx;
                            }
                        }

                        let mut emit_start = false;
                        let entry = tools_acc.entry(idx).or_insert_with(|| {
                            emit_start = true;
                            let resolved_id = if id.is_empty() {
                                format!("call_{idx}")
                            } else {
                                id.to_string()
                            };
                            (resolved_id, name.to_string(), String::new())
                        });
                        let placeholder_id = format!("call_{idx}");
                        if !id.is_empty() && entry.0 == placeholder_id && entry.0 != id {
                            entry.0 = id.to_string();
                            emit_start = true;
                        }
                        if entry.1.is_empty() && !name.is_empty() {
                            entry.1 = name.to_string();
                            emit_start = true;
                        }
                        if emit_start
                            && tx
                                .send(Ok(StreamEvent::ToolCallStart {
                                    index: idx,
                                    call_id: entry.0.clone(),
                                    name: entry.1.clone(),
                                }))
                                .await
                                .is_err()
                        {
                            return;
                        }
                        if !args_delta.is_empty() {
                            entry.2.push_str(args_delta);
                            if tx
                                .send(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    delta: args_delta.to_string(),
                                }))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    if !saw_done && !saw_finish_reason {
        tracing::warn!(
            text_len = text_acc.len(),
            reasoning_len = reasoning_acc.len(),
            tool_count = tools_acc.len(),
            "OpenAI Chat stream ended unexpectedly before completion"
        );
        let _ = tx
            .send(Err(transport_failure(
                "OpenAI Chat stream ended unexpectedly before completion",
            )))
            .await;
        return;
    }

    if !tools_acc.is_empty() && finish == FinishReason::Stop {
        finish = FinishReason::ToolUse;
    }
    if !reasoning_acc.trim().is_empty() {
        let tuples: Vec<(String, String, String)> = tools_acc.values().cloned().collect();
        replay_cache.insert(
            &text_acc,
            &tuples,
            ReplayEntry::OpenAiReasoningContent(reasoning_acc),
        );
    }
    let _ = tx.send(Ok(StreamEvent::Done(finish))).await;
}

pub async fn probe(client: &reqwest::Client, cfg: &ExecutorConfig) -> (bool, Option<u16>, String) {
    let url = build_chat_url(&cfg.base_url);
    let is_deepseek = is_deepseek_target(&cfg.base_url, &cfg.model_id);
    let mut body = json!({
        "model": cfg.model_id.trim(),
        "messages": [{ "role": "user", "content": "ping" }],
        "stream": false,
    });
    if uses_max_completion_tokens(&cfg.model_id) {
        body["max_completion_tokens"] = json!(32);
    } else {
        body["max_tokens"] = json!(32);
    }
    if cfg.supports_thinking && !cfg.reasoning_effort.trim().is_empty() {
        let effort_raw = cfg.reasoning_effort.trim().to_ascii_lowercase();
        let effort = if is_deepseek {
            effort_raw.as_str()
        } else if effort_raw == "max" {
            "high"
        } else {
            effort_raw.as_str()
        };
        body["reasoning_effort"] = json!(effort);
    }
    let mut request = client
        .post(&url)
        .header("content-type", "application/json")
        .json(&body);
    if !cfg.api_key.trim().is_empty() {
        request = request.bearer_auth(cfg.api_key.trim());
    }
    match request.send().await {
        Ok(resp) => {
            let status = resp.status().as_u16();
            if resp.status().is_success() {
                (true, Some(status), "Connected (OpenAI Chat)".to_string())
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
    use crate::translate::InternalToolCall;
    use crate::wire::GeminiStreamBuilder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn builds_expected_urls_and_token_limit_fields() {
        assert_eq!(
            build_chat_url("https://api.deepseek.com"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            build_chat_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            build_chat_url("http://127.0.0.1:8080/v1/chat/completions"),
            "http://127.0.0.1:8080/v1/chat/completions"
        );

        assert!(uses_max_completion_tokens("gpt-5"));
        assert!(uses_max_completion_tokens("openai/o3-mini"));
        assert!(!uses_max_completion_tokens("deepseek-chat"));
    }

    #[tokio::test]
    async fn streams_high_volume_chunks_and_split_tool_metadata_without_dropping() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let mut sse = String::new();
            // 超过旧版 64 容量通道的 150 条连续增量分片，验证零丢字
            for i in 0..150 {
                sse.push_str(&format!(
                    "data: {{\"id\":\"chat-bulk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":\"x{i} \"}}}}]}}\n\n"
                ));
            }
            // 分片工具调用：chunk 0 只有 id，chunk 1 才给 function.name 和部分 args
            sse.push_str("data: {\"id\":\"chat-bulk\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_split_1\",\"type\":\"function\",\"function\":{}}]}}]}\n\n");
            sse.push_str("data: {\"id\":\"chat-bulk\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n");
            sse.push_str("data: {\"id\":\"chat-bulk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n");
            sse.push_str("data: [DONE]\n\n");

            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n{}",
                sse.len(),
                sse
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let cfg = ExecutorConfig {
            enabled: true,
            protocol: "openai-chat".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-test".into(),
            model_id: "deepseek-chat".into(),
            ..Default::default()
        };
        let req = InternalRequest {
            messages: vec![InternalMessage::User(vec![InternalPart::Text("go".into())])],
            max_output_tokens: 1024,
            ..Default::default()
        };
        let cache = Arc::new(ReplayCache::new());
        let (tx, mut rx) = mpsc::channel(4);
        let cfg_clone = cfg.clone();
        let cache_clone = cache.clone();
        tokio::spawn(async move {
            execute_stream(reqwest::Client::new(), cfg_clone, req, cache_clone, tx).await;
        });

        let mut builder = GeminiStreamBuilder::new();
        let mut text = String::new();
        while let Some(ev) = rx.recv().await {
            let ev = ev.unwrap();
            if let StreamEvent::TextDelta(ref s) = ev {
                text.push_str(s);
            }
            builder.apply(ev);
        }
        assert!(text.contains("x0 "));
        assert!(text.contains("x149 "));
        let finished = builder.finish();
        let fc = finished.candidates[0].content.parts[0]
            .function_call
            .as_ref()
            .expect("split tool call must survive");
        assert_eq!(fc.name, "read_file");
        assert_eq!(fc.id.as_deref(), Some("call_split_1"));
    }

    #[tokio::test]
    async fn streams_deepseek_reasoning_and_replays_from_memory_cache() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = concat!(
                "data: {\"id\":\"chat-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think step\"}}]}\n\n",
                "data: {\"id\":\"chat-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ds1\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}]}}]}\n\n",
                "data: {\"id\":\"chat-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"prompt_cache_hit_tokens\":8}}\n\n",
                "data: [DONE]\n\n"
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
            protocol: "openai-chat".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-test".into(),
            model_id: "deepseek-reasoner".into(),
            supports_thinking: true,
            reasoning_effort: "high".into(),
            ..Default::default()
        };
        let req = InternalRequest {
            system: Some("sys".into()),
            messages: vec![InternalMessage::User(vec![InternalPart::Text("go".into())])],
            max_output_tokens: 1024,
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

        let next_req = InternalRequest {
            messages: vec![InternalMessage::Assistant {
                text: String::new(),
                thinking: String::new(),
                tool_calls: vec![InternalToolCall {
                    call_id: "call_ds1".into(),
                    name: "read_file".into(),
                    // 故意加空格测试 JSON 规范化键命中
                    arguments_json: r#"{ "path" : "a.txt" }"#.into(),
                }],
            }],
            max_output_tokens: 1024,
            ..Default::default()
        };
        let body = build_chat_body(&cfg, &next_req, &cache, true);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][1]["reasoning_content"], "think step");
    }

    #[test]
    fn handles_planner_handoff_thinking_mode_tool_choice_and_gpt5_constraints() {
        let ds_cfg = ExecutorConfig {
            enabled: true,
            protocol: "openai-chat".into(),
            base_url: "https://api.deepseek.com".into(),
            api_key: "sk-ds".into(),
            model_id: "deepseek-flash".into(),
            supports_thinking: true,
            reasoning_effort: "max".into(),
            ..Default::default()
        };
        let handoff_req = InternalRequest {
            messages: vec![
                InternalMessage::User(vec![InternalPart::Text("plan task".into())]),
                InternalMessage::Assistant {
                    text: String::new(),
                    thinking: "Gemini planner decided to exit plan mode.".into(),
                    tool_calls: vec![InternalToolCall {
                        call_id: "call_plan_1".into(),
                        name: "exit_plan_mode".into(),
                        arguments_json: r#"{"plan":"fix"}"#.into(),
                    }],
                },
                InternalMessage::ToolResult {
                    call_id: "call_plan_1".into(),
                    name: "exit_plan_mode".into(),
                    output: "Plan mode is off".into(),
                },
                InternalMessage::Assistant {
                    text: String::new(),
                    thinking: String::new(),
                    tool_calls: vec![InternalToolCall {
                        call_id: "call_hist_2".into(),
                        name: "read_file".into(),
                        arguments_json: "{}".into(),
                    }],
                },
                InternalMessage::ToolResult {
                    call_id: "call_hist_2".into(),
                    name: "read_file".into(),
                    output: "ok".into(),
                },
            ],
            tools: vec![crate::translate::InternalTool {
                name: "read_file".into(),
                description: "read".into(),
                parameters: json!({"type":"object","properties":{}}),
            }],
            tool_choice: Some(InternalToolChoice::Specific("read_file".into())),
            stop_sequences: vec![
                "S1".into(),
                "S2".into(),
                "S3".into(),
                "S4".into(),
                "S5".into(),
            ],
            temperature: Some(0.5),
            top_p: Some(0.9),
            max_output_tokens: 16384,
            ..Default::default()
        };
        let cache = ReplayCache::new();
        let ds_body = build_chat_body(&ds_cfg, &handoff_req, &cache, true);
        assert_eq!(ds_body["reasoning_effort"], "max");
        assert_eq!(ds_body["tool_choice"], "auto");
        assert_eq!(ds_body["stop"], json!(["S1", "S2", "S3", "S4"]));
        assert_eq!(
            ds_body["messages"][1]["reasoning_content"],
            "Gemini planner decided to exit plan mode."
        );
        assert_eq!(ds_body["messages"][1]["content"], "");
        assert_eq!(ds_body["messages"][3]["reasoning_content"], "(continuing)");

        let gpt5_cfg = ExecutorConfig {
            enabled: true,
            protocol: "openai-chat".into(),
            base_url: "https://api.openai.com/v1".into(),
            api_key: "sk-oai".into(),
            model_id: "gpt-5".into(),
            supports_thinking: true,
            reasoning_effort: "max".into(),
            ..Default::default()
        };
        let oai_body = build_chat_body(&gpt5_cfg, &handoff_req, &cache, true);
        assert_eq!(oai_body["reasoning_effort"], "high");
        assert!(oai_body.get("max_completion_tokens").is_some());
        assert!(oai_body.get("temperature").is_none());
        assert!(oai_body.get("top_p").is_none());
    }
}
