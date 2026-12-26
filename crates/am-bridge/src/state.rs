//! 为 `am-gui` 提供的桥接运行时门面：配置、启停、状态与聚合查询。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use am_core::config::BridgeConfig;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use std::time::Duration;

use crate::checkpoint::{CheckpointDiff, CheckpointStore, CheckpointSummary};
use crate::security::SecurityProfile;
use crate::store::{AuditEntry, BridgeStore, OAuthGrant, PairingCodeRecord};
use crate::tools::{self, ToolContext};
use crate::tunnel::{
    EnableFunnelResult, FunnelActivationSnapshot, FunnelBeginOutcome, PublicProbeResult,
    QuickTunnelHandle, QuickTunnelStatus, StartQuickTunnelResult, TunnelHealthSnapshot,
    TunnelProvider,
};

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
    #[error("restore conflict: {0}")]
    RestoreConflict(Box<crate::checkpoint::RestoreConflict>),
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
    /// 当前生效的公网入口通道：none / tailscale_funnel / cloudflared_quick / manual_override
    pub tunnel_provider: String,
    /// 后台 /health 探活与自动重连快照
    pub tunnel_health: TunnelHealthSnapshot,
    /// 零配置 cloudflared 临时隧道状态
    pub quick_tunnel: QuickTunnelStatus,
    /// 受管 Tailscale Funnel 浏览器审批状态
    #[serde(default)]
    pub funnel_activation: FunnelActivationSnapshot,
}

pub const HEALTH_PROBE_INTERVAL_SECS: u64 = 45;
pub const HEALTH_DEGRADED_RETRY_SECS: u64 = 10;
pub const HEALTH_IDLE_CHECK_SECS: u64 = 15;
pub const HEALTH_RECONNECT_FAILURE_THRESHOLD: u32 = 3;
pub const RECONNECT_BACKOFF_SECS: &[u64] = &[60, 180, 300];
pub const QUICK_TUNNEL_STARTUP_GRACE_SECS: i64 = 90;
pub const FUNNEL_STARTUP_GRACE_SECS: i64 = 20;

