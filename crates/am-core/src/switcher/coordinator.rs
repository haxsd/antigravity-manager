//! 进程级 + 跨进程的切号串行协调器。
//!
//! GUI 手动切号、后台自动切号与 CLI 可能同时进入 `SwitchEngine::switch_classic_app`，
//! 交错执行会导致 Keyring / SQLite / 文件凭据 / 进程重启互相踩踏（界面显示 A，客户端实际是 B）。
//! 这里用「进程内互斥 + 跨进程文件锁」保证同一时刻只有一个切号在进行，并对外暴露阶段进度。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

/// 跨进程锁文件：超过该时长未释放视为崩溃残留
const STALE_LOCK_AGE: Duration = Duration::from_secs(30);
/// 等待其他切号持锁者的最长时间
const LOCK_WAIT_TIMEOUT: Duration = Duration::from_secs(10);
/// 自旋间隔
const LOCK_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// 切号阶段（供 GUI 展示进度）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchStage {
    RefreshingToken,
    WritingCredentials,
    RestartingHost,
    PersistingState,
    Completed,
    Failed,
}

impl SwitchStage {
    pub fn as_str(self) -> &'static str {
        match self {
            SwitchStage::RefreshingToken => "refreshing_token",
            SwitchStage::WritingCredentials => "writing_credentials",
            SwitchStage::RestartingHost => "restarting_host",
            SwitchStage::PersistingState => "persisting_state",
            SwitchStage::Completed => "completed",
            SwitchStage::Failed => "failed",
        }
    }
}

/// 切号进度事件（前端通过 `switch://progress` 订阅）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchProgressEvent {
    pub account_id: String,
    pub email: String,
    pub stage: SwitchStage,
    pub message: String,
}

impl SwitchProgressEvent {
    pub fn new(
        account_id: impl Into<String>,
        email: impl Into<String>,
        stage: SwitchStage,
        message: impl Into<String>,
    ) -> Self {
        Self {
            account_id: account_id.into(),
            email: email.into(),
            stage,
            message: message.into(),
        }
    }
}

static SWITCH_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

fn switch_mutex() -> &'static Mutex<()> {
    SWITCH_MUTEX.get_or_init(|| Mutex::new(()))
}

fn switch_lock_path() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("Cannot resolve user home directory"))?;
    Ok(home.join(".antigravity_tools").join(".switch.lock"))
}

/// 跨进程切号锁；`Drop` 时自动删除锁文件。
pub struct CrossProcessSwitchLock {
    path: PathBuf,
}

impl CrossProcessSwitchLock {
    /// 获取锁；已有持锁者时最多等待 `LOCK_WAIT_TIMEOUT`，陈旧锁会被回收。
    pub fn acquire() -> Result<Self> {
        let path = switch_lock_path()?;
        Self::acquire_at(path, LOCK_WAIT_TIMEOUT)
    }

    /// 在指定路径获取锁（供测试隔离使用）。
    pub fn acquire_at(path: PathBuf, wait_timeout: Duration) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let started = SystemTime::now();
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let _ = writeln!(
                        file,
                        "pid={} ts={}",
                        std::process::id(),
                        chrono::Utc::now().timestamp()
                    );
                    return Ok(Self { path });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    if Self::is_stale(&path) {
                        warn!(
                            "Recovering stale switch lock at {:?} (holder crashed)",
                            path
                        );
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if started.elapsed().unwrap_or_default() >= wait_timeout {
                        return Err(anyhow!(
                            "另一个切号操作正在进行（等待超过 {}s）：{:?}",
                            wait_timeout.as_secs(),
                            path
                        ));
                    }
                    std::thread::sleep(LOCK_POLL_INTERVAL);
                }
                Err(e) => return Err(anyhow!("Failed to create switch lock {:?}: {}", path, e)),
            }
        }
    }

    fn is_stale(path: &PathBuf) -> bool {
        // 优先按文件内容里记录的时间戳判定，其次回退到 mtime
        if let Ok(content) = std::fs::read_to_string(path) {
            if let Some(ts) = content
                .split_whitespace()
                .find_map(|kv| kv.strip_prefix("ts="))
                .and_then(|v| v.parse::<i64>().ok())
            {
                let age = chrono::Utc::now().timestamp() - ts;
                return age > STALE_LOCK_AGE.as_secs() as i64;
            }
        }
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age > STALE_LOCK_AGE)
    }
}

impl Drop for CrossProcessSwitchLock {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path) {
            debug!("Failed to remove switch lock {:?}: {}", self.path, e);
        }
    }
}

/// 切号临界区守卫：同时持有进程内互斥与跨进程文件锁。
pub struct SwitchGuard {
    _process: std::sync::MutexGuard<'static, ()>,
    _file: CrossProcessSwitchLock,
}

impl SwitchGuard {
    pub fn acquire() -> Result<Self> {
        let process = switch_mutex()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let file = CrossProcessSwitchLock::acquire()?;
        Ok(Self {
            _process: process,
            _file: file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_stage_serializes_snake_case() {
        let stage = SwitchStage::RestartingHost;
        assert_eq!(
            serde_json::to_string(&stage).unwrap(),
            "\"restarting_host\""
        );
        let back: SwitchStage = serde_json::from_str("\"persisting_state\"").unwrap();
        assert_eq!(back, SwitchStage::PersistingState);
    }

    #[test]
    fn stale_lock_is_reclaimed() {
        let path = std::env::temp_dir().join(format!(
            "am-switch-lock-test-{}.lock",
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_file(&path);

        // 伪造一个陈旧锁（时间戳在很久以前）
        std::fs::write(&path, format!("pid=1 ts={}\n", 0)).unwrap();
        let lock = CrossProcessSwitchLock::acquire_at(path.clone(), Duration::from_secs(2))
            .expect("stale lock should be reclaimed");
        assert!(path.exists());
        drop(lock);
        assert!(!path.exists(), "lock file must be removed on drop");
    }

    #[test]
    fn live_lock_blocks_second_holder() {
        let path = std::env::temp_dir().join(format!(
            "am-switch-lock-test-{}.lock",
            uuid::Uuid::new_v4().simple()
        ));
        let first = CrossProcessSwitchLock::acquire_at(path.clone(), Duration::from_secs(2))
            .expect("first acquire");
        assert!(path.exists());
        assert!(!CrossProcessSwitchLock::is_stale(&path));

        // 持锁期间再次获取应超时报错
        let second = CrossProcessSwitchLock::acquire_at(path.clone(), Duration::from_millis(300));
        assert!(second.is_err(), "live lock must block second holder");

        drop(first);
        assert!(!path.exists());
    }
}
