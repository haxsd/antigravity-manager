//! OpenAI Responses API 协议转换器（支持 `reasoning.encrypted_content` 内存回放与背压流）。

use std::collections::HashMap;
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

pub fn build_responses_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/responses") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/responses")
    } else {
        format!("{trimmed}/v1/responses")
    }
}

pub fn build_responses_body(
    cfg: &ExecutorConfig,
    req: &InternalRequest,
    replay_cache: &ReplayCache,
    stream: bool,
) -> Value {
    let mut input = Vec::<Value>::new();
    for msg in &req.messages {
        match msg {
            InternalMessage::User(parts) => {
                let content: Vec<Value> = parts
                    .iter()
                    .map(|p| match p {
                        InternalPart::Text(t) => json!({ "type": "input_text", "text": t }),
                        InternalPart::Image {
                            mime_type,
                            data_base64,
                        } => json!({
                            "type": "input_image",
                            "image_url": format!("data:{mime_type};base64,{data_base64}")
                        }),
                    })
                    .collect();
                input.push(json!({ "type": "message", "role": "user", "content": content }));
            }
            InternalMessage::Assistant {
                text, tool_calls, ..
            } => {
                let tuples = assistant_tool_tuples(tool_calls);
                if let Some(ReplayEntry::OpenAiResponsesItems(items)) =
                    replay_cache.lookup(text, &tuples)
                {
                    input.extend(items);
                }
                if !text.is_empty() {
                    input.push(json!({
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": text }],
                    }));
                }
                for tc in tool_calls {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": tc.call_id,
                        "name": tc.name,
                        "arguments": tc.arguments_json,
                    }));
                }
            }
            InternalMessage::ToolResult {
                call_id, output, ..
            } => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": output,
                }));
            }
        }
    }

    let mut body = json!({
        "model": cfg.model_id.trim(),
        "input": input,
        "max_output_tokens": req.max_output_tokens,
        "store": false,
        "stream": stream,
    });
    if let Some(sys) = &req.system {
        if !sys.trim().is_empty() {
            body["instructions"] = json!(sys);
        }
    }
    if cfg.supports_thinking {
        let effort_raw = cfg.reasoning_effort.trim().to_ascii_lowercase();
        let effort = match effort_raw.as_str() {
            "" => "medium",
            "max" => "high",
            other => other,
        };
        body["reasoning"] = json!({ "effort": effort, "summary": "auto" });
        body["include"] = json!(["reasoning.encrypted_content"]);
    }
    let suppress_tools = matches!(req.tool_choice, Some(InternalToolChoice::None));
    if !req.tools.is_empty() && !suppress_tools {
        let tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect();
        body["tools"] = Value::Array(tools);
        if let Some(choice) = &req.tool_choice {
            body["tool_choice"] = match choice {
                InternalToolChoice::Auto => json!("auto"),
                InternalToolChoice::None => json!("none"),
                InternalToolChoice::Required => json!("required"),
                InternalToolChoice::Specific(name) => {
                    if req.tools.iter().any(|t| t.name == *name) {
                        json!({ "type": "function", "name": name })
                    } else {
                        json!("auto")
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
    let url = build_responses_url(&cfg.base_url);
    let body = build_responses_body(&cfg, &req, &replay_cache, true);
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
                    "Failed to connect to OpenAI Responses upstream: {e}"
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
    let mut reasoning_items = Vec::<Value>::new();
    let mut tools_by_item_id: HashMap<String, usize> = HashMap::new();
    let mut tools_list: Vec<(String, String, String)> = Vec::new();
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
        let trimmed = data.trim();
        if trimmed == "[DONE]" {
            saw_terminal = true;
            break;
        }
        let payload = match serde_json::from_str::<Value>(trimmed) {
            Ok(payload) => payload,
            Err(err) => {
                tracing::warn!(
                    raw_len = trimmed.len(),
                    error = %err,
                    "Skipped malformed JSON SSE event from OpenAI Responses upstream"
                );
                continue;
            }
        };
        let kind = payload
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or(&event_name);

        if !started {
            started = true;
            let id = payload
                .get("response")
                .and_then(|r| r.get("id"))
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

        match kind {
            "response.output_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty() {
                        text_acc.push_str(delta);
                        if tx
                            .send(Ok(StreamEvent::TextDelta(delta.to_string())))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                if let Some(delta) = payload.get("delta").and_then(Value::as_str) {
                    if !delta.is_empty()
                        && tx
                            .send(Ok(StreamEvent::ThinkingDelta(delta.to_string())))
                            .await
                            .is_err()
                    {
                        return;
                    }
                }
            }
            "response.output_item.added" => {
                if let Some(item) = payload.get("item").and_then(Value::as_object) {
                    if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let item_id = item
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or(&item_id)
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let idx = *tools_by_item_id.entry(item_id).or_insert_with(|| {
                            let idx = tools_list.len();
                            tools_list.push((call_id.clone(), name.clone(), String::new()));
                            idx
                        });
                        if let Some(entry) = tools_list.get_mut(idx) {
                            if !call_id.is_empty() {
                                entry.0 = call_id.clone();
                            }
                            if !name.is_empty() {
                                entry.1 = name.clone();
                            }
                        }
                        if tx
                            .send(Ok(StreamEvent::ToolCallStart {
                                index: idx,
                                call_id,
                                name,
                            }))
                            .await
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            "response.function_call_arguments.delta" => {
                let item_id = payload.get("item_id").and_then(Value::as_str).unwrap_or("");
                let delta = payload.get("delta").and_then(Value::as_str).unwrap_or("");
                if let Some(&idx) = tools_by_item_id.get(item_id) {
                    if let Some(entry) = tools_list.get_mut(idx) {
                        entry.2.push_str(delta);
                        if !delta.is_empty()
                            && tx
                                .send(Ok(StreamEvent::ToolCallDelta {
                                    index: idx,
                                    delta: delta.to_string(),
                                }))
                                .await
                                .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            "response.output_item.done" => {
                if let Some(item) = payload.get("item") {
                    if item.get("type").and_then(Value::as_str) == Some("reasoning")
                        && item
                            .get("encrypted_content")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                    {
                        reasoning_items.push(item.clone());
                    } else if item.get("type").and_then(Value::as_str) == Some("function_call") {
                        let item_id = item.get("id").and_then(Value::as_str).unwrap_or("");
                        let call_id = item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or(item_id)
                            .to_string();
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let args = item.get("arguments").and_then(Value::as_str).unwrap_or("");

                        let (idx, newly_created) = match tools_by_item_id.get(item_id).copied() {
                            Some(idx) => (idx, false),
                            None => {
                                let idx = tools_list.len();
                                tools_by_item_id.insert(item_id.to_string(), idx);
                                tools_list.push((call_id.clone(), name.clone(), String::new()));
                                (idx, true)
                            }
                        };
                        let mut meta_updated = newly_created;
                        if let Some(entry) = tools_list.get_mut(idx) {
                            if entry.0.is_empty() && !call_id.is_empty() {
                                entry.0 = call_id.clone();
                                meta_updated = true;
                            }
                            if entry.1.is_empty() && !name.is_empty() {
                                entry.1 = name.clone();
                                meta_updated = true;
                            }
                            if meta_updated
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
                            if entry.2.is_empty() && !args.is_empty() {
                                entry.2.push_str(args);
                                if tx
                                    .send(Ok(StreamEvent::ToolCallDelta {
                                        index: idx,
                                        delta: args.to_string(),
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
            "response.completed" | "response.incomplete" => {
                saw_terminal = true;
                if kind == "response.incomplete" {
                    finish = FinishReason::Length;
                }
                if let Some(usage) = payload
                    .get("response")
                    .and_then(|r| r.get("usage"))
                    .and_then(Value::as_object)
                {
                    let input = usage.get("input_tokens").and_then(Value::as_u64);
                    let output = usage.get("output_tokens").and_then(Value::as_u64);
                    let total = usage.get("total_tokens").and_then(Value::as_u64);
                    let cached = usage
                        .get("input_tokens_details")
                        .and_then(|d| d.get("cached_tokens"))
                        .and_then(Value::as_u64);
                    let reasoning = usage
                        .get("output_tokens_details")
                        .and_then(|d| d.get("reasoning_tokens"))
                        .and_then(Value::as_u64);
                    if tx
                        .send(Ok(StreamEvent::Usage(TokenUsage {
                            input_tokens: input,
                            output_tokens: output,
                            total_tokens: total,
                            cached_tokens: cached,
                            reasoning_tokens: reasoning,
                        })))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                break;
            }
            "response.failed" | "error" => {
                let raw_msg = payload
                    .get("response")
                    .and_then(|r| r.get("error"))
                    .and_then(|e| e.get("message"))
                    .or_else(|| payload.get("error").and_then(|e| e.get("message")))
                    .and_then(Value::as_str)
                    .unwrap_or("Responses stream failed");
                let _ = tx.send(Err(map_upstream_error(502, raw_msg))).await;
                return;
            }
            _ => {}
        }
    }

    if !saw_terminal {
        tracing::warn!(
            text_len = text_acc.len(),
            reasoning_count = reasoning_items.len(),
            tool_count = tools_list.len(),
            "OpenAI Responses stream ended unexpectedly before completion"
        );
        let _ = tx
            .send(Err(transport_failure(
                "OpenAI Responses stream ended unexpectedly before completion",
            )))
            .await;
        return;
    }
    if !tools_list.is_empty() && finish == FinishReason::Stop {
        finish = FinishReason::ToolUse;
    }
    if !reasoning_items.is_empty() {
        replay_cache.insert(
            &text_acc,
            &tools_list,
            ReplayEntry::OpenAiResponsesItems(reasoning_items),
        );
    }
    let _ = tx.send(Ok(StreamEvent::Done(finish))).await;
}

pub async fn probe(client: &reqwest::Client, cfg: &ExecutorConfig) -> (bool, Option<u16>, String) {
    let url = build_responses_url(&cfg.base_url);
    let body = json!({
        "model": cfg.model_id.trim(),
        "input": [{ "type": "message", "role": "user", "content": "ping" }],
        "max_output_tokens": 16,
        "store": false,
        "stream": false,
    });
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
                (
                    true,
                    Some(status),
                    "Connected (OpenAI Responses)".to_string(),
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
    use crate::wire::GeminiStreamBuilder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn caches_encrypted_reasoning_items_without_leaking_to_gemini_wire() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let sse = concat!(
                "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"thinking...\"}\n\n",
                "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"encrypted_content\":\"cipher_secret\"}}\n\n",
                "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_r1\",\"name\":\"run_cmd\"}}\n\n",
                "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"cmd\\\":\\\"ls\\\"}\"}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"usage\":{\"input_tokens\":20,\"output_tokens\":8}}}\n\n"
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
            protocol: "openai-responses".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-test".into(),
            model_id: "gpt-5".into(),
            supports_thinking: true,
            reasoning_effort: "high".into(),
            ..Default::default()
        };
        let req = InternalRequest {
            messages: vec![InternalMessage::User(vec![InternalPart::Text("hi".into())])],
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
        let wire_done = builder.finish();
        let serialized_wire = serde_json::to_string(&wire_done).unwrap();
        assert!(!serialized_wire.contains("cipher_secret"));
        assert_eq!(
            wire_done.candidates[0].content.parts[0]
                .thought_signature
                .as_deref(),
            Some(crate::wire::PLACEHOLDER_THOUGHT_SIGNATURE)
        );

        let follow_up = InternalRequest {
            messages: vec![
                InternalMessage::User(vec![InternalPart::Text("hi".into())]),
                InternalMessage::Assistant {
                    text: String::new(),
                    thinking: String::new(),
                    tool_calls: vec![crate::translate::InternalToolCall {
                        call_id: "call_r1".into(),
                        name: "run_cmd".into(),
                        arguments_json: r#"{"cmd":"ls"}"#.into(),
                    }],
                },
            ],
            max_output_tokens: 1024,
            ..Default::default()
        };
        let body = build_responses_body(&cfg, &follow_up, &cache, true);
        assert_eq!(body["input"][0]["type"], "message");
        assert_eq!(body["reasoning"]["summary"], "auto");
        assert_eq!(body["input"][1]["type"], "reasoning");
        assert_eq!(body["input"][1]["encrypted_content"], "cipher_secret");
        assert_eq!(body["input"][2]["type"], "function_call");
    }
}