pub fn startup_grace_secs(provider: TunnelProvider) -> Option<i64> {
    match provider {
        TunnelProvider::CloudflaredQuick => Some(QUICK_TUNNEL_STARTUP_GRACE_SECS),
        TunnelProvider::TailscaleFunnel => Some(FUNNEL_STARTUP_GRACE_SECS),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealthWatchOutcome {
    NoAction,
    ReconnectTailscale,
    ReconnectCloudflared,
}

pub fn reconnect_cooldown_secs(attempts: u32) -> u64 {
    let idx = (attempts as usize).min(RECONNECT_BACKOFF_SECS.len() - 1);
    RECONNECT_BACKOFF_SECS[idx]
}

pub fn apply_probe_result(
    snapshot: &mut TunnelHealthSnapshot,
    provider: TunnelProvider,
    url: &str,
    result: &PublicProbeResult,
    now_secs: i64,
) -> HealthWatchOutcome {
    snapshot.provider = provider.as_str().to_string();
    snapshot.public_url = Some(url.to_string());
    snapshot.last_checked_at = Some(now_secs);
    if result.reachable {
        snapshot.state = "healthy".to_string();
        snapshot.last_ok_at = Some(now_secs);
        snapshot.latency_ms = result.latency_ms;
        snapshot.consecutive_failures = 0;
        snapshot.reconnect_attempts = 0;
        snapshot.last_error = None;
        snapshot.activation_url = None;
        snapshot.grace_until = None;
        return HealthWatchOutcome::NoAction;
    }
    if snapshot.grace_until.is_some_and(|until| now_secs < until) {
        snapshot.state = "warming".to_string();
        snapshot.consecutive_failures = 0;
        snapshot.last_error = None;
        return HealthWatchOutcome::NoAction;
    }
    snapshot.grace_until = None;
    snapshot.consecutive_failures = snapshot.consecutive_failures.saturating_add(1);
    snapshot.last_error = Some(match (&result.error, result.status_code) {
        (Some(err), _) if !err.is_empty() => err.clone(),
        (_, Some(code)) => format!("HTTP {code}"),
        _ => "公网探活失败".to_string(),
    });
    if snapshot.consecutive_failures < HEALTH_RECONNECT_FAILURE_THRESHOLD {
        snapshot.state = "degraded".to_string();
        return HealthWatchOutcome::NoAction;
    }
    match provider {
        TunnelProvider::ManualOverride | TunnelProvider::None => {
            snapshot.state = "offline".to_string();
            HealthWatchOutcome::NoAction
        }
        _ => {
            if snapshot.activation_url.is_some() {
                snapshot.state = "offline".to_string();
                return HealthWatchOutcome::NoAction;
            }
            if let Some(last) = snapshot.last_reconnect_at {
                let cooldown = reconnect_cooldown_secs(snapshot.reconnect_attempts) as i64;
                if now_secs.saturating_sub(last) < cooldown {
                    snapshot.state = "offline".to_string();
                    return HealthWatchOutcome::NoAction;
                }
            }
            snapshot.state = "reconnecting".to_string();
            match provider {
                TunnelProvider::TailscaleFunnel => HealthWatchOutcome::ReconnectTailscale,
                TunnelProvider::CloudflaredQuick => HealthWatchOutcome::ReconnectCloudflared,
                _ => HealthWatchOutcome::NoAction,
            }
        }
    }
}

pub fn apply_reconnect_success(
    snapshot: &mut TunnelHealthSnapshot,
    provider: TunnelProvider,
    new_url: Option<String>,
    now_secs: i64,
) {
    snapshot.provider = provider.as_str().to_string();
    if let Some(url) = new_url {
        snapshot.public_url = Some(url);
    }
    snapshot.consecutive_failures = 0;
    snapshot.last_reconnect_at = Some(now_secs);
    snapshot.last_error = None;
    snapshot.activation_url = None;
    snapshot.grace_until = startup_grace_secs(provider).map(|s| now_secs.saturating_add(s));
    snapshot.state = if snapshot.grace_until.is_some() {
        "warming".to_string()
    } else {
        "degraded".to_string()
    };
}

pub fn apply_reconnect_activation_required(
    snapshot: &mut TunnelHealthSnapshot,
    activation_url: String,
    message: String,
    now_secs: i64,
) {
    snapshot.state = "offline".to_string();
    snapshot.activation_url = Some(activation_url);
    snapshot.last_error = Some(message);
    snapshot.last_reconnect_at = Some(now_secs);
    snapshot.grace_until = None;
}

pub fn apply_reconnect_failure(snapshot: &mut TunnelHealthSnapshot, err: String, now_secs: i64) {
    snapshot.state = "offline".to_string();
    snapshot.reconnect_attempts = snapshot.reconnect_attempts.saturating_add(1);
    snapshot.last_reconnect_at = Some(now_secs);
    snapshot.last_error = Some(err);
    snapshot.grace_until = None;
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

struct PendingFunnelSession {
    session_id: u64,
    port: u16,
    activation_url: String,
    cancel_tx: Option<tokio::sync::oneshot::Sender<()>>,
    join: JoinHandle<()>,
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
    quick_tunnel: Mutex<Option<QuickTunnelHandle>>,
    quick_tunnel_downloading: AtomicBool,
    quick_tunnel_error: RwLock<Option<String>>,
    active_tunnel_provider: RwLock<TunnelProvider>,
    tunnel_health: RwLock<TunnelHealthSnapshot>,
    health_watch_handle: Mutex<Option<JoinHandle<()>>>,
    tunnel_op_lock: Arc<tokio::sync::Mutex<()>>,
    pending_funnel: Mutex<Option<PendingFunnelSession>>,
    funnel_activation: RwLock<FunnelActivationSnapshot>,
    funnel_session_seq: AtomicU64,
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
                quick_tunnel: Mutex::new(None),
                quick_tunnel_downloading: AtomicBool::new(false),
                quick_tunnel_error: RwLock::new(None),
                active_tunnel_provider: RwLock::new(TunnelProvider::None),
                tunnel_health: RwLock::new(TunnelHealthSnapshot::default()),
                health_watch_handle: Mutex::new(None),
                tunnel_op_lock: Arc::new(tokio::sync::Mutex::new(())),
                pending_funnel: Mutex::new(None),
                funnel_activation: RwLock::new(FunnelActivationSnapshot::default()),
                funnel_session_seq: AtomicU64::new(0),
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

    fn quick_tunnel_is_alive(&self) -> bool {
        let mut dead_handle: Option<QuickTunnelHandle> = None;
        let alive = {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let is_alive = guard.as_mut().map(|h| h.is_alive()).unwrap_or(false);
            if !is_alive {
                dead_handle = guard.take();
            }
            is_alive
        };
        if let Some(dead) = dead_handle {
            dead.stop_blocking();
            let mut err = self
                .inner
                .quick_tunnel_error
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if err.is_none() {
                *err = Some("cloudflared 临时隧道进程已退出".to_string());
            }
        }
        alive
    }

    /// 解析当前实际生效的公网基地址与通道提供方：
    /// 活跃临时隧道 > 显式自定义域名 > 自动探测缓存（Tailscale Funnel）。
    pub fn effective_public_base(&self) -> Option<(String, TunnelProvider)> {
        let was_quick = *self
            .inner
            .active_tunnel_provider
            .read()
            .unwrap_or_else(|e| e.into_inner())
            == TunnelProvider::CloudflaredQuick;
        let quick_url = if self.quick_tunnel_is_alive() {
            let guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.as_ref().map(|h| h.public_url().to_string())
        } else {
            None
        };
        let result = if let Some(url) = quick_url {
            Some((url, TunnelProvider::CloudflaredQuick))
        } else if was_quick {
            self.cached_public_base()
                .map(|url| (url, TunnelProvider::CloudflaredQuick))
        } else if let Some(url) = PublicBaseUrl::from_config(&self.config()).base {
            Some((url, TunnelProvider::ManualOverride))
        } else {
            self.cached_public_base()
                .map(|url| (url, TunnelProvider::TailscaleFunnel))
        };
        let provider = result
            .as_ref()
            .map(|(_, p)| *p)
            .unwrap_or(TunnelProvider::None);
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = provider;
        result
    }

    pub fn quick_tunnel_status(&self) -> QuickTunnelStatus {
        let managed = crate::tunnel::managed_cloudflared_path(&self.inner.base_dir);
        let found = crate::tunnel::find_cloudflared_bin(&self.inner.base_dir);
        let mut dead_handle: Option<QuickTunnelHandle> = None;
        let mut running = false;
        let mut public_url = None;
        let mut target_port = None;
        {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(handle) = guard.as_mut() {
                if handle.is_alive() {
                    running = true;
                    public_url = Some(handle.public_url().to_string());
                    target_port = Some(handle.target_port());
                } else {
                    dead_handle = guard.take();
                }
            }
        }
        if let Some(dead) = dead_handle {
            dead.stop_blocking();
        }
        QuickTunnelStatus {
            installed: found.is_some(),
            managed_bin_path: if managed.is_file() {
                Some(managed.to_string_lossy().into_owned())
            } else {
                None
            },
            running,
            downloading: self.inner.quick_tunnel_downloading.load(Ordering::SeqCst),
            public_url,
            target_port,
            error: self
                .inner
                .quick_tunnel_error
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }

    fn sync_health_target_from_effective(&self) {
        let effective = self.effective_public_base();
        let mut snap = self
            .inner
            .tunnel_health
            .write()
            .unwrap_or_else(|e| e.into_inner());
        match effective {
            Some((url, provider)) => {
                if snap.public_url.as_deref() != Some(url.as_str())
                    || snap.provider != provider.as_str()
                {
                    *snap = TunnelHealthSnapshot {
                        state: "degraded".to_string(),
                        provider: provider.as_str().to_string(),
                        public_url: Some(url),
                        ..Default::default()
                    };
                }
            }
            None => {
                if snap.public_url.is_some() || snap.state != "idle" {
                    *snap = TunnelHealthSnapshot::default();
                }
            }
        }
    }

    fn mark_funnel_activation_completed(&self, message: &str) {
        let mut act = self
            .inner
            .funnel_activation
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *act = FunnelActivationSnapshot {
            state: "completed".to_string(),
            activation_url: None,
            message: Some(message.to_string()),
            started_at: act.started_at,
            expires_at: None,
        };
    }

    fn mark_funnel_activation_failed(&self, message: &str) {
        let mut act = self
            .inner
            .funnel_activation
            .write()
            .unwrap_or_else(|e| e.into_inner());
        act.state = "failed".to_string();
        act.activation_url = None;
        act.message = Some(message.to_string());
        act.expires_at = None;
    }

    pub fn mark_tailscale_funnel_active(&self, url: Option<String>) {
        if self.quick_tunnel_is_alive() {
            return;
        }
        self.set_cached_public_base(url.clone());
        let provider = if url.is_some() {
            TunnelProvider::TailscaleFunnel
        } else {
            TunnelProvider::None
        };
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = provider;
        if let Some(url) = url {
            {
                let mut snap = self
                    .inner
                    .tunnel_health
                    .write()
                    .unwrap_or_else(|e| e.into_inner());
                *snap = TunnelHealthSnapshot {
                    state: "warming".to_string(),
                    provider: TunnelProvider::TailscaleFunnel.as_str().to_string(),
                    public_url: Some(url),
                    grace_until: Some(chrono::Utc::now().timestamp() + FUNNEL_STARTUP_GRACE_SECS),
                    ..Default::default()
                };
            }
            let pending = {
                let mut guard = self
                    .inner
                    .pending_funnel
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard.take()
            };
            if let Some(mut session) = pending {
                if let Some(tx) = session.cancel_tx.take() {
                    let _ = tx.send(());
                }
            }
            let mut act = self
                .inner
                .funnel_activation
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if act.state == "awaiting_approval" || act.state == "starting" {
                act.state = "completed".to_string();
                act.activation_url = None;
                act.message = Some("Funnel 已启用".to_string());
                act.expires_at = None;
            }
        }
    }

    pub fn clear_tailscale_funnel(&self) {
        if self.quick_tunnel_is_alive() {
            return;
        }
        self.set_cached_public_base(None);
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelProvider::None;
        *self
            .inner
            .tunnel_health
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelHealthSnapshot::default();
        let pending_finished = {
            let guard = self
                .inner
                .pending_funnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.as_ref().map(|s| s.join.is_finished()).unwrap_or(true)
        };
        if pending_finished {
            *self
                .inner
                .funnel_activation
                .write()
                .unwrap_or_else(|e| e.into_inner()) = FunnelActivationSnapshot::default();
        }
    }

    async fn cancel_pending_funnel_unlocked(&self, reset_state: bool) {
        let session = {
            let mut guard = self
                .inner
                .pending_funnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(mut session) = session {
            if let Some(tx) = session.cancel_tx.take() {
                let _ = tx.send(());
            }
            let mut join = session.join;
            if tokio::time::timeout(Duration::from_secs(2), &mut join)
                .await
                .is_err()
            {
                join.abort();
            }
        }
        if reset_state {
            *self
                .inner
                .funnel_activation
                .write()
                .unwrap_or_else(|e| e.into_inner()) = FunnelActivationSnapshot::default();
            let mut snap = self
                .inner
                .tunnel_health
                .write()
                .unwrap_or_else(|e| e.into_inner());
            snap.activation_url = None;
            if snap.last_error.as_deref() == Some("等待浏览器批准 Tailscale Funnel") {
                snap.last_error = None;
            }
        }
    }

    fn abort_pending_funnel_blocking(&self) {
        let session = {
            let mut guard = self
                .inner
                .pending_funnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(mut session) = session {
            if let Some(tx) = session.cancel_tx.take() {
                let _ = tx.send(());
            }
            session.join.abort();
        }
        *self
            .inner
            .funnel_activation
            .write()
            .unwrap_or_else(|e| e.into_inner()) = FunnelActivationSnapshot::default();
    }

    pub async fn cancel_funnel_activation(&self) -> FunnelActivationSnapshot {
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        self.cancel_pending_funnel_unlocked(true).await;
        self.inner
            .funnel_activation
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub async fn disable_funnel(&self) -> Result<String, String> {
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        self.cancel_pending_funnel_unlocked(true).await;
        let res = crate::tunnel::disable_funnel().await;
        self.clear_tailscale_funnel();
        res
    }

    pub async fn enable_funnel(
        &self,
        wait_for_approval: bool,
    ) -> Result<EnableFunnelResult, String> {
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        self.enable_funnel_unlocked(wait_for_approval).await
    }

    /// 持锁版本：调用方必须已持有 `tunnel_op_lock`。
    async fn enable_funnel_unlocked(
        &self,
        wait_for_approval: bool,
    ) -> Result<EnableFunnelResult, String> {
        let port = self.status().port;
        if wait_for_approval {
            let existing = {
                let guard = self
                    .inner
                    .pending_funnel
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                guard.as_ref().and_then(|s| {
                    if s.port == port && !s.join.is_finished() {
                        Some(s.activation_url.clone())
                    } else {
                        None
                    }
                })
            };
            if let Some(activation_url) = existing {
                return Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: true,
                    activation_url: Some(activation_url),
                    message: "正在等待浏览器批准 Tailscale Funnel，批准后将自动完成启用"
                        .to_string(),
                    status: crate::tunnel::detect_tailscale(port)
                        .await
                        .unwrap_or_default(),
                });
            }
        }

        let pre = crate::tunnel::detect_tailscale(port)
            .await
            .unwrap_or_default();
        if !pre.installed {
            let msg = "未安装 Tailscale，请先安装并登录".to_string();
            self.mark_funnel_activation_failed(&msg);
            return Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: None,
                message: msg,
                status: pre,
            });
        }
        if pre.funnel_active {
            self.cancel_pending_funnel_unlocked(true).await;
            self.stop_quick_tunnel_unlocked().await;
            self.mark_tailscale_funnel_active(pre.public_url.clone());
            self.mark_funnel_activation_completed("Funnel 已启用");
            return Ok(EnableFunnelResult {
                ok: true,
                pending_approval: false,
                activation_url: None,
                message: "Funnel 已启用".to_string(),
                status: pre,
            });
        }
        if pre.backend_state.eq_ignore_ascii_case("NeedsLogin") {
            let msg = "Tailscale 尚未登录，请先在系统托盘打开 Tailscale 完成登录".to_string();
            self.mark_funnel_activation_failed(&msg);
            return Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: None,
                message: msg,
                status: pre,
            });
        }
        if pre.backend_state.eq_ignore_ascii_case("Stopped") {
            let msg = "Tailscale 当前未连接，请先在系统托盘启用 Tailscale".to_string();
            self.mark_funnel_activation_failed(&msg);
            return Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: None,
                message: msg,
                status: pre,
            });
        }

        self.cancel_pending_funnel_unlocked(true).await;
        self.stop_quick_tunnel_unlocked().await;
        {
            let mut act = self
                .inner
                .funnel_activation
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *act = FunnelActivationSnapshot {
                state: "starting".to_string(),
                activation_url: None,
                message: Some("正在启动 Tailscale Funnel...".to_string()),
                started_at: Some(chrono::Utc::now().timestamp()),
                expires_at: None,
            };
        }

        match crate::tunnel::begin_funnel_enable(port, Duration::from_secs(12)).await {
            Ok(FunnelBeginOutcome::Completed { output }) => {
                if let Some(url) = crate::tunnel::extract_complete_activation_url(&output, true) {
                    let msg = "请在浏览器完成授权后重新点击开启".to_string();
                    {
                        let mut act = self
                            .inner
                            .funnel_activation
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        *act = FunnelActivationSnapshot {
                            state: "failed".to_string(),
                            activation_url: Some(url.clone()),
                            message: Some(msg.clone()),
                            started_at: Some(chrono::Utc::now().timestamp()),
                            expires_at: None,
                        };
                    }
                    return Ok(EnableFunnelResult {
                        ok: false,
                        pending_approval: false,
                        activation_url: Some(url),
                        message: msg,
                        status: crate::tunnel::detect_tailscale(port)
                            .await
                            .unwrap_or_default(),
                    });
                }
                let status = crate::tunnel::detect_tailscale(port)
                    .await
                    .unwrap_or_default();
                if status.funnel_active {
                    self.mark_tailscale_funnel_active(status.public_url.clone());
                    self.mark_funnel_activation_completed("Funnel 已启用");
                    return Ok(EnableFunnelResult {
                        ok: true,
                        pending_approval: false,
                        activation_url: None,
                        message: "Funnel 已启用".to_string(),
                        status,
                    });
                }
                let msg = output
                    .lines()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty())
                    .unwrap_or("Funnel 启用失败")
                    .to_string();
                self.mark_funnel_activation_failed(&msg);
                Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: false,
                    activation_url: None,
                    message: msg,
                    status,
                })
            }
            Ok(FunnelBeginOutcome::AwaitingApproval {
                activation_url,
                mut child,
                mut drain_tasks,
            }) => {
                if !wait_for_approval {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    for task in drain_tasks {
                        task.abort();
                    }
                    let msg = "需要在浏览器中批准 Tailscale Funnel".to_string();
                    {
                        let mut act = self
                            .inner
                            .funnel_activation
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        *act = FunnelActivationSnapshot {
                            state: "failed".to_string(),
                            activation_url: Some(activation_url.clone()),
                            message: Some(msg.clone()),
                            started_at: Some(chrono::Utc::now().timestamp()),
                            expires_at: None,
                        };
                    }
                    return Ok(EnableFunnelResult {
                        ok: false,
                        pending_approval: false,
                        activation_url: Some(activation_url),
                        message: msg,
                        status: pre,
                    });
                }

                const FUNNEL_APPROVAL_TIMEOUT_SECS: u64 = 300;
                let now = chrono::Utc::now().timestamp();
                let session_id = self.inner.funnel_session_seq.fetch_add(1, Ordering::SeqCst) + 1;
                {
                    let mut act = self
                        .inner
                        .funnel_activation
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    *act = FunnelActivationSnapshot {
                        state: "awaiting_approval".to_string(),
                        activation_url: Some(activation_url.clone()),
                        message: Some(
                            "等待你在浏览器批准 Tailscale Funnel，批准后将自动完成启用".to_string(),
                        ),
                        started_at: Some(now),
                        expires_at: Some(now + FUNNEL_APPROVAL_TIMEOUT_SECS as i64),
                    };
                }
                {
                    let mut snap = self
                        .inner
                        .tunnel_health
                        .write()
                        .unwrap_or_else(|e| e.into_inner());
                    snap.activation_url = Some(activation_url.clone());
                    snap.last_error = Some("等待浏览器批准 Tailscale Funnel".to_string());
                }

                let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
                let mgr = self.clone();
                let url_for_task = activation_url.clone();
                let mut pending_guard = self
                    .inner
                    .pending_funnel
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let join = tokio::spawn(async move {
                    let cleanup_drain = |tasks: &mut Vec<tokio::task::JoinHandle<()>>| {
                        for task in tasks.drain(..) {
                            task.abort();
                        }
                    };
                    enum MonitorExit {
                        Exited,
                        Cancelled,
                        TimedOut,
                    }
                    let exit = tokio::select! {
                        _ = child.wait() => {
                            cleanup_drain(&mut drain_tasks);
                            MonitorExit::Exited
                        }
                        _ = &mut cancel_rx => {
                            let _ = child.kill().await;
                            let _ = child.wait().await;
                            cleanup_drain(&mut drain_tasks);
                            MonitorExit::Cancelled
                        }
                        _ = tokio::time::sleep(Duration::from_secs(FUNNEL_APPROVAL_TIMEOUT_SECS)) => {
                            let _ = child.kill().await;
                            let _ = child.wait().await;
                            cleanup_drain(&mut drain_tasks);
                            MonitorExit::TimedOut
                        }
                    };

                    {
                        let mut guard = mgr
                            .inner
                            .pending_funnel
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if guard
                            .as_ref()
                            .map(|s| s.session_id == session_id)
                            .unwrap_or(false)
                        {
                            *guard = None;
                        }
                    }

                    match exit {
                        MonitorExit::Exited => {
                            let mut activated = false;
                            for attempt in 0..3u64 {
                                if attempt > 0 {
                                    tokio::time::sleep(Duration::from_secs(1)).await;
                                }
                                if let Ok(st) = crate::tunnel::detect_tailscale(port).await {
                                    if st.funnel_active {
                                        mgr.mark_tailscale_funnel_active(st.public_url.clone());
                                        mgr.mark_funnel_activation_completed("Funnel 已启用");
                                        activated = true;
                                        break;
                                    }
                                }
                            }
                            if !activated {
                                let msg = "Tailscale Funnel 子进程已退出但未生效，请确认已在浏览器批准并重新尝试"
                                    .to_string();
                                mgr.mark_funnel_activation_failed(&msg);
                                let mut snap = mgr
                                    .inner
                                    .tunnel_health
                                    .write()
                                    .unwrap_or_else(|e| e.into_inner());
                                snap.activation_url = None;
                                snap.last_error = Some(msg);
                            } else {
                                let probe_mgr = mgr.clone();
                                let probe_url = mgr.effective_public_base().map(|(u, _)| u);
                                if let Some(probe_url) = probe_url {
                                    tokio::spawn(async move {
                                        tokio::time::sleep(Duration::from_secs(2)).await;
                                        let res =
                                            crate::tunnel::probe_public_health(&probe_url).await;
                                        let now = chrono::Utc::now().timestamp();
                                        let mut snap = probe_mgr
                                            .inner
                                            .tunnel_health
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        if snap.public_url.as_deref() == Some(probe_url.as_str()) {
                                            let _ = apply_probe_result(
                                                &mut snap,
                                                TunnelProvider::TailscaleFunnel,
                                                &probe_url,
                                                &res,
                                                now,
                                            );
                                        }
                                    });
                                }
                            }
                        }
                        MonitorExit::Cancelled => {}
                        MonitorExit::TimedOut => {
                            let msg = "等待浏览器批准超时，已自动清理后台进程，请重新点击开启"
                                .to_string();
                            mgr.mark_funnel_activation_failed(&msg);
                            let mut snap = mgr
                                .inner
                                .tunnel_health
                                .write()
                                .unwrap_or_else(|e| e.into_inner());
                            snap.activation_url = None;
                            snap.last_error = Some(msg);
                        }
                    }
                });

                *pending_guard = Some(PendingFunnelSession {
                    session_id,
                    port,
                    activation_url: url_for_task,
                    cancel_tx: Some(cancel_tx),
                    join,
                });
                drop(pending_guard);

                Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: true,
                    activation_url: Some(activation_url),
                    message: "已获取 Funnel 授权链接，请在浏览器批准，批准后将自动继续".into(),
                    status: pre,
                })
            }
            Ok(FunnelBeginOutcome::TimedOut { partial_output }) => {
                let detail = partial_output
                    .lines()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty());
                let msg = match detail {
                    Some(line) => format!("tailscale 命令超时（已自动清理子进程）: {line}"),
                    None => "tailscale 命令超时（已自动清理子进程），请检查 Tailscale 状态后重试"
                        .to_string(),
                };
                self.mark_funnel_activation_failed(&msg);
                Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: false,
                    activation_url: None,
                    message: msg,
                    status: crate::tunnel::detect_tailscale(port)
                        .await
                        .unwrap_or_default(),
                })
            }
            Err(e) => {
                self.mark_funnel_activation_failed(&e);
                Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: false,
                    activation_url: None,
                    message: e,
                    status: crate::tunnel::detect_tailscale(port)
                        .await
                        .unwrap_or_default(),
                })
            }
        }
    }

    fn stop_health_watcher(&self) {
        let old = {
            let mut guard = self
                .inner
                .health_watch_handle
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(handle) = old {
            handle.abort();
        }
    }

    fn spawn_health_watcher(&self) {
        self.stop_health_watcher();
        let cfg = self.config();
        if !cfg.enabled || !cfg.health_watch_enabled {
            return;
        }
        let mgr = self.clone();
        let handle = tokio::spawn(async move {
            mgr.health_watch_loop().await;
        });
        *self
            .inner
            .health_watch_handle
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    }

    async fn health_watch_loop(&self) {
        loop {
            if self.inner.shutting_down.load(Ordering::SeqCst) || !self.is_running() {
                break;
            }
            let cfg = self.config();
            if !cfg.enabled || !cfg.health_watch_enabled {
                break;
            }
            let effective = self.effective_public_base();
            let sleep_secs = match effective {
                None => {
                    {
                        let mut snap = self
                            .inner
                            .tunnel_health
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        if snap.state != "idle" || snap.public_url.is_some() {
                            *snap = TunnelHealthSnapshot::default();
                        }
                    }
                    HEALTH_IDLE_CHECK_SECS
                }
                Some((url, provider)) => {
                    let quick_dead = provider == TunnelProvider::CloudflaredQuick
                        && !self.quick_tunnel_is_alive();
                    let res = if quick_dead {
                        PublicProbeResult {
                            reachable: false,
                            status_code: None,
                            latency_ms: None,
                            error: Some("cloudflared 临时隧道进程已退出".to_string()),
                        }
                    } else {
                        crate::tunnel::probe_public_health(&url).await
                    };
                    let now = chrono::Utc::now().timestamp();
                    let outcome = {
                        let mut snap = self
                            .inner
                            .tunnel_health
                            .write()
                            .unwrap_or_else(|e| e.into_inner());
                        if quick_dead {
                            snap.grace_until = None;
                            let threshold = HEALTH_RECONNECT_FAILURE_THRESHOLD.saturating_sub(1);
                            if snap.consecutive_failures < threshold {
                                snap.consecutive_failures = threshold;
                            }
                        }
                        apply_probe_result(&mut snap, provider, &url, &res, now)
                    };
                    let mut force_fast = false;
                    match outcome {
                        HealthWatchOutcome::NoAction => {}
                        HealthWatchOutcome::ReconnectTailscale => {
                            let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
                            if self.is_running() && !self.inner.shutting_down.load(Ordering::SeqCst)
                            {
                                match self.enable_funnel_unlocked(false).await {
                                    Ok(result) => {
                                        if result.ok {
                                            if let Some(new_url) = result.status.public_url.clone()
                                            {
                                                self.set_cached_public_base(Some(new_url.clone()));
                                                *self
                                                    .inner
                                                    .active_tunnel_provider
                                                    .write()
                                                    .unwrap_or_else(|e| e.into_inner()) =
                                                    TunnelProvider::TailscaleFunnel;
                                                let mut snap = self
                                                    .inner
                                                    .tunnel_health
                                                    .write()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                apply_reconnect_success(
                                                    &mut snap,
                                                    TunnelProvider::TailscaleFunnel,
                                                    Some(new_url),
                                                    chrono::Utc::now().timestamp(),
                                                );
                                                force_fast = true;
                                            } else {
                                                let mut snap = self
                                                    .inner
                                                    .tunnel_health
                                                    .write()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                apply_reconnect_failure(
                                                    &mut snap,
                                                    "Funnel 重连成功但未返回公网域名".to_string(),
                                                    chrono::Utc::now().timestamp(),
                                                );
                                            }
                                        } else if let Some(act) = result.activation_url {
                                            let mut snap = self
                                                .inner
                                                .tunnel_health
                                                .write()
                                                .unwrap_or_else(|e| e.into_inner());
                                            apply_reconnect_activation_required(
                                                &mut snap,
                                                act,
                                                result.message,
                                                chrono::Utc::now().timestamp(),
                                            );
                                        } else {
                                            let mut snap = self
                                                .inner
                                                .tunnel_health
                                                .write()
                                                .unwrap_or_else(|e| e.into_inner());
                                            apply_reconnect_failure(
                                                &mut snap,
                                                result.message,
                                                chrono::Utc::now().timestamp(),
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        let mut snap = self
                                            .inner
                                            .tunnel_health
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        apply_reconnect_failure(
                                            &mut snap,
                                            err,
                                            chrono::Utc::now().timestamp(),
                                        );
                                    }
                                }
                            }
                        }
                        HealthWatchOutcome::ReconnectCloudflared => {
                            let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
                            if self.is_running() && !self.inner.shutting_down.load(Ordering::SeqCst)
                            {
                                let old = {
                                    let mut guard = self
                                        .inner
                                        .quick_tunnel
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    guard.take()
                                };
                                if let Some(handle) = old {
                                    handle.stop_blocking();
                                }
                                match crate::tunnel::ensure_cloudflared_bin(&self.inner.base_dir)
                                    .await
                                {
                                    Ok((bin, _)) => {
                                        let port = self.status().port;
                                        match crate::tunnel::spawn_quick_tunnel(&bin, port).await {
                                            Ok(handle) => {
                                                if !self.is_running()
                                                    || self
                                                        .inner
                                                        .shutting_down
                                                        .load(Ordering::SeqCst)
                                                {
                                                    handle.stop_async().await;
                                                } else {
                                                    let new_url = handle.public_url().to_string();
                                                    {
                                                        let mut guard = self
                                                            .inner
                                                            .quick_tunnel
                                                            .lock()
                                                            .unwrap_or_else(|e| e.into_inner());
                                                        *guard = Some(handle);
                                                    }
                                                    self.set_cached_public_base(Some(
                                                        new_url.clone(),
                                                    ));
                                                    *self
                                                        .inner
                                                        .active_tunnel_provider
                                                        .write()
                                                        .unwrap_or_else(|e| e.into_inner()) =
                                                        TunnelProvider::CloudflaredQuick;
                                                    *self
                                                        .inner
                                                        .quick_tunnel_error
                                                        .write()
                                                        .unwrap_or_else(|e| e.into_inner()) = None;
                                                    let mut snap = self
                                                        .inner
                                                        .tunnel_health
                                                        .write()
                                                        .unwrap_or_else(|e| e.into_inner());
                                                    apply_reconnect_success(
                                                        &mut snap,
                                                        TunnelProvider::CloudflaredQuick,
                                                        Some(new_url),
                                                        chrono::Utc::now().timestamp(),
                                                    );
                                                    force_fast = true;
                                                }
                                            }
                                            Err(err) => {
                                                *self
                                                    .inner
                                                    .quick_tunnel_error
                                                    .write()
                                                    .unwrap_or_else(|e| e.into_inner()) =
                                                    Some(err.clone());
                                                let mut snap = self
                                                    .inner
                                                    .tunnel_health
                                                    .write()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                apply_reconnect_failure(
                                                    &mut snap,
                                                    err,
                                                    chrono::Utc::now().timestamp(),
                                                );
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        *self
                                            .inner
                                            .quick_tunnel_error
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner()) = Some(err.clone());
                                        let mut snap = self
                                            .inner
                                            .tunnel_health
                                            .write()
                                            .unwrap_or_else(|e| e.into_inner());
                                        apply_reconnect_failure(
                                            &mut snap,
                                            err,
                                            chrono::Utc::now().timestamp(),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    if force_fast {
                        2
                    } else {
                        let snap = self
                            .inner
                            .tunnel_health
                            .read()
                            .unwrap_or_else(|e| e.into_inner());
                        match snap.state.as_str() {
                            "healthy" => HEALTH_PROBE_INTERVAL_SECS,
                            "warming" | "degraded" => HEALTH_DEGRADED_RETRY_SECS,
                            _ => 30,
                        }
                    }
                }
            };
            tokio::time::sleep(Duration::from_secs(sleep_secs.max(1))).await;
        }
    }

    pub async fn start_quick_tunnel(&self) -> Result<StartQuickTunnelResult, String> {
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        if !self.is_running() {
            return Err("请先启动桥接服务，再开启零配置临时隧道".to_string());
        }
        self.cancel_pending_funnel_unlocked(true).await;
        let old = {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(handle) = old {
            handle.stop_async().await;
        }
        self.inner
            .quick_tunnel_downloading
            .store(true, Ordering::SeqCst);
        let ensure_result = crate::tunnel::ensure_cloudflared_bin(&self.inner.base_dir).await;
        self.inner
            .quick_tunnel_downloading
            .store(false, Ordering::SeqCst);
        let (bin, downloaded) = match ensure_result {
            Ok(v) => v,
            Err(err) => {
                *self
                    .inner
                    .quick_tunnel_error
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = Some(err.clone());
                return Err(err);
            }
        };
        let port = self.status().port;
        let handle = match crate::tunnel::spawn_quick_tunnel(&bin, port).await {
            Ok(h) => h,
            Err(err) => {
                *self
                    .inner
                    .quick_tunnel_error
                    .write()
                    .unwrap_or_else(|e| e.into_inner()) = Some(err.clone());
                return Err(err);
            }
        };
        let url = handle.public_url().to_string();
        *self
            .inner
            .quick_tunnel_error
            .write()
            .unwrap_or_else(|e| e.into_inner()) = None;
        {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *guard = Some(handle);
        }
        self.set_cached_public_base(Some(url.clone()));
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelProvider::CloudflaredQuick;
        {
            let mut snap = self
                .inner
                .tunnel_health
                .write()
                .unwrap_or_else(|e| e.into_inner());
            *snap = TunnelHealthSnapshot {
                state: "warming".to_string(),
                provider: TunnelProvider::CloudflaredQuick.as_str().to_string(),
                public_url: Some(url.clone()),
                grace_until: Some(chrono::Utc::now().timestamp() + QUICK_TUNNEL_STARTUP_GRACE_SECS),
                ..Default::default()
            };
        }
        let mgr = self.clone();
        let probe_url = url.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let still_same = matches!(
                mgr.effective_public_base(),
                Some((ref u, TunnelProvider::CloudflaredQuick)) if u == &probe_url
            );
            if !still_same {
                return;
            }
            let res = crate::tunnel::probe_public_health(&probe_url).await;
            let now = chrono::Utc::now().timestamp();
            let mut snap = mgr
                .inner
                .tunnel_health
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if snap.public_url.as_deref() == Some(probe_url.as_str()) {
                let _ = apply_probe_result(
                    &mut snap,
                    TunnelProvider::CloudflaredQuick,
                    &probe_url,
                    &res,
                    now,
                );
            }
        });
        let status = self.quick_tunnel_status();
        Ok(StartQuickTunnelResult {
            ok: true,
            public_url: Some(url),
            downloaded,
            message: if downloaded {
                "已下载 cloudflared 并开启零配置临时隧道（重启或重连后域名会变化）".to_string()
            } else {
                "已开启零配置临时隧道（重启或重连后域名会变化）".to_string()
            },
            status,
        })
    }

    pub async fn stop_quick_tunnel(&self) -> QuickTunnelStatus {
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        self.stop_quick_tunnel_unlocked().await
    }

    async fn stop_quick_tunnel_unlocked(&self) -> QuickTunnelStatus {
        let old = {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        let had_handle = old.is_some();
        if let Some(handle) = old {
            handle.stop_async().await;
        }
        let was_quick = had_handle
            || *self
                .inner
                .active_tunnel_provider
                .read()
                .unwrap_or_else(|e| e.into_inner())
                == TunnelProvider::CloudflaredQuick;
        if was_quick {
            *self
                .inner
                .active_tunnel_provider
                .write()
                .unwrap_or_else(|e| e.into_inner()) = TunnelProvider::None;
            self.set_cached_public_base(None);
            *self
                .inner
                .tunnel_health
                .write()
                .unwrap_or_else(|e| e.into_inner()) = TunnelHealthSnapshot::default();
        }
        self.quick_tunnel_status()
    }

    pub async fn probe_public_now(
        &self,
        base_url_override: Option<String>,
    ) -> Result<PublicProbeResult, String> {
        let explicit = base_url_override
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        let effective = self.effective_public_base();
        let target = explicit
            .clone()
            .or_else(|| effective.as_ref().map(|(u, _)| u.clone()));
        let Some(url) = target else {
            return Err(
                "尚未检测到公网地址，请先开启零配置临时隧道、Tailscale Funnel 或配置自定义域名"
                    .to_string(),
            );
        };
        let res = crate::tunnel::probe_public_health(&url).await;
        let matches_current = effective
            .as_ref()
            .map(|(u, _)| u.trim_end_matches('/') == url.trim_end_matches('/'))
            .unwrap_or(false);
        if matches_current {
            let provider = effective
                .as_ref()
                .map(|(_, p)| *p)
                .unwrap_or(TunnelProvider::None);
            let now = chrono::Utc::now().timestamp();
            let mut snap = self
                .inner
                .tunnel_health
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let _ = apply_probe_result(&mut snap, provider, &url, &res, now);
        }
        Ok(res)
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
        let effective = self.effective_public_base();
        let (public_base, provider) = match effective {
            Some((base, provider)) => (Some(base), provider),
            None => (None, TunnelProvider::None),
        };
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
        let tunnel_health = self
            .inner
            .tunnel_health
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let quick_tunnel = self.quick_tunnel_status();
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
            tunnel_provider: provider.as_str().to_string(),
            tunnel_health,
            quick_tunnel,
            funnel_activation: self
                .inner
                .funnel_activation
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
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
        mut new_cfg: BridgeConfig,
    ) -> Result<BridgeStatus, BridgeError> {
        if let Some(raw) = new_cfg.workspace_root.as_deref() {
            if !raw.trim().is_empty() {
                crate::security::validate_workspace_root(raw)?;
            }
        }
        new_cfg.allowed_redirect_hosts =
            crate::oauth::validate_and_normalize_extra_hosts(&new_cfg.allowed_redirect_hosts)?;
        let old = self.config();
        let was_running = self.is_running();
        let port_changed = old.port != new_cfg.port;
        let health_watch_changed = old.health_watch_enabled != new_cfg.health_watch_enabled;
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
            } else if health_watch_changed {
                if new_cfg.health_watch_enabled {
                    self.spawn_health_watcher();
                } else {
                    self.stop_health_watcher();
                    *self
                        .inner
                        .tunnel_health
                        .write()
                        .unwrap_or_else(|e| e.into_inner()) = TunnelHealthSnapshot::default();
                }
            }
            if self.is_running() && new_cfg.health_watch_enabled {
                self.sync_health_target_from_effective();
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
            .update_config_locked(new_cfg)
            .await
            .map_err(|e| e.to_string())?;

        let applied = self.config();
        if let Err(err) = persist(&applied) {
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

        if cfg.health_watch_enabled {
            self.spawn_health_watcher();
        }
        // 尝试自动探测公网地址
        if self.cached_public_base().is_none() && cfg.public_url_override.is_none() {
            let mgr = self.clone();
            let port = real_addr.port();
            tokio::spawn(async move {
                if let Ok(ts) = crate::tunnel::detect_tailscale(port).await {
                    if ts.funnel_active {
                        mgr.mark_tailscale_funnel_active(ts.public_url.clone());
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
        self.stop_health_watcher();
        let _tunnel_op = self.inner.tunnel_op_lock.lock().await;
        self.cancel_pending_funnel_unlocked(true).await;
        let quick = {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(handle) = quick {
            handle.stop_async().await;
        }
        self.set_cached_public_base(None);
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelProvider::None;
        *self
            .inner
            .tunnel_health
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelHealthSnapshot::default();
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
        self.stop_health_watcher();
        self.abort_pending_funnel_blocking();
        let quick = {
            let mut guard = self
                .inner
                .quick_tunnel
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(handle) = quick {
            handle.stop_blocking();
        }
        self.set_cached_public_base(None);
        *self
            .inner
            .active_tunnel_provider
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelProvider::None;
        *self
            .inner
            .tunnel_health
            .write()
            .unwrap_or_else(|e| e.into_inner()) = TunnelHealthSnapshot::default();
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

    /// 还原快照；`force = false` 时若文件在 AI 改动后又被改过会返回冲突而不写入。
    pub fn restore_checkpoint(
        &self,
        id: &str,
        force: bool,
    ) -> Result<CheckpointSummary, BridgeError> {
        let ws = self
            .current_workspace()?
            .ok_or_else(|| BridgeError::Invalid("尚未配置工作区目录".into()))?;
        let meta = self.inner.checkpoints.restore(&ws, id, force)?;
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

    #[tokio::test]
    async fn update_config_validates_and_normalizes_extra_redirect_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();

        let bad_cfg = BridgeConfig {
            allowed_redirect_hosts: vec!["*.wild.example.com".to_string()],
            ..Default::default()
        };
        let err = mgr.update_config(bad_cfg).await.unwrap_err();
        assert!(err.to_string().contains("额外回调域名格式无效"), "{err}");
        assert!(mgr.config().allowed_redirect_hosts.is_empty());

        let good_cfg = BridgeConfig {
            allowed_redirect_hosts: vec![
                " MCP.Example.COM ".to_string(),
                "https://partner.dev/".to_string(),
                "mcp.example.com".to_string(),
            ],
            ..Default::default()
        };
        let mut persisted = Vec::new();
        mgr.update_config_with_persist::<_, String>(good_cfg, |c| {
            persisted = c.allowed_redirect_hosts.clone();
            Ok(())
        })
        .await
        .unwrap();
        let expected = vec!["mcp.example.com".to_string(), "partner.dev".to_string()];
        assert_eq!(persisted, expected);
        assert_eq!(mgr.config().allowed_redirect_hosts, expected);
    }

    fn probe_res(
        reachable: bool,
        status_code: Option<u16>,
        error: Option<&str>,
    ) -> PublicProbeResult {
        PublicProbeResult {
            reachable,
            status_code,
            latency_ms: Some(20),
            error: error.map(|s| s.to_string()),
        }
    }

    #[test]
    fn health_state_machine_degrades_then_reconnects_after_threshold() {
        let mut snap = TunnelHealthSnapshot::default();
        let fail = probe_res(false, Some(503), None);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &fail,
                100
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(snap.state, "degraded");
        assert_eq!(snap.consecutive_failures, 1);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &fail,
                110
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(snap.state, "degraded");
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &fail,
                120
            ),
            HealthWatchOutcome::ReconnectTailscale
        );
        assert_eq!(snap.state, "reconnecting");

        apply_reconnect_failure(&mut snap, "funnel down".into(), 125);
        assert_eq!(snap.state, "offline");
        assert_eq!(snap.reconnect_attempts, 1);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &fail,
                130
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(snap.state, "offline");
        assert_eq!(reconnect_cooldown_secs(1), 180);

        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &fail,
                310
            ),
            HealthWatchOutcome::ReconnectTailscale
        );
        assert_eq!(snap.state, "reconnecting");

        let ok = probe_res(true, Some(200), None);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::TailscaleFunnel,
                "https://a.ts.net",
                &ok,
                320
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(snap.state, "healthy");
        assert_eq!(snap.consecutive_failures, 0);
        assert_eq!(snap.reconnect_attempts, 0);
    }

    #[test]
    fn manual_override_never_triggers_tunnel_reconnect() {
        let mut snap = TunnelHealthSnapshot::default();
        let fail = probe_res(false, None, Some("timeout"));
        for i in 0..3 {
            let out = apply_probe_result(
                &mut snap,
                TunnelProvider::ManualOverride,
                "https://proxy.example",
                &fail,
                100 + i * 10,
            );
            assert_eq!(out, HealthWatchOutcome::NoAction);
        }
        assert_eq!(snap.state, "offline");
        assert_eq!(snap.consecutive_failures, 3);
    }

    #[test]
    fn quick_tunnel_failure_triggers_cloudflared_reconnect_after_threshold() {
        let mut snap = TunnelHealthSnapshot::default();
        let fail = probe_res(false, Some(530), None);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                1
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                2
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                3
            ),
            HealthWatchOutcome::ReconnectCloudflared
        );
        assert_eq!(snap.state, "reconnecting");
        apply_reconnect_success(
            &mut snap,
            TunnelProvider::CloudflaredQuick,
            Some("https://b.trycloudflare.com".into()),
            10,
        );
        assert_eq!(
            snap.public_url.as_deref(),
            Some("https://b.trycloudflare.com")
        );
        assert_eq!(snap.consecutive_failures, 0);
        assert!(snap.last_error.is_none());
    }

    #[test]
    fn activation_url_prevents_reconnect_loop() {
        let mut snap = TunnelHealthSnapshot::default();
        apply_reconnect_activation_required(
            &mut snap,
            "https://login.tailscale.com/f/funnel?x=1".into(),
            "需要在浏览器确认".into(),
            50,
        );
        let fail = probe_res(false, None, Some("dns fail"));
        for i in 0..3 {
            assert_eq!(
                apply_probe_result(
                    &mut snap,
                    TunnelProvider::TailscaleFunnel,
                    "https://a.ts.net",
                    &fail,
                    60 + i
                ),
                HealthWatchOutcome::NoAction
            );
        }
        assert_eq!(snap.state, "offline");
        assert!(snap.activation_url.is_some());
    }

    #[test]
    fn dead_quick_tunnel_keeps_provider_and_does_not_misclassify_tailscale() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        mgr.set_cached_public_base(Some("https://dead-quick.trycloudflare.com".into()));
        *mgr.inner.active_tunnel_provider.write().unwrap() = TunnelProvider::CloudflaredQuick;
        let (url, provider) = mgr.effective_public_base().unwrap();
        assert_eq!(url, "https://dead-quick.trycloudflare.com");
        assert_eq!(provider, TunnelProvider::CloudflaredQuick);
    }

    #[test]
    fn quick_tunnel_grace_period_absorbs_dns_propagation_without_reconnecting() {
        let mut snap = TunnelHealthSnapshot {
            state: "warming".to_string(),
            provider: TunnelProvider::CloudflaredQuick.as_str().to_string(),
            public_url: Some("https://a.trycloudflare.com".into()),
            grace_until: Some(190),
            ..Default::default()
        };
        let fail = probe_res(false, Some(530), None);
        for t in [100, 120, 150, 189] {
            assert_eq!(
                apply_probe_result(
                    &mut snap,
                    TunnelProvider::CloudflaredQuick,
                    "https://a.trycloudflare.com",
                    &fail,
                    t
                ),
                HealthWatchOutcome::NoAction
            );
            assert_eq!(snap.state, "warming");
            assert_eq!(snap.consecutive_failures, 0);
            assert!(snap.last_error.is_none());
        }

        // 宽限期内一旦就绪立即转为 healthy 并清除宽限期
        let ok = probe_res(true, Some(200), None);
        assert_eq!(
            apply_probe_result(
                &mut snap,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &ok,
                160
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(snap.state, "healthy");
        assert!(snap.grace_until.is_none());

        // 宽限期结束后连续失败 3 次按原状态机触发重连
        let mut expired = TunnelHealthSnapshot {
            grace_until: Some(190),
            ..Default::default()
        };
        assert_eq!(
            apply_probe_result(
                &mut expired,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                191
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(expired.consecutive_failures, 1);
        assert!(expired.grace_until.is_none());
        assert_eq!(
            apply_probe_result(
                &mut expired,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                201
            ),
            HealthWatchOutcome::NoAction
        );
        assert_eq!(
            apply_probe_result(
                &mut expired,
                TunnelProvider::CloudflaredQuick,
                "https://a.trycloudflare.com",
                &fail,
                211
            ),
            HealthWatchOutcome::ReconnectCloudflared
        );
    }

    #[test]
    fn reconnect_success_sets_new_grace_window_for_quick_tunnel() {
        let mut snap = TunnelHealthSnapshot {
            state: "reconnecting".to_string(),
            ..Default::default()
        };
        apply_reconnect_success(
            &mut snap,
            TunnelProvider::CloudflaredQuick,
            Some("https://fresh.trycloudflare.com".into()),
            1000,
        );
        assert_eq!(snap.state, "warming");
        assert_eq!(
            snap.grace_until,
            Some(1000 + QUICK_TUNNEL_STARTUP_GRACE_SECS)
        );
    }

    fn attach_pending_funnel_for_test(mgr: &BridgeManager, session_id: u64, port: u16) {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let join = tokio::spawn(async move {
            let _ = rx.await;
        });
        *mgr.inner.funnel_activation.write().unwrap() = FunnelActivationSnapshot {
            state: "awaiting_approval".to_string(),
            activation_url: Some("https://login.tailscale.com/f/funnel?node=x".to_string()),
            message: Some("等待浏览器批准 Tailscale Funnel".to_string()),
            started_at: Some(1),
            expires_at: Some(301),
        };
        {
            let mut snap = mgr.inner.tunnel_health.write().unwrap();
            snap.activation_url = Some("https://login.tailscale.com/f/funnel?node=x".to_string());
            snap.last_error = Some("等待浏览器批准 Tailscale Funnel".to_string());
        }
        *mgr.inner.pending_funnel.lock().unwrap() = Some(PendingFunnelSession {
            session_id,
            port,
            activation_url: "https://login.tailscale.com/f/funnel?node=x".to_string(),
            cancel_tx: Some(tx),
            join,
        });
    }

    #[test]
    fn status_defaults_funnel_activation_to_idle() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        let st = mgr.status();
        assert_eq!(st.funnel_activation.state, "idle");
        assert!(st.funnel_activation.activation_url.is_none());
        assert!(st.funnel_activation.message.is_none());
    }

    #[tokio::test]
    async fn cancel_funnel_activation_cleans_pending_session_and_resets_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        attach_pending_funnel_for_test(&mgr, 1, 8787);

        let snap = mgr.cancel_funnel_activation().await;
        assert_eq!(snap.state, "idle");
        assert!(snap.activation_url.is_none());
        assert!(mgr.inner.pending_funnel.lock().unwrap().is_none());
        let st = mgr.status();
        assert!(st.tunnel_health.activation_url.is_none());
        assert!(st.tunnel_health.last_error.is_none());
    }

    #[tokio::test]
    async fn stop_clears_pending_funnel_session_and_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        attach_pending_funnel_for_test(&mgr, 2, 8787);

        let _ = mgr.stop().await;
        assert!(mgr.inner.pending_funnel.lock().unwrap().is_none());
        assert_eq!(mgr.status().funnel_activation.state, "idle");
    }

    #[tokio::test]
    async fn stop_blocking_clears_pending_funnel_session_and_state() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = BridgeManager::with_base_dir(dir.path().to_path_buf()).unwrap();
        attach_pending_funnel_for_test(&mgr, 3, 8787);

        mgr.stop_blocking();
        assert!(mgr.inner.pending_funnel.lock().unwrap().is_none());
        assert_eq!(mgr.status().funnel_activation.state, "idle");
    }
}
