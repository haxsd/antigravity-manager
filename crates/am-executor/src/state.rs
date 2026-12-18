//! 执行模型网关管理器：管理启停、配置热更新、切号环境变量同步与连通测试。

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use am_core::config::ExecutorConfig;
use am_core::switcher::SwitchEngine;

use crate::catalog::catalog_model_key;
use crate::cleanup::{cleanup_custom_executor_settings, has_residual_executor_config};
use crate::discovery::{fetch_models as fetch_upstream_models, FetchModelsResult};
use crate::gateway::{ExecutorGateway, GatewayMetrics};
use crate::security::validate_upstream_base_url;
use crate::translate::probe_connection;

#[derive(Debug, thiserror::Error)]
pub enum ExecutorError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl From<ExecutorError> for String {
    fn from(err: ExecutorError) -> Self {
        err.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutorStatus {
    pub running: bool,
    pub port: u16,
    pub endpoint: Option<String>,
    pub catalog_model_key: Option<String>,
    pub display_name: Option<String>,
    pub last_error: Option<String>,
    pub has_residual_config: bool,
    #[serde(default)]
    pub catalog_fetches: u64,
    #[serde(default)]
    pub experiments_fetches: u64,
    #[serde(default)]
    pub last_catalog_fetch_at: Option<u64>,
    #[serde(default)]
    pub executor_requests: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestConnectionResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub status_code: Option<u16>,
    pub message: String,
}

struct ServerHandle {
    port: u16,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: JoinHandle<()>,
}

impl ServerHandle {
    async fn shutdown_graceful(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        let mut join = self.join;
        if tokio::time::timeout(std::time::Duration::from_secs(2), &mut join)
            .await
            .is_err()
        {
            join.abort();
        }
    }

    fn shutdown_blocking(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
        self.join.abort();
    }
}

struct ExecutorInner {
    config: Arc<RwLock<ExecutorConfig>>,
    handle: Mutex<Option<ServerHandle>>,
    metrics: Arc<GatewayMetrics>,
    last_error: RwLock<Option<String>>,
    op_lock: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone)]
pub struct ExecutorManager {
    inner: Arc<ExecutorInner>,
}

impl Default for ExecutorManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutorManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(ExecutorInner {
                config: Arc::new(RwLock::new(ExecutorConfig::default())),
                handle: Mutex::new(None),
                metrics: Arc::new(GatewayMetrics::default()),
                last_error: RwLock::new(None),
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
            }),
        }
    }

    pub fn reset_metrics(&self) {
        self.inner.metrics.reset();
    }

    pub fn is_running(&self) -> bool {
        self.inner
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn status(&self) -> ExecutorStatus {
        let cfg = self
            .inner
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let active_port = self
            .inner
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|h| h.port);
        let running = active_port.is_some();
        let port = active_port.unwrap_or(cfg.port);
        let endpoint = running.then(|| format!("http://127.0.0.1:{port}"));
        let model_key =
            (running && !cfg.model_id.trim().is_empty()).then(|| catalog_model_key(&cfg));
        let display_name = running.then(|| {
            if cfg.display_name.trim().is_empty() {
                cfg.model_id.trim().to_string()
            } else {
                cfg.display_name.trim().to_string()
            }
        });
        let last_error = self
            .inner
            .last_error
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .or_else(|| self.inner.metrics.last_error());
        let (catalog_fetches, experiments_fetches, last_catalog_fetch_at, executor_requests) =
            self.inner.metrics.snapshot();
        ExecutorStatus {
            running,
            port,
            endpoint,
            catalog_model_key: model_key,
            display_name,
            last_error,
            has_residual_config: has_residual_executor_config(),
            catalog_fetches,
            experiments_fetches,
            last_catalog_fetch_at,
            executor_requests,
        }
    }

    pub async fn apply_config(&self, cfg: ExecutorConfig) -> Result<ExecutorStatus, ExecutorError> {
        let _guard = self.inner.op_lock.lock().await;

        if cfg.enabled {
            validate_enabled_config(&cfg)?;
            {
                let mut stored = self.inner.config.write().unwrap_or_else(|e| e.into_inner());
                *stored = cfg.clone();
            }

            let same_port_running = self
                .inner
                .handle
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|h| h.port == cfg.port);

            if !same_port_running {
                let old_handle = {
                    self.inner
                        .handle
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take()
                };
                if let Some(old) = old_handle {
                    old.shutdown_graceful().await;
                }

                let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, cfg.port));
                let listener = match TcpListener::bind(addr).await {
                    Ok(l) => l,
                    Err(err) => {
                        SwitchEngine::set_executor_gateway_endpoint(None);
                        *self
                            .inner
                            .last_error
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = Some(err.to_string());
                        return Err(ExecutorError::Io(err));
                    }
                };
                let bound_port = listener.local_addr()?.port();
                let router = ExecutorGateway::with_metrics(
                    self.inner.config.clone(),
                    self.inner.metrics.clone(),
                )
                .router();
                let (tx, rx) = tokio::sync::oneshot::channel::<()>();
                let join = tokio::spawn(async move {
                    let _ = axum::serve(listener, router)
                        .with_graceful_shutdown(async move {
                            let _ = rx.await;
                        })
                        .await;
                });

                *self.inner.handle.lock().unwrap_or_else(|e| e.into_inner()) = Some(ServerHandle {
                    port: bound_port,
                    shutdown: Some(tx),
                    join,
                });
                SwitchEngine::set_executor_gateway_endpoint(Some(format!(
                    "http://127.0.0.1:{bound_port}"
                )));
            } else {
                SwitchEngine::set_executor_gateway_endpoint(Some(format!(
                    "http://127.0.0.1:{}",
                    cfg.port
                )));
            }
            *self
                .inner
                .last_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
        } else {
            {
                let mut stored = self.inner.config.write().unwrap_or_else(|e| e.into_inner());
                *stored = cfg;
            }
            let old_handle = {
                self.inner
                    .handle
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
            };
            if let Some(old) = old_handle {
                old.shutdown_graceful().await;
            }
            SwitchEngine::set_executor_gateway_endpoint(None);
            self.inner.metrics.reset();
            *self
                .inner
                .last_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = None;
            if let Err(err) = cleanup_custom_executor_settings() {
                tracing::warn!(%err, "Failed to auto-clean residual executor config on disable");
            }
        }

        Ok(self.status())
    }

    pub fn stop_blocking(&self) {
        if let Some(handle) = self
            .inner
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            handle.shutdown_blocking();
        }
        SwitchEngine::set_executor_gateway_endpoint(None);
        if let Err(err) = cleanup_custom_executor_settings() {
            tracing::warn!(%err, "Failed to clean residual executor config during shutdown");
        }
    }

    pub async fn test_connection(
        cfg: &ExecutorConfig,
    ) -> Result<TestConnectionResult, ExecutorError> {
        let _ = validate_upstream_base_url(&cfg.base_url).map_err(ExecutorError::Invalid)?;
        if cfg.model_id.trim().is_empty() {
            return Err(ExecutorError::Invalid("Model ID cannot be empty".into()));
        }
        if !matches!(
            cfg.protocol.trim().to_ascii_lowercase().as_str(),
            "openai-chat" | "openai-responses" | "responses" | "anthropic" | "anthropic-messages"
        ) {
            return Err(ExecutorError::Invalid(format!(
                "Unsupported protocol: {}",
                cfg.protocol
            )));
        }

        let client = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| ExecutorError::Invalid(e.to_string()))?;

        let started = Instant::now();
        let (ok, status_code, message) = probe_connection(&client, cfg).await;
        let latency_ms = started.elapsed().as_millis() as u64;
        Ok(TestConnectionResult {
            ok,
            latency_ms,
            status_code,
            message,
        })
    }

    pub async fn fetch_models(cfg: &ExecutorConfig) -> Result<FetchModelsResult, ExecutorError> {
        fetch_upstream_models(cfg).await
    }
}

fn validate_enabled_config(cfg: &ExecutorConfig) -> Result<(), ExecutorError> {
    validate_upstream_base_url(&cfg.base_url).map_err(ExecutorError::Invalid)?;
    if cfg.model_id.trim().is_empty() {
        return Err(ExecutorError::Invalid("Model ID cannot be empty".into()));
    }
    if cfg.port < 1024 {
        return Err(ExecutorError::Invalid(
            "Local gateway port must be between 1024 and 65535".into(),
        ));
    }
    if !matches!(
        cfg.protocol.trim().to_ascii_lowercase().as_str(),
        "openai-chat" | "openai-responses" | "responses" | "anthropic" | "anthropic-messages"
    ) {
        return Err(ExecutorError::Invalid(format!(
            "Unsupported protocol: {}",
            cfg.protocol
        )));
    }
    Ok(())
}
