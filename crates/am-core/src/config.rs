use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

fn default_poll_interval() -> u64 {
    30
}

fn default_true() -> bool {
    true
}

fn default_exhaustion_threshold() -> f64 {
    5.0
}

fn default_strategy() -> String {
    "max-quota".to_string()
}

fn default_pool() -> String {
    "balanced".to_string()
}

/// 配额自动轮询配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaPollingConfig {
    /// 是否开启定时静默轮询 (默认 false, 环保省电)
    #[serde(default)]
    pub enabled: bool,
    /// 轮询间隔 (分钟, 默认 30 分钟)
    #[serde(default = "default_poll_interval")]
    pub interval_minutes: u64,
    /// 是否仅对当前处于活跃状态的账号进行轮询
    #[serde(default = "default_true")]
    pub active_only: bool,
}

impl Default for QuotaPollingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: default_poll_interval(),
            active_only: true,
        }
    }
}

/// 智能自动切换配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoSwitchConfig {
    /// 是否开启额度耗尽自动切号 (默认 false)
    #[serde(default)]
    pub enabled: bool,
    /// 额度耗尽触发切换的百分比阈值 (0.0 ~ 100.0, 默认 <= 5.0 即 5%；自动兼容 0~1 旧小数格式)
    #[serde(default = "default_exhaustion_threshold")]
    pub trigger_exhaustion_threshold: f64,
    /// 是否在遭遇 429 限流时触发切换
    #[serde(default = "default_true")]
    pub trigger_on_rate_limit: bool,
    /// 切换策略 (max-quota, expiring-soon, tier-first, least-used, priority, random)
    #[serde(default = "default_strategy")]
    pub strategy: String,
    /// 偏好模型池 (balanced, claude, gemini)
    #[serde(default = "default_pool")]
    pub pool: String,
    /// 切换时是否发送系统桌面通知
    #[serde(default = "default_true")]
    pub desktop_notification: bool,
}

impl AutoSwitchConfig {
    /// 归一化获取百分制阈值 (0.0 ~ 100.0)，兼容历史 `0.05` / `0.1` 小数配置
    pub fn effective_exhaustion_threshold_pct(&self) -> f64 {
        let raw = self.trigger_exhaustion_threshold;
        if raw > 0.0 && raw < 1.0 {
            raw * 100.0
        } else {
            raw.clamp(0.0, 100.0)
        }
    }
}

impl Default for AutoSwitchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_exhaustion_threshold: default_exhaustion_threshold(),
            trigger_on_rate_limit: true,
            strategy: default_strategy(),
            pool: default_pool(),
            desktop_notification: true,
        }
    }
}

/// 自定义宿主路径配置 (允许用户覆写默认配置目录)
///
/// 精简分叉只支持 Antigravity 桌面客户端，因此仅保留 `app`；旧配置里的
/// `ide` / `plugin` / `cli` 字段会被 serde 忽略。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CustomPathsConfig {
    #[serde(default)]
    pub app: Option<String>,
}

fn default_tray_click_action() -> String {
    "popover".to_string()
}

fn default_lang() -> String {
    "zh".to_string()
}

fn default_update_interval_hours() -> u64 {
    24
}

fn default_bridge_port() -> u16 {
    8787
}

fn default_bridge_profile() -> String {
    "standard".to_string()
}

/// 远程网页桥接（MCP over HTTPS）配置
///
/// 默认全部关闭，仅在用户于「桥接」页签显式开启并选定工作区后才监听本地端口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeConfig {
    /// 是否启用远程网页桥接服务
    #[serde(default)]
    pub enabled: bool,
    /// 本地监听端口（仅绑定 127.0.0.1）
    #[serde(default = "default_bridge_port")]
    pub port: u16,
    /// 允许云端客户端读写的工作区根目录
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    /// 安全档位: "readonly" | "standard" | "power"
    #[serde(default = "default_bridge_profile")]
    pub security_profile: String,
    /// 紧急暂停写入（所有远端写操作直接拒绝）
    #[serde(default)]
    pub writes_paused: bool,
    /// 随应用启动自动拉起桥接服务
    #[serde(default = "default_true")]
    pub auto_start_with_app: bool,
    /// 启动时自动确保 Tailscale Funnel 已映射到本端口
    #[serde(default)]
    pub auto_tunnel_funnel: bool,
    /// 手动指定公网基地址（如自有反向代理域名），留空则自动探测
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url_override: Option<String>,
    /// 桥接运行且存在公网入口时，后台定期探测公网 /health 并在连续失败后自动重拉受管隧道
    #[serde(default = "default_true")]
    pub health_watch_enabled: bool,
    /// 额外允许的 OAuth 回调域名（精确主机名匹配，如 `mcp.example.com`）；
    /// 默认已放行 Gemini / Claude / ChatGPT 官方回调域名与本机回环地址
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_redirect_hosts: Vec<String>,
}

