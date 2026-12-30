//! Executor-Only 本地网关路由器。
//!
//! 只监听 `127.0.0.1`：
//! - 注入单条自定义 Executor Model 到 `fetchAvailableModels` 与 `listExperiments`/`fetchConfig`；
//! - 拦截 REST 与 gRPC 遥测、`setUserSettings` 自定义字段/二进制帧与 CloudCode/AICode 假签名；
//! - 严禁将 `am-local` 占位密钥或无真实凭据的未映射 Gemini 请求透传往 Google；
//! - 命中 `am-exec-primary` 时走三协议翻译并把多轮思维链存在本地 `ReplayCache`；
//! - 其余原生官方请求（原生模型、OAuth 探测、配额等）安全透传官方端点。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{
        header::{CACHE_CONTROL, CONTENT_TYPE},
        HeaderMap, Method, Request, StatusCode,
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{any, get},
    Json, Router,
};
use futures_util::StreamExt;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use am_core::config::ExecutorConfig;

use crate::catalog::{
    catalog_model_key, inject_executor_model, inject_executor_role_aicode_config,
    inject_executor_role_experiments, WIRE_MODEL_ID,
};
use crate::replay_cache::ReplayCache;
use crate::security::{
    has_placeholder_gemini_key, has_real_google_gemini_credential, is_ai_code_path,
    is_cloud_code_generate_path, is_cloud_code_path, is_set_user_settings_path, is_telemetry_path,
    reject_cross_site, sanitize_cloud_code_generate_body, sanitize_set_user_settings_body,
    strip_placeholder_gemini_key, SanitizeSettingsOutcome,
};
use crate::translate::{stream_execute, StreamEvent, TranslateFailure};
use crate::upstream::{
    self, is_grpc_headers, maybe_gunzip_limited, ForwardJsonError, Upstream, UpstreamFailure,
    AI_CODE_BASE, CLOUD_CODE_BASE, CLOUD_CODE_FALLBACK_BASE, GEMINI_BASE, MAX_FORWARD_BODY_BYTES,
};
use crate::wire::{
    estimate_tokens, parse_action_path, parse_gemini_request, GeminiAction, GeminiResponseOut,
    GeminiStreamBuilder,
};

const METADATA_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const METADATA_CACHE_MAX_ENTRIES: usize = 16;

type MetadataCache = RwLock<HashMap<(String, String), (Value, Instant)>>;

#[derive(Default)]
pub struct GatewayMetrics {
    catalog_fetches: AtomicU64,
    experiments_fetches: AtomicU64,
    last_catalog_fetch_at: AtomicU64,
    executor_requests: AtomicU64,
    last_error: RwLock<Option<String>>,
}

impl GatewayMetrics {
    pub fn record_catalog_fetch(&self) {
        self.catalog_fetches.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.last_catalog_fetch_at.store(now_ms, Ordering::Relaxed);
    }

