//! MCP Streamable HTTP 端点（JSON-RPC 2.0）与健康检查。

use std::time::Instant;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::ApiState;
use crate::security::redact_secrets;
use crate::tools;

pub const MCP_SERVER_NAME: &str = "antigravity-bridge";
pub const SUPPORTED_MCP_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];

fn cors_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "authorization, content-type, mcp-session-id, mcp-protocol-version, last-event-id",
        ),
    );
    h.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("mcp-session-id, www-authenticate"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h
}

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut resp = (status, Json(body)).into_response();
    for (k, v) in cors_headers().iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    resp
}

fn empty_response(status: StatusCode, extra: HeaderMap) -> Response {
    let mut resp = status.into_response();
    for (k, v) in cors_headers().iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    for (k, v) in extra.iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    resp
}

/// 推导对外基地址（优先级：用户显式覆盖 > 自动探测的公网地址 > 请求头 > 回环）。
pub fn resolve_public_base(state: &ApiState, headers: &HeaderMap) -> String {
    if let Some(base) = crate::state::PublicBaseUrl::from_config(&state.manager.config()).base {
        return base;
    }
    if let Some(base) = state.manager.cached_public_base() {
        return base;
    }
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let proto = headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("http");
        let host = host.split(',').next().unwrap_or(host).trim();
        if !host.is_empty() {
            return format!("{proto}://{host}");
        }
    }
    format!("http://127.0.0.1:{}", state.manager.status().port)
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let rest = raw
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| raw.trim().strip_prefix("bearer "))?;
    let token = rest.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

pub(crate) fn unauthorized(state: &ApiState, headers: &HeaderMap) -> Response {
    let base = resolve_public_base(state, headers);
    let mut extra = HeaderMap::new();
    let challenge =
        format!("Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource\"");
    if let Ok(v) = HeaderValue::from_str(&challenge) {
        extra.insert(header::WWW_AUTHENTICATE, v);
    }
    empty_response(StatusCode::UNAUTHORIZED, extra)
}

pub async fn handle_health() -> Response {
    let body = json!({
        "ok": true,
        "service": "antigravity-bridge",
        "version": env!("CARGO_PKG_VERSION"),
    });
    json_response(StatusCode::OK, body)
}

pub async fn handle_options() -> Response {
    empty_response(StatusCode::NO_CONTENT, HeaderMap::new())
}

pub async fn handle_mcp_get() -> Response {
    // 本实现不使用服务端主动推送通道，返回 405 让客户端回退到 POST。
    empty_response(StatusCode::METHOD_NOT_ALLOWED, HeaderMap::new())
}

pub async fn handle_mcp_delete() -> Response {
    empty_response(StatusCode::OK, HeaderMap::new())
}

pub async fn handle_mcp_post(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let token = match bearer_token(&headers) {
        Some(t) => t,
        None => return unauthorized(&state, &headers),
    };
    match state.manager.store().validate_access_token(&token) {
        Ok(Some(_family)) => {}
        _ => return unauthorized(&state, &headers),
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({"jsonrpc":"2.0","id":Value::Null,"error":{"code":-32700,"message":format!("Parse error: {e}")}}),
            )
        }
    };

    let accepts_sse = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.contains("text/event-stream"))
        .unwrap_or(false);
    let wants_progress = payload
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("progressToken"))
        .is_some();

    if payload
        .get("method")
        .and_then(|m| m.as_str())
        .map(|m| m.starts_with("notifications/"))
        .unwrap_or(false)
    {
        return empty_response(StatusCode::ACCEPTED, HeaderMap::new());
    }

    let is_tools_call = payload.get("method").and_then(|m| m.as_str()) == Some("tools/call");
    if is_tools_call && wants_progress && accepts_sse {
        return sse_tools_call(state, payload).await;
    }

    let (result, session_id) = match dispatch(&state, payload).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let mut extra = HeaderMap::new();
    if let Some(sid) = session_id {
        if let Ok(v) = HeaderValue::from_str(&sid) {
            extra.insert("mcp-session-id", v);
        }
    }
    if result.is_null() {
        return empty_response(StatusCode::ACCEPTED, extra);
    }
    let mut resp = json_response(StatusCode::OK, result);
    for (k, v) in extra.iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    resp
}

/// SSE 流式响应：先发进度心跳，再发最终结果。
async fn sse_tools_call(state: ApiState, payload: Value) -> Response {
    use axum::response::sse::{Event, Sse};
    use std::convert::Infallible;
    use tokio_stream::wrappers::ReceiverStream;

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(8);
    let progress_token = payload
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("progressToken"))
        .cloned()
        .unwrap_or(Value::Null);

    tokio::spawn(async move {
        let mut exec = tokio::spawn(async move { dispatch(&state, payload).await });
        let mut beat = tokio::time::interval(std::time::Duration::from_secs(8));
        beat.tick().await;
        loop {
            tokio::select! {
                biased;
                joined = &mut exec => {
                    let result = match joined {
                        Ok(Ok((v, _sid))) => v,
                        Ok(Err(resp)) => json!({"jsonrpc":"2.0","id":Value::Null,"error":{"code":-32603,"message":format!("upstream status {}", resp.status().as_u16())}}),
                        Err(e) => json!({"jsonrpc":"2.0","id":Value::Null,"error":{"code":-32603,"message":e.to_string()}}),
                    };
                    if let Ok(ev) = Event::default().event("message").json_data(result) {
                        let _ = tx.send(Ok(ev)).await;
                    }
                    break;
                }
                _ = beat.tick() => {
                    let progress = json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": progress_token.clone(), "progress": 1 }
                    });
                    if let Ok(ev) = Event::default().event("message").json_data(progress) {
                        if tx.send(Ok(ev)).await.is_err() {
                            exec.abort();
                            break;
                        }
                    }
                }
            }
        }
    });

    let stream = ReceiverStream::new(rx);
    let mut resp = Sse::new(stream).into_response();
    for (k, v) in cors_headers().iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    resp.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    resp
}

