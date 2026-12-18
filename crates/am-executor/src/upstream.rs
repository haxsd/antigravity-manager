//! Antigravity 官方端点透传客户端（CloudCode / AICode / Gemini Developer API）。

use std::io::Read;
use std::time::Duration;

use axum::{
    body::Bytes,
    http::{HeaderMap, Method, StatusCode},
};
use flate2::read::GzDecoder;
use serde_json::Value;

pub const CLOUD_CODE_BASE: &str = "https://daily-cloudcode-pa.googleapis.com";
pub const CLOUD_CODE_FALLBACK_BASE: &str = "https://cloudcode-pa.googleapis.com";
pub const AI_CODE_BASE: &str = "https://aicode.googleapis.com";
pub const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com";

pub const MAX_FORWARD_BODY_BYTES: usize = 32 * 1024 * 1024;
const METADATA_TIMEOUT: Duration = Duration::from_secs(15);
const METADATA_RETRY_DELAY: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub struct Upstream {
    base: String,
    fallback_base: Option<String>,
    metadata_client: reqwest::Client,
    stream_client: reqwest::Client,
}

#[derive(Debug)]
pub enum ForwardJsonError {
    UpstreamStatus(Box<UpstreamFailure>),
    Transport(String),
}

#[derive(Debug)]
pub struct UpstreamFailure {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl std::fmt::Display for ForwardJsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UpstreamStatus(fail) => write!(f, "upstream HTTP {}", fail.status.as_u16()),
            Self::Transport(msg) => f.write_str(msg),
        }
    }
}

fn is_failover_u16(code: u16) -> bool {
    matches!(code, 401 | 403 | 404 | 429) || code >= 500
}

pub fn is_grpc_headers(headers: &HeaderMap) -> bool {
    headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| {
            ct.trim()
                .to_ascii_lowercase()
                .starts_with("application/grpc")
        })
}

impl Upstream {
    pub fn new(base: &str) -> Self {
        Self::build(base, None)
    }

    pub fn with_fallback(base: &str, fallback: &str) -> Self {
        let fb = fallback.trim().trim_end_matches('/').to_string();
        let clean_base = base.trim().trim_end_matches('/');
        let fallback_opt = (!fb.is_empty() && fb != clean_base).then_some(fb);
        Self::build(clean_base, fallback_opt)
    }

