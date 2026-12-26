//! OAuth 2.1（PKCE S256 + DCR + 2 分钟一次性配对码）最小闭环。
//!
//! 覆盖 RFC 9728（受保护资源元数据）、RFC 8414（授权服务器元数据）、
//! RFC 7591（动态客户端注册）与 OAuth 2.1 授权码/刷新令牌流程。

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::ApiState;
use crate::mcp::resolve_public_base;
use crate::state::BridgeError;
use crate::store::AuthCodeConsumeResult;

fn cors() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    h.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("authorization, content-type"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h
}

fn with_cors(mut resp: Response) -> Response {
    for (k, v) in cors().iter() {
        resp.headers_mut().insert(k, v.clone());
    }
    resp
}

fn json_ok(body: Value) -> Response {
    with_cors((StatusCode::OK, Json(body)).into_response())
}

fn json_err(status: StatusCode, code: &str, desc: &str) -> Response {
    with_cors(
        (
            status,
            Json(json!({"error": code, "error_description": desc})),
        )
            .into_response(),
    )
}

fn html_escape(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// ---------------- 元数据 ----------------

async fn protected_resource(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let base = resolve_public_base(&state, &headers);
    json_ok(json!({
        "resource": format!("{base}/mcp"),
        "authorization_servers": [base],
        "bearer_methods_supported": ["header"],
        "resource_name": "Antigravity Bridge",
    }))
}

async fn auth_server_metadata(State(state): State<ApiState>, headers: HeaderMap) -> Response {
    let base = resolve_public_base(&state, &headers);
    json_ok(json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/oauth/authorize"),
        "token_endpoint": format!("{base}/oauth/token"),
        "registration_endpoint": format!("{base}/oauth/register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ["mcp"],
    }))
}

async fn options_noop() -> Response {
    with_cors(StatusCode::NO_CONTENT.into_response())
}

// ---------------- 动态客户端注册 ----------------

async fn register_client(State(state): State<ApiState>, body: Json<Value>) -> Response {
    if !state
        .register_limiter
        .check(20, std::time::Duration::from_secs(60))
    {
        let mut resp = json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "slow_down",
            "too many client registrations, retry later",
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return resp;
    }

    let client_name = body
        .get("client_name")
        .and_then(|v| v.as_str())
        .unwrap_or("MCP Client")
        .trim()
        .to_string();
    if client_name.chars().count() > 128 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "client_name must be at most 128 characters",
        );
    }
    let redirect_uris: Vec<String> = body
        .get("redirect_uris")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|u| u.as_str().map(|s| s.trim().to_string()))
                .collect()
        })
        .unwrap_or_default();
    if redirect_uris.is_empty() {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uris is required",
        );
    }
    if redirect_uris.len() > 10 {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "at most 10 redirect_uris are allowed",
        );
    }
    let extra_hosts = state.manager.config().allowed_redirect_hosts;
    for uri in &redirect_uris {
        if uri.chars().count() > 512 {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                "each redirect_uri must be at most 512 characters",
            );
        }
        if !is_allowed_redirect_uri(uri, &extra_hosts) {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_redirect_uri",
                "redirect_uri host is not allowed: only known Gemini / Claude / ChatGPT callbacks, \
                 local loopback, or hosts added in bridge advanced settings",
            );
        }
    }
    match state
        .manager
        .store()
        .register_client(&client_name, &redirect_uris)
    {
        Ok(client_id) => with_cors(
            (
                StatusCode::CREATED,
                Json(json!({
                    "client_id": client_id,
                    "client_name": client_name,
                    "redirect_uris": redirect_uris,
                    "token_endpoint_auth_method": "none",
                    "grant_types": ["authorization_code", "refresh_token"],
                    "response_types": ["code"],
                })),
            )
                .into_response(),
        ),
        Err(e) => match &e {
            BridgeError::Invalid(msg) => {
                json_err(StatusCode::TOO_MANY_REQUESTS, "too_many_clients", msg)
            }
            _ => json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &e.to_string(),
            ),
        },
    }
}

