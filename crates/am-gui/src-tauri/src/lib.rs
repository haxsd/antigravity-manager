mod bridge_cmds;
mod executor_cmds;
mod oauth_flow;
mod single_instance;
mod tray;
mod updater;
#[cfg(windows)]
mod windows_autostart;

use am_core::config::{AppConfig, UiStateConfig};
use am_core::ops_log::OpsAnalyticsReport;
use am_core::stats::{self, LocalUsageReport, MasterAnalyticsReport, UsageRange};
use am_core::storage::backup::ImportReport;
use am_core::types::{AccountView, ActiveHostStatus, QuotaSummary};
use am_core::{AntigravityManager, SystemInfo};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use updater::{UpdateController, UpdateSnapshot};

struct DaemonWakeup(Arc<tokio::sync::Notify>);

#[tauri::command]
async fn get_stats_report(
    state: tauri::State<'_, AntigravityManager>,
    start_ts_ms: Option<i64>,
    end_ts_ms: Option<i64>,
) -> Result<MasterAnalyticsReport, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        manager.get_local_usage_stats_in_range(start_ts_ms, end_ts_ms)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_ops_analytics(
    state: tauri::State<'_, AntigravityManager>,
    start_ts_ms: Option<i64>,
    end_ts_ms: Option<i64>,
) -> Result<OpsAnalyticsReport, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || manager.get_ops_analytics(start_ts_ms, end_ts_ms))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_local_recorded_usage(
    start_ts_ms: Option<i64>,
    end_ts_ms: Option<i64>,
) -> Result<LocalUsageReport, String> {
    static SCAN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let range = UsageRange {
        start_ts_ms,
        end_ts_ms,
    };
    range.validate().map_err(|e| e.to_string())?;
    let guard = SCAN.lock().await;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        stats::get_local_recorded_usage(range)
    })
    .await
    .map_err(|_| "Local usage scan failed".to_string())?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_active_hosts(
    state: tauri::State<'_, AntigravityManager>,
) -> Result<ActiveHostStatus, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || manager.get_active_hosts())
        .await
        .map_err(|e| format!("Task join error: {}", e))
}

#[tauri::command]
async fn get_accounts(
    state: tauri::State<'_, AntigravityManager>,
) -> Result<Vec<AccountView>, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || manager.list_full_accounts())
        .await
        .map_err(|e| format!("Task join error: {}", e))?
        .map(|accounts| accounts.into_iter().map(AccountView::from).collect())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn switch_account(
    app: tauri::AppHandle,
    state: tauri::State<'_, AntigravityManager>,
    account: String,
    restart: Option<bool>,
) -> Result<AccountView, String> {
    let should_restart = restart.unwrap_or(false);
    let progress_app = app.clone();
    let switched = state
        .switch_account_with_refresh_progress(&account, should_restart, move |event| {
            let _ = progress_app.emit("switch://progress", event);
        })
        .await
        .map_err(|e| e.to_string())?;

    let _ = app.emit("tray://accounts-changed", ());
    Ok(AccountView::from(switched))
}

#[tauri::command]
async fn smart_pick_account(
    app: tauri::AppHandle,
    state: tauri::State<'_, AntigravityManager>,
    strategy: Option<String>,
    prefer: Option<String>,
    tag: Option<String>,
) -> Result<Option<AccountView>, String> {
    let res = state
        .smart_switch_with_refresh(strategy.as_deref(), prefer.as_deref(), tag, false)
        .await
        .map_err(|e| e.to_string())?;
    if res.is_some() {
        let _ = app.emit("tray://accounts-changed", ());
    }
    Ok(res.map(AccountView::from))
}