    fn build(base: &str, fallback_base: Option<String>) -> Self {
        let metadata_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(METADATA_TIMEOUT)
            .build()
            .expect("build executor metadata HTTP client");
        let stream_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("build executor stream HTTP client");
        Self {
            base: base.trim_end_matches('/').to_string(),
            fallback_base,
            metadata_client,
            stream_client,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    fn bases(&self) -> Vec<&str> {
        let mut out = vec![self.base.as_str()];
        if let Some(fb) = self.fallback_base.as_deref() {
            out.push(fb);
        }
        out
    }

    pub async fn forward_stream(
        &self,
        method: &Method,
        path_and_query: &str,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Result<reqwest::Response, String> {
        let req_method =
            reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
        let is_grpc = is_grpc_headers(headers);
        let bases = self.bases();
        let mut last_err = String::from("no upstream configured");

        for (idx, base) in bases.iter().enumerate() {
            let mut builder = self
                .stream_client
                .request(req_method.clone(), format!("{base}{path_and_query}"))
                .headers(outbound_headers_for(headers, is_grpc));
            if !body.is_empty() {
                builder = builder.body(body.clone());
            }
            match builder.send().await {
                Ok(resp) => {
                    if is_failover_u16(resp.status().as_u16()) && idx + 1 < bases.len() {
                        tracing::warn!(
                            status = resp.status().as_u16(),
                            base,
                            path = %path_and_query,
                            "Primary stream upstream returned failover status; failing over to fallback"
                        );
                        continue;
                    }
                    return Ok(resp);
                }
                Err(e) => {
                    last_err = e.to_string();
                    if idx + 1 < bases.len() {
                        tracing::warn!(
                            base,
                            path = %path_and_query,
                            error = %last_err,
                            "Primary stream upstream transport failed; failing over to fallback"
                        );
                    }
                }
            }
        }
        Err(last_err)
    }

    pub async fn forward_json(
        &self,
        method: &Method,
        path_and_query: &str,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Result<Value, ForwardJsonError> {
        let bases = self.bases();
        let mut last_err = ForwardJsonError::Transport("exhausted metadata retries".into());

        for (idx, base) in bases.iter().enumerate() {
            let has_fallback = idx + 1 < bases.len();
            for attempt in 1..=2 {
                match self
                    .forward_json_once(base, method, path_and_query, headers, body.clone())
                    .await
                {
                    Ok(val) => return Ok(val),
                    Err(ForwardJsonError::UpstreamStatus(fail)) => {
                        let code = fail.status.as_u16();
                        if is_failover_u16(code) {
                            if code >= 500 && attempt < 2 {
                                tracing::warn!(
                                    attempt,
                                    code,
                                    base,
                                    path = %path_and_query,
                                    "Metadata upstream returned 5xx; retrying once"
                                );
                                last_err = ForwardJsonError::UpstreamStatus(fail);
                                tokio::time::sleep(METADATA_RETRY_DELAY).await;
                                continue;
                            }
                            if has_fallback {
                                tracing::warn!(
                                    code,
                                    base,
                                    path = %path_and_query,
                                    "Primary metadata endpoint returned failover status; trying fallback"
                                );
                                last_err = ForwardJsonError::UpstreamStatus(fail);
                                break;
                            }
                        }
                        return Err(ForwardJsonError::UpstreamStatus(fail));
                    }
                    Err(ForwardJsonError::Transport(msg)) => {
                        last_err = ForwardJsonError::Transport(msg.clone());
                        if attempt < 2 {
                            tracing::warn!(
                                attempt,
                                base,
                                path = %path_and_query,
                                error = %msg,
                                "Antigravity metadata attempt failed; retrying once"
                            );
                            tokio::time::sleep(METADATA_RETRY_DELAY).await;
                        } else if has_fallback {
                            tracing::warn!(
                                base,
                                path = %path_and_query,
                                error = %msg,
                                "Primary metadata endpoint transport failed; trying fallback"
                            );
                        }
                    }
                }
            }
        }
        Err(last_err)
    }

    async fn forward_json_once(
        &self,
        base: &str,
        method: &Method,
        path_and_query: &str,
        headers: &HeaderMap,
        body: Bytes,
    ) -> Result<Value, ForwardJsonError> {
        let req_method =
            reqwest::Method::from_bytes(method.as_str().as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut builder = self
            .metadata_client
            .request(req_method, format!("{base}{path_and_query}"))
            .headers(outbound_headers_for(headers, false));
        if !body.is_empty() {
            builder = builder.body(body);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| ForwardJsonError::Transport(e.to_string()))?;
        let status = resp.status();
        let is_gzip = resp
            .headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|enc| enc.to_ascii_lowercase().contains("gzip"));
        if !status.is_success() {
            let resp_headers = response_headers(resp.headers());
            let raw_body = read_bytes_limited(resp, MAX_FORWARD_BODY_BYTES)
                .await
                .map_err(ForwardJsonError::Transport)?;
            let decoded = maybe_gunzip_limited(&raw_body, is_gzip, MAX_FORWARD_BODY_BYTES)
                .unwrap_or(raw_body);
            return Err(ForwardJsonError::UpstreamStatus(Box::new(
                UpstreamFailure {
                    status: status_from_u16(status.as_u16()),
                    headers: resp_headers,
                    body: Bytes::from(decoded),
                },
            )));
        }
        let bytes = read_bytes_limited(resp, MAX_FORWARD_BODY_BYTES)
            .await
            .map_err(ForwardJsonError::Transport)?;
        let decoded = maybe_gunzip_limited(&bytes, is_gzip, MAX_FORWARD_BODY_BYTES)
            .map_err(ForwardJsonError::Transport)?;
        serde_json::from_slice(&decoded)
            .map_err(|e| ForwardJsonError::Transport(format!("invalid upstream JSON: {e}")))
    }
}

pub fn maybe_gunzip_limited(
    bytes: &[u8],
    header_gzip: bool,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let looks_gzip = header_gzip || bytes.starts_with(&[0x1f, 0x8b]);
    if !looks_gzip {
        return Ok(bytes.to_vec());
    }
    let decoder = GzDecoder::new(bytes);
    let mut limited = decoder.take((limit as u64).saturating_add(1));
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| format!("failed to gunzip upstream response: {e}"))?;
    if out.len() > limit {
        return Err(format!(
            "gunzipped upstream response exceeded {limit} bytes"
        ));
    }
    Ok(out)
}

pub fn outbound_headers(src: &HeaderMap) -> HeaderMap {
    outbound_headers_for(src, false)
}

pub fn outbound_headers_for(src: &HeaderMap, preserve_grpc_te: bool) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in src {
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "accept-encoding"
                | "keep-alive"
                | "proxy-connection"
                | "upgrade"
                | "trailer"
        ) {
            continue;
        }
        if name.as_str() == "te" && !preserve_grpc_te {
            continue;
        }
        out.append(name.clone(), value.clone());
    }
    out
}

pub fn response_headers(src: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in src {
        if matches!(
            name.as_str(),
            "connection"
                | "content-length"
                | "transfer-encoding"
                | "content-encoding"
                | "keep-alive"
        ) {
            continue;
        }
        out.append(name.clone(), value.clone());
    }
    out
}

pub fn status_from_u16(code: u16) -> StatusCode {
    StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_GATEWAY)
}