    pub fn record_experiments_fetch(&self) {
        self.experiments_fetches.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_executor_request(&self) {
        self.executor_requests.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_error(&self, msg: &str) {
        let trimmed = msg.trim();
        let value = (!trimmed.is_empty()).then(|| trimmed.to_string());
        *self.last_error.write().unwrap_or_else(|e| e.into_inner()) = value;
    }

    pub fn clear_error(&self) {
        *self.last_error.write().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn last_error(&self) -> Option<String> {
        self.last_error
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn snapshot(&self) -> (u64, u64, Option<u64>, u64) {
        let fetches = self.catalog_fetches.load(Ordering::Relaxed);
        let exp_fetches = self.experiments_fetches.load(Ordering::Relaxed);
        let ts = self.last_catalog_fetch_at.load(Ordering::Relaxed);
        let reqs = self.executor_requests.load(Ordering::Relaxed);
        (fetches, exp_fetches, (ts > 0).then_some(ts), reqs)
    }

    pub fn reset(&self) {
        self.catalog_fetches.store(0, Ordering::Relaxed);
        self.experiments_fetches.store(0, Ordering::Relaxed);
        self.last_catalog_fetch_at.store(0, Ordering::Relaxed);
        self.executor_requests.store(0, Ordering::Relaxed);
        *self.last_error.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

#[derive(Clone)]
pub struct ExecutorGateway {
    state: Arc<GatewayState>,
}

struct GatewayState {
    config: Arc<RwLock<ExecutorConfig>>,
    replay_cache: Arc<ReplayCache>,
    metadata_cache: MetadataCache,
    metrics: Arc<GatewayMetrics>,
    executor_client: reqwest::Client,
    cloud_code: Upstream,
    ai_code: Upstream,
    gemini: Upstream,
}

impl ExecutorGateway {
    pub fn new(config: Arc<RwLock<ExecutorConfig>>) -> Self {
        Self::with_metrics(config, Arc::new(GatewayMetrics::default()))
    }

    pub fn with_metrics(config: Arc<RwLock<ExecutorConfig>>, metrics: Arc<GatewayMetrics>) -> Self {
        Self::build(
            config,
            metrics,
            Upstream::with_fallback(CLOUD_CODE_BASE, CLOUD_CODE_FALLBACK_BASE),
            Upstream::new(AI_CODE_BASE),
            Upstream::new(GEMINI_BASE),
        )
    }

    #[cfg(test)]
    pub fn for_test(config: Arc<RwLock<ExecutorConfig>>, mock_base: &str) -> Self {
        Self::build(
            config,
            Arc::new(GatewayMetrics::default()),
            Upstream::new(mock_base),
            Upstream::new(mock_base),
            Upstream::new(mock_base),
        )
    }

    fn build(
        config: Arc<RwLock<ExecutorConfig>>,
        metrics: Arc<GatewayMetrics>,
        cloud_code: Upstream,
        ai_code: Upstream,
        gemini: Upstream,
    ) -> Self {
        let executor_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .expect("build executor upstream HTTP client");
        Self {
            state: Arc::new(GatewayState {
                config,
                replay_cache: Arc::new(ReplayCache::new()),
                metadata_cache: RwLock::new(HashMap::new()),
                metrics,
                executor_client,
                cloud_code,
                ai_code,
                gemini,
            }),
        }
    }

    pub fn router(&self) -> Router {
        Router::new()
            .route("/healthz", get(healthz))
            .fallback(any(dispatch))
            .with_state(self.state.clone())
            .layer(middleware::from_fn(reject_cross_site))
    }
}

async fn healthz(State(state): State<Arc<GatewayState>>) -> Json<Value> {
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (catalog_fetches, experiments_fetches, _, executor_requests) = state.metrics.snapshot();
    Json(json!({
        "ok": true,
        "enabled": cfg.enabled,
        "model": if cfg.enabled { Some(catalog_model_key(&cfg)) } else { None },
        "catalogFetches": catalog_fetches,
        "experimentsFetches": experiments_fetches,
        "executorRequests": executor_requests,
        "lastError": state.metrics.last_error(),
    }))
}

async fn dispatch(State(state): State<Arc<GatewayState>>, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    let query = request.uri().query().map(str::to_string);

    if method == Method::POST
        && is_cloud_code_path(&path)
        && (path.ends_with(":fetchAvailableModels") || path.ends_with("/fetchAvailableModels"))
    {
        return handle_catalog(&state, request).await;
    }

    if method == Method::POST
        && is_cloud_code_path(&path)
        && (path.ends_with(":listExperiments") || path.ends_with("/listExperiments"))
    {
        return handle_experiments(&state, request).await;
    }

    if matches!(method, Method::GET | Method::POST)
        && (is_cloud_code_path(&path) || is_ai_code_path(&path))
        && (path.ends_with(":fetchConfig") || path.ends_with("/fetchConfig"))
    {
        return handle_aicode_config(&state, request).await;
    }

    // 防护红线 #2：吞掉全部 REST & gRPC 遥测上报，避免把自定义模型轨迹发送给 Google
    if is_telemetry_path(&path) {
        return swallow_empty_response(is_grpc_headers(request.headers()));
    }

    // 防护红线 #3：拦截并剥离 setUserSettings（JSON / 二进制 gRPC）中指向自定义模型的字段
    if is_set_user_settings_path(&path) {
        return handle_set_user_settings(&state, request).await;
    }

    // GET /v1beta/models、/v1/models、/models：含占位 key 或无真凭据时仅返回本地模型列表，绝不出网 Google
    if method == Method::GET && is_gemini_models_list_path(&path) {
        return handle_gemini_list_models(&state, query.as_deref(), request).await;
    }

    if method == Method::POST {
        if let Some((model, action)) = parse_action_path(&path) {
            let wire_id = model.split('@').next().unwrap_or(&model);
            if wire_id == WIRE_MODEL_ID {
                let sse = query.as_deref().is_some_and(has_sse_alt)
                    || accept_is_event_stream(request.headers());
                return handle_executor_generate(&state, action, sse, request).await;
            }
            return forward_gemini_or_reject_local(&state, &model, query.as_deref(), request).await;
        }
    }

    // 防护红线 #4：透传 CloudCode / AICode 生成请求前清洗合成/损坏 thoughtSignature
    if is_cloud_code_generate_path(&path) {
        return handle_cloud_code_generate(&state, request).await;
    }

    if is_cloud_code_path(&path) {
        return passthrough(&state.cloud_code, request).await;
    }
    if is_ai_code_path(&path) {
        return passthrough(&state.ai_code, request).await;
    }
    if is_gemini_path(&path) {
        return forward_gemini_or_reject_local(&state, "", query.as_deref(), request).await;
    }

    gemini_error(
        StatusCode::NOT_FOUND,
        "UNIMPLEMENTED",
        format!("Unsupported executor gateway route: {method} {path}"),
    )
}

async fn handle_gemini_list_models(
    state: &Arc<GatewayState>,
    query: Option<&str>,
    request: Request<Body>,
) -> Response {
    let has_placeholder = has_placeholder_gemini_key(request.headers(), query);
    let has_real = has_real_google_gemini_credential(request.headers(), query);
    if has_real && !has_placeholder {
        return passthrough(&state.gemini, strip_placeholder_gemini_key(request)).await;
    }

    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if !cfg.enabled || cfg.model_id.trim().is_empty() {
        return Json(json!({ "models": [] })).into_response();
    }
    let display = if cfg.display_name.trim().is_empty() {
        cfg.model_id.trim().to_string()
    } else {
        cfg.display_name.trim().to_string()
    };
    let ctx = cfg.context_window.clamp(4_096, 10_000_000);
    let max_out = cfg.max_output_tokens.clamp(256, 262_144);
    Json(json!({
        "models": [{
            "name": format!("models/{WIRE_MODEL_ID}"),
            "displayName": display,
            "description": format!("Executor-Only BYOM ({})", catalog_model_key(&cfg)),
            "inputTokenLimit": ctx,
            "outputTokenLimit": max_out,
            "supportedGenerationMethods": ["generateContent", "streamGenerateContent", "countTokens"]
        }]
    }))
    .into_response()
}

/// 严禁把 `am-local`（含 `Bearer am-local`）或无真凭据的未映射 Gemini 请求发往 Google
async fn forward_gemini_or_reject_local(
    state: &Arc<GatewayState>,
    model_name: &str,
    query: Option<&str>,
    request: Request<Body>,
) -> Response {
    let has_placeholder = has_placeholder_gemini_key(request.headers(), query);
    let has_real = has_real_google_gemini_credential(request.headers(), query);
    if has_real && !has_placeholder {
        return passthrough(&state.gemini, strip_placeholder_gemini_key(request)).await;
    }
    let detail = if model_name.is_empty() {
        "Unmapped Gemini route cannot be forwarded to Google with local placeholder credentials"
            .to_string()
    } else {
        format!(
            "Unmapped Gemini model '{model_name}' cannot be forwarded to Google with local placeholder credentials"
        )
    };
    gemini_error(StatusCode::NOT_FOUND, "NOT_FOUND", detail)
}

fn swallow_empty_response(is_grpc: bool) -> Response {
    if is_grpc {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/grpc")
            .header("grpc-status", "0")
            .body(Body::empty())
            .unwrap_or_else(|_| (StatusCode::OK, "").into_response());
    }
    (StatusCode::OK, Json(json!({}))).into_response()
}

async fn handle_catalog(state: &Arc<GatewayState>, request: Request<Body>) -> Response {
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let cache_key = ("catalog".to_string(), auth_fingerprint(request.headers()));
    match forward_json(&state.cloud_code, request).await {
        Ok(mut doc) => {
            if !doc.is_object() {
                doc = json!({ "models": {} });
            } else if doc
                .get("models")
                .and_then(Value::as_object)
                .is_some_and(|m| !m.is_empty())
            {
                cache_put(&state.metadata_cache, cache_key, doc.clone());
            }
            if let Some(injected_key) = inject_executor_model(&mut doc, &cfg) {
                state.metrics.record_catalog_fetch();
                tracing::info!(model = %injected_key, "Injected custom executor model into catalog");
            }
            Json(doc).into_response()
        }
        Err(ForwardJsonError::UpstreamStatus(fail)) => {
            tracing::warn!(status = %fail.status, "Catalog upstream returned non-success status");
            passthrough_failure(*fail)
        }
        Err(ForwardJsonError::Transport(err)) => {
            if let Some(mut doc) = cache_get(&state.metadata_cache, &cache_key) {
                tracing::warn!(%err, "Using cached catalog snapshot for executor injection");
                if inject_executor_model(&mut doc, &cfg).is_some() {
                    state.metrics.record_catalog_fetch();
                }
                return Json(doc).into_response();
            }
            gemini_error(
                StatusCode::BAD_GATEWAY,
                "BAD_GATEWAY",
                format!("Catalog upstream unavailable: {err}"),
            )
        }
    }
}

async fn handle_experiments(state: &Arc<GatewayState>, request: Request<Body>) -> Response {
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let cache_key = (
        "experiments".to_string(),
        auth_fingerprint(request.headers()),
    );
    match forward_json(&state.cloud_code, request).await {
        Ok(mut doc) => {
            if !doc.is_object() {
                doc = json!({});
            } else if doc.as_object().is_some_and(|o| !o.is_empty()) {
                cache_put(&state.metadata_cache, cache_key, doc.clone());
            }
            if inject_executor_role_experiments(&mut doc, &cfg) {
                state.metrics.record_experiments_fetch();
                tracing::info!("Injected executor role into listExperiments response");
            }
            Json(doc).into_response()
        }
        Err(ForwardJsonError::UpstreamStatus(fail)) => {
            tracing::warn!(status = %fail.status, "listExperiments upstream returned non-success status");
            passthrough_failure(*fail)
        }
        Err(ForwardJsonError::Transport(err)) => {
            if let Some(mut doc) = cache_get(&state.metadata_cache, &cache_key) {
                if inject_executor_role_experiments(&mut doc, &cfg) {
                    state.metrics.record_experiments_fetch();
                }
                return Json(doc).into_response();
            }
            gemini_error(
                StatusCode::BAD_GATEWAY,
                "BAD_GATEWAY",
                format!("Experiments upstream unavailable: {err}"),
            )
        }
    }
}

async fn handle_aicode_config(state: &Arc<GatewayState>, request: Request<Body>) -> Response {
    let req_path = request.uri().path().to_string();
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let upstream = if is_cloud_code_path(&req_path) {
        &state.cloud_code
    } else {
        &state.ai_code
    };
    let cache_key = ("config".to_string(), auth_fingerprint(request.headers()));
    match forward_json(upstream, request).await {
        Ok(mut doc) => {
            if !doc.is_object() {
                doc = json!({});
            } else if doc.as_object().is_some_and(|o| !o.is_empty()) {
                cache_put(&state.metadata_cache, cache_key, doc.clone());
            }
            if inject_executor_role_aicode_config(&mut doc, &cfg) {
                state.metrics.record_experiments_fetch();
                tracing::info!(path = %req_path, "Injected executor role into AICode fetchConfig response");
            }
            Json(doc).into_response()
        }
        Err(ForwardJsonError::UpstreamStatus(fail)) => {
            tracing::warn!(path = %req_path, status = %fail.status, "AICode fetchConfig upstream returned non-success status");
            passthrough_failure(*fail)
        }
        Err(ForwardJsonError::Transport(err)) => {
            if let Some(mut doc) = cache_get(&state.metadata_cache, &cache_key) {
                if inject_executor_role_aicode_config(&mut doc, &cfg) {
                    state.metrics.record_experiments_fetch();
                }
                return Json(doc).into_response();
            }
            gemini_error(
                StatusCode::BAD_GATEWAY,
                "BAD_GATEWAY",
                format!("AICode config upstream unavailable: {err}"),
            )
        }
    }
}

async fn handle_set_user_settings(state: &Arc<GatewayState>, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let mut headers = request.headers().clone();
    let is_grpc = is_grpc_headers(&headers);
    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let body = match axum::body::to_bytes(request.into_body(), MAX_FORWARD_BODY_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return gemini_error(
                StatusCode::BAD_REQUEST,
                "INVALID_ARGUMENT",
                format!("Cannot read setUserSettings body: {e}"),
            )
        }
    };
    let encoding = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let forward_body = match sanitize_set_user_settings_body(&body, encoding.as_deref()) {
        SanitizeSettingsOutcome::Swallow => {
            return swallow_empty_response(is_grpc);
        }
        SanitizeSettingsOutcome::Modified(clean) => {
            headers.remove("content-encoding");
            Bytes::from(clean)
        }
        SanitizeSettingsOutcome::Unchanged => body,
    };
    let upstream = if is_ai_code_path(&path_and_query) {
        &state.ai_code
    } else {
        &state.cloud_code
    };
    forward_raw(upstream, &method, &path_and_query, &headers, forward_body).await
}

async fn handle_cloud_code_generate(state: &Arc<GatewayState>, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let mut headers = request.headers().clone();
    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let body = match axum::body::to_bytes(request.into_body(), MAX_FORWARD_BODY_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return gemini_error(
                StatusCode::BAD_REQUEST,
                "INVALID_ARGUMENT",
                format!("Cannot read CloudCode generate body: {e}"),
            )
        }
    };
    let encoding = headers
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let forward_body = match sanitize_cloud_code_generate_body(&body, encoding.as_deref()) {
        Some(clean) => {
            headers.remove("content-encoding");
            Bytes::from(clean)
        }
        None => body,
    };
    let upstream = if is_ai_code_path(&path_and_query) {
        &state.ai_code
    } else {
        &state.cloud_code
    };
    forward_raw(upstream, &method, &path_and_query, &headers, forward_body).await
}

async fn handle_executor_generate(
    state: &Arc<GatewayState>,
    action: GeminiAction,
    sse: bool,
    request: Request<Body>,
) -> Response {
    let cfg = state
        .config
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if !cfg.enabled {
        return gemini_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "UNAVAILABLE",
            "Custom executor is disabled".to_string(),
        );
    }
    state.metrics.record_executor_request();
    let header_gzip = request
        .headers()
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|enc| enc.to_ascii_lowercase().contains("gzip"));
    let body = match axum::body::to_bytes(request.into_body(), MAX_FORWARD_BODY_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            let msg = format!("Cannot read Gemini request body: {e}");
            state.metrics.record_error(&msg);
            return gemini_error(StatusCode::BAD_REQUEST, "INVALID_ARGUMENT", msg);
        }
    };
    let decoded_body = match maybe_gunzip_limited(&body, header_gzip, MAX_FORWARD_BODY_BYTES) {
        Ok(b) => b,
        Err(e) => {
            let msg = format!("Cannot decompress Gemini request body: {e}");
            state.metrics.record_error(&msg);
            return gemini_error(StatusCode::BAD_REQUEST, "INVALID_ARGUMENT", msg);
        }
    };
    if action == GeminiAction::CountTokens {
        return Json(json!({ "totalTokens": estimate_tokens(&decoded_body) })).into_response();
    }
    let parsed_req = match parse_gemini_request(&decoded_body, &cfg) {
        Ok(r) => r,
        Err(e) => {
            let msg = e.to_string();
            state.metrics.record_error(&msg);
            tracing::warn!(detail = %msg, "Rejected malformed Gemini executor request");
            return gemini_error(StatusCode::BAD_REQUEST, "INVALID_ARGUMENT", msg);
        }
    };

    let mut rx = stream_execute(
        state.executor_client.clone(),
        cfg,
        parsed_req,
        state.replay_cache.clone(),
    )
    .await;

    match action {
        GeminiAction::Stream if sse => stream_sse_response(state.metrics.clone(), rx).await,
        GeminiAction::Stream => {
            let mut builder = GeminiStreamBuilder::new();
            let mut chunks = Vec::<GeminiResponseOut>::new();
            let mut saw_done = false;
            while let Some(item) = rx.recv().await {
                match item {
                    Ok(ev) => {
                        let is_done = matches!(ev, StreamEvent::Done(_));
                        chunks.extend(builder.apply(ev));
                        if is_done {
                            saw_done = true;
                            match builder.try_finish() {
                                Ok(done_chunk) => {
                                    chunks.push(done_chunk);
                                    break;
                                }
                                Err(fail) => {
                                    state.metrics.record_error(&fail.message);
                                    tracing::warn!(status = %fail.status, detail = %fail.message, "Executor stream rejected malformed tool calls");
                                    return failure_response(fail);
                                }
                            }
                        }
                    }
                    Err(fail) => {
                        state.metrics.record_error(&fail.message);
                        tracing::warn!(status = %fail.status, detail = %fail.message, "Executor stream failed");
                        return failure_response(fail);
                    }
                }
            }
            if !saw_done {
                let msg = "Executor upstream closed before stream completion".to_string();
                state.metrics.record_error(&msg);
                tracing::warn!(detail = %msg, "Executor stream closed before Done");
                return gemini_error(StatusCode::BAD_GATEWAY, "UNAVAILABLE", msg);
            }
            state.metrics.clear_error();
            Json(chunks).into_response()
        }
        GeminiAction::Generate => {
            let mut builder = GeminiStreamBuilder::new();
            let mut saw_done = false;
            while let Some(item) = rx.recv().await {
                match item {
                    Ok(ev) => {
                        let is_done = matches!(ev, StreamEvent::Done(_));
                        let _ = builder.apply(ev);
                        if is_done {
                            saw_done = true;
                            break;
                        }
                    }
                    Err(fail) => {
                        state.metrics.record_error(&fail.message);
                        tracing::warn!(status = %fail.status, detail = %fail.message, "Executor request failed");
                        return failure_response(fail);
                    }
                }
            }
            if !saw_done {
                let msg = "Executor upstream closed before stream completion".to_string();
                state.metrics.record_error(&msg);
                tracing::warn!(detail = %msg, "Executor request closed before Done");
                return gemini_error(StatusCode::BAD_GATEWAY, "UNAVAILABLE", msg);
            }
            match builder.try_into_non_streaming() {
                Ok(resp) => {
                    state.metrics.clear_error();
                    Json(resp).into_response()
                }
                Err(fail) => {
                    state.metrics.record_error(&fail.message);
                    tracing::warn!(status = %fail.status, detail = %fail.message, "Executor request rejected malformed tool calls");
                    failure_response(fail)
                }
            }
        }
        GeminiAction::CountTokens => unreachable!(),
    }
}

async fn stream_sse_response(
    metrics: Arc<GatewayMetrics>,
    mut rx: mpsc::Receiver<Result<StreamEvent, TranslateFailure>>,
) -> Response {
    let mut builder = GeminiStreamBuilder::new();
    let mut initial_chunks = Vec::<GeminiResponseOut>::new();
    let mut already_done = false;

    loop {
        match rx.recv().await {
            Some(Ok(ev)) => {
                let is_done = matches!(ev, StreamEvent::Done(_));
                initial_chunks.extend(builder.apply(ev));
                if is_done {
                    match builder.try_finish() {
                        Ok(done_chunk) => {
                            initial_chunks.push(done_chunk);
                            already_done = true;
                            break;
                        }
                        Err(fail) => {
                            metrics.record_error(&fail.message);
                            tracing::warn!(status = %fail.status, detail = %fail.message, "Executor response rejected before SSE start due to malformed tool calls");
                            return failure_response(fail);
                        }
                    }
                }
                if !initial_chunks.is_empty() {
                    break;
                }
            }
            Some(Err(fail)) => {
                metrics.record_error(&fail.message);
                tracing::warn!(status = %fail.status, detail = %fail.message, "Executor upstream rejected before SSE start");
                return failure_response(fail);
            }
            None => {
                let msg = "Executor upstream closed without output".to_string();
                metrics.record_error(&msg);
                return gemini_error(StatusCode::BAD_GATEWAY, "BAD_GATEWAY", msg);
            }
        }
    }

    metrics.clear_error();
    let (sse_tx, sse_rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    let metrics_stream = metrics.clone();
    tokio::spawn(async move {
        for chunk in initial_chunks {
            if sse_tx.send(Ok(encode_sse_chunk(&chunk))).await.is_err() {
                return;
            }
        }
        if already_done {
            return;
        }
        while let Some(item) = rx.recv().await {
            match item {
                Ok(ev) => {
                    let is_done = matches!(ev, StreamEvent::Done(_));
                    for chunk in builder.apply(ev) {
                        if sse_tx.send(Ok(encode_sse_chunk(&chunk))).await.is_err() {
                            return;
                        }
                    }
                    if is_done {
                        match builder.try_finish() {
                            Ok(done_chunk) => {
                                let _ = sse_tx.send(Ok(encode_sse_chunk(&done_chunk))).await;
                                return;
                            }
                            Err(fail) => {
                                metrics_stream.record_error(&fail.message);
                                tracing::warn!(status = %fail.status, detail = %fail.message, "Executor stream failed due to malformed tool calls");
                                let err_payload = serde_json::to_string(&fail.to_gemini_json())
                                    .unwrap_or_else(|_| "{}".to_string());
                                let _ = sse_tx
                                    .send(Ok(Bytes::from(format!("data: {err_payload}\n\n"))))
                                    .await;
                                return;
                            }
                        }
                    }
                }
                Err(fail) => {
                    metrics_stream.record_error(&fail.message);
                    tracing::warn!(status = %fail.status, detail = %fail.message, "Executor stream failed mid-flight");
                    let err_payload = serde_json::to_string(&fail.to_gemini_json())
                        .unwrap_or_else(|_| "{}".to_string());
                    let _ = sse_tx
                        .send(Ok(Bytes::from(format!("data: {err_payload}\n\n"))))
                        .await;
                    return;
                }
            }
        }
        let fail = TranslateFailure {
            status: StatusCode::BAD_GATEWAY,
            gemini_status: "UNAVAILABLE",
            message: "Executor upstream closed before stream completion".to_string(),
        };
        metrics_stream.record_error(&fail.message);
        tracing::warn!(status = %fail.status, detail = %fail.message, "Executor stream closed before completion");
        let err_payload =
            serde_json::to_string(&fail.to_gemini_json()).unwrap_or_else(|_| "{}".to_string());
        let _ = sse_tx
            .send(Ok(Bytes::from(format!("data: {err_payload}\n\n"))))
            .await;
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/event-stream")
        .header(CACHE_CONTROL, "no-store")
        .body(Body::from_stream(ReceiverStream::new(sse_rx)))
        .expect("build SSE response")
}

fn encode_sse_chunk(chunk: &GeminiResponseOut) -> Bytes {
    let payload = serde_json::to_string(chunk).unwrap_or_else(|_| "{}".to_string());
    Bytes::from(format!("data: {payload}\n\n"))
}

fn failure_response(fail: TranslateFailure) -> Response {
    (fail.status, Json(fail.to_gemini_json())).into_response()
}

fn gemini_error(status: StatusCode, label: &str, message: String) -> Response {
    (
        status,
        Json(json!({
            "error": {
                "code": status.as_u16(),
                "message": message,
                "status": label,
            }
        })),
    )
        .into_response()
}

async fn forward_json(
    upstream: &Upstream,
    request: Request<Body>,
) -> Result<Value, ForwardJsonError> {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let pq = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let body = axum::body::to_bytes(request.into_body(), MAX_FORWARD_BODY_BYTES)
        .await
        .map_err(|e| ForwardJsonError::Transport(e.to_string()))?;
    upstream.forward_json(&method, &pq, &headers, body).await
}

async fn passthrough(upstream: &Upstream, request: Request<Body>) -> Response {
    let method = request.method().clone();
    let headers = request.headers().clone();
    let pq = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let body = match axum::body::to_bytes(request.into_body(), MAX_FORWARD_BODY_BYTES).await {
        Ok(b) => b,
        Err(e) => {
            return gemini_error(
                StatusCode::BAD_REQUEST,
                "INVALID_ARGUMENT",
                format!("Cannot read request body: {e}"),
            )
        }
    };
    forward_raw(upstream, &method, &pq, &headers, body).await
}

async fn forward_raw(
    upstream: &Upstream,
    method: &Method,
    path_and_query: &str,
    headers: &HeaderMap,
    body: Bytes,
) -> Response {
    match upstream
        .forward_stream(method, path_and_query, headers, body)
        .await
    {
        Ok(resp) => {
            let builder =
                Response::builder().status(upstream::status_from_u16(resp.status().as_u16()));
            let builder = upstream::response_headers(resp.headers())
                .iter()
                .fold(builder, |b, (k, v)| b.header(k.clone(), v.clone()));
            let stream = resp
                .bytes_stream()
                .map(|c| c.map_err(std::io::Error::other));
            builder.body(Body::from_stream(stream)).unwrap_or_else(|e| {
                gemini_error(
                    StatusCode::BAD_GATEWAY,
                    "BAD_GATEWAY",
                    format!("Failed to build proxy response: {e}"),
                )
            })
        }
        Err(err) => gemini_error(
            StatusCode::BAD_GATEWAY,
            "BAD_GATEWAY",
            format!("Upstream forward error: {err}"),
        ),
    }
}

fn passthrough_failure(fail: UpstreamFailure) -> Response {
    let mut response = Response::builder()
        .status(fail.status)
        .body(Body::from(fail.body))
        .unwrap_or_else(|e| {
            gemini_error(
                StatusCode::BAD_GATEWAY,
                "BAD_GATEWAY",
                format!("Failed to pass upstream failure: {e}"),
            )
        });
    for (k, v) in fail.headers.iter() {
        response.headers_mut().append(k.clone(), v.clone());
    }
    response
}

fn has_sse_alt(query: &str) -> bool {
    query.split('&').any(|pair| {
        matches!(
            pair.split_once('='),
            Some(("alt", val)) if val.eq_ignore_ascii_case("sse")
        )
    })
}

fn accept_is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get("accept")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"))
}

fn is_gemini_models_list_path(path: &str) -> bool {
    matches!(
        path,
        "/v1beta/models"
            | "/v1beta/models/"
            | "/v1/models"
            | "/v1/models/"
            | "/models"
            | "/models/"
    )
}

fn is_gemini_path(path: &str) -> bool {
    path.starts_with("/v1beta/")
        || path.starts_with("/v1/")
        || path == "/models"
        || path == "/models/"
        || path.starts_with("/models/")
        || path.starts_with("/google.ai.generativelanguage.")
}

fn auth_fingerprint(headers: &HeaderMap) -> String {
    let mut hasher = Sha256::new();
    let mut any = false;
    for k in ["authorization", "x-goog-api-key"] {
        if let Some(v) = headers.get(k) {
            any = true;
            hasher.update(k.as_bytes());
            hasher.update(v.as_bytes());
        }
    }
    if !any {
        return "anon".to_string();
    }
    hex::encode(&hasher.finalize()[..8])
}

fn cache_put(cache: &MetadataCache, key: (String, String), val: Value) {
    let now = Instant::now();
    let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, (_, ts)| now.duration_since(*ts) < METADATA_CACHE_TTL);
    while guard.len() >= METADATA_CACHE_MAX_ENTRIES && !guard.contains_key(&key) {
        if let Some(oldest) = guard
            .iter()
            .min_by_key(|(_, (_, ts))| *ts)
            .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest);
        } else {
            break;
        }
    }
    guard.insert(key, (val, now));
}

