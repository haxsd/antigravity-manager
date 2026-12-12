//! 为 `am-gui` 提供的桥接运行时门面：配置、启停、状态与聚合查询。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use am_core::config::BridgeConfig;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::checkpoint::{CheckpointDiff, CheckpointStore, CheckpointSummary};
use crate::security::SecurityProfile;
use crate::store::{AuditEntry, BridgeStore, OAuthGrant, PairingCodeRecord};
use crate::tools::{self, ToolContext};

#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("path error: {0}")]
    Path(#[from] crate::security::PathError),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl From<BridgeError> for String {
    fn from(e: BridgeError) -> Self {
        e.to_string()
    }
}

/// 默认数据根目录：`~/.antigravity_tools/bridge`
pub fn default_base_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".antigravity_tools")
        .join("bridge")
}

pub type PairingCode = PairingCodeRecord;

/// 对外暴露的服务状态快照（供前端渲染）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeStatus {
    pub running: bool,
    pub port: u16,
    pub workspace_root: Option<String>,
    pub security_profile: String,
    pub writes_paused: bool,
    pub tool_count: usize,
    pub public_base_url: Option<String>,
    pub mcp_endpoint: Option<String>,
    pub active_grants: usize,
    pub error: Option<String>,
    /// 配置版本号：每次成功应用配置后递增，供前端判断运行时/磁盘是否同步
    pub config_version: u64,
}

/// 公网基地址解析结果。
#[derive(Debug, Clone, Default)]
pub struct PublicBaseUrl {
    pub base: Option<String>,
    pub source: Option<String>,
}

impl PublicBaseUrl {
    pub fn from_config(cfg: &BridgeConfig) -> Self {
        let override_url = cfg
            .public_url_override
            .as_deref()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        match override_url {
            Some(url) => Self {
                base: Some(url),
                source: Some("config".to_string()),
            },
            None => Self::default(),
        }
    }
}

/// 运行中的 HTTP 服务句柄。
pub struct ServerHandle {
    pub addr: SocketAddr,
    pub shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub join: JoinHandle<()>,
}

impl ServerHandle {
    /// 异步路径：发送关闭信号后最多等待 2 秒，超时强制中止。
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

    /// 同步路径（应用退出）：发出关闭信号后直接中止，进程结束会释放端口。
    fn shutdown_blocking(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        // 允许事件循环完成收尾，避免端口未释放
        std::thread::sleep(std::time::Duration::from_millis(80));
        self.join.abort();
    }
}

struct BridgeInner {
    base_dir: PathBuf,
    store: Arc<BridgeStore>,
    checkpoints: Arc<CheckpointStore>,
    io_semaphore: Arc<tokio::sync::Semaphore>,
    config: RwLock<BridgeConfig>,
    handle: Mutex<Option<ServerHandle>>,
    cached_public_base: RwLock<Option<String>>,
    last_error: RwLock<Option<String>>,
    started_at: RwLock<Option<i64>>,
    shutting_down: AtomicBool,
    /// 启停/配置变更的串行操作锁，避免 stop/start 交错
    op_lock: Arc<tokio::sync::Mutex<()>>,
    config_version: AtomicU64,
}

/// 桥接服务管理器（Tauri State 使用）。
#[derive(Clone)]
pub struct BridgeManager {
    inner: Arc<BridgeInner>,
}

impl BridgeManager {
    /// 使用默认数据目录创建（`~/.antigravity_tools/bridge`）。
    pub fn new() -> Result<Self, BridgeError> {
        Self::with_base_dir(default_base_dir())
    }

    /// 使用自定义数据目录创建（单元测试隔离用）。
    pub fn with_base_dir(base_dir: PathBuf) -> Result<Self, BridgeError> {
        std::fs::create_dir_all(&base_dir)?;
        let store = Arc::new(BridgeStore::open(&base_dir)?);
        let checkpoints = Arc::new(CheckpointStore::open(&base_dir)?);
        Ok(Self {
            inner: Arc::new(BridgeInner {
                base_dir,
                store,
                checkpoints,
                io_semaphore: Arc::new(tokio::sync::Semaphore::new(2)),
                config: RwLock::new(BridgeConfig::default()),
                handle: Mutex::new(None),
                cached_public_base: RwLock::new(None),
                last_error: RwLock::new(None),
                started_at: RwLock::new(None),
                shutting_down: AtomicBool::new(false),
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                config_version: AtomicU64::new(0),
            }),
        })
    }