// ---------------- 授权页 ----------------

#[derive(Debug, Deserialize)]
struct AuthorizeQuery {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    #[serde(default, rename = "response_type")]
    response_type: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// 默认放行的官方网页客户端 OAuth 回调主机（精确匹配，不做子域通配）。
///
/// - Gemini（Google 连接应用平台 / Gemini Enterprise）：`oauth-redirect*.googleusercontent.com`、
///   `vertexaisearch.cloud.google.com`，以及 `gemini.google.com`
/// - Claude：`claude.ai`、`claude.com`
/// - ChatGPT：`chatgpt.com`、`chat.openai.com`
///
/// 其他客户端需在桥接高级设置的「额外允许的回调域名」里手动添加。
pub const DEFAULT_REDIRECT_HOSTS: &[&str] = &[
    "gemini.google.com",
    "oauth-redirect.googleusercontent.com",
    "oauth-redirect-sandbox.googleusercontent.com",
    "oauth-redirect-test.googleusercontent.com",
    "vertexaisearch.cloud.google.com",
    "claude.ai",
    "claude.com",
    "chatgpt.com",
    "chat.openai.com",
];

const LOOPBACK_HOSTS: &[&str] = &["localhost", "127.0.0.1", "[::1]"];

/// 把用户填写的额外域名规整为小写主机名；容忍 `https://` 前缀与末尾 `/`，
/// 校验为合法 DNS 主机名（含路径、端口、通配符、用户信息、空白或非法标签返回 `None`）。
pub fn normalize_extra_host(raw: &str) -> Option<String> {
    let lower = raw.trim().to_ascii_lowercase();
    let host = lower
        .strip_prefix("https://")
        .unwrap_or(&lower)
        .trim_end_matches('/');
    if host.is_empty() || host.len() > 253 || host.starts_with('.') || host.ends_with('.') {
        return None;
    }
    if host.contains("..") {
        return None;
    }
    let valid = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    valid.then(|| host.to_string())
}

/// 校验并规整用户配置的额外回调域名：忽略纯空白项，遇非法项直接报错，保序去重。
pub fn validate_and_normalize_extra_hosts(raw: &[String]) -> Result<Vec<String>, BridgeError> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(host) = normalize_extra_host(trimmed) else {
            return Err(BridgeError::Invalid(format!(
                "额外回调域名格式无效: {trimmed}（仅支持纯主机名，如 mcp.example.com，不支持路径、端口、http:// 或通配符）"
            )));
        };
        if seen.insert(host.clone()) {
            out.push(host);
        }
    }
    Ok(out)
}

/// 回调地址白名单：
/// - 本机回环（localhost / 127.0.0.1 / [::1]）允许 http 与 https，端口任意；
/// - 其余只允许 https，且主机必须精确命中 [`DEFAULT_REDIRECT_HOSTS`] 或用户配置的额外域名；
/// - 拒绝控制字符、反斜杠、fragment（`#...`）与用户信息（`user@host`），防止解析分歧与伪装。
fn is_allowed_redirect_uri(uri: &str, extra_hosts: &[String]) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_control() || b == b'\\') {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if url.fragment().is_some() {
        return false;
    }
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str().map(|h| h.to_ascii_lowercase()) else {
        return false;
    };
    match url.scheme() {
        "http" => LOOPBACK_HOSTS.contains(&host.as_str()),
        "https" => {
            LOOPBACK_HOSTS.contains(&host.as_str())
                || DEFAULT_REDIRECT_HOSTS.contains(&host.as_str())
                || extra_hosts
                    .iter()
                    .filter_map(|h| normalize_extra_host(h))
                    .any(|h| h == host)
        }
        _ => false,
    }
}

fn redirect_host_of(uri: &str) -> String {
    reqwest::Url::parse(uri.trim())
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| uri.to_string())
}