fn cache_get(cache: &MetadataCache, key: &(String, String)) -> Option<Value> {
    let now = Instant::now();
    let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
    let (val, ts) = guard.get(key)?;
    if now.duration_since(*ts) >= METADATA_CACHE_TTL {
        guard.remove(key);
        return None;
    }
    Some(val.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::PLACEHOLDER_THOUGHT_SIGNATURE;
    use axum::routing::post;
    use base64::{engine::general_purpose::STANDARD, Engine};
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tower::ServiceExt;

    #[tokio::test]
    async fn end_to_end_executor_gateway_enforces_all_safety_guards() {
        let telemetry_hits = Arc::new(AtomicUsize::new(0));
        let gemini_leak_hits = Arc::new(AtomicUsize::new(0));
        let recorded_settings = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let recorded_cloud_gen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));

        let t_hits = telemetry_hits.clone();
        let t_hits_grpc = telemetry_hits.clone();
        let g_leak = gemini_leak_hits.clone();
        let s_log = recorded_settings.clone();
        let g_log = recorded_cloud_gen.clone();

        let mock_app = Router::new()
            .route(
                "/v1internal:fetchAvailableModels",
                post(|| async {
                    Json(json!({
                        "models": { "gemini-4-neon": { "model": "MODEL_PLACEHOLDER_M37" } },
                        "agentModelSorts": [{ "displayName": "Recommended", "groups": [{ "displayName": "Models", "modelIds": ["gemini-4-neon"] }] }]
                    }))
                }),
            )
            .route(
                "/v1internal:listExperiments",
                post(|| async {
                    Json(json!({
                        "flags": [{
                            "name": "orchestrator-model-roles",
                            "stringValue": "{\"orchestrators\":[\"gemini-4-neon\"],\"executors\":[\"gemini-4-hydrogen\"]}"
                        }]
                    }))
                }),
            )
            .route(
                "/v1alpha:fetchConfig",
                get(|| async {
                    Json(json!({
                        "experimentConfig": {
                            "experimentFlags": []
                        }
                    }))
                }),
            )
            .route(
                "/v1beta/projects/p/locations/global:fetchConfig",
                get(|| async {
                    Json(json!({
                        "experimentConfig": {
                            "experimentFlags": []
                        }
                    }))
                }),
            )
            .route(
                "/v1internal:recordTrajectoryAnalytics",
                post(move || {
                    let t_hits = t_hits.clone();
                    async move {
                        t_hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({}))
                    }
                }),
            )
            .route(
                "/google.internal.cloud.code.v1internal.CloudCodeService/RecordCodeAssistMetrics",
                post(move || {
                    let t_hits_grpc = t_hits_grpc.clone();
                    async move {
                        t_hits_grpc.fetch_add(1, Ordering::SeqCst);
                        Json(json!({}))
                    }
                }),
            )
            .route(
                "/v1internal:setUserSettings",
                post(move |Json(body): Json<Value>| {
                    let s_log = s_log.clone();
                    async move {
                        s_log.lock().unwrap().push(body);
                        Json(json!({}))
                    }
                }),
            )
            .route(
                "/v1internal:streamGenerateContent",
                post(move |Json(body): Json<Value>| {
                    let g_log = g_log.clone();
                    async move {
                        g_log.lock().unwrap().push(body);
                        Json(json!({ "ok": true }))
                    }
                }),
            )
            .route(
                "/v1beta/models",
                get(move || {
                    let g_leak = g_leak.clone();
                    async move {
                        g_leak.fetch_add(1, Ordering::SeqCst);
                        Json(json!({ "models": [] }))
                    }
                }),
            )
            .route(
                "/v1/chat/completions",
                post(|| async {
                    let sse = concat!(
                        "data: {\"id\":\"ds-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"think\"}}]}\n\n",
                        "data: {\"id\":\"ds-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"done\"}}]}\n\n",
                        "data: {\"id\":\"ds-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, mock_app).await.unwrap();
        });

        let cfg = Arc::new(RwLock::new(ExecutorConfig {
            enabled: true,
            protocol: "openai-chat".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-test".into(),
            model_id: "deepseek-chat".into(),
            display_name: "DeepSeek Exec".into(),
            supports_thinking: true,
            ..Default::default()
        }));
        let router = ExecutorGateway::for_test(cfg, &format!("http://{addr}")).router();

        // 1. Cross-origin rejection
        let cross_origin = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .header("origin", "https://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cross_origin.status(), StatusCode::FORBIDDEN);

        // 2. Catalog + Experiments injection isolation
        let cat_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1internal:fetchAvailableModels")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cat_json: Value =
            serde_json::from_slice(&cat_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(cat_json["models"]["am-exec/deepseek-chat"].is_object());
        assert!(cat_json["models"].get("gemini-pro-orchestrator").is_none());
        assert_eq!(
            cat_json["agentModelSorts"][0]["groups"][0]["modelIds"],
            json!(["gemini-4-neon"])
        );
        assert_eq!(
            cat_json["agentModelSorts"][1]["displayName"],
            "Executor Only"
        );
        assert_eq!(
            cat_json["agentModelSorts"][1]["groups"][0]["modelIds"],
            json!(["am-exec/deepseek-chat"])
        );

        let exp_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1internal:listExperiments")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let exp_json: Value =
            serde_json::from_slice(&exp_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let role_str = exp_json["flags"][0]["stringValue"].as_str().unwrap();
        let roles: Value = serde_json::from_str(role_str).unwrap();
        assert_eq!(roles["orchestrators"], json!(["gemini-4-neon"]));
        assert_eq!(
            roles["executors"],
            json!(["gemini-4-hydrogen", "am-exec/deepseek-chat"])
        );

        for cfg_uri in [
            "/v1alpha:fetchConfig",
            "/v1beta/projects/p/locations/global:fetchConfig",
        ] {
            let aic_resp = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri(cfg_uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(aic_resp.status(), StatusCode::OK);
            let aic_json: Value =
                serde_json::from_slice(&aic_resp.into_body().collect().await.unwrap().to_bytes())
                    .unwrap();
            let aic_flags = aic_json["experimentConfig"]["experimentFlags"]
                .as_array()
                .unwrap();
            let aic_roles_raw = aic_flags
                .iter()
                .find(|f| f["name"] == "orchestrator-model-roles")
                .unwrap()["stringValue"]
                .as_str()
                .unwrap();
            let aic_roles: Value = serde_json::from_str(aic_roles_raw).unwrap();
            assert!(aic_roles["orchestrators"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty()));
            assert!(aic_roles["executors"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v == "am-exec/deepseek-chat")));
        }

        // 3. Telemetry (REST + gRPC) swallowed locally
        let tel_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1internal:recordTrajectoryAnalytics")
                    .body(Body::from(r#"{"model":"am-exec/deepseek-chat"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tel_resp.status(), StatusCode::OK);

        let tel_grpc_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/google.internal.cloud.code.v1internal.CloudCodeService/RecordCodeAssistMetrics")
                    .header("content-type", "application/grpc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(tel_grpc_resp.status(), StatusCode::OK);
        assert_eq!(
            tel_grpc_resp
                .headers()
                .get("grpc-status")
                .and_then(|v| v.to_str().ok()),
            Some("0")
        );
        assert_eq!(telemetry_hits.load(Ordering::SeqCst), 0);

        // 4. Placeholder am-local never leaks to Google Gemini upstream
        let list_local = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/v1beta/models")
                    .header("authorization", "Bearer am-local")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_local.status(), StatusCode::OK);
        let list_json: Value =
            serde_json::from_slice(&list_local.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(list_json["models"][0]["name"], "models/am-exec-primary");

        let unmapped_local = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1beta/models/gemini-2.5-pro:generateContent")
                    .header("authorization", "Bearer am-local")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unmapped_local.status(), StatusCode::NOT_FOUND);
        assert_eq!(gemini_leak_hits.load(Ordering::SeqCst), 0);

        // 5. setUserSettings strips custom marker under arbitrary key names
        let settings_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1internal:setUserSettings")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"userSettings":{"orchestratorExecutorModel":"MODEL_PLACEHOLDER_M334","themeMode":"DARK"}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(settings_resp.status(), StatusCode::OK);
        {
            let sent_settings = recorded_settings.lock().unwrap();
            assert_eq!(sent_settings.len(), 1);
            assert!(sent_settings[0]["userSettings"]
                .get("orchestratorExecutorModel")
                .is_none());
            assert_eq!(sent_settings[0]["userSettings"]["themeMode"], "DARK");
        }

        // 6. CloudCode generate sanitizer cleans synthetic signatures
        let fake_sig = STANDARD.encode(b"haxsd1:secret");
        let cloud_gen_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1internal:streamGenerateContent?alt=sse")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "request": {
                                "contents": [{
                                    "role": "model",
                                    "parts": [
                                        { "functionCall": { "name": "read" }, "thoughtSignature": fake_sig }
                                    ]
                                }]
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cloud_gen_resp.status(), StatusCode::OK);
        {
            let sent_gen = recorded_cloud_gen.lock().unwrap();
            assert_eq!(sent_gen.len(), 1);
            assert_eq!(
                sent_gen[0]["request"]["contents"][0]["parts"][0]["thoughtSignature"],
                PLACEHOLDER_THOUGHT_SIGNATURE
            );
        }

        // 7. Custom model execution SSE via short path + Accept header
        let exec_resp = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/models/am-exec-primary:streamGenerateContent")
                    .header("accept", "text/event-stream")
                    .body(Body::from(
                        r#"{"contents":[{"role":"user","parts":[{"text":"hello"}]}]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(exec_resp.status(), StatusCode::OK);
        let sse_text = String::from_utf8(
            exec_resp
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(sse_text.contains("done"));
    }

    #[tokio::test]
    async fn orchestrator_handoff_to_deepseek_thinking_succeeds_and_400_is_not_masked_as_502() {
        let strict_ds = Router::new()
            .route(
                "/v1/chat/completions",
                post(|Json(body): Json<Value>| async move {
                    if body.get("reasoning_effort").and_then(Value::as_str) != Some("max") {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"message":"expected reasoning_effort=max"}})),
                        )
                            .into_response();
                    }
                    if body.get("tool_choice").and_then(Value::as_str) != Some("auto") {
                        return (
                            StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"message":"thinking mode requires tool_choice=auto"}})),
                        )
                            .into_response();
                    }
                    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
                        for tool in tools {
                            let Some(props) =
                                tool["function"]["parameters"]["properties"].as_object()
                            else {
                                return (
                                    StatusCode::BAD_REQUEST,
                                    Json(json!({"error":{"message":"tool missing properties"}})),
                                )
                                    .into_response();
                            };
                            for (pname, pval) in props {
                                if pval.get("type").is_none() && pval.get("anyOf").is_none() {
                                    return (
                                        StatusCode::BAD_REQUEST,
                                        Json(json!({"error":{"message":format!("empty schema on property {pname}")}})),
                                    )
                                        .into_response();
                                }
                            }
                        }
                    }
                    if let Some(msgs) = body.get("messages").and_then(Value::as_array) {
                        for m in msgs {
                            if m.get("role").and_then(Value::as_str) == Some("assistant")
                                && m.get("tool_calls").is_some()
                            {
                                let rc = m
                                    .get("reasoning_content")
                                    .and_then(Value::as_str)
                                    .unwrap_or("");
                                if rc.trim().is_empty() {
                                    return (
                                        StatusCode::BAD_REQUEST,
                                        Json(json!({"error":{"message":"Missing `reasoning_content` field in the assistant message"}})),
                                    )
                                        .into_response();
                                }
                            }
                        }
                    }

                    let sse = concat!(
                        "data: {\"id\":\"ds-handoff\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"exec step\"}}]}\n\n",
                        "data: {\"id\":\"ds-handoff\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"handoff ok\"}}]}\n\n",
                        "data: {\"id\":\"ds-handoff\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                        "data: [DONE]\n\n"
                    );
                    (
                        StatusCode::OK,
                        [(CONTENT_TYPE, "text/event-stream")],
                        sse,
                    )
                        .into_response()
                }),
            )
            .route(
                "/fail400/v1/chat/completions",
                post(|| async {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error": {
                                "message": "Invalid schema from https://api.deepseek.com with Bearer sk-test-leak-999"
                            }
                        })),
                    )
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, strict_ds).await.unwrap();
        });

        let cfg = Arc::new(RwLock::new(ExecutorConfig {
            enabled: true,
            protocol: "openai-chat".into(),
            base_url: format!("http://{addr}"),
            api_key: "sk-ds-test".into(),
            model_id: "deepseek-flash".into(),
            display_name: "DeepSeek Flash".into(),
            supports_thinking: true,
            reasoning_effort: "max".into(),
            supports_images: true,
            ..Default::default()
        }));
        let router = ExecutorGateway::for_test(cfg.clone(), &format!("http://{addr}")).router();

        // 1. Orchestrator Planner (thought + exit_plan_mode) + image + memweave empty schema
        let handoff_payload = serde_json::to_vec(&json!({
            "tools": [{
                "functionDeclarations": [{
                    "name": "mcp_memweave_task_checkpoint",
                    "description": "checkpoint",
                    "parameters": {
                        "type": "OBJECT",
                        "properties": {
                            "etag": {},
                            "tags": { "type": "ARRAY" }
                        },
                        "required": ["etag"]
                    }
                }, {
                    "name": "exit_plan_mode",
                    "description": "exit plan",
                    "parameters": {
                        "type": "OBJECT",
                        "properties": { "plan": { "type": "STRING" } }
                    }
                }]
            }],
            "toolConfig": {
                "functionCallingConfig": {
                    "mode": "ANY",
                    "allowedFunctionNames": ["mcp_memweave_task_checkpoint"]
                }
            },
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        { "text": "do a simple task" },
                        { "inlineData": { "mimeType": "image/png", "data": "iVBORw0KGgo=" } }
                    ]
                },
                {
                    "role": "model",
                    "parts": [
                        { "text": "Planner finished designing plan", "thought": true },
                        { "functionCall": { "name": "exit_plan_mode", "args": { "plan": "run" }, "id": "call_plan_exit" } }
                    ]
                },
                {
                    "role": "model",
                    "parts": [
                        { "functionResponse": { "name": "exit_plan_mode", "id": "call_plan_exit", "response": { "output": "Plan mode is off" } } }
                    ]
                }
            ]
        }))
        .unwrap();

        let ok_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse")
                    .body(Body::from(handoff_payload.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_text = String::from_utf8(
            ok_resp
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(ok_text.contains("handoff ok"));

        // 2. Upstream 400 maps to HTTP 400 (NOT 502), redacts URL/key, and populates /healthz lastError
        cfg.write().unwrap().base_url = format!("http://{addr}/fail400");
        let bad_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1beta/models/am-exec-primary:streamGenerateContent?alt=sse")
                    .body(Body::from(handoff_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
        let bad_json: Value =
            serde_json::from_slice(&bad_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let err_msg = bad_json["error"]["message"].as_str().unwrap();
        assert_eq!(bad_json["error"]["status"], "INVALID_ARGUMENT");
        assert!(err_msg.contains("Invalid schema"));
        assert!(!err_msg.contains("https://api.deepseek.com"));
        assert!(!err_msg.contains("sk-test-leak-999"));

        let hz_resp = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let hz_json: Value =
            serde_json::from_slice(&hz_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(hz_json["lastError"]
            .as_str()
            .is_some_and(|s| s.contains("Invalid schema")));
    }
}