    pub fn base_dir(&self) -> &PathBuf {
        &self.inner.base_dir
    }

    pub fn store(&self) -> Arc<BridgeStore> {
        Arc::clone(&self.inner.store)
    }

    pub fn checkpoints(&self) -> Arc<CheckpointStore> {
        Arc::clone(&self.inner.checkpoints)
    }

    pub fn config(&self) -> BridgeConfig {
        self.inner
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn profile(&self) -> SecurityProfile {
        SecurityProfile::parse(&self.config().security_profile)
    }

    pub fn is_running(&self) -> bool {
        self.inner
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    pub fn cached_public_base(&self) -> Option<String> {
        self.inner
            .cached_public_base
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_cached_public_base(&self, value: Option<String>) {
        *self
            .inner
            .cached_public_base
            .write()
            .unwrap_or_else(|e| e.into_inner()) = value;
    }

    pub fn current_workspace(&self) -> Result<Option<PathBuf>, BridgeError> {
        let cfg = self.config();
        match cfg.workspace_root.as_deref() {
            Some(raw) if !raw.trim().is_empty() => {
                Ok(Some(crate::security::validate_workspace_root(raw)?))
            }
            _ => Ok(None),
        }
    }

    /// 构造工具执行上下文（工作区/档位/暂停开关，共享全局重 IO 信号量）。
    pub fn tool_context(&self) -> Result<ToolContext, BridgeError> {
        let cfg = self.config();
        let workspace = self.current_workspace()?;
        Ok(ToolContext {
            workspace,
            profile: SecurityProfile::parse(&cfg.security_profile),
            writes_paused: cfg.writes_paused,
            store: Arc::clone(&self.inner.store),
            checkpoints: Arc::clone(&self.inner.checkpoints),
            io_semaphore: Arc::clone(&self.inner.io_semaphore),
        })
    }

    pub fn status(&self) -> BridgeStatus {
        let cfg = self.config();
        let running = self.is_running();
        let handle_addr = self
            .inner
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|h| h.addr.port())
            .unwrap_or(cfg.port);
        let public_base = PublicBaseUrl::from_config(&cfg)
            .base
            .or_else(|| self.cached_public_base());
        let mcp_endpoint = public_base
            .as_ref()
            .map(|b| format!("{}/mcp", b.trim_end_matches('/')))
            .or_else(|| {
                if running {
                    Some(format!("http://127.0.0.1:{}/mcp", handle_addr))
                } else {
                    None
                }
            });
        let active_grants = self.inner.store.list_grants().map(|g| g.len()).unwrap_or(0);
        BridgeStatus {
            running,
            port: handle_addr,
            workspace_root: cfg.workspace_root.clone(),
            security_profile: SecurityProfile::parse(&cfg.security_profile)
                .as_str()
                .to_string(),
            writes_paused: cfg.writes_paused,
            tool_count: self.profile().tool_count(),
            public_base_url: public_base,
            mcp_endpoint,
            active_grants,
            error: self
                .inner
                .last_error
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            config_version: self.inner.config_version.load(Ordering::Relaxed),
        }
    }

    /// 更新配置；若运行中则仅热更新（工作区/档位/暂停开关立即生效），
    /// 端口变化则平滑重启监听。启动失败会回滚内存配置，避免状态分裂。
    pub async fn update_config(&self, new_cfg: BridgeConfig) -> Result<BridgeStatus, BridgeError> {
        let _op = self.inner.op_lock.lock().await;
        self.update_config_locked(new_cfg).await
    }

    /// 持锁版本：调用方必须已持有 `op_lock`。
    async fn update_config_locked(
        &self,
        new_cfg: BridgeConfig,
    ) -> Result<BridgeStatus, BridgeError> {
        if let Some(raw) = new_cfg.workspace_root.as_deref() {
            if !raw.trim().is_empty() {
                crate::security::validate_workspace_root(raw)?;
            }
        }
        let old = self.config();
        let was_running = self.is_running();
        let port_changed = old.port != new_cfg.port;
        *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = new_cfg.clone();
        if was_running {
            if port_changed || !new_cfg.enabled {
                self.stop_locked().await;
                if new_cfg.enabled {
                    if let Err(e) = self.start_locked().await {
                        *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = old.clone();
                        if old.enabled {
                            let _ = self.start_locked().await;
                        }
                        return Err(e);
                    }
                }
            }
        } else if new_cfg.enabled {
            if let Err(e) = self.start_locked().await {
                *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = old;
                return Err(e);
            }
        }
        self.inner.config_version.fetch_add(1, Ordering::SeqCst);
        Ok(self.status())
    }

    /// 应用配置并持久化，保证「运行时与磁盘」一致：
    /// 先应用运行时，再落盘；落盘失败时回滚运行时与内存配置，避免出现「服务已运行但配置未保存」。
    pub async fn update_config_with_persist<F, E>(
        &self,
        new_cfg: BridgeConfig,
        persist: F,
    ) -> Result<BridgeStatus, String>
    where
        F: FnOnce(&BridgeConfig) -> Result<(), E>,
        E: std::fmt::Display,
    {
        let _op = self.inner.op_lock.lock().await;
        let old = self.config();
        let was_running = self.is_running();
        let status = self
            .update_config_locked(new_cfg.clone())
            .await
            .map_err(|e| e.to_string())?;

        if let Err(err) = persist(&new_cfg) {
            // 回滚运行时状态与内存配置
            *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = old.clone();
            let now_running = self.is_running();
            if now_running {
                self.stop_locked().await;
            }
            if was_running && old.enabled {
                let _ = self.start_locked().await;
            }
            return Err(format!("配置未能持久化（已回滚运行时状态）: {err}"));
        }
        Ok(status)
    }

    /// 仅写入配置，不触发启停（启动引导 / 单元测试使用）。
    pub fn set_config(&self, cfg: BridgeConfig) {
        *self.inner.config.write().unwrap_or_else(|e| e.into_inner()) = cfg;
    }

    /// 应用已持久化配置（启动时调用）。
    pub async fn apply_saved_config(&self, cfg: BridgeConfig) -> Result<(), BridgeError> {
        let _op = self.inner.op_lock.lock().await;
        let should_start = cfg.enabled && cfg.auto_start_with_app;
        self.set_config(cfg);
        if should_start {
            self.start_locked().await?;
        }
        Ok(())
    }

    /// 启动 HTTP 服务（绑定 127.0.0.1）。
    pub async fn start(&self) -> Result<BridgeStatus, BridgeError> {
        let _op = self.inner.op_lock.lock().await;
        self.start_locked().await
    }

    /// 持锁版本：调用方必须已持有 `op_lock`（避免重入死锁）。
    async fn start_locked(&self) -> Result<BridgeStatus, BridgeError> {
        if self.is_running() {
            return Ok(self.status());
        }
        let cfg = self.config();
        if !cfg.enabled {
            return Ok(self.status());
        }
        if cfg
            .workspace_root
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
        {
            let msg = "尚未选择工作区目录".to_string();
            *self
                .inner
                .last_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
            return Err(BridgeError::Invalid(msg));
        }
        // 提前校验工作区，避免端口被占后才发现配置错误
        let ctx = self.tool_context()?;
        if ctx.workspace.is_none() {
            return Err(BridgeError::Invalid("工作区无效".into()));
        }
        self.inner.shutting_down.store(false, Ordering::SeqCst);
        let base = crate::api::ApiState::new(self.clone());
        let app = crate::api::build_router(base);
        let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
        let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| {
            let msg = format!("端口 {} 绑定失败: {e}", cfg.port);
            *self
                .inner
                .last_error
                .write()
                .unwrap_or_else(|e| e.into_inner()) = Some(msg.clone());
            BridgeError::Internal(msg)
        })?;
        let real_addr = listener.local_addr()?;
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let join = tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = rx.await;
            });
            if let Err(err) = server.await {
                tracing::warn!("am-bridge server stopped: {err}");
            }
        });
        {
            let mut guard = self.inner.handle.lock().unwrap_or_else(|e| e.into_inner());
            *guard = Some(ServerHandle {
                addr: real_addr,
                shutdown: Some(tx),
                join,
            });
        }
        *self
            .inner
            .last_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        *self
            .inner
            .started_at
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(chrono::Utc::now().timestamp());

        // 尝试自动探测公网地址
        if self.cached_public_base().is_none() && cfg.public_url_override.is_none() {
            let mgr = self.clone();
            let port = real_addr.port();
            tokio::spawn(async move {
                if let Ok(ts) = crate::tunnel::detect_tailscale(port).await {
                    if ts.funnel_active {
                        mgr.set_cached_public_base(ts.public_url.clone());
                    }
                }
            });
        }
        Ok(self.status())
    }

    /// 停止 HTTP 服务。
    pub async fn stop(&self) -> BridgeStatus {
        let _op = self.inner.op_lock.lock().await;
        self.stop_locked().await
    }

    /// 持锁版本：调用方必须已持有 `op_lock`。
    async fn stop_locked(&self) -> BridgeStatus {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        let handle = {
            let mut guard = self.inner.handle.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(h) = handle {
            h.shutdown_graceful().await;
        }
        *self
            .inner
            .started_at
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        self.status()
    }

    /// 应用退出时的同步停止（避免退出阶段无法等待异步）。
    pub fn stop_blocking(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        let handle = {
            let mut guard = self.inner.handle.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(h) = handle {
            h.shutdown_blocking();
        }
    }

    // ---------- 配对码 / 授权 / 审计 / 快照 ----------

    pub fn generate_pairing_code(&self) -> Result<PairingCode, BridgeError> {
        self.inner.store.issue_pairing_code()
    }

    pub fn consume_pairing_code(&self, raw: &str) -> Result<bool, BridgeError> {
        self.inner.store.consume_pairing_code(raw)
    }

    pub fn list_grants(&self) -> Result<Vec<OAuthGrant>, BridgeError> {
        self.inner.store.list_grants()
    }

    pub fn revoke_grant(&self, family_id: &str) -> Result<bool, BridgeError> {
        self.inner.store.revoke_grant(family_id)
    }

    pub fn revoke_all_grants(&self) -> Result<usize, BridgeError> {
        self.inner.store.revoke_all_grants()
    }

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, BridgeError> {
        self.inner.store.list_audit(limit)
    }

    pub fn list_checkpoints(&self, limit: usize) -> Result<Vec<CheckpointSummary>, BridgeError> {
        let ws = self.current_workspace().ok().flatten();
        self.inner.checkpoints.list(ws.as_deref(), limit)
    }

    pub fn checkpoint_diff(&self, id: &str) -> Result<CheckpointDiff, BridgeError> {
        let ws = self
            .current_workspace()?
            .ok_or_else(|| BridgeError::Invalid("尚未配置工作区目录".into()))?;
        self.inner.checkpoints.diff(&ws, id)
    }

    pub fn restore_checkpoint(&self, id: &str) -> Result<CheckpointSummary, BridgeError> {
        let ws = self
            .current_workspace()?
            .ok_or_else(|| BridgeError::Invalid("尚未配置工作区目录".into()))?;
        let meta = self.inner.checkpoints.restore(&ws, id)?;
        Ok(CheckpointSummary {
            id: meta.id,
            action: meta.action,
            rel_path: meta.rel_path,
            existed: meta.existed,
            original_size: meta.original_size,
            created_at: meta.created_at,
        })
    }

    /// 合并所有工具定义（供 tools/list 使用）。
    pub fn tool_defs(&self) -> Vec<serde_json::Value> {
        tools::tool_definitions(self.profile())
    }
}

impl Default for BridgeManager {
    fn default() -> Self {
        Self::new().expect("failed to initialise default BridgeManager")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_contexts_share_single_io_semaphore() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        let c1 = mgr.tool_context().unwrap();
        let c2 = mgr.tool_context().unwrap();
        assert!(Arc::ptr_eq(&c1.io_semaphore, &c2.io_semaphore));
    }

    #[tokio::test]
    async fn persist_failure_rolls_back_runtime_and_config() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();

        let cfg = BridgeConfig {
            enabled: true,
            port: 0,
            workspace_root: Some(workspace.to_string_lossy().into_owned()),
            ..Default::default()
        };

        let err = mgr
            .update_config_with_persist::<_, String>(cfg, |_| Err("disk full".to_string()))
            .await
            .unwrap_err();
        assert!(err.contains("配置未能持久化"), "unexpected: {err}");

        // 运行时与内存配置都必须回滚
        assert!(
            !mgr.is_running(),
            "service must be stopped after failed persist"
        );
        let now = mgr.config();
        assert!(!now.enabled);
        assert_ne!(now.port, 0);
        assert!(mgr.status().workspace_root.is_none());
    }

    #[tokio::test]
    async fn successful_update_bumps_config_version() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        let before = mgr.status().config_version;

        let cfg = BridgeConfig::default();
        let status = mgr
            .update_config_with_persist::<_, String>(cfg, |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(status.config_version, before + 1);
    }
}