impl Default for BridgeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_bridge_port(),
            workspace_root: None,
            security_profile: default_bridge_profile(),
            writes_paused: false,
            auto_start_with_app: true,
            auto_tunnel_funnel: false,
            public_url_override: None,
            health_watch_enabled: true,
            allowed_redirect_hosts: Vec::new(),
        }
    }
}

/// 应用在线更新与自动检查偏好
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// 启动后静默自动检查更新 (默认 true)
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// 自动检查最小冷却间隔（小时，默认 24 小时）
    #[serde(default = "default_update_interval_hours")]
    pub check_interval_hours: u64,
    /// 最近一次自动检查 UNIX 时间戳（秒）
    #[serde(default)]
    pub last_check_time: u64,
    /// 用户主动跳过提醒的版本号（如 "0.0.2"）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_version: Option<String>,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            auto_check: true,
            check_interval_hours: default_update_interval_hours(),
            last_check_time: 0,
            skipped_version: None,
        }
    }
}

/// 系统菜单栏 / 托盘悬浮窗与启动生命周期配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrayConfig {
    /// 是否启用系统菜单栏/托盘图标 (默认 true)
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 左键点击托盘图标行为: "popover" (悬浮小窗) | "main" (打开/隐藏主窗口) | "menu" (弹出原生菜单)
    #[serde(default = "default_tray_click_action")]
    pub left_click_action: String,
    /// 点击主窗口关闭按钮时是否隐藏到后台托盘而非退出程序 (默认 true)
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    /// 是否开启系统开机自启动 (默认 false)
    #[serde(default)]
    pub auto_launch: bool,
    /// 免打扰启动（留在托盘）：开机自启时不弹出主窗口；手动打开仍显示主窗口；系统无托盘时自动回退显示窗口 (默认 true)
    #[serde(default = "default_true")]
    pub quiet_autostart: bool,
    /// 轻量模式：隐藏到托盘或免打扰自启时直接销毁释放前端 WebView 进程，唤醒时按需重建 (默认 false)
    #[serde(default)]
    pub lightweight_mode: bool,
    /// 托盘原生菜单当前语言代码 (zh, zh-TW, en, ja, ko, ru, es, pt, tr, vi, ar, my)
    #[serde(default = "default_lang")]
    pub language: String,
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            left_click_action: default_tray_click_action(),
            close_to_tray: true,
            auto_launch: false,
            quiet_autostart: true,
            lightweight_mode: false,
            language: default_lang(),
        }
    }
}

/// GUI 界面状态自动记忆（持久化至 config.json，防止清理 WebView 缓存或换包后丢失）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiStateConfig {
    /// 上次停留的主窗口页面 ("dashboard" | "accounts" | "stats" | "bridge" | "settings")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tab: Option<String>,
    /// 首页仪表盘上次选中的宿主 ("app" | "ide" | "plugin" | "cli")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard_host: Option<String>,
    /// 首页仪表盘备用账号池选号/排序策略 ("max-quota" | "expiring-soon" | "tier-first" | "least-used")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard_pick_strategy: Option<String>,
    /// 首页仪表盘模型池偏好 ("balanced" | "claude" | "gemini")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard_pool_preference: Option<String>,
    /// 账号管理页排序方式 ("health_default" | "tier_desc" | "name_asc" | "custom")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts_sort_mode: Option<String>,
    /// 账号管理页视图模式 ("table" | "card")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts_view_mode: Option<String>,
    /// 界面与字体整体等比例缩放百分比（85..=150，默认 120）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_zoom: Option<u16>,
}

