//! 外置回归与边界契约测试：验证 `am-executor` 对非法工具参数、提前断流与工具槽位冲突的处理。

use std::sync::{Arc, RwLock};

use am_core::config::ExecutorConfig;
use am_executor::gateway::{ExecutorGateway, GatewayMetrics};
use am_executor::replay_cache::ReplayCache;
use am_executor::translate::anthropic::execute_stream as anthropic_execute_stream;
use am_executor::translate::openai_responses::execute_stream as responses_execute_stream;
use am_executor::translate::{
    FinishReason, InternalMessage, InternalPart, InternalRequest, StreamEvent,
};
use am_executor::wire::GeminiStreamBuilder;
use axum::http::StatusCode;
use axum::routing::post;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

fn build_malformed_builder(with_text: bool) -> GeminiStreamBuilder {
    let mut builder = GeminiStreamBuilder::new();
    if with_text {
        builder.apply(StreamEvent::ThinkingDelta("analyzing edit plan".into()));
        builder.apply(StreamEvent::TextDelta("继续完成编辑。".into()));
    }
    builder.apply(StreamEvent::ToolCallStart {
        index: 0,
        call_id: "call_00_ds".into(),
        name: "mcp_agy-fast_fast_apply_edits".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 0,
        delta: r#"{"edits":[{"secret":"TOP_SECRET_RAW_123","broken":"#.into(),
    });
    builder.apply(StreamEvent::Done(FinishReason::ToolUse));
    builder
}

#[test]
fn builder_rejects_malformed_tool_json_without_leaking_raw_arguments() {
    for with_text in [false, true] {
        let builder = build_malformed_builder(with_text);
        let fail = builder
            .try_finish()
            .expect_err("malformed sole tool call must fail instead of masquerading as STOP");
        assert_eq!(fail.status, StatusCode::BAD_GATEWAY);
        assert_eq!(fail.gemini_status, "UNAVAILABLE");
        assert!(fail.message.contains("mcp_agy-fast_fast_apply_edits"));
        assert!(fail.message.contains("bytes"));
        assert!(!fail.message.contains("TOP_SECRET_RAW_123"));
        let wire_err = fail.to_gemini_json();
        assert_eq!(wire_err["error"]["code"], 502);
        assert_eq!(wire_err["error"]["status"], "UNAVAILABLE");

        let fail_non_stream = build_malformed_builder(with_text)
            .try_into_non_streaming()
            .expect_err("non-streaming finish must also reject malformed sole tool call");
        assert_eq!(fail_non_stream.status, StatusCode::BAD_GATEWAY);
        assert_eq!(fail_non_stream.gemini_status, "UNAVAILABLE");
        assert!(fail_non_stream
            .message
            .contains("mcp_agy-fast_fast_apply_edits"));
        assert!(!fail_non_stream.message.contains("TOP_SECRET_RAW_123"));
    }
}