type DispatchResult = Result<(Value, Option<String>), Response>;

#[allow(clippy::result_large_err)]
async fn dispatch(state: &ApiState, payload: Value) -> DispatchResult {
    let id = payload.get("id").cloned().unwrap_or(Value::Null);
    let method = payload
        .get("method")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let params = payload.get("params").cloned().unwrap_or(json!({}));
    let has_id = payload.get("id").is_some();

    match method.as_str() {
        "" | "notifications/initialized" | "notifications/cancelled" => Ok((Value::Null, None)),
        "ping" => Ok((
            if has_id {
                json!({"jsonrpc":"2.0","id":id,"result":{}})
            } else {
                Value::Null
            },
            None,
        )),
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let negotiated = if SUPPORTED_MCP_VERSIONS.contains(&requested) {
                requested.to_string()
            } else {
                SUPPORTED_MCP_VERSIONS[0].to_string()
            };
            let instr = match state.manager.tool_context() {
                Ok(ctx) => instructions(&ctx),
                Err(_) => "Antigravity Bridge: workspace not configured.".to_string(),
            };
            let session = format!("amb_{}", uuid::Uuid::new_v4().simple());
            Ok((
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": negotiated,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": MCP_SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
                        "instructions": instr,
                    }
                }),
                Some(session),
            ))
        }
        "tools/list" => {
            let defs = state.manager.tool_defs();
            Ok((
                json!({"jsonrpc":"2.0","id":id,"result":{"tools":defs}}),
                None,
            ))
        }
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let started = Instant::now();
            let ctx = match state.manager.tool_context() {
                Ok(c) => c,
                Err(e) => {
                    let msg = redact_secrets(&e.to_string());
                    return Ok((
                        json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"content":[{"type":"text","text":msg}]}}),
                        None,
                    ));
                }
            };
            let result = tools::call_tool(&ctx, &name, &args).await;
            let elapsed = started.elapsed().as_millis() as i64;
            let (is_error, content, summary) = match result {
                Ok(tools::ToolOutput::Text(text)) => {
                    let summary: String = text.chars().take(180).collect();
                    (
                        false,
                        vec![json!({ "type": "text", "text": redact_secrets(&text) })],
                        redact_secrets(&summary),
                    )
                }
                Ok(tools::ToolOutput::Blocks { content, summary }) => {
                    let redacted: Vec<Value> = content
                        .into_iter()
                        .map(|mut block| {
                            if block.get("type").and_then(|t| t.as_str()) == Some("text") {
                                if let Some(text) = block.get("text").and_then(|t| t.as_str()) {
                                    let clean = redact_secrets(text);
                                    if let Some(obj) = block.as_object_mut() {
                                        obj.insert("text".into(), json!(clean));
                                    }
                                }
                            }
                            block
                        })
                        .collect();
                    (false, redacted, redact_secrets(&summary))
                }
                Err(msg) => {
                    let clean = redact_secrets(&msg);
                    (
                        true,
                        vec![json!({ "type": "text", "text": clean.clone() })],
                        clean,
                    )
                }
            };
            let _ = state
                .manager
                .store()
                .record_audit(&name, &summary, !is_error, elapsed);
            Ok((
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "isError": is_error, "content": content }
                }),
                None,
            ))
        }
        other => Ok((
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": format!("Method not found: {other}")}
            }),
            None,
        )),
    }
}

fn instructions(ctx: &tools::ToolContext) -> String {
    let ws = ctx
        .workspace
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "-".to_string());
    let profile = ctx.profile.as_str();
    let mut s = String::new();
    s.push_str("Antigravity Bridge: local workspace access over MCP.\n");
    s.push_str(&format!("Workspace: {ws}\n"));
    s.push_str(&format!(
        "Mode: {profile} ({} tools).{}\n",
        ctx.profile.tool_count(),
        if ctx.writes_paused {
            " Writes are currently PAUSED."
        } else {
            ""
        }
    ));
    s.push_str("Guidance:\n");
    s.push_str("- Prefer files_search / files_read to inspect code; use workspace_info first in unfamiliar repos.\n");
    s.push_str("- Large files: call files_outline first to get symbol line numbers, then files_read only the needed slice.\n");
    s.push_str("- Reading several files: batch them in one files_read(files=[...]) call instead of one call per file.\n");
    s.push_str("- For .docx / .pdf use files_read_doc (native text extraction); scanned PDFs may return no text.\n");
    s.push_str("- To edit .docx Word documents in place while preserving template styles/tables/images, use files_patch_docx (body & table text only; not for comments/track-changes/complex fields; auto-snapshotted).\n");
    s.push_str("- For images (.png/.jpg/.webp/.gif) use files_read_image (returns native image content).\n");
    s.push_str("- To reduce confirmation prompts when editing multiple files, batch them in one files_patch(files=[...]) call.\n");
    s.push_str("- After edits use checkpoints_manage(action=\"diff\"|\"restore\") to inspect or roll back.\n");
    if ctx.profile.allows_shell() {
        s.push_str("- shell_exec is available but must not be used for pure waiting/sleep.\n");
    } else {
        s.push_str("- No terminal access in this mode; use the dedicated file tools.\n");
    }
    s
}

/// 供路由装配使用的 MCP 路由片段。
pub fn mcp_routes() -> Router<ApiState> {
    Router::new().route("/health", get(handle_health)).route(
        "/mcp",
        post(handle_mcp_post)
            .get(handle_mcp_get)
            .delete(handle_mcp_delete)
            .options(handle_options),
    )
}