impl UiStateConfig {
    pub fn is_empty(&self) -> bool {
        self.last_tab.is_none()
            && self.dashboard_host.is_none()
            && self.dashboard_pick_strategy.is_none()
            && self.dashboard_pool_preference.is_none()
            && self.accounts_sort_mode.is_none()
            && self.accounts_view_mode.is_none()
            && self.ui_zoom.is_none()
    }

    pub fn merge_from(&mut self, patch: UiStateConfig) {
        if patch.last_tab.is_some() {
            self.last_tab = patch.last_tab;
        }
        if patch.dashboard_host.is_some() {
            self.dashboard_host = patch.dashboard_host;
        }
        if patch.dashboard_pick_strategy.is_some() {
            self.dashboard_pick_strategy = patch.dashboard_pick_strategy;
        }
        if patch.dashboard_pool_preference.is_some() {
            self.dashboard_pool_preference = patch.dashboard_pool_preference;
        }
        if patch.accounts_sort_mode.is_some() {
            self.accounts_sort_mode = patch.accounts_sort_mode;
        }
        if patch.accounts_view_mode.is_some() {
            self.accounts_view_mode = patch.accounts_view_mode;
        }
        if patch.ui_zoom.is_some() {
            self.ui_zoom = patch.ui_zoom;
        }
    }
}

fn default_executor_port() -> u16 {
    43126
}

fn default_executor_protocol() -> String {
    "openai-chat".to_string()
}

fn default_executor_context_window() -> u64 {
    128_000
}

fn default_executor_max_output_tokens() -> u64 {
    16_384
}

/// 自定义执行模型（Executor-Only BYOM）配置
///
/// 默认全部关闭（`enabled: false`），仅在用户显式启用时监听本地回环端口，
/// 并在通过管理器拉起或切换 Antigravity 桌面客户端时注入子进程环境变量，
/// 仅向设置页的「Executor Model」暴露自定义模型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_executor_port")]
    pub port: u16,
    /// 支持: "openai-chat" | "openai-responses" | "anthropic"
    #[serde(default = "default_executor_protocol")]
    pub protocol: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default = "default_executor_context_window")]
    pub context_window: u64,
    #[serde(default = "default_executor_max_output_tokens")]
    pub max_output_tokens: u64,
    #[serde(default)]
    pub supports_thinking: bool,
    /// "" | "low" | "medium" | "high" | "max"
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub supports_images: bool,
}

impl Default for ExecutorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: default_executor_port(),
            protocol: default_executor_protocol(),
            base_url: String::new(),
            api_key: String::new(),
            model_id: String::new(),
            display_name: String::new(),
            context_window: default_executor_context_window(),
            max_output_tokens: default_executor_max_output_tokens(),
            supports_thinking: false,
            reasoning_effort: String::new(),
            supports_images: false,
        }
    }
}

/// 全局管理配置结构体 (~/.antigravity_tools/config.json)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub quota_polling: QuotaPollingConfig,
    #[serde(default)]
    pub auto_switch: AutoSwitchConfig,
    #[serde(default)]
    pub custom_paths: CustomPathsConfig,
    #[serde(default)]
    pub tray: TrayConfig,
    #[serde(default)]
    pub ui_state: UiStateConfig,
    #[serde(default)]
    pub bridge: BridgeConfig,
    #[serde(default)]
    pub executor: ExecutorConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    /// 显式配置的 Antigravity 客户端启动参数（重启切号时透传给客户端，按 flag 覆盖自动继承参数）
    #[serde(default)]
    pub launch_args: Vec<String>,
    /// 保留旧版 / 其他工具写入的未知顶层字段，避免保存设置时静默丢失
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

static CONFIG_IO_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();

fn config_io_lock() -> &'static std::sync::Mutex<()> {
    CONFIG_IO_LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

impl AppConfig {
    pub fn config_path() -> Result<PathBuf> {
        let home = dirs::home_dir().context("Cannot resolve user home directory")?;
        Ok(home.join(".antigravity_tools").join("config.json"))
    }

    /// 加载配置；解析失败时先备份损坏文件（防止下次保存覆写原始配置）再回退默认值。
    fn load_unlocked() -> Self {
        Self::try_load_unlocked().unwrap_or_default()
    }

