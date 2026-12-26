//! 桥接（Remote MCP Bridge）相关的 Tauri 命令。
//!
//! 设计要点：
//! - 服务启停以「运行时成功」为准，避免把坏配置（如未选工作区、端口冲突）持久化为 `enabled=true`；
//! - 配置的持久化统一写入 `AppConfig.bridge`，由前端「桥接」页签驱动。

use am_bridge::tunnel::{
    detect_tailscale, EnableFunnelResult, FunnelActivationSnapshot, PublicProbeResult,
    QuickTunnelStatus, StartQuickTunnelResult, TunnelStatus,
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

/// 启动服务：运行时成功 + 配置落盘都成功后才算成功（落盘失败会回滚运行时）。
#[tauri::command]
pub async fn bridge_start(state: tauri::State<'_, BridgeManager>) -> CmdResult<BridgeStatus> {
    let mut cfg = AppConfig::load().bridge;
    cfg.enabled = true;
    state
        .update_config_with_persist(cfg, |c| persist(c.clone()))
        .await
}

/// 停止服务：落盘与关闭监听在同一串行临界区内完成；落盘失败会回滚运行时。
#[tauri::command]
pub async fn bridge_stop(state: tauri::State<'_, BridgeManager>) -> CmdResult<BridgeStatus> {
    let mut cfg = AppConfig::load().bridge;
    cfg.enabled = false;
    state
        .update_config_with_persist(cfg, |c| persist(c.clone()))
        .await
}

/// 更新配置（工作区 / 档位 / 端口 / 暂停写入等），运行中热更新；落盘失败会回滚运行时。
#[tauri::command]
pub async fn bridge_update_config(
    state: tauri::State<'_, BridgeManager>,
    config: BridgeConfig,
) -> CmdResult<BridgeStatus> {
    state
        .update_config_with_persist(config, |c| persist(c.clone()))
        .await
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
        state.mark_tailscale_funnel_active(status.public_url.clone());
    } else {
        let current = state.status();
        if current.tunnel_provider == "tailscale_funnel"
            && status.installed
            && status.backend_state == "Running"
        {
            state.clear_tailscale_funnel();
        }
    }
    Ok(status)
}

/// 检测零配置 cloudflared 临时隧道状态。
#[tauri::command]
pub fn bridge_detect_quick_tunnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<QuickTunnelStatus> {
    Ok(state.quick_tunnel_status())
}

/// 一键按需下载并开启零配置 cloudflared 临时隧道。
#[tauri::command]
pub async fn bridge_start_quick_tunnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<StartQuickTunnelResult> {
    state.start_quick_tunnel().await
}

/// 关闭零配置 cloudflared 临时隧道并终止子进程。
#[tauri::command]
pub async fn bridge_stop_quick_tunnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<QuickTunnelStatus> {
    Ok(state.stop_quick_tunnel().await)
}

/// 一键启用 Funnel（首次会自动托管子进程等待浏览器批准）。
#[tauri::command]
pub async fn bridge_enable_funnel(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<EnableFunnelResult> {
    state.enable_funnel(true).await
}

/// 关闭 Funnel 映射。
#[tauri::command]
pub async fn bridge_disable_funnel(state: tauri::State<'_, BridgeManager>) -> CmdResult<String> {
    state.disable_funnel().await
}

/// 取消正在等待浏览器批准的 Funnel 授权会话并回收后台子进程。
#[tauri::command]
pub async fn bridge_cancel_funnel_activation(
    state: tauri::State<'_, BridgeManager>,
) -> CmdResult<FunnelActivationSnapshot> {
    Ok(state.cancel_funnel_activation().await)
}

/// 探测公网 `/health` 是否有响应。
#[tauri::command]
pub async fn bridge_probe_public(
    state: tauri::State<'_, BridgeManager>,
    base_url: Option<String>,
) -> CmdResult<PublicProbeResult> {
    state.probe_public_now(base_url).await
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

/// 一键回滚到指定快照；文件在 AI 改动后又被改过时返回冲突，需 `force = true` 才覆盖。
#[tauri::command]
pub fn bridge_restore_checkpoint(
    state: tauri::State<'_, BridgeManager>,
    id: String,
    force: Option<bool>,
) -> CmdResult<BridgeCheckpointSummary> {
    state
        .restore_checkpoint(&id, force.unwrap_or(false))
        .map_err(|e| match e {
            am_bridge::BridgeError::RestoreConflict(c) => format!(
                "restore conflict:{}",
                serde_json::to_string(&*c).unwrap_or_else(|_| c.to_string())
            ),
            other => other.to_string(),
        })
}
