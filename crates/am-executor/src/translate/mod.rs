//! 内部统一协议抽象、脱敏错误映射与异步 SSE 事件读取器。

pub mod anthropic;
pub mod openai_chat;
pub mod openai_responses;

use std::pin::Pin;
use std::sync::Arc;

use axum::http::StatusCode;
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use am_core::config::ExecutorConfig;

use crate::replay_cache::ReplayCache;

#[derive(Clone, Debug, PartialEq)]
pub enum InternalPart {
    Text(String),
    Image {
        mime_type: String,
        data_base64: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct InternalToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments_json: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InternalMessage {
    User(Vec<InternalPart>),
    Assistant {
        text: String,
        thinking: String,
        tool_calls: Vec<InternalToolCall>,
    },
    ToolResult {
        call_id: String,
        name: String,
        output: String,
    },
}

#[derive(Clone, Debug)]
pub struct InternalTool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InternalToolChoice {
    Auto,
    None,
    Required,
    Specific(String),
}

#[derive(Clone, Debug, Default)]
pub struct InternalRequest {
    pub system: Option<String>,
    pub messages: Vec<InternalMessage>,
    pub tools: Vec<InternalTool>,
    pub tool_choice: Option<InternalToolChoice>,
    pub stop_sequences: Vec<String>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub max_output_tokens: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishReason {
    Stop,
    ToolUse,
    Length,
}

#[derive(Clone, Debug, Default)]
pub struct TokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub cached_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

#[derive(Clone, Debug)]
pub enum StreamEvent {
    Start {
        response_id: String,
    },
    TextDelta(String),
    ThinkingDelta(String),
    ToolCallStart {
        index: usize,
        call_id: String,
        name: String,
    },
    ToolCallDelta {
        index: usize,
        delta: String,
    },
    Usage(TokenUsage),
    Done(FinishReason),
}

#[derive(Clone, Debug)]
pub struct TranslateFailure {
    pub status: StatusCode,
    pub gemini_status: &'static str,
    pub message: String,
}

impl TranslateFailure {
    pub fn to_gemini_json(&self) -> Value {
        json!({
            "error": {
                "code": self.status.as_u16(),
                "message": self.message,
                "status": self.gemini_status,
            }
        })
    }
}

fn sanitize_upstream_error_detail(raw_body: &str) -> Option<String> {
    let extracted = serde_json::from_str::<Value>(raw_body.trim())
        .ok()
        .and_then(|v| {
            v.get("error")
                .and_then(|e| {
                    e.get("message")
                        .or_else(|| e.get("detail"))
                        .and_then(Value::as_str)
                })
                .or_else(|| {
                    v.get("message")
                        .or_else(|| v.get("detail"))
                        .and_then(Value::as_str)
                })
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            raw_body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_string()
        });

    let collapsed: String = extracted.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }

    let mut sanitized_tokens = Vec::new();
    let mut skip_next_bearer_token = false;
    for tok in collapsed.split(' ') {
        if skip_next_bearer_token {
            sanitized_tokens.push("[REDACTED]".to_string());
            skip_next_bearer_token = false;
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        if lower == "bearer" {
            sanitized_tokens.push("Bearer".to_string());
            skip_next_bearer_token = true;
            continue;
        }
        if lower.contains("http://") || lower.contains("https://") {
            sanitized_tokens.push("[URL]".to_string());
            continue;
        }
        let trimmed_punct =
            tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        if trimmed_punct.starts_with("sk-")
            || trimmed_punct.starts_with("AIza")
            || trimmed_punct.starts_with("xoxb-")
            || trimmed_punct.starts_with("ghp_")
        {
            sanitized_tokens.push("[REDACTED]".to_string());
            continue;
        }
        sanitized_tokens.push(tok.to_string());
    }

    let joined = sanitized_tokens.join(" ");
    let mut chars = joined.chars();
    let truncated: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        Some(format!("{truncated}…"))
    } else {
        Some(truncated)
    }
}

/// 映射上游 HTTP 失败为脱敏的 Gemini 错误结构（绝不回显原始 URL、API Key 或上游堆栈）
pub fn map_upstream_error(status_code: u16, raw_body: &str) -> TranslateFailure {
    let lower = raw_body.to_ascii_lowercase();
    let is_context_overflow = [
        "context_length_exceeded",
        "maximum context length",
        "context length exceeded",
        "context window exceeded",
        "prompt is too long",
        "exceeds the maximum context",
        "too many tokens",
    ]
    .iter()
    .any(|m| lower.contains(m));

    let detail_suffix = sanitize_upstream_error_detail(raw_body)
        .map(|d| format!(": {d}"))
        .unwrap_or_default();

    if status_code == 401 {
        return TranslateFailure {
            status: StatusCode::UNAUTHORIZED,
            gemini_status: "UNAUTHENTICATED",
            message: format!("Executor upstream rejected credentials (HTTP 401){detail_suffix}"),
        };
    }
    if status_code == 403 {
        return TranslateFailure {
            status: StatusCode::FORBIDDEN,
            gemini_status: "PERMISSION_DENIED",
            message: format!("Executor upstream denied access (HTTP 403){detail_suffix}"),
        };
    }
    if status_code == 404 {
        return TranslateFailure {
            status: StatusCode::NOT_FOUND,
            gemini_status: "NOT_FOUND",
            message: format!(
                "Executor upstream endpoint or model not found (HTTP 404){detail_suffix}"
            ),
        };
    }
    if status_code == 429 {
        return TranslateFailure {
            status: StatusCode::TOO_MANY_REQUESTS,
            gemini_status: "RESOURCE_EXHAUSTED",
            message: format!("Executor upstream rate limit exceeded (HTTP 429){detail_suffix}"),
        };
    }
    if is_context_overflow {
        return TranslateFailure {
            status: StatusCode::BAD_REQUEST,
            gemini_status: "INVALID_ARGUMENT",
            message: format!(
                "Executor request exceeds upstream model context limit{detail_suffix}"
            ),
        };
    }
    if (400..500).contains(&status_code) {
        return TranslateFailure {
            status: StatusCode::BAD_REQUEST,
            gemini_status: "INVALID_ARGUMENT",
            message: format!(
                "Executor upstream rejected request (HTTP {status_code}){detail_suffix}"
            ),
        };
    }
    TranslateFailure {
        status: StatusCode::BAD_GATEWAY,
        gemini_status: "UNAVAILABLE",
        message: format!("Executor upstream returned HTTP {status_code}{detail_suffix}"),
    }
}

pub fn transport_failure(detail: &str) -> TranslateFailure {
    TranslateFailure {
        status: StatusCode::BAD_GATEWAY,
        gemini_status: "BAD_GATEWAY",
        message: detail.to_string(),
    }
}

pub fn assistant_tool_tuples(calls: &[InternalToolCall]) -> Vec<(String, String, String)> {
    calls
        .iter()
        .map(|c| (c.call_id.clone(), c.name.clone(), c.arguments_json.clone()))
        .collect()
}

/// 分派流式执行到对应协议转换器
pub async fn stream_execute(
    client: reqwest::Client,
    cfg: ExecutorConfig,
    req: InternalRequest,
    replay_cache: Arc<ReplayCache>,
) -> mpsc::Receiver<Result<StreamEvent, TranslateFailure>> {
    let (tx, rx) = mpsc::channel(128);
    let protocol = cfg.protocol.trim().to_ascii_lowercase();
    tokio::spawn(async move {
        match protocol.as_str() {
            "openai-responses" | "responses" => {
                openai_responses::execute_stream(client, cfg, req, replay_cache, tx).await;
            }
            "anthropic" | "anthropic-messages" => {
                anthropic::execute_stream(client, cfg, req, replay_cache, tx).await;
            }
            _ => {
                openai_chat::execute_stream(client, cfg, req, replay_cache, tx).await;
            }
        }
    });
    rx
}

/// 异步 SSE 读取器：跨 TCP chunk 缓冲并按事件逐条 yield，支持下游 `tx.send().await` 背压
pub struct SseReader {
    stream: Pin<Box<dyn Stream<Item = Result<Bytes, reqwest::Error>> + Send>>,
    buf: Vec<u8>,
    current_event: String,
    current_data: String,
    eof: bool,
}

impl SseReader {
    pub fn new(response: reqwest::Response) -> Self {
        Self {
            stream: Box::pin(response.bytes_stream()),
            buf: Vec::new(),
            current_event: String::new(),
            current_data: String::new(),
            eof: false,
        }
    }

    pub async fn next_event(&mut self) -> Result<Option<(String, String)>, String> {
        loop {
            while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let mut line_bytes = self.buf.drain(..=pos).collect::<Vec<u8>>();
                if line_bytes.ends_with(b"\n") {
                    line_bytes.pop();
                }
                if line_bytes.ends_with(b"\r") {
                    line_bytes.pop();
                }
                let line = String::from_utf8_lossy(&line_bytes);
                if line.is_empty() {
                    if !self.current_data.is_empty() {
                        let ev = std::mem::take(&mut self.current_event);
                        let data = std::mem::take(&mut self.current_data);
                        return Ok(Some((ev, data)));
                    }
                    self.current_event.clear();
                } else if let Some(ev) = line.strip_prefix("event:") {
                    self.current_event = ev.trim().to_string();
                } else if let Some(data) = line.strip_prefix("data:") {
                    let piece = data.strip_prefix(' ').unwrap_or(data);
                    if !self.current_data.is_empty() {
                        self.current_data.push('\n');
                    }
                    self.current_data.push_str(piece);
                }
            }

            if self.eof {
                if !self.buf.is_empty() {
                    let remaining = std::mem::take(&mut self.buf);
                    let line = String::from_utf8_lossy(&remaining);
                    let trimmed = line.trim_end_matches('\r');
                    if let Some(ev) = trimmed.strip_prefix("event:") {
                        self.current_event = ev.trim().to_string();
                    } else if let Some(data) = trimmed.strip_prefix("data:") {
                        let piece = data.strip_prefix(' ').unwrap_or(data);
                        if !self.current_data.is_empty() {
                            self.current_data.push('\n');
                        }
                        self.current_data.push_str(piece);
                    }
                }
                if !self.current_data.is_empty() {
                    let ev = std::mem::take(&mut self.current_event);
                    let data = std::mem::take(&mut self.current_data);
                    return Ok(Some((ev, data)));
                }
                return Ok(None);
            }

            match self.stream.next().await {
                Some(Ok(chunk)) => self.buf.extend_from_slice(&chunk),
                Some(Err(e)) => return Err(format!("SSE stream read error: {e}")),
                None => self.eof = true,
            }
        }
    }
}

/// 生成上游连接探测结果
pub async fn probe_connection(
    client: &reqwest::Client,
    cfg: &ExecutorConfig,
) -> (bool, Option<u16>, String) {
    let protocol = cfg.protocol.trim().to_ascii_lowercase();
    match protocol.as_str() {
        "openai-responses" | "responses" => openai_responses::probe(client, cfg).await,
        "anthropic" | "anthropic-messages" => anthropic::probe(client, cfg).await,
        _ => openai_chat::probe(client, cfg).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_upstream_errors_accurately_and_redacts_secrets() {
        let bad = map_upstream_error(
            400,
            r#"{"error":{"message":"Missing `reasoning_content` at https://api.deepseek.com/v1 with Bearer sk-secret-token-123456"}}"#,
        );
        assert_eq!(bad.status, StatusCode::BAD_REQUEST);
        assert_eq!(bad.gemini_status, "INVALID_ARGUMENT");
        assert!(bad.message.contains("Missing `reasoning_content`"));
        assert!(!bad.message.contains("https://api.deepseek.com"));
        assert!(!bad.message.contains("sk-secret-token-123456"));

        let unprocessable = map_upstream_error(422, r#"{"detail":"invalid schema"}"#);
        assert_eq!(unprocessable.status, StatusCode::BAD_REQUEST);
        assert_eq!(unprocessable.gemini_status, "INVALID_ARGUMENT");
        assert!(unprocessable.message.contains("invalid schema"));

        let forbidden = map_upstream_error(403, "model access denied for sk-abc123");
        assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
        assert_eq!(forbidden.gemini_status, "PERMISSION_DENIED");
        assert!(!forbidden.message.contains("sk-abc123"));

        let missing = map_upstream_error(404, r#"{"error":{"message":"model not found"}}"#);
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
        assert_eq!(missing.gemini_status, "NOT_FOUND");
        assert!(missing.message.contains("model not found"));
    }
}