async fn read_bytes_limited(resp: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    let mut resp = resp;
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if buf.len() + chunk.len() > limit {
            return Err(format!("upstream response exceeded {limit} bytes"));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use flate2::{write::GzEncoder, Compression};
    use serde_json::json;
    use std::io::Write;

    #[tokio::test]
    async fn decodes_gzip_json_and_falls_back_on_primary_failure_and_429() {
        let fallback_app = Router::new().route(
            "/v1internal:test",
            get(|| async {
                let raw = serde_json::to_vec(&json!({ "ok": true, "source": "fallback" })).unwrap();
                let mut enc = GzEncoder::new(Vec::new(), Compression::default());
                enc.write_all(&raw).unwrap();
                let gz = enc.finish().unwrap();
                ([(axum::http::header::CONTENT_ENCODING, "gzip")], gz)
            }),
        );
        let fb_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fb_addr = fb_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(fb_listener, fallback_app).await.unwrap();
        });

        let rate_limited_app = Router::new().route(
            "/v1internal:test",
            get(|| async { (StatusCode::TOO_MANY_REQUESTS, "quota exhausted on daily") }),
        );
        let rl_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let rl_addr = rl_listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(rl_listener, rate_limited_app).await.unwrap();
        });

        // 1. Primary HTTP 429 时立即切到 fallback 并正确解压 gzip
        let upstream_rl =
            Upstream::with_fallback(&format!("http://{rl_addr}"), &format!("http://{fb_addr}"));
        let res = upstream_rl
            .forward_json(
                &Method::GET,
                "/v1internal:test",
                &HeaderMap::new(),
                Bytes::new(),
            )
            .await
            .unwrap();
        assert_eq!(res["ok"], true);
        assert_eq!(res["source"], "fallback");

        // 2. Primary 端口不可达时同样回退到 fallback
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let upstream_dead =
            Upstream::with_fallback(&format!("http://{dead_addr}"), &format!("http://{fb_addr}"));
        let res2 = upstream_dead
            .forward_json(
                &Method::GET,
                "/v1internal:test",
                &HeaderMap::new(),
                Bytes::new(),
            )
            .await
            .unwrap();
        assert_eq!(res2["source"], "fallback");

        // 3. 验证仅 gRPC 保留 `te: trailers`
        let mut grpc_headers = HeaderMap::new();
        grpc_headers.insert("content-type", "application/grpc".parse().unwrap());
        grpc_headers.insert("te", "trailers".parse().unwrap());
        assert_eq!(
            outbound_headers_for(&grpc_headers, true)
                .get("te")
                .and_then(|v| v.to_str().ok()),
            Some("trailers")
        );
        assert!(outbound_headers_for(&grpc_headers, false)
            .get("te")
            .is_none());
    }
}