#[test]
fn builder_rejects_unnamed_tool_call_with_payload() {
    let mut builder = GeminiStreamBuilder::new();
    builder.apply(StreamEvent::ToolCallStart {
        index: 0,
        call_id: "call_x".into(),
        name: String::new(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 0,
        delta: r#"{"a":1}"#.into(),
    });
    builder.apply(StreamEvent::Done(FinishReason::ToolUse));

    let fail = builder
        .try_finish()
        .expect_err("unnamed tool call with payload must fail");
    assert_eq!(fail.status, StatusCode::BAD_GATEWAY);
    assert_eq!(fail.gemini_status, "UNAVAILABLE");
    assert!(fail.message.contains("<unnamed>"));
    assert!(fail.message.contains("missing function name"));
}

#[test]
fn builder_rejects_non_object_and_invalid_double_encoded_tool_arguments() {
    for (raw, expected) in [
        ("[1,2,3]", "expected JSON object"),
        ("42", "expected JSON object"),
        ("true", "expected JSON object"),
        ("\"[1,2]\"", "double-encoded"),
        ("\"{broken\"", "double-encoded"),
    ] {
        let mut builder = GeminiStreamBuilder::new();
        builder.apply(StreamEvent::ToolCallStart {
            index: 0,
            call_id: "call_bad".into(),
            name: "run".into(),
        });
        builder.apply(StreamEvent::ToolCallDelta {
            index: 0,
            delta: raw.into(),
        });
        builder.apply(StreamEvent::Done(FinishReason::ToolUse));

        let fail = builder
            .try_finish()
            .expect_err("non-object arguments must fail");
        assert!(
            fail.message.contains(expected),
            "raw={raw}, got={}",
            fail.message
        );
    }
}

#[test]
fn builder_unpacks_single_layer_double_encoded_json_object() {
    let mut builder = GeminiStreamBuilder::new();
    builder.apply(StreamEvent::ToolCallStart {
        index: 0,
        call_id: "call_wrapped".into(),
        name: "read_file".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 0,
        delta: "\"{\\\"path\\\":\\\"src/main.rs\\\"}\"".into(),
    });
    builder.apply(StreamEvent::ToolCallStart {
        index: 1,
        call_id: "call_empty".into(),
        name: "ping".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 1,
        delta: "\"   \"".into(),
    });
    builder.apply(StreamEvent::Done(FinishReason::ToolUse));

    let done = builder
        .try_finish()
        .expect("double-encoded object must unpack");
    assert_eq!(done.candidates[0].content.parts.len(), 2);
    let first = done.candidates[0].content.parts[0]
        .function_call
        .as_ref()
        .unwrap();
    assert_eq!(first.name, "read_file");
    assert_eq!(first.args, json!({ "path": "src/main.rs" }));
    let second = done.candidates[0].content.parts[1]
        .function_call
        .as_ref()
        .unwrap();
    assert_eq!(second.name, "ping");
    assert_eq!(second.args, json!({}));
}

#[test]
fn builder_preserves_valid_tool_when_sibling_tool_is_malformed() {
    let mut builder = GeminiStreamBuilder::new();
    builder.apply(StreamEvent::ToolCallStart {
        index: 0,
        call_id: "call_ok".into(),
        name: "read_file".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 0,
        delta: r#"{"path":"ok.rs"}"#.into(),
    });
    builder.apply(StreamEvent::ToolCallStart {
        index: 1,
        call_id: "call_bad".into(),
        name: "edit_file".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 1,
        delta: r#"{"half"#.into(),
    });
    builder.apply(StreamEvent::Done(FinishReason::ToolUse));

    let done = builder
        .try_finish()
        .expect("valid sibling tool call should survive partial failure");
    assert_eq!(done.candidates[0].content.parts.len(), 1);
    let fc = done.candidates[0].content.parts[0]
        .function_call
        .as_ref()
        .unwrap();
    assert_eq!(fc.name, "read_file");
    assert_eq!(fc.args, json!({ "path": "ok.rs" }));
}

#[test]
fn builder_drops_tool_calls_under_max_tokens_without_malformed_error() {
    let mut builder = GeminiStreamBuilder::new();
    builder.apply(StreamEvent::ToolCallStart {
        index: 0,
        call_id: "call_trunc".into(),
        name: "edit_file".into(),
    });
    builder.apply(StreamEvent::ToolCallDelta {
        index: 0,
        delta: r#"{"path":"a"#.into(),
    });
    builder.apply(StreamEvent::Done(FinishReason::Length));

    let done = builder
        .try_finish()
        .expect("MAX_TOKENS truncation should report MAX_TOKENS, not malformed error");
    assert!(done.candidates[0].content.parts.is_empty());
    assert_eq!(done.candidates[0].finish_reason, Some("MAX_TOKENS"));
}

async fn spawn_axum_mock(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

async fn spawn_raw_sse_once(body: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{body}"
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });
    format!("http://{addr}")
}

fn build_gateway(protocol: &str, base_url: &str) -> (Router, Arc<GatewayMetrics>) {
    let cfg = Arc::new(RwLock::new(ExecutorConfig {
        enabled: true,
        protocol: protocol.into(),
        base_url: base_url.to_string(),
        api_key: "sk-test".into(),
        model_id: "deepseek-flash".into(),
        display_name: "DeepSeek Flash".into(),
        supports_thinking: true,
        ..Default::default()
    }));
    let metrics = Arc::new(GatewayMetrics::default());
    let router = ExecutorGateway::with_metrics(cfg, metrics.clone()).router();
    (router, metrics)
}

