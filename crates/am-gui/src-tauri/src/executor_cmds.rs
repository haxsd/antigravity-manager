//! 自定义执行模型（Executor-Only BYOM）相关的 Tauri 命令。

use am_core::config::{AppConfig, ExecutorConfig};
use am_core::switcher::SwitchEngine;
use am_executor::{
    cleanup_custom_executor_settings, ExecutorManager, ExecutorStatus, FetchModelsResult,
    TestConnectionResult,
};

type CmdResult<T> = Result<T, String>;

fn persist(cfg: ExecutorConfig) -> CmdResult<()> {
    AppConfig::update(|existing| existing.executor = cfg).map_err(|e| e.to_string())?;
    Ok(())
}

/// 读取执行模型网关配置
#[tauri::command]
pub fn executor_get_config() -> CmdResult<ExecutorConfig> {
    Ok(AppConfig::load().executor)
}

/// 读取运行时状态与残留检测结果
#[tauri::command]
pub fn executor_get_status(state: tauri::State<'_, ExecutorManager>) -> ExecutorStatus {
    state.status()
}

/// 更新并应用执行模型网关配置（仅在运行时成功后持久化；从启用切到关闭且客户端在运行时先停后清再直连重启，杜绝回写复活）
#[tauri::command]
pub async fn executor_update_config(
    state: tauri::State<'_, ExecutorManager>,
    config: ExecutorConfig,
    restart_app: Option<bool>,
) -> CmdResult<ExecutorStatus> {
    let was_active = state.is_running() || AppConfig::load().executor.enabled;

    if !config.enabled && was_active {
        SwitchEngine::set_executor_gateway_endpoint(None);
        let classic_was_running = tokio::task::spawn_blocking(|| {
            if SwitchEngine::is_classic_running() {
                SwitchEngine::kill_classic_app();
                let _ = SwitchEngine::wait_for_classic_app_exit(5);
                std::thread::sleep(std::time::Duration::from_millis(200));
                true
            } else {
                false
            }
        })
        .await
        .map_err(|e| format!("Task join error: {e}"))?;

        let status = state
            .apply_config(config.clone())
            .await
            .map_err(|e| e.to_string())?;
        persist(config)?;

        if classic_was_running || restart_app == Some(true) {
            tokio::task::spawn_blocking(SwitchEngine::relaunch_classic_app)
                .await
                .map_err(|e| format!("Task join error: {e}"))?
                .map_err(|e| e.to_string())?;
        }
        return Ok(status);
    }

    let status = state
        .apply_config(config.clone())
        .await
        .map_err(|e| e.to_string())?;
    persist(config)?;
    if restart_app == Some(true) {
        state.reset_metrics();
        tokio::task::spawn_blocking(SwitchEngine::relaunch_classic_app)
            .await
            .map_err(|e| format!("Task join error: {e}"))?
            .map_err(|e| e.to_string())?;
        return Ok(state.status());
    }
    Ok(status)
}

/// 测试上游连接是否可达及凭据是否有效
#[tauri::command]
pub async fn executor_test_connection(config: ExecutorConfig) -> CmdResult<TestConnectionResult> {
    ExecutorManager::test_connection(&config)
        .await
        .map_err(|e| e.to_string())
}

/// 清理 `~/.gemini/config/config.json` 中指向自定义模型的执行器配置残留
#[tauri::command]
pub fn executor_cleanup_residual(
    state: tauri::State<'_, ExecutorManager>,
) -> CmdResult<ExecutorStatus> {
    cleanup_custom_executor_settings().map_err(|e| e.to_string())?;
    Ok(state.status())
}

/// 从上游 `/models` 拉取可用模型列表（OpenAI / Anthropic）
#[tauri::command]
pub async fn executor_fetch_models(config: ExecutorConfig) -> CmdResult<FetchModelsResult> {
    ExecutorManager::fetch_models(&config)
        .await
        .map_err(|e| e.to_string())
}