#[tauri::command]
async fn refresh_account_quota(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
) -> Result<QuotaSummary, String> {
    state
        .refresh_account_quota(&account_id)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn refresh_all_quotas(
    state: tauri::State<'_, AntigravityManager>,
) -> Result<Vec<(String, bool)>, String> {
    let raw = state
        .refresh_all_quotas()
        .await
        .map_err(|e| e.to_string())?;
    Ok(raw
        .into_iter()
        .map(|(email, res)| (email, res.is_ok()))
        .collect())
}

#[tauri::command]
fn reorder_accounts(
    app: tauri::AppHandle,
    state: tauri::State<'_, AntigravityManager>,
    account_ids: Vec<String>,
) -> Result<(), String> {
    state
        .reorder_accounts(&account_ids)
        .map_err(|e| e.to_string())?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(())
}

#[tauri::command]
fn delete_account(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
) -> Result<bool, String> {
    state.delete_account(&account_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_accounts(
    state: tauri::State<'_, AntigravityManager>,
    account_ids: Vec<String>,
) -> Result<usize, String> {
    let mut count = 0;
    for id in account_ids {
        if state.delete_account(&id).map_err(|e| e.to_string())? {
            count += 1;
        }
    }
    Ok(count)
}

#[tauri::command]
fn set_account_tags(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
    tags: Vec<String>,
) -> Result<AccountView, String> {
    state
        .set_account_tags(&account_id, &tags)
        .map(AccountView::from)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn add_account_by_token(
    app: tauri::AppHandle,
    state: tauri::State<'_, AntigravityManager>,
    refresh_token: String,
    tags: Vec<String>,
    oauth_client_key: Option<String>,
) -> Result<AccountView, String> {
    let acc = state
        .add_account_by_token_with_client(&refresh_token, tags, oauth_client_key.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(AccountView::from(acc))
}

#[tauri::command]
async fn prepare_oauth_url(
    app: tauri::AppHandle,
    oauth_client_key: Option<String>,
) -> Result<String, String> {
    oauth_flow::prepare_oauth_url(Some(app), oauth_client_key).await
}

#[tauri::command]
async fn start_oauth_login(
    app: tauri::AppHandle,
    state_mgr: tauri::State<'_, AntigravityManager>,
    oauth_client_key: Option<String>,
) -> Result<AccountView, String> {
    let acc =
        oauth_flow::start_oauth_login(app.clone(), state_mgr.inner(), oauth_client_key).await?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(acc)
}

#[tauri::command]
async fn complete_oauth_login(
    app: tauri::AppHandle,
    state_mgr: tauri::State<'_, AntigravityManager>,
) -> Result<AccountView, String> {
    let acc = oauth_flow::complete_oauth_login(app.clone(), state_mgr.inner()).await?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(acc)
}

#[tauri::command]
async fn cancel_oauth_login() -> Result<(), String> {
    oauth_flow::cancel_oauth_flow();
    Ok(())
}

#[tauri::command]
async fn submit_oauth_code(
    app: tauri::AppHandle,
    state_mgr: tauri::State<'_, AntigravityManager>,
    code: String,
    state: Option<String>,
) -> Result<AccountView, String> {
    let acc = oauth_flow::submit_oauth_code(state_mgr.inner(), code, state).await?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(acc)
}

#[tauri::command]
async fn import_from_local_db(
    app: tauri::AppHandle,
    state_mgr: tauri::State<'_, AntigravityManager>,
) -> Result<Vec<AccountView>, String> {
    let accounts = state_mgr
        .import_accounts_from_local_db()
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(accounts.into_iter().map(AccountView::from).collect())
}

#[tauri::command]
async fn import_from_custom_db(
    app: tauri::AppHandle,
    state_mgr: tauri::State<'_, AntigravityManager>,
    db_path: String,
) -> Result<AccountView, String> {
    let acc = state_mgr
        .import_account_from_custom_db(std::path::Path::new(&db_path))
        .await
        .map_err(|e| e.to_string())?;
    let _ = app.emit("tray://accounts-changed", ());
    Ok(AccountView::from(acc))
}

#[tauri::command]
fn clear_account_forbidden(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
) -> Result<AccountView, String> {
    state
        .clear_account_forbidden(&account_id)
        .map(AccountView::from)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn disable_account(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
    reason: Option<String>,
) -> Result<AccountView, String> {
    state
        .disable_account(&account_id, reason.as_deref())
        .map(AccountView::from)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn enable_account(
    state: tauri::State<'_, AntigravityManager>,
    account_id: String,
) -> Result<AccountView, String> {
    state
        .enable_account(&account_id)
        .map(AccountView::from)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn export_accounts_backup(
    account_ids: Option<Vec<String>>,
    state: tauri::State<'_, AntigravityManager>,
) -> Result<String, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        manager.export_selected_accounts_json(account_ids.as_deref())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn import_accounts_backup(
    state: tauri::State<'_, AntigravityManager>,
    backup_json: String,
    overwrite: bool,
) -> Result<ImportReport, String> {
    let manager = state.inner().clone();
    tokio::task::spawn_blocking(move || manager.import_accounts_json(&backup_json, overwrite))
        .await
        .map_err(|e| format!("Task join error: {}", e))?
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_app_config() -> Result<AppConfig, String> {
    Ok(AppConfig::load())
}

#[tauri::command]
fn save_app_config(
    app: tauri::AppHandle,
    wakeup: tauri::State<'_, DaemonWakeup>,
    config: AppConfig,
) -> Result<(), String> {
    let saved = AppConfig::update(|existing| {
        // 桥接页签与执行模型网关由独立命令管理，不随通用设置表单提交而被清空
        let preserved_bridge = existing.bridge.clone();
        let preserved_executor = existing.executor.clone();
        let preserved_extra = existing.extra.clone();
        let preserved_ui = if config.ui_state.is_empty() && !existing.ui_state.is_empty() {
            existing.ui_state.clone()
        } else {
            config.ui_state.clone()
        };
        let preserved_last_check = if config.update.last_check_time == 0 {
            existing.update.last_check_time
        } else {
            config.update.last_check_time
        };
        let preserved_skipped = config
            .update
            .skipped_version
            .clone()
            .or_else(|| existing.update.skipped_version.clone());

        *existing = config;
        existing.bridge = preserved_bridge;
        existing.executor = preserved_executor;
        existing.extra = preserved_extra;
        existing.ui_state = preserved_ui;
        existing.update.last_check_time = preserved_last_check;
        existing.update.skipped_version = preserved_skipped;
    })
    .map_err(|e| e.to_string())?;
    tray::sync_tray_config(&app, &saved);
    wakeup.0.notify_one();
    let _ = app.emit("tray://ui-state-changed", ());
    Ok(())
}

#[tauri::command]
fn patch_ui_state(app: tauri::AppHandle, patch: UiStateConfig) -> Result<UiStateConfig, String> {
    let cfg = AppConfig::update(|existing| {
        existing.ui_state.merge_from(patch);
    })
    .map_err(|e| e.to_string())?;
    let _ = app.emit("tray://ui-state-changed", ());
    Ok(cfg.ui_state)
}

#[tauri::command]
async fn show_main_window(app: tauri::AppHandle, tab: Option<String>) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tray::dispatch(&app, move |app| {
        let visible = tray::activate_main_window(app);
        if visible {
            if let Some(tab) = tab.filter(|tab| !tab.is_empty()) {
                let _ = app.emit("tray://navigate-tab", tab);
            }
        }
        let _ = tx.send(visible);
    });
    match tokio::time::timeout(std::time::Duration::from_secs(15), rx).await {
        Ok(Ok(true)) => Ok(()),
        _ => Err("Could not open the main window".into()),
    }
}

#[tauri::command]
fn hide_mini_popover(app: tauri::AppHandle) -> Result<(), String> {
    tray::dispatch(&app, tray::hide_mini_window);
    Ok(())
}

#[tauri::command]
fn set_mini_pinned(app: tauri::AppHandle, pinned: bool) -> Result<bool, String> {
    tray::set_mini_pinned_state(&app, pinned);
    Ok(tray::is_mini_pinned())
}

#[tauri::command]
fn get_mini_pinned() -> Result<bool, String> {
    Ok(tray::is_mini_pinned())
}

#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    tray::mark_app_exiting();
    app.exit(0);
}

#[tauri::command]
fn toggle_auto_launch(app: tauri::AppHandle, enable: bool) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let autolaunch = app.autolaunch();
    if enable {
        #[cfg(windows)]
        windows_autostart::enable(&app)?;
        #[cfg(not(windows))]
        autolaunch
            .enable()
            .map_err(|e| format!("Failed to enable auto-launch: {}", e))?;
    } else if let Err(e) = autolaunch.disable() {
        let msg = e.to_string();
        if !msg.contains("os error 2")
            && !msg.contains("No such file")
            && !msg.contains("找不到指定的文件")
        {
            return Err(format!("Failed to disable auto-launch: {}", e));
        }
    }
    let _ = AppConfig::update(|cfg| {
        cfg.tray.auto_launch = enable;
    });
    Ok(enable)
}

#[tauri::command]
fn is_auto_launch_enabled(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    let enabled = app.autolaunch().is_enabled().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if enabled {
        return windows_autostart::registered(&app);
    }
    Ok(enabled)
}

#[tauri::command]
fn sync_ui_preferences(
    app: tauri::AppHandle,
    lang: Option<String>,
    theme: Option<String>,
) -> Result<(), String> {
    if let Some(ref l) = lang {
        let _ = AppConfig::update(|cfg| {
            if cfg.tray.language != *l {
                cfg.tray.language = l.clone();
            }
        });
        tray::rebuild_tray_menu(&app, l);
    }
    let _ = app.emit(
        "tray://prefs-synced",
        serde_json::json!({
            "lang": lang,
            "theme": theme,
        }),
    );
    Ok(())
}

#[tauri::command]
async fn get_system_info(
    app: tauri::AppHandle,
    state: tauri::State<'_, AntigravityManager>,
) -> Result<SystemInfo, String> {
    let manager = state.inner().clone();
    let version = app.package_info().version.to_string();
    tokio::task::spawn_blocking(move || manager.get_system_info(&version))
        .await
        .map_err(|e| format!("Task join error: {}", e))
}

#[tauri::command]
fn get_app_version(app: tauri::AppHandle) -> Result<String, String> {
    Ok(app.package_info().version.to_string())
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Only http:// and https:// URLs are allowed".to_string());
    }
    open::that(&url).map_err(|e| format!("Failed to open browser URL: {}", e))
}

#[tauri::command]
fn prune_logs(
    state: tauri::State<'_, AntigravityManager>,
    days: Option<u32>,
) -> Result<usize, String> {
    state
        .prune_ops_logs(days.unwrap_or(30))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn get_update_state(controller: tauri::State<'_, UpdateController>) -> UpdateSnapshot {
    controller.snapshot()
}

#[tauri::command]
async fn check_for_updates(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
) -> Result<am_core::UpdateInfo, String> {
    controller.check_manual(&app).await
}

#[tauri::command]
async fn download_update(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
    force_native: Option<bool>,
) -> Result<(), String> {
    controller
        .download_update(&app, force_native.unwrap_or(false))
        .await
}

#[tauri::command]
async fn apply_and_restart_update(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
) -> Result<(), String> {
    controller.apply_and_restart(&app).await
}

#[tauri::command]
fn dismiss_update_banner(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
) -> UpdateSnapshot {
    controller.dismiss_banner(&app)
}

#[tauri::command]
fn skip_update_version(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
    version: String,
) -> Result<UpdateSnapshot, String> {
    controller.skip_version(&app, &version)
}

/// 兼容旧命令：一次性下载、验签、安装并重启更新
#[tauri::command]
async fn install_update(
    app: tauri::AppHandle,
    controller: tauri::State<'_, UpdateController>,
    force_native: Option<bool>,
) -> Result<(), String> {
    controller
        .download_update(&app, force_native.unwrap_or(false))
        .await?;
    controller.apply_and_restart(&app).await
}

fn handle_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    let label = window.label();
    match event {
        tauri::WindowEvent::Focused(false) if label == "mini" => {
            tray::dispatch(window.app_handle(), |app| {
                if !tray::is_mini_pinned()
                    && app.get_webview_window("mini").is_some_and(|w| {
                        matches!(w.is_visible(), Ok(true)) && matches!(w.is_focused(), Ok(false))
                    })
                {
                    tray::record_mini_blur();
                    tray::hide_mini_window(app);
                }
            });
        }
        tauri::WindowEvent::CloseRequested { api, .. } if label == "main" => {
            if !tray::is_app_exiting() {
                let cfg = AppConfig::load();
                if tray::is_tray_available() && cfg.tray.enabled && cfg.tray.close_to_tray {
                    api.prevent_close();
                    if cfg.tray.lightweight_mode {
                        tray::dispatch(window.app_handle(), tray::enter_lightweight_mode);
                    } else {
                        let _ = window.hide();
                        #[cfg(target_os = "macos")]
                        {
                            let _ = window
                                .app_handle()
                                .set_activation_policy(tauri::ActivationPolicy::Accessory);
                        }
                        tray::schedule_main_idle_reclaim(window.app_handle());
                    }
                } else {
                    tray::mark_app_exiting();
                    window.app_handle().exit(0);
                }
            }
        }
        _ => {}
    }
}

#[tauri::command]
async fn scan_task_logs(
    threshold_mb: Option<u64>,
) -> Result<am_core::task_log_guard::TaskLogScanReport, String> {
    let mb = threshold_mb.unwrap_or(am_core::task_log_guard::DEFAULT_THRESHOLD_MB);
    tauri::async_runtime::spawn_blocking(move || am_core::task_log_guard::scan_task_logs(mb, 2000))
        .await
        .map_err(|e| format!("Task log scan join error: {e}"))
}

#[tauri::command]
async fn clean_stale_task_logs(
    threshold_mb: Option<u64>,
) -> Result<am_core::task_log_guard::CleanTaskLogsResult, String> {
    let mb = threshold_mb.unwrap_or(am_core::task_log_guard::DEFAULT_THRESHOLD_MB);
    tauri::async_runtime::spawn_blocking(move || am_core::task_log_guard::clean_stale_task_logs(mb))
        .await
        .map_err(|e| format!("Task log clean join error: {e}"))
}

#[tauri::command]
async fn set_task_log_guard_rule(enabled: bool) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if enabled {
            am_core::task_log_guard::install_guard_rule().map(|_| true)
        } else {
            am_core::task_log_guard::uninstall_guard_rule().map(|_| false)
        }
    })
    .await
    .map_err(|e| format!("Task log rule join error: {e}"))?
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_task_log_dir(dir_path: String) -> Result<(), String> {
    let path = std::path::PathBuf::from(&dir_path);
    if !path.exists() || !path.is_dir() {
        return Err(format!("Directory does not exist: {dir_path}"));
    }
    let brain_root =
        am_core::task_log_guard::task_log_root().ok_or_else(|| "No home dir".to_string())?;
    let canonical_root = brain_root
        .canonicalize()
        .map_err(|e| format!("Failed to resolve task log root: {e}"))?;
    let canonical_path = path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve directory: {e}"))?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(format!(
            "Refusing to open directory outside task log root: {dir_path}"
        ));
    }
    open::that(&canonical_path).map_err(|e| format!("Failed to open directory: {e}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 跨平台单实例守卫（macOS / Windows / Linux 通用；进程异常退出时内核自动释放文件锁）。
    // 第二实例不再静默退出，而是经激活通道请首实例把主窗口带到前台（Refs #4155）。
    let mut primary_instance = match single_instance::acquire() {
        single_instance::Acquired::Primary(primary) => Some(primary),
        single_instance::Acquired::Activated => return,
        single_instance::Acquired::PrimaryWithoutLock(reason) => {
            // 锁文件不可用时照常启动，只放弃这一轮的单实例保护，不能因此打不开。
            eprintln!("[SingleInstance] {reason}");
            None
        }
        single_instance::Acquired::Unresponsive(reason) => {
            single_instance::report_unresponsive(&reason);
            return;
        }
    };

    // 紧凑 Tokio 运行时：限制工作线程为 2、阻塞池上限 4 且空闲 15s 自动回收，
    // 显著降低多核 Windows / Linux / macOS 下的线程栈与 allocator arena 内存占用
    let compact_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .thread_keep_alive(std::time::Duration::from_secs(15))
        .enable_all()
        .build()
        .expect("failed to build compact tokio runtime");
    tauri::async_runtime::set(compact_rt.handle().clone());

    let manager = AntigravityManager::new().expect("failed to initialize AntigravityManager");
    let daemon = manager.create_daemon_service();
    let daemon_wakeup = daemon.wakeup_handle();
    let daemon_cell = std::sync::Mutex::new(Some(daemon));
    let bridge = am_bridge::BridgeManager::new().expect("failed to initialize BridgeManager");
    let bridge_for_setup = bridge.clone();
    let executor = am_executor::ExecutorManager::new();
    let executor_for_setup = executor.clone();

    let app = tauri::Builder::default()
        .manage(manager)
        .manage(DaemonWakeup(daemon_wakeup))
        .manage(UpdateController::new())
        .manage(bridge)
        .manage(executor)
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            tray::start_window_actions(app.handle())?;
            tray::apply_macos_dock_icon();
            if let Some(icon) = app.default_window_icon().cloned() {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.set_icon(icon);
                }
            }
            if let Err(err) = tray::init_tray(app.handle()) {
                eprintln!("[Tray] Initialization failed: {err}");
            }
            tray::apply_startup_launch_policy(app.handle());
            // 桥接：默认关闭、零端口占用；仅在配置显式启用时异步自启
            let bridge_cfg = AppConfig::load().bridge;
            bridge_for_setup.set_config(bridge_cfg.clone());
            if bridge_cfg.enabled && bridge_cfg.auto_start_with_app {
                let mgr = bridge_for_setup.clone();
                tauri::async_runtime::spawn(async move {
                    match mgr.apply_saved_config(bridge_cfg.clone()).await {
                        Ok(_) => {
                            if bridge_cfg.auto_tunnel_funnel {
                                match am_bridge::tunnel::enable_funnel(bridge_cfg.port).await {
                                    Ok(res) => {
                                        if res.ok {
                                            mgr.mark_tailscale_funnel_active(
                                                res.status.public_url.clone(),
                                            );
                                        }
                                    }
                                    Err(err) => eprintln!("[Bridge] Auto funnel failed: {err}"),
                                }
                            }
                        }
                        Err(err) => eprintln!("[Bridge] Auto-start failed: {err}"),
                    }
                });
            }
            // 执行模型网关：默认关闭、零端口占用；仅在配置显式启用时异步拉起，否则主动清残留
            let exec_cfg = AppConfig::load().executor;
            if exec_cfg.enabled {
                let exec_mgr = executor_for_setup.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = exec_mgr.apply_config(exec_cfg).await {
                        eprintln!("[Executor] Auto-start failed: {err}");
                    }
                });
            } else if let Err(err) = am_executor::cleanup_custom_executor_settings() {
                eprintln!("[Executor] Startup residual cleanup skipped: {err}");
            }
            updater::spawn_auto_check_scheduler(app.handle().clone());
            if let Some(daemon) = daemon_cell.lock().ok().and_then(|mut g| g.take()) {
                tauri::async_runtime::spawn(async move {
                    daemon.run_loop().await;
                });
            }
            tauri::async_runtime::spawn(async move {});
            Ok(())
        })
        .on_window_event(handle_window_event)
        .invoke_handler(tauri::generate_handler![
            get_stats_report,
            get_ops_analytics,
            get_local_recorded_usage,
            get_active_hosts,
            get_accounts,
            switch_account,
            smart_pick_account,
            refresh_account_quota,
            refresh_all_quotas,
            reorder_accounts,
            delete_account,
            delete_accounts,
            set_account_tags,
            add_account_by_token,
            prepare_oauth_url,
            start_oauth_login,
            complete_oauth_login,
            cancel_oauth_login,
            submit_oauth_code,
            import_from_local_db,
            import_from_custom_db,
            clear_account_forbidden,
            disable_account,
            enable_account,
            export_accounts_backup,
            import_accounts_backup,
            get_app_config,
            save_app_config,
            patch_ui_state,
            show_main_window,
            hide_mini_popover,
            set_mini_pinned,
            get_mini_pinned,
            quit_app,
            toggle_auto_launch,
            is_auto_launch_enabled,
            sync_ui_preferences,
            get_system_info,
            get_app_version,
            open_external_url,
            prune_logs,
            get_update_state,
            check_for_updates,
            download_update,
            apply_and_restart_update,
            dismiss_update_banner,
            skip_update_version,
            install_update,
            bridge_cmds::bridge_get_config,
            bridge_cmds::bridge_get_status,
            bridge_cmds::bridge_start,
            bridge_cmds::bridge_stop,
            bridge_cmds::bridge_update_config,
            bridge_cmds::bridge_generate_pairing_code,
            bridge_cmds::bridge_list_grants,
            bridge_cmds::bridge_revoke_grant,
            bridge_cmds::bridge_revoke_all_grants,
            bridge_cmds::bridge_detect_tunnel,
            bridge_cmds::bridge_detect_quick_tunnel,
            bridge_cmds::bridge_start_quick_tunnel,
            bridge_cmds::bridge_stop_quick_tunnel,
            bridge_cmds::bridge_enable_funnel,
            bridge_cmds::bridge_disable_funnel,
            bridge_cmds::bridge_probe_public,
            bridge_cmds::bridge_list_audit_logs,
            bridge_cmds::bridge_list_checkpoints,
            bridge_cmds::bridge_get_checkpoint_diff,
            bridge_cmds::bridge_restore_checkpoint,
            executor_cmds::executor_get_config,
            executor_cmds::executor_get_status,
            executor_cmds::executor_update_config,
            executor_cmds::executor_test_connection,
            executor_cmds::executor_cleanup_residual,
            executor_cmds::executor_fetch_models,
            scan_task_logs,
            clean_stale_task_logs,
            set_task_log_guard_rule,
            open_task_log_dir,
        ])
        .build(tauri::generate_context!())
        .expect("error while building antigravity manager application");

    app.run(move |app_handle, event| match event {
        tauri::RunEvent::Ready => {
            if tray::take_lightweight_on_ready() {
                tray::dispatch(app_handle, tray::enter_lightweight_mode);
            }
            if let Some(primary) = primary_instance.take() {
                single_instance::spawn_activation_listener(primary, app_handle.clone());
            }
        }
        // 当轻量模式销毁全部前端 WebView 窗口时阻止主进程自动退出，保持后台托盘常驻
        tauri::RunEvent::ExitRequested {
            code: None, api, ..
        } => {
            if !tray::is_app_exiting() && tray::is_tray_available() {
                api.prevent_exit();
            }
        }
        tauri::RunEvent::Exit => {
            // 无论从托盘、关闭按钮还是热更新退出，都同步停服释放端口
            app_handle
                .state::<am_bridge::BridgeManager>()
                .stop_blocking();
            app_handle
                .state::<am_executor::ExecutorManager>()
                .stop_blocking();
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !has_visible_windows {
                tray::show_main_window(app_handle);
            }
        }
        _ => {}
    });
}