async fn post_gateway(router: &Router, uri: &str, body: Value) -> (StatusCode, String) {
    let resp = router
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri(uri)
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn get_healthz(router: &Router) -> Value {
    let resp = router
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri("/healthz")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn gateway_streaming_sse_reports_error_frame_instead_of_stop_on_malformed_tool_args() {
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let sse = concat!(
                "data: {\"id\":\"ds-bad\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"analyzing edit\"}}]}\n\n",
                "data: {\"id\":\"ds-bad\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"继续完成编辑\"}}]}\n\n",
                "data: {\"id\":\"ds-bad\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_00_ds\",\"type\":\"function\",\"function\":{\"name\":\"mcp_agy-fast_fast_apply_edits\",\"arguments\":\"{\\\"edits\\\":[{\\\"secret\\\":\\\"LEAK_ME_999\\\",\\\"broken\\\":\"}}]}}]}\n\n",
                "data: {\"id\":\"ds-bad\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let base = spawn_axum_mock(mock).await;
    let (router, _metrics) = build_gateway("openai-chat", &base);

    let (status, body) = post_gateway(
        &router,
        "/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse",
        json!({ "contents": [{ "role": "user", "parts": [{ "text": "edit" }] }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("\"finishReason\":\"STOP\""),
        "malformed tool call must never terminate with STOP: {body}"
    );
    assert!(
        !body.contains("LEAK_ME_999"),
        "error frame must not leak raw arguments: {body}"
    );
    assert!(
        body.contains("\"error\""),
        "expected SSE error frame: {body}"
    );
    assert!(
        body.contains("\"UNAVAILABLE\""),
        "expected UNAVAILABLE: {body}"
    );
    assert!(
        body.contains("mcp_agy-fast_fast_apply_edits"),
        "expected tool name in error: {body}"
    );

    let hz = get_healthz(&router).await;
    let last_error = hz["lastError"].as_str().unwrap_or("");
    assert!(
        last_error.contains("mcp_agy-fast_fast_apply_edits"),
        "healthz lastError should record malformed tool error, got: {hz}"
    );
}

#[tokio::test]
async fn gateway_sse_preflight_returns_502_json_when_only_tool_call_is_malformed() {
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let sse = concat!(
                "data: {\"id\":\"ds-pre\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_00_pre\",\"type\":\"function\",\"function\":{\"name\":\"mcp_agy-fast_fast_apply_edits\",\"arguments\":\"{\\\"edits\\\":[{\\\"half\\\":\"}}]}}]}\n\n",
                "data: {\"id\":\"ds-pre\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let base = spawn_axum_mock(mock).await;
    let (router, _metrics) = build_gateway("openai-chat", &base);

    let (status, body) = post_gateway(
        &router,
        "/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse",
        json!({ "contents": [{ "role": "user", "parts": [{ "text": "edit" }] }] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["error"]["code"], 502);
    assert_eq!(parsed["error"]["status"], "UNAVAILABLE");
    assert!(parsed["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("mcp_agy-fast_fast_apply_edits"));

    let hz = get_healthz(&router).await;
    assert!(hz["lastError"]
        .as_str()
        .unwrap_or("")
        .contains("mcp_agy-fast_fast_apply_edits"));
}

#[tokio::test]
async fn gateway_non_sse_and_generate_return_502_on_malformed_tool_args() {
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let sse = concat!(
                "data: {\"id\":\"ds-non-sse\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_00_ns\",\"type\":\"function\",\"function\":{\"name\":\"run\",\"arguments\":\"{\\\"cmd\\\":\\\"echo\"}}]}}]}\n\n",
                "data: {\"id\":\"ds-non-sse\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let base = spawn_axum_mock(mock).await;
    let (router, _metrics) = build_gateway("openai-chat", &base);
    let payload = json!({ "contents": [{ "role": "user", "parts": [{ "text": "run" }] }] });

    for uri in [
        "/v1beta/models/am-exec-primary:streamGenerateContent",
        "/v1beta/models/am-exec-primary:generateContent",
    ] {
        let (status, body) = post_gateway(&router, uri, payload.clone()).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "uri={uri}, body={body}");
        let parsed: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["error"]["code"], 502);
        assert_eq!(parsed["error"]["status"], "UNAVAILABLE");
    }
}

#[tokio::test]
async fn gateway_early_eof_mid_stream_reports_error_frame_without_stop() {
    let partial = concat!(
        "data: {\"id\":\"chat-eof\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking...\"}}]}\n\n",
        "data: {\"id\":\"chat-eof\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_eof\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a\"}}]}}]}\n\n"
    )
    .to_string();
    let base = spawn_raw_sse_once(partial).await;
    let (router, _metrics) = build_gateway("openai-chat", &base);

    let (status, body) = post_gateway(
        &router,
        "/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse",
        json!({ "contents": [{ "role": "user", "parts": [{ "text": "read" }] }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !body.contains("\"finishReason\":\"STOP\""),
        "truncated stream must not emit STOP: {body}"
    );
    assert!(
        body.contains("\"error\""),
        "expected SSE error frame: {body}"
    );
    assert!(
        body.contains("ended unexpectedly before completion"),
        "expected premature completion detail: {body}"
    );

    let hz = get_healthz(&router).await;
    assert!(
        hz["lastError"]
            .as_str()
            .unwrap_or("")
            .contains("ended unexpectedly before completion"),
        "healthz lastError should record premature EOF: {hz}"
    );
}

#[tokio::test]
async fn gateway_openai_chat_colliding_tool_index_preserves_both_calls() {
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let sse = concat!(
                "data: {\"id\":\"chat-collide\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_00_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.rs\\\"}\"}}]}}]}\n\n",
                "data: {\"id\":\"chat-collide\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_00_b\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"b.rs\\\"}\"}}]}}]}\n\n",
                "data: {\"id\":\"chat-collide\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                sse,
            )
        }),
    );
    let base = spawn_axum_mock(mock).await;
    let (router, _metrics) = build_gateway("openai-chat", &base);

    let (status, body) = post_gateway(
        &router,
        "/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse",
        json!({ "contents": [{ "role": "user", "parts": [{ "text": "read both" }] }] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.contains("\"error\""), "unexpected error: {body}");
    assert!(body.contains("\"call_00_a\""), "missing first call: {body}");
    assert!(body.contains("\"a.rs\""), "missing first args: {body}");
    assert!(
        body.contains("\"call_00_b\""),
        "missing second call: {body}"
    );
    assert!(body.contains("\"b.rs\""), "missing second args: {body}");
}

#[tokio::test]
async fn translate_streams_reject_premature_eof_across_protocols() {
    // Anthropic premature EOF after partial text
    let anthropic_partial = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_eof\",\"usage\":{\"input_tokens\":5}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"partial\"}}\n\n"
    )
    .to_string();
    let anthropic_base = spawn_raw_sse_once(anthropic_partial).await;
    let anthropic_cfg = ExecutorConfig {
        enabled: true,
        protocol: "anthropic".into(),
        base_url: anthropic_base,
        api_key: "sk-ant".into(),
        model_id: "claude-sonnet".into(),
        ..Default::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let req = InternalRequest {
        messages: vec![InternalMessage::User(vec![InternalPart::Text("hi".into())])],
        max_output_tokens: 1024,
        ..Default::default()
    };
    anthropic_execute_stream(
        reqwest::Client::new(),
        anthropic_cfg,
        req,
        Arc::new(ReplayCache::new()),
        tx,
    )
    .await;
    let mut anthropic_err = None;
    while let Some(item) = rx.recv().await {
        if let Err(fail) = item {
            anthropic_err = Some(fail);
            break;
        }
    }
    let anthropic_err = anthropic_err.expect("Anthropic premature EOF must error");
    assert!(anthropic_err
        .message
        .contains("Anthropic stream ended unexpectedly before completion"));

    // OpenAI Responses premature EOF after partial text
    let responses_partial = concat!(
        "data: {\"type\":\"response.in_progress\",\"response\":{\"id\":\"resp_eof\"}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n"
    )
    .to_string();
    let responses_base = spawn_raw_sse_once(responses_partial).await;
    let responses_cfg = ExecutorConfig {
        enabled: true,
        protocol: "openai-responses".into(),
        base_url: responses_base,
        api_key: "sk-test".into(),
        model_id: "gpt-5".into(),
        supports_thinking: true,
        reasoning_effort: "high".into(),
        ..Default::default()
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let req = InternalRequest {
        messages: vec![InternalMessage::User(vec![InternalPart::Text("hi".into())])],
        max_output_tokens: 1024,
        ..Default::default()
    };
    responses_execute_stream(
        reqwest::Client::new(),
        responses_cfg,
        req,
        Arc::new(ReplayCache::new()),
        tx,
    )
    .await;
    let mut responses_err = None;
    while let Some(item) = rx.recv().await {
        if let Err(fail) = item {
            responses_err = Some(fail);
            break;
        }
    }
    let responses_err = responses_err.expect("Responses premature EOF must error");
    assert!(responses_err
        .message
        .contains("OpenAI Responses stream ended unexpectedly before completion"));
    assert_eq!(responses_err.status, StatusCode::BAD_GATEWAY);
}