async fn authorize_page(
    State(state): State<ApiState>,
    axum::extract::Query(q): axum::extract::Query<AuthorizeQuery>,
) -> Response {
    let _ = &q.response_type;
    let client_id = q.client_id.clone().unwrap_or_default();
    let redirect_uri = q.redirect_uri.clone().unwrap_or_default();
    let Some((client_name, allowed_uris)) =
        state.manager.store().client_meta(&client_id).ok().flatten()
    else {
        return with_cors(
            (
                StatusCode::BAD_REQUEST,
                Html(
                    "<!doctype html><meta charset=\"utf-8\"><body style=\"font-family:system-ui;padding:40px\">\
                     <h2>未知客户端</h2><p>该 client_id 未在本机注册，请在网页端重新添加 MCP 服务。</p></body>"
                        .to_string(),
                ),
            )
                .into_response(),
        );
    };
    // 旧版注册时未做域名白名单：授权时再按当前白名单复核一次
    let extra_hosts = state.manager.config().allowed_redirect_hosts;
    if !allowed_uris.iter().any(|u| u == &redirect_uri)
        || !is_allowed_redirect_uri(&redirect_uri, &extra_hosts)
    {
        return with_cors(
            (
                StatusCode::BAD_REQUEST,
                Html(
                    "<!doctype html><meta charset=\"utf-8\"><body style=\"font-family:system-ui;padding:40px\">\
                     <h2>回调地址不匹配</h2><p>redirect_uri 与注册信息不一致，或不在允许的回调域名内，已拒绝授权。</p></body>"
                        .to_string(),
                ),
            )
                .into_response(),
        );
    }
    if q.code_challenge.as_deref().unwrap_or("").is_empty() {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "PKCE code_challenge is required",
        );
    }

    let cfg = state.manager.config();
    let profile = crate::security::SecurityProfile::parse(&cfg.security_profile);
    let actions = match profile {
        crate::security::SecurityProfile::ReadOnly => "读取、搜索、列出与大纲（只读，无终端）",
        crate::security::SecurityProfile::Standard => "读取、搜索、改写文件与文档解析（无终端）",
        crate::security::SecurityProfile::Power => {
            "读取、搜索、改写文件、文档解析与终端命令（无命令白名单）"
        }
    };
    let workspace = cfg
        .workspace_root
        .as_deref()
        .unwrap_or("（未设置）")
        .to_string();
    let error_html = q
        .error
        .as_deref()
        .map(|e| {
            format!(
                "<div class=\"err\">{}</div>",
                html_escape(match e {
                    "bad_code" => "配对码无效或已过期，请在 Antigravity Manager 桌面端「桥接」页签重新生成 2 分钟配对码。",
                    other => other,
                })
            )
        })
        .unwrap_or_default();

    let hidden = [
        ("client_id", client_id.clone()),
        ("redirect_uri", redirect_uri.clone()),
        ("state", q.state.clone().unwrap_or_default()),
        (
            "code_challenge",
            q.code_challenge.clone().unwrap_or_default(),
        ),
        (
            "code_challenge_method",
            q.code_challenge_method
                .clone()
                .unwrap_or_else(|| "S256".to_string()),
        ),
        (
            "scope",
            q.scope.clone().unwrap_or_else(|| "mcp".to_string()),
        ),
    ]
    .iter()
    .map(|(k, v)| {
        format!(
            "<input type=\"hidden\" name=\"{}\" value=\"{}\">",
            html_escape(k),
            html_escape(v)
        )
    })
    .collect::<String>();

    let bullets = if profile.allows_shell() {
        format!(
            "<li>允许的操作：{}</li><li>文件工具限定在上方工作区目录；终端命令以当前用户身份运行，无命令白名单且理论上可访问工作区外文件</li><li>拒绝桌面控制；随时可在桌面端切换回标准模式或吊销授权</li>",
            html_escape(actions)
        )
    } else {
        format!(
            "<li>允许的操作：{}</li><li>仅能访问上方工作区目录</li><li>无终端与桌面控制权限</li>",
            html_escape(actions)
        )
    };

    let page = format!(
        r#"<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>授权 Antigravity Bridge</title>
<style>
  :root {{ color-scheme: light dark; }}
  * {{ box-sizing: border-box; }}
  body {{ margin:0; min-height:100vh; display:flex; align-items:center; justify-content:center;
         font-family: -apple-system, "Segoe UI", "Microsoft YaHei", system-ui, sans-serif;
         background:#0b0b0f; color:#e8e8ec; padding:24px; }}
  .card {{ width:100%; max-width:520px; background:#141419; border:1px solid rgba(255,255,255,.08);
           border-radius:20px; padding:28px; box-shadow:0 24px 60px rgba(0,0,0,.45); }}
  h1 {{ font-size:19px; margin:0 0 6px; }}
  .sub {{ font-size:13px; color:#9a9aa6; margin:0 0 20px; }}
  dl {{ display:grid; grid-template-columns:96px 1fr; gap:8px 12px; font-size:13px; margin:0 0 18px;
        padding:14px; background:rgba(255,255,255,.03); border-radius:12px; }}
  dt {{ color:#8b8b98; }}
  dd {{ margin:0; word-break:break-all; }}
  ul {{ font-size:13px; color:#c3c3cd; padding-left:18px; margin:0 0 18px; line-height:1.7; }}
  .err {{ background:rgba(255,70,70,.12); border:1px solid rgba(255,70,70,.35); color:#ffb3b3;
          font-size:13px; padding:10px 12px; border-radius:10px; margin-bottom:16px; }}
  label {{ display:block; font-size:12px; color:#8b8b98; margin-bottom:6px; }}
  input[type=text] {{ width:100%; padding:12px 14px; border-radius:12px; border:1px solid rgba(255,255,255,.12);
          background:#0f0f13; color:#fff; font-size:20px; letter-spacing:2px; text-align:center;
          font-family:ui-monospace, Consolas, monospace; outline:none; }}
  input[type=text]:focus {{ border-color:#4c7dff; }}
  .row {{ display:flex; gap:10px; margin-top:20px; }}
  button {{ flex:1; padding:12px; border-radius:12px; border:none; font-size:14px; font-weight:600; cursor:pointer; }}
  .approve {{ background:#fff; color:#111; }}
  .deny {{ background:rgba(255,255,255,.08); color:#ddd; }}
  .hint {{ font-size:12px; color:#7b7b88; margin-top:14px; line-height:1.6; }}
</style></head>
<body><form class="card" method="post" action="/oauth/authorize">
  <h1>授权远程 MCP 访问</h1>
  <p class="sub">允许该客户端连接你本机的 Antigravity Bridge。</p>
  <dl>
    <dt>客户端</dt><dd>{client_name}</dd>
    <dt>回调域名</dt><dd>{redirect_host}</dd>
    <dt>工作区</dt><dd>{workspace}</dd>
  </dl>
  <ul>
    {bullets}
  </ul>
  {error_html}
  <label for="code">2 分钟一次性配对码（XXXX-XXXX）</label>
  <input id="code" type="text" name="code" placeholder="XXXX-XXXX" autocomplete="off" autofocus maxlength="12" required>
  {hidden}
  <div class="row">
    <button class="approve" type="submit">批准授权</button>
    <button class="deny" type="button" onclick="window.close()">拒绝</button>
  </div>
  <p class="hint">配对码在 Antigravity Manager 桌面端「桥接」页签一键生成，120 秒内有效且只能使用一次。</p>
</form></body></html>"#,
        client_name = html_escape(&client_name),
        redirect_host = html_escape(&redirect_host_of(&redirect_uri)),
        workspace = html_escape(&workspace),
        bullets = bullets,
        error_html = error_html,
        hidden = hidden,
    );
    with_cors((StatusCode::OK, Html(page)).into_response())
}

#[derive(Debug, Deserialize)]
struct AuthorizeForm {
    client_id: String,
    redirect_uri: String,
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: String,
    code: String,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

async fn authorize_submit(
    State(state): State<ApiState>,
    Form(form): Form<AuthorizeForm>,
) -> Response {
    if !state
        .authorize_limiter
        .check(30, std::time::Duration::from_secs(60))
    {
        let mut resp = json_err(
            StatusCode::TOO_MANY_REQUESTS,
            "slow_down",
            "too many authorization attempts, retry later",
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return resp;
    }

    let Some((client_name, allowed_uris)) = state
        .manager
        .store()
        .client_meta(&form.client_id)
        .ok()
        .flatten()
    else {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_client",
            "unknown client_id",
        );
    };
    let extra_hosts = state.manager.config().allowed_redirect_hosts;
    if !allowed_uris.iter().any(|u| u == &form.redirect_uri)
        || !is_allowed_redirect_uri(&form.redirect_uri, &extra_hosts)
    {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "redirect_uri mismatch",
        );
    }
    let code_ok = state
        .manager
        .store()
        .consume_pairing_code(&form.code)
        .unwrap_or(false);
    if !code_ok {
        // 回跳授权页并提示重新输入
        let target = format!(
            "/oauth/authorize?client_id={}&redirect_uri={}&state={}&code_challenge={}&code_challenge_method={}&scope={}&error=bad_code",
            urlencode(&form.client_id),
            urlencode(&form.redirect_uri),
            urlencode(form.state.as_deref().unwrap_or("")),
            urlencode(&form.code_challenge),
            urlencode(if form.code_challenge_method.is_empty() {
                "S256"
            } else {
                &form.code_challenge_method
            }),
            urlencode(form.scope.as_deref().unwrap_or("mcp")),
        );
        let mut resp = with_cors(
            (
                StatusCode::SEE_OTHER,
                [(
                    header::LOCATION,
                    HeaderValue::from_str(&target).unwrap_or(HeaderValue::from_static("/")),
                )],
            )
                .into_response(),
        );
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return resp;
    }

    let method = if form.code_challenge_method.is_empty() {
        "S256"
    } else {
        form.code_challenge_method.as_str()
    };
    if method != "S256" {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "only S256 PKCE is supported",
        );
    }
    let host = redirect_host_of(&form.redirect_uri);
    let family_id = match state
        .manager
        .store()
        .create_grant(&form.client_id, &client_name, &host)
    {
        Ok(f) => f,
        Err(e) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &e.to_string(),
            )
        }
    };
    let code = match state.manager.store().issue_auth_code(
        &form.client_id,
        &form.redirect_uri,
        &form.code_challenge,
        method,
        &family_id,
    ) {
        Ok(c) => c,
        Err(e) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &e.to_string(),
            )
        }
    };
    let sep = if form.redirect_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    let mut redirect = format!("{}{}code={}", form.redirect_uri, sep, urlencode(&code));
    if let Some(st) = form.state.as_deref() {
        if !st.is_empty() {
            redirect.push_str(&format!("&state={}", urlencode(st)));
        }
    }
    let mut resp = with_cors(
        (
            StatusCode::SEE_OTHER,
            [(
                header::LOCATION,
                HeaderValue::from_str(&redirect).unwrap_or(HeaderValue::from_static("/")),
            )],
        )
            .into_response(),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn urlencode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

// ---------------- Token 端点 ----------------

#[derive(Debug, Deserialize)]
struct TokenForm {
    grant_type: String,
    #[serde(default)]
    code: String,
    #[serde(default)]
    code_verifier: String,
    #[serde(default)]
    redirect_uri: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    refresh_token: String,
}

fn parse_token_body(headers: &HeaderMap, body: &[u8]) -> Result<TokenForm, String> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if content_type.contains("application/json") {
        serde_json::from_slice(body).map_err(|e| format!("invalid JSON body: {e}"))
    } else {
        serde_urlencoded::from_bytes(body).map_err(|e| format!("invalid form body: {e}"))
    }
}

fn token_payload(access: &str, refresh: &str) -> Response {
    with_cors(
        (
            StatusCode::OK,
            Json(json!({
                "access_token": access,
                "token_type": "Bearer",
                "expires_in": crate::store::ACCESS_TOKEN_TTL_SECS,
                "refresh_token": refresh,
                "scope": "mcp",
            })),
        )
            .into_response(),
    )
}

async fn token(State(state): State<ApiState>, headers: HeaderMap, body: Bytes) -> Response {
    let form: TokenForm = match parse_token_body(&headers, &body) {
        Ok(f) => f,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", &msg),
    };
    match form.grant_type.as_str() {
        "authorization_code" => {
            let consumed = match state.manager.store().verify_and_consume_auth_code(
                &form.code,
                &form.client_id,
                &form.redirect_uri,
                &form.code_verifier,
            ) {
                Ok(v) => v,
                Err(e) => {
                    return json_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        &e.to_string(),
                    )
                }
            };
            let family_id = match consumed {
                AuthCodeConsumeResult::Consumed { family_id } => family_id,
                AuthCodeConsumeResult::InvalidOrExpired => {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "invalid_grant",
                        "authorization code is invalid or expired",
                    )
                }
                AuthCodeConsumeResult::ClientMismatch => {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "invalid_client",
                        "client_id mismatch",
                    )
                }
                AuthCodeConsumeResult::RedirectMismatch => {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "invalid_grant",
                        "redirect_uri mismatch",
                    )
                }
                AuthCodeConsumeResult::PkceFailed => {
                    return json_err(
                        StatusCode::BAD_REQUEST,
                        "invalid_grant",
                        "PKCE verification failed",
                    )
                }
            };
            match state.manager.store().issue_tokens(&family_id) {
                Ok((access, refresh)) => token_payload(&access, &refresh),
                Err(e) => json_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "server_error",
                    &e.to_string(),
                ),
            }
        }
        "refresh_token" => match state
            .manager
            .store()
            .rotate_refresh_token(&form.refresh_token)
        {
            Ok(Some((_family, access, refresh))) => token_payload(&access, &refresh),
            Ok(None) => json_err(
                StatusCode::BAD_REQUEST,
                "invalid_grant",
                "refresh token is invalid, expired or revoked",
            ),
            Err(e) => json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                &e.to_string(),
            ),
        },
        other => json_err(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            &format!("unsupported grant_type: {other}"),
        ),
    }
}

// ---------------- 路由 ----------------

pub fn oauth_routes() -> Router<ApiState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource).options(options_noop),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource).options(options_noop),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(auth_server_metadata).options(options_noop),
        )
        .route(
            "/.well-known/oauth-authorization-server/mcp",
            get(auth_server_metadata).options(options_noop),
        )
        .route(
            "/.well-known/openid-configuration",
            get(auth_server_metadata).options(options_noop),
        )
        .route(
            "/oauth/register",
            post(register_client).options(options_noop),
        )
        .route(
            "/oauth/authorize",
            get(authorize_page)
                .post(authorize_submit)
                .options(options_noop),
        )
        .route("/oauth/token", post(token).options(options_noop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_allows_default_official_hosts() {
        for uri in [
            "https://claude.ai/api/mcp/auth_callback",
            "https://claude.com/api/mcp/auth_callback",
            "https://chatgpt.com/connector_platform_oauth_redirect",
            "https://chat.openai.com/connector/oauth/abc",
            "https://oauth-redirect.googleusercontent.com/r/project-id",
            "https://vertexaisearch.cloud.google.com/oauth-redirect",
            "https://gemini.google.com/callback",
            "HTTPS://Claude.AI/api/mcp/auth_callback",
        ] {
            assert!(is_allowed_redirect_uri(uri, &[]), "{uri} should be allowed");
        }
    }

    #[test]
    fn redirect_allows_loopback() {
        for uri in [
            "http://localhost:3118/callback",
            "http://127.0.0.1/callback",
            "http://[::1]:8080/cb",
            "https://localhost:8443/cb",
        ] {
            assert!(is_allowed_redirect_uri(uri, &[]), "{uri} should be allowed");
        }
    }

    #[test]
    fn redirect_rejects_unknown_and_spoofed_hosts() {
        for uri in [
            "https://evil.com/cb",
            "https://evil-claude.ai/cb",
            "https://claude.ai.evil.com/cb",
            "https://sub.claude.ai/cb",
            "https://claude.ai@evil.com/cb",
            "https://claude.ai\\@evil.com/cb",
            "https://cla\tude.ai/cb",
            "https://claude.ai/\r\nfoo",
            "https://claude.ai/cb#frag",
            "https://user:pass@claude.ai/cb",
            "http://claude.ai/api/mcp/auth_callback",
            "http://evil.com/cb",
            "http://localhost.evil.com/cb",
            "javascript:alert(1)",
            "https://",
            "not a url",
        ] {
            assert!(
                !is_allowed_redirect_uri(uri, &[]),
                "{uri} should be rejected"
            );
        }
    }

    #[test]
    fn redirect_allows_configured_extra_hosts() {
        let extra = vec![
            " Example.COM ".to_string(),
            "https://mcp.partner.dev/".to_string(),
            "*.wild.dev".to_string(),
        ];
        assert!(is_allowed_redirect_uri("https://example.com/cb", &extra));
        assert!(is_allowed_redirect_uri(
            "https://mcp.partner.dev/oauth",
            &extra
        ));
        // 精确匹配：子域与通配条目都不放行，http 也不放行
        assert!(!is_allowed_redirect_uri("https://a.example.com/cb", &extra));
        assert!(!is_allowed_redirect_uri("https://x.wild.dev/cb", &extra));
        assert!(!is_allowed_redirect_uri("http://example.com/cb", &extra));
        assert!(!is_allowed_redirect_uri("https://example.com/cb", &[]));
    }

    #[test]
    fn validate_extra_hosts_normalizes_and_rejects_invalid() {
        let valid = vec![
            " Example.COM ".to_string(),
            "https://mcp.partner.dev/".to_string(),
            "example.com".to_string(),
            "   ".to_string(),
        ];
        assert_eq!(
            validate_and_normalize_extra_hosts(&valid).unwrap(),
            vec!["example.com".to_string(), "mcp.partner.dev".to_string()]
        );
        for bad in [
            "mcp.example.com/callback",
            "mcp.example.com:8443",
            "*.example.com",
            "http://mcp.example.com",
            ".",
            "a..b.com",
            "-bad.example.com",
            "bad-.example.com",
        ] {
            assert!(
                validate_and_normalize_extra_hosts(&[bad.to_string()]).is_err(),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn urlencode_escapes_reserved() {
        assert_eq!(urlencode("a b&c=d/e"), "a%20b%26c%3Dd%2Fe");
        assert_eq!(urlencode("safe-._~ABC123"), "safe-._~ABC123");
    }

    #[test]
    fn redirect_host_extracts_host() {
        assert_eq!(
            redirect_host_of("https://oauth-redirect.googleusercontent.com/r/x"),
            "oauth-redirect.googleusercontent.com"
        );
        assert_eq!(redirect_host_of("https://x.test:8443/cb"), "x.test");
        assert_eq!(redirect_host_of("http://[::1]:8080/cb"), "[::1]");
    }

    #[test]
    fn html_escape_blocks_tags() {
        assert_eq!(html_escape("<script>"), "&lt;script&gt;");
    }
}
