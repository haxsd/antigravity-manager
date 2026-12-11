//! 桥接（Remote MCP Bridge）相关的 Tauri 命令。
//!
//! 设计要点：
//! - 服务启停以「运行时成功」为准，避免把坏配置（如未选工作区、端口冲突）持久化为 `enabled=true`；
//! - 配置的持久化统一写入 `AppConfig.bridge`，由前端「桥接」页签驱动。

use am_bridge::tunnel::{
    detect_tailscale, disable_funnel, enable_funnel, probe_public_health, EnableFunnelResult,
    PublicProbeResult, TunnelStatus,
};
use am_bridge::{
    AuditEntry, BridgeCheckpointDiff, BridgeCheckpointSummary, BridgeManager, BridgeStatus,
    OAuthGrant, PairingCode,
};
use am_core::config::{AppConfig, BridgeConfig};

type CmdResult<T> = Result<T, String>;

fn persist(cfg: BridgeConfig) -> CmdResult<()> {
    AppConfig::update(|existing| existing.bridge = cfg).map_err(|e| e.to_string())?;
    Ok(())
}

/// 读取桥接配置（不含运行时状态）。
#[tauri::command]
pub fn bridge_get_config() -> CmdResult<BridgeConfig> {
    Ok(AppConfig::load().bridge)
}

/// 读取运行时状态快照。
#[tauri::command]
pub fn bridge_get_status(state: tauri::State<'_, BridgeManager>) -> BridgeStatus {
    state.status()
}

/// 启动服务：成功后才把 `enabled=true` 落盘。
#[tauri::command]
pub async fn bridge_start(state: tauri::State<'_, BridgeManager>) -> CmdResult<BridgeStatus> {
    let mut cfg = AppConfig::load().bridge;
    cfg.enabled = true;
    let status = state
        .update_config(cfg.clone())
        .await
        .map_err(|e| e.to_string())?;
    persist(cfg)?;
    Ok(status)
}

/// 停止服务：先落盘 `enabled=false`，再关闭监听。
#[tauri::command]
pub async fn bridge_stop(state: tauri::State<'_, BridgeManager>) -> CmdResult<BridgeStatus> {
    let mut cfg = AppConfig::load().bridge;
    cfg.enabled = false;
    persist(cfg.clone())?;
    state.set_config(cfg);
    Ok(state.stop().await)
}

/// 更新配置（工作区 / 档位 / 端口 / 暂停写入等），运行中热更新。
#[tauri::command]
pub async fn bridge_update_config(
    state: tauri::State<'_, BridgeManager>,
    config: BridgeConfig,
) -> CmdResult<BridgeStatus> {
    let status = state
        .update_config(config.clone())
        .await
        .map_err(|e| e.to_string())?;
    persist(config)?;
    Ok(status)
}

/// 生成 2 分钟一次性配对码。
#[tauri::command]
pub fn bridge_generate_pairing_code(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<PairingCode> {
    state.generate_pairing_code().map_err(|e| e.to_string())
}

/// 列出已授权客户端。
#[tauri::command]
pub fn bridge_list_grants(state: tauri::State<'_, BridgeManager>) -> CmdResult<Vec<OAuthGrant>> {
    state.list_grants().map_err(|e| e.to_string())
}

/// 吊销单个授权（按授权家族）。
#[tauri::command]
pub fn bridge_revoke_grant(
    state: tauri::State<'_, BridgeManager>,
    family_id: String,
) -> CmdResult<bool> {
    state.revoke_grant(&family_id).map_err(|e| e.to_string())
}

/// 吊销全部授权。
#[tauri::command]
pub fn bridge_revoke_all_grants(state: tauri::State<'_, BridgeManager>) -> CmdResult<usize> {
    state.revoke_all_grants().map_err(|e| e.to_string())
}

/// 探测 Tailscale 安装状态与 Funnel 映射。
#[tauri::command]
pub async fn bridge_detect_tunnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<TunnelStatus> {
    let port = state.status().port;
    let status = detect_tailscale(port).await?;
    if status.funnel_active {
        if let Some(url) = status.public_url.clone() {
            state.set_cached_public_base(Some(url));
        }
    }
    Ok(status)
}

/// 一键启用 Funnel（首次可能需要用户点击激活链接）。
#[tauri::command]
pub async fn bridge_enable_funnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<EnableFunnelResult> {
    let port = state.status().port;
    let result = enable_funnel(port).await?;
    if result.ok {
        if let Some(url) = result.status.public_url.clone() {
            state.set_cached_public_base(Some(url));
        }
    }
    Ok(result)
}

/// 关闭 Funnel 映射。
#[tauri::command]
pub async fn bridge_disable_funnel(state: tauri::State<'_, BridgeManager>) -> CmdResult<String> {
    let text = disable_funnel().await?;
    state.set_cached_public_base(None);
    Ok(text)
}

/// 探测公网 `/health` 是否有响应。
#[tauri::command]
pub async fn bridge_probe_public(
    state: tauri::State<'_, BridgeManager>,
    base_url: Option<String>,
) -> CmdResult<PublicProbeResult> {
    let target = base_url
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| state.status().public_base_url);
    let Some(url) = target else {
        return Err("尚未检测到公网地址，请先启用 Tailscale Funnel".to_string());
    };
    Ok(probe_public_health(&url).await)
}

/// 操作审计日志（倒序）。
#[tauri::command]
pub fn bridge_list_audit_logs(
    state: tauri::State<'_, BridgeManager>,
    limit: Option<usize>,
) -> CmdResult<Vec<AuditEntry>> {
    state
        .list_audit(limit.unwrap_or(50).clamp(1, 200))
        .map_err(|e| e.to_string())
}

/// 变更快照列表。
#[tauri::command]
pub fn bridge_list_checkpoints(
    state: tauri::State<'_, BridgeManager>,
    limit: Option<usize>,
) -> CmdResult<Vec<BridgeCheckpointSummary>> {
    state
        .list_checkpoints(limit.unwrap_or(30).clamp(1, 50))
        .map_err(|e| e.to_string())
}

/// 查看单个快照的 diff。
#[tauri::command]
pub fn bridge_get_checkpoint_diff(
    state: tauri::State<'_, BridgeManager>,
    id: String,
) -> CmdResult<BridgeCheckpointDiff> {
    state.checkpoint_diff(&id).map_err(|e| e.to_string())
}

/// 一键回滚到指定快照。
#[tauri::command]
pub fn bridge_restore_checkpoint(
    state: tauri::State<'_, BridgeManager>,
    id: String,
) -> CmdResult<BridgeCheckpointSummary> {
    state.restore_checkpoint(&id).map_err(|e| e.to_string())
}