    fn try_load_unlocked() -> Result<Self> {
        let p = Self::config_path()?;
        if !p.exists() {
            return Ok(Self::default());
        }
        let content = fs::read_to_string(&p)
            .with_context(|| format!("Failed to read config file: {:?}", p))?;
        match serde_json::from_str::<Self>(&content) {
            Ok(cfg) => Ok(cfg),
            Err(err) => {
                let ts = chrono::Utc::now().timestamp();
                let backup = p.with_file_name(format!("config.json.corrupt.{ts}"));
                let backup_note = match fs::copy(&p, &backup) {
                    Ok(_) => format!("backed up to {:?}", backup),
                    Err(e) => format!("backup failed: {e}"),
                };
                tracing::warn!(
                    target: "am-core::config",
                    "config.json is corrupted ({err}); {}",
                    backup_note
                );
                Err(err).with_context(|| format!("config.json is corrupted; {backup_note}"))
            }
        }
    }

    fn save_unlocked(&self) -> Result<()> {
        let p = Self::config_path()?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        crate::storage::atomic_write_secure(&p, &content)?;
        Ok(())
    }

    pub fn load() -> Self {
        let _guard = config_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        Self::load_unlocked()
    }

    /// 严格加载：文件损坏时返回结构化错误（已自动备份损坏文件），供需要拒绝静默降级的调用方使用。
    pub fn try_load() -> Result<Self> {
        let _guard = config_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        Self::try_load_unlocked()
    }

    pub fn save(&self) -> Result<()> {
        let _guard = config_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        self.save_unlocked()
    }

    /// 进程内串行化原子读-改-写，消除 `patch_ui_state` / `save_app_config` / `toggle_auto_launch` 并发覆盖竞态
    pub fn update<F>(mutator: F) -> Result<Self>
    where
        F: FnOnce(&mut Self),
    {
        let _guard = config_io_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = Self::load_unlocked();
        mutator(&mut cfg);
        cfg.save_unlocked()?;
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_zoom_defaults_to_none_and_merges_roundtrip() {
        let mut state = UiStateConfig::default();
        assert!(state.is_empty());
        assert_eq!(state.ui_zoom, None);

        state.merge_from(UiStateConfig {
            ui_zoom: Some(120),
            ..Default::default()
        });
        assert!(!state.is_empty());
        assert_eq!(state.ui_zoom, Some(120));

        let cfg = AppConfig {
            ui_state: state,
            ..Default::default()
        };
        let raw = serde_json::to_string(&cfg).unwrap();
        let restored: AppConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(restored.ui_state.ui_zoom, Some(120));
    }

    #[test]
    fn executor_config_defaults_and_roundtrips_with_legacy_json() {
        let legacy_json = r#"{"quota_polling":{"enabled":false},"unknown_legacy_field":123}"#;
        let parsed: AppConfig =
            serde_json::from_str(legacy_json).expect("legacy config should parse");
        assert!(!parsed.executor.enabled);
        assert_eq!(parsed.executor.port, 43126);
        assert_eq!(parsed.executor.protocol, "openai-chat");
        assert_eq!(parsed.executor.context_window, 128_000);
        assert_eq!(parsed.executor.max_output_tokens, 16_384);

        let mut cfg = AppConfig::default();
        cfg.executor.enabled = true;
        cfg.executor.port = 43128;
        cfg.executor.protocol = "anthropic".to_string();
        cfg.executor.base_url = "https://api.example.com".to_string();
        cfg.executor.model_id = "deepseek-reasoner".to_string();
        cfg.executor.supports_thinking = true;
        cfg.executor.reasoning_effort = "high".to_string();
        let serialized = serde_json::to_string(&cfg).unwrap();
        let roundtrip: AppConfig = serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtrip.executor, cfg.executor);
    }

    #[test]
    fn launch_args_default_empty_and_roundtrip() {
        let legacy: AppConfig =
            serde_json::from_str(r#"{"quota_polling":{"enabled":false}}"#).unwrap();
        assert!(legacy.launch_args.is_empty());

        let cfg = AppConfig {
            launch_args: vec![
                "--remote-debugging-port=9222".to_string(),
                "--lang=en".to_string(),
            ],
            ..Default::default()
        };
        let raw = serde_json::to_string(&cfg).unwrap();
        let restored: AppConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(restored.launch_args, cfg.launch_args);
    }
}
