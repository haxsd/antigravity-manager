use super::{is_antigravity_ide_str, SwitchEngine};
use anyhow::Result;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub const EXECUTOR_GEMINI_API_KEY_PLACEHOLDER: &str = "am-local";

const ACTIVE_HOSTS_CACHE_TTL: Duration = Duration::from_secs(2);
static ACTIVE_HOSTS_CACHE: OnceLock<Mutex<Option<(Instant, crate::types::ActiveHostStatus)>>> =
    OnceLock::new();
static EXECUTOR_GATEWAY_ENDPOINT: OnceLock<RwLock<Option<String>>> = OnceLock::new();

fn executor_gateway_slot() -> &'static RwLock<Option<String>> {
    EXECUTOR_GATEWAY_ENDPOINT.get_or_init(|| RwLock::new(None))
}

impl SwitchEngine {
    /// 精简跨平台进程刷新：仅按需读取 cmd/exe（及可选 memory），避免拉取全量 env/cwd/disk 元数据，
    /// 显著降低 Windows `OpenProcess` 与 Linux `/proc` 遍历开销
    pub(crate) fn refresh_processes_minimal(sys: &mut System, include_memory: bool) {
        let mut kind = ProcessRefreshKind::new()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet);
        if include_memory {
            kind = kind.with_memory();
        }
        sys.refresh_processes_specifics(ProcessesToUpdate::All, kind);
    }

    /// 主动失效宿主进程探活缓存（如切号/杀进程后立即重新探测）
    pub fn invalidate_active_hosts_cache() {
        if let Some(lock) = ACTIVE_HOSTS_CACHE.get() {
            if let Ok(mut guard) = lock.lock() {
                *guard = None;
            }
        }
    }

    /// 设置或清空当前进程内运行的自定义执行模型网关地址（仅由 ExecutorManager 在监听/停服时调用）
    pub fn set_executor_gateway_endpoint(endpoint: Option<String>) {
        let normalized = endpoint
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty());
        if let Ok(mut guard) = executor_gateway_slot().write() {
            *guard = normalized;
        }
    }

    /// 读取当前进程内激活的自定义执行模型网关地址
    pub fn get_executor_gateway_endpoint() -> Option<String> {
        executor_gateway_slot()
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// 为即将拉起的 Antigravity 子进程按开关注入或剥离网关环境变量（不写任何全局系统环境变量）
    pub(crate) fn apply_executor_env(cmd: &mut std::process::Command, endpoint: Option<&str>) {
        let existing_key = std::env::var_os("GEMINI_API_KEY")
            .and_then(|value| value.into_string().ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        Self::apply_executor_env_with_key(cmd, endpoint, existing_key.as_deref());
    }

    pub(crate) fn apply_executor_env_with_key(
        cmd: &mut std::process::Command,
        endpoint: Option<&str>,
        existing_gemini_api_key: Option<&str>,
    ) {
        if let Some(ep) = endpoint.map(str::trim).filter(|s| !s.is_empty()) {
            cmd.env("CLOUD_CODE_URL", ep)
                .env("GOOGLE_GEMINI_BASE_URL", ep)
                .env("AICODE_ENDPOINT_URL", ep);
            let has_user_key = existing_gemini_api_key
                .map(str::trim)
                .is_some_and(|key| !key.is_empty());
            if !has_user_key {
                cmd.env("GEMINI_API_KEY", EXECUTOR_GEMINI_API_KEY_PLACEHOLDER);
            }
        } else {
            cmd.env_remove("CLOUD_CODE_URL")
                .env_remove("GOOGLE_GEMINI_BASE_URL")
                .env_remove("AICODE_ENDPOINT_URL");
            if existing_gemini_api_key
                .map(str::trim)
                .is_some_and(|key| key == EXECUTOR_GEMINI_API_KEY_PLACEHOLDER)
            {
                cmd.env_remove("GEMINI_API_KEY");
            }
        }
    }
    /// 排除本管理器/CLI/守护进程自身，防止误判或误杀
    pub(super) fn is_manager_or_tools_process(pid: u32, name: &str, exe: &str, cmd: &str) -> bool {
        if pid == std::process::id() {
            return true;
        }
        name.contains("antigravity-tools")
            || exe.contains("antigravity-tools")
            || name.contains("antigravity-manager")
            || exe.contains("antigravity-manager")
            || name.starts_with("am-gui")
            || name.starts_with("am-cli")
            || name.starts_with("am-daemon")
            || exe.contains("/am-gui")
            || exe.contains("\\am-gui")
            || exe.contains("/am-cli")
            || exe.contains("\\am-cli")
            || cmd.contains("antigravity-tools")
    }

    /// 判定是否为子进程/helper（排除出主进程根列表，确保 language_server 只能作为后代被定位）
    pub(super) fn is_helper_process(name: &str, cmd: &str, exe: &str) -> bool {
        cmd.contains("--type=")
            || name.contains("helper")
            || name.contains("crashpad")
            || name.contains("language_server")
            || exe.contains("language_server")
            || name == "agy"
            || name == "agy.exe"
            || exe.ends_with("/agy")
            || exe.ends_with("\\agy.exe")
    }

    /// 跨平台判定是否为 Antigravity 经典版进程（macOS / Windows / Linux），严格隔离 IDE 与管理器自身
    pub(super) fn is_classic_process(pid: u32, name: &str, exe: &str, cmd: &str) -> bool {
        if Self::is_manager_or_tools_process(pid, name, exe, cmd) {
            return false;
        }
        if is_antigravity_ide_str(name)
            || is_antigravity_ide_str(exe)
            || is_antigravity_ide_str(cmd)
        {
            return false;
        }
        exe.contains("antigravity.app")
            || cmd.contains("antigravity.app")
            || name == "antigravity"
            || name == "antigravity.exe"
            || exe.ends_with("/antigravity")
            || exe.ends_with("\\antigravity.exe")
            || exe.contains("\\antigravity\\")
            || exe.contains("/antigravity/")
    }

    /// 跨平台判定是否为 language_server / agy 语言服务子进程
    pub(super) fn is_language_server_process(
        name: &str,
        exe: &str,
        cmd: &str,
        include_agy: bool,
    ) -> bool {
        if name.contains("language_server") || exe.contains("language_server") {
            return true;
        }
        if include_agy {
            return name == "agy"
                || name == "agy.exe"
                || exe.ends_with("/agy")
                || exe.ends_with("\\agy.exe")
                || cmd.contains("--hub");
        }
        false
    }

    /// 从进程命令行参数中提取 --user-data-dir 路径（支持 `--user-data-dir=PATH` 与 `--user-data-dir PATH`）
    pub(super) fn extract_user_data_dir_from_cmd(args: &[std::ffi::OsString]) -> Option<PathBuf> {
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            let s = arg.to_string_lossy();
            if let Some(val) = s.strip_prefix("--user-data-dir=") {
                if !val.trim().is_empty() {
                    return Some(PathBuf::from(val.trim()));
                }
            } else if s == "--user-data-dir" {
                if let Some(next) = iter.next() {
                    let val = next.to_string_lossy();
                    if !val.trim().is_empty() {
                        return Some(PathBuf::from(val.trim()));
                    }
                }
            }
        }
        None
    }

    /// 强制终止单个进程（Windows 用 taskkill /F /PID，Unix 用 kill -9）
    pub(super) fn force_kill_pid(pid: u32) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            let _ = std::process::Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .creation_flags(0x08000000) // CREATE_NO_WINDOW
                .output();
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .output();
        }
    }

    /// 判定经典版是否正在运行
    pub fn is_classic_running() -> bool {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        for (pid, process) in sys.processes() {
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_classic_process(pid.as_u32(), &name, &exe, &cmd) {
                return true;
            }
        }
        false
    }

    /// 判定 Antigravity IDE 是否正在运行
    pub fn is_ide_running() -> bool {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        for (pid, process) in sys.processes() {
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_manager_or_tools_process(pid.as_u32(), &name, &exe, &cmd) {
                continue;
            }

            if is_antigravity_ide_str(&name)
                || is_antigravity_ide_str(&exe)
                || is_antigravity_ide_str(&cmd)
            {
                return true;
            }
        }
        false
    }

    /// 获取 Antigravity 经典版主进程根 PID（跨平台，排除 helper）
    pub(super) fn get_classic_main_pids(sys: &System) -> Vec<u32> {
        let mut roots = Vec::new();
        for (pid, process) in sys.processes() {
            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_classic_process(pid_u32, &name, &exe, &cmd)
                && !Self::is_helper_process(&name, &cmd, &exe)
            {
                roots.push(pid_u32);
            }
        }
        roots
    }

    /// 获取 Antigravity IDE 主进程根 PID（跨平台，排除 helper 与管理器自身）
    pub(super) fn get_ide_main_pids(sys: &System) -> Vec<u32> {
        let mut roots = Vec::new();
        for (pid, process) in sys.processes() {
            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd) {
                continue;
            }

            if (is_antigravity_ide_str(&name)
                || is_antigravity_ide_str(&exe)
                || is_antigravity_ide_str(&cmd))
                && !Self::is_helper_process(&name, &cmd, &exe)
            {
                roots.push(pid_u32);
            }
        }
        roots
    }

    /// 广度优先展开进程后代 PID
    pub(super) fn expand_descendants(sys: &System, roots: &[u32]) -> Vec<u32> {
        let mut descendants = Vec::new();
        let mut frontier = roots.to_vec();
        let mut visited: std::collections::HashSet<u32> = roots.iter().cloned().collect();

        while let Some(parent) = frontier.pop() {
            for (pid, process) in sys.processes() {
                if process.parent().map(|p| p.as_u32()) == Some(parent) {
                    let pid_u32 = pid.as_u32();
                    if visited.insert(pid_u32) {
                        descendants.push(pid_u32);
                        frontier.push(pid_u32);
                    }
                }
            }
        }
        descendants
    }

    /// 热切：终止经典版旗下 language_server 并返回杀死的 PID 列表
    pub fn kill_classic_language_server_and_get_pids() -> Result<Vec<u32>> {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        let roots = Self::get_classic_main_pids(&sys);
        let descendants = Self::expand_descendants(&sys, &roots);

        let mut killed = Vec::new();
        for pid_u32 in descendants {
            if let Some(process) = sys.process(sysinfo::Pid::from_u32(pid_u32)) {
                let name = process.name().to_string_lossy().to_lowercase();
                let exe = process
                    .exe()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let cmd = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");

                if Self::is_language_server_process(&name, &exe, &cmd, false) {
                    Self::force_kill_pid(pid_u32);
                    killed.push(pid_u32);
                }
            }
        }

        // 补救扫盲：若进程树断裂未展开，通过精准命令行特征匹配
        if killed.is_empty() {
            for (pid, process) in sys.processes() {
                let pid_u32 = pid.as_u32();
                let name = process.name().to_string_lossy().to_lowercase();
                let exe = process
                    .exe()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let cmd = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");

                if Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd)
                    || is_antigravity_ide_str(&exe)
                    || is_antigravity_ide_str(&cmd)
                {
                    continue;
                }

                if Self::is_language_server_process(&name, &exe, &cmd, false)
                    && (cmd.contains("--override_ide_name antigravity")
                        || cmd.contains("antigravity.app")
                        || exe.contains("antigravity"))
                {
                    Self::force_kill_pid(pid_u32);
                    killed.push(pid_u32);
                }
            }
        }

        Ok(killed)
    }

    /// 热切：终止经典版旗下 language_server
    pub fn kill_classic_language_server() -> Result<usize> {
        Self::kill_classic_language_server_and_get_pids().map(|pids| pids.len())
    }

    /// 热切：终止 IDE 旗下的 language_server 或 agy 并返回杀死的 PID 列表
    pub fn kill_ide_language_server_and_get_pids() -> Result<Vec<u32>> {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        let roots = Self::get_ide_main_pids(&sys);
        let descendants = Self::expand_descendants(&sys, &roots);

        let mut killed = Vec::new();
        for pid_u32 in descendants {
            if let Some(process) = sys.process(sysinfo::Pid::from_u32(pid_u32)) {
                let name = process.name().to_string_lossy().to_lowercase();
                let exe = process
                    .exe()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let cmd = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");

                if Self::is_language_server_process(&name, &exe, &cmd, true) {
                    Self::force_kill_pid(pid_u32);
                    killed.push(pid_u32);
                }
            }
        }
        Ok(killed)
    }

    /// 热切：终止 IDE 旗下的 language_server 或 agy
    pub fn kill_ide_language_server() -> Result<usize> {
        Self::kill_ide_language_server_and_get_pids().map(|pids| pids.len())
    }

    /// 等待经典版 language_server 重新拉起 (敏捷 100ms 快速轮询 + 排除旧 PID)
    pub fn wait_for_classic_language_server_respawn_excluding(
        timeout_secs: u64,
        killed_pids: &[u32],
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);
        let roots = Self::get_classic_main_pids(&sys);

        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            Self::refresh_processes_minimal(&mut sys, false);

            let descendants = Self::expand_descendants(&sys, &roots);
            for pid_u32 in &descendants {
                if killed_pids.contains(pid_u32) {
                    continue;
                }
                if let Some(process) = sys.process(sysinfo::Pid::from_u32(*pid_u32)) {
                    let name = process.name().to_string_lossy().to_lowercase();
                    let exe = process
                        .exe()
                        .map(|p| p.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let cmd = process
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if Self::is_language_server_process(&name, &exe, &cmd, false) {
                        return true;
                    }
                }
            }

            // 兜底命令行特征扫描新 PID
            for (pid, process) in sys.processes() {
                let pid_u32 = pid.as_u32();
                if killed_pids.contains(&pid_u32) {
                    continue;
                }
                let name = process.name().to_string_lossy().to_lowercase();
                let exe = process
                    .exe()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let cmd = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");

                if Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd)
                    || is_antigravity_ide_str(&exe)
                    || is_antigravity_ide_str(&cmd)
                {
                    continue;
                }

                if Self::is_language_server_process(&name, &exe, &cmd, false)
                    && (cmd.contains("--override_ide_name antigravity")
                        || cmd.contains("antigravity.app")
                        || exe.contains("antigravity"))
                {
                    return true;
                }
            }
        }
        false
    }

    /// 等待经典版 language_server 重新拉起 (有界轮询 15s)
    pub fn wait_for_classic_language_server_respawn(timeout_secs: u64) -> bool {
        Self::wait_for_classic_language_server_respawn_excluding(timeout_secs, &[])
    }

    /// 等待 IDE 语言服务/agy 重新拉起 (敏捷 100ms 快速轮询 + 预缓存主进程 roots + 排除旧 PID)
    pub fn wait_for_ide_language_server_respawn_excluding(
        timeout_secs: u64,
        killed_pids: &[u32],
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);
        let roots = Self::get_ide_main_pids(&sys);

        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            Self::refresh_processes_minimal(&mut sys, false);

            let current_roots = if !roots.is_empty() {
                roots.clone()
            } else {
                Self::get_ide_main_pids(&sys)
            };
            let descendants = Self::expand_descendants(&sys, &current_roots);

            for pid_u32 in descendants {
                if killed_pids.contains(&pid_u32) {
                    continue;
                }
                if let Some(process) = sys.process(sysinfo::Pid::from_u32(pid_u32)) {
                    let name = process.name().to_string_lossy().to_lowercase();
                    let exe = process
                        .exe()
                        .map(|p| p.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let cmd = process
                        .cmd()
                        .iter()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .collect::<Vec<_>>()
                        .join(" ");

                    if Self::is_language_server_process(&name, &exe, &cmd, true) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 等待 IDE 语言服务/agy 重新拉起 (有界轮询 15s)
    pub fn wait_for_ide_language_server_respawn(timeout_secs: u64) -> bool {
        Self::wait_for_ide_language_server_respawn_excluding(timeout_secs, &[])
    }

    /// 关闭经典版所有进程（含主进程展开的后代 language_server/helper 与直接匹配的经典版进程，去重后强杀）
    pub fn kill_classic_app() {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        let mut pids_to_kill = std::collections::HashSet::new();
        let roots = Self::get_classic_main_pids(&sys);
        for pid_u32 in roots
            .iter()
            .copied()
            .chain(Self::expand_descendants(&sys, &roots))
        {
            if let Some(process) = sys.process(sysinfo::Pid::from_u32(pid_u32)) {
                let name = process.name().to_string_lossy().to_lowercase();
                let exe = process
                    .exe()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let cmd = process
                    .cmd()
                    .iter()
                    .map(|s| s.to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd)
                    && (Self::is_classic_process(pid_u32, &name, &exe, &cmd)
                        || Self::is_helper_process(&name, &cmd, &exe)
                        || Self::is_language_server_process(&name, &exe, &cmd, false))
                {
                    pids_to_kill.insert(pid_u32);
                }
            }
        }

        for (pid, process) in sys.processes() {
            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_classic_process(pid_u32, &name, &exe, &cmd) {
                pids_to_kill.insert(pid_u32);
            }
        }

        for pid_u32 in pids_to_kill {
            Self::force_kill_pid(pid_u32);
        }
        Self::invalidate_active_hosts_cache();
    }

    /// 轮询等待经典版所有进程完全退出（每 100ms 检查一次，避免旧进程回写或单实例锁冲突）
    pub fn wait_for_classic_app_exit(timeout_secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        loop {
            if !Self::is_classic_running() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 关闭 IDE 所有进程
    pub fn kill_ide_app() {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        for (pid, process) in sys.processes() {
            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd) {
                continue;
            }

            if is_antigravity_ide_str(&name)
                || is_antigravity_ide_str(&exe)
                || is_antigravity_ide_str(&cmd)
            {
                Self::force_kill_pid(pid_u32);
            }
        }
        Self::invalidate_active_hosts_cache();
    }

    /// 根据特征匹配关闭单个进程（如 agy_acp_server）
    pub fn kill_process_by_pattern(pattern: &str) {
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        let pattern_lower = pattern.to_lowercase();
        for (pid, process) in sys.processes() {
            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd) {
                continue;
            }

            if name.contains(&pattern_lower)
                || exe.contains(&pattern_lower)
                || cmd.contains(&pattern_lower)
            {
                let _ = process.kill();
            }
        }
        Self::invalidate_active_hosts_cache();
    }

    /// 从当前运行中的主进程按严格白名单采集需要保留的启动参数（如 `--remote-debugging-port`、`--user-data-dir`）
    fn collect_inherited_launch_args(app_name: &str) -> Vec<String> {
        let is_ide = app_name.contains("IDE");
        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);

        for process in sys.processes().values() {
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd: Vec<String> = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_string())
                .collect();
            if cmd.is_empty() {
                continue;
            }

            let cmd_joined = cmd.join(" ");
            let is_target = if is_ide {
                (is_antigravity_ide_str(&name) || is_antigravity_ide_str(&exe))
                    && !Self::is_manager_or_tools_process(
                        process.pid().as_u32(),
                        &name,
                        &exe,
                        &cmd_joined,
                    )
                    && !Self::is_helper_process(&name, &cmd_joined, &exe)
            } else {
                Self::is_classic_process(process.pid().as_u32(), &name, &exe, &cmd_joined)
                    && !Self::is_helper_process(&name, &cmd_joined, &exe)
            };
            if !is_target {
                continue;
            }

            // 排除 Electron Renderer/GPU/Helper 等子进程与管理器/工具自身
            if name.contains("helper")
                || exe.contains("helper")
                || cmd.iter().any(|arg| arg.starts_with("--type="))
                || Self::is_manager_or_tools_process(
                    process.pid().as_u32(),
                    &name,
                    &exe,
                    &cmd_joined,
                )
            {
                continue;
            }

            let extracted = extract_allowlisted_launch_args(&cmd);
            if !extracted.is_empty() {
                return extracted;
            }
        }
        Vec::new()
    }

    /// 跨平台优雅激活/唤起目标应用窗口至前台 (冷启动或前台聚焦，自动回收子进程防止 `<defunct>` 僵尸)
    pub(super) fn application_launcher(
        app_name: &'static str,
    ) -> Result<impl FnOnce() -> Result<()>> {
        let inherited_args = Self::collect_inherited_launch_args(app_name);
        let mut configured_args = crate::config::AppConfig::load().launch_args;
        if let Ok(env_args) = std::env::var("AM_LAUNCH_ARGS") {
            let parsed: Vec<String> = env_args.split_whitespace().map(|s| s.to_string()).collect();
            if !parsed.is_empty() {
                configured_args = parsed;
            }
        }
        let launch_args = merge_launch_args(inherited_args, configured_args);

        #[cfg(windows)]
        let executable = {
            let _ = app_name;
            let target = am_proxy::TargetApp::AntigravityApp;
            am_proxy::resolve_target_binary(target)?
        };
        let endpoint = Self::get_executor_gateway_endpoint();
        Ok(move || {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

                let mut cmd = std::process::Command::new(executable);
                cmd.args(&launch_args)
                    .env_remove("ELECTRON_RUN_AS_NODE")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                Self::apply_executor_env(&mut cmd, endpoint.as_deref());
                cmd.spawn()?;
            }
            #[cfg(not(windows))]
            Self::activate_application(app_name, endpoint.as_deref(), &launch_args);
            Ok(())
        })
    }

    #[cfg(target_os = "macos")]
    fn find_macos_app_executable(app_name: &str) -> Option<PathBuf> {
        let bundle_name = if app_name.contains("IDE") {
            "Antigravity IDE.app"
        } else {
            "Antigravity.app"
        };
        let mut roots = vec![PathBuf::from("/Applications")];
        if let Some(home) = dirs::home_dir() {
            roots.insert(0, home.join("Applications"));
        }
        for root in roots {
            for exe in ["Antigravity", "Electron"] {
                let candidate = root.join(bundle_name).join("Contents/MacOS").join(exe);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    #[cfg(not(windows))]
    fn activate_application(app_name: &str, endpoint: Option<&str>, launch_args: &[String]) {
        #[cfg(target_os = "macos")]
        {
            let is_ide = app_name.contains("IDE");
            let launched_direct = if endpoint.is_some() {
                if let Some(exe) = Self::find_macos_app_executable(app_name) {
                    let mut direct = std::process::Command::new(exe);
                    direct
                        .args(launch_args)
                        .env_remove("ELECTRON_RUN_AS_NODE")
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    Self::apply_executor_env(&mut direct, endpoint);
                    crate::runtime::spawn_and_reap(direct);
                    true
                } else {
                    false
                }
            } else {
                false
            };

            if !launched_direct {
                let target_bundle = if is_ide {
                    "Antigravity IDE.app"
                } else {
                    "Antigravity.app"
                };

                let mut cmd = std::process::Command::new("open");
                cmd.env_remove("ELECTRON_RUN_AS_NODE");
                Self::apply_executor_env(&mut cmd, endpoint);
                cmd.arg("-a").arg(target_bundle);
                if !launch_args.is_empty() {
                    cmd.arg("--args").args(launch_args);
                }
                crate::runtime::spawn_and_reap(cmd);
            }

            let target_app = if is_ide {
                "Antigravity IDE"
            } else {
                "Antigravity"
            };
            let script = format!("tell application \"{}\" to activate", target_app);
            let mut osa = std::process::Command::new("osascript");
            osa.arg("-e").arg(&script);
            crate::runtime::spawn_and_reap(osa);
        }

        #[cfg(target_os = "linux")]
        {
            // 使用位置参数 `$1` 安全后台脱钩，1ms 内同步回收 `sh`，由 init 接管长期运行的 GUI 进程（零僵尸、零线程滞留）
            let bin = app_name.to_lowercase();
            let mut cmd = std::process::Command::new("sh");
            cmd.args([
                "-c",
                "bin=\"$1\"; shift; \"$bin\" \"$@\" >/dev/null 2>&1 &",
                "--",
                &bin,
            ])
            .args(launch_args)
            .env_remove("ELECTRON_RUN_AS_NODE")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
            Self::apply_executor_env(&mut cmd, endpoint);
            let _ = cmd.status();
        }
    }

    /// 从已刷新的单份 `System` 快照中单遍探测客户端运行状态（避免重复扫描 OS 进程表）
    pub(crate) fn detect_active_hosts_from_sys(sys: &System) -> crate::types::ActiveHostStatus {
        let mut app_running = false;

        for (pid, process) in sys.processes() {
            if app_running {
                break;
            }

            let pid_u32 = pid.as_u32();
            let name = process.name().to_string_lossy().to_lowercase();
            let exe = process
                .exe()
                .map(|p| p.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            let cmd = process
                .cmd()
                .iter()
                .map(|s| s.to_string_lossy().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");

            if !Self::is_manager_or_tools_process(pid_u32, &name, &exe, &cmd)
                && Self::is_classic_process(pid_u32, &name, &exe, &cmd)
            {
                app_running = true;
            }
        }

        let app_version = crate::version::get_antigravity_version()
            .ok()
            .map(|v| v.short_version);

        crate::types::ActiveHostStatus {
            app_account: None,
            app_running,
            app_version,
        }
    }

    /// 探测各宿主在系统中的实时激活与运行状态 (跨平台：单遍精简扫描 + 2s 短时节流缓存)
    pub fn detect_active_hosts() -> crate::types::ActiveHostStatus {
        let cache = ACTIVE_HOSTS_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(guard) = cache.lock() {
            if let Some((ts, ref cached)) = *guard {
                if ts.elapsed() < ACTIVE_HOSTS_CACHE_TTL {
                    return cached.clone();
                }
            }
        }

        let mut sys = System::new();
        Self::refresh_processes_minimal(&mut sys, false);
        let status = Self::detect_active_hosts_from_sys(&sys);

        if let Ok(mut guard) = cache.lock() {
            *guard = Some((Instant::now(), status.clone()));
        }
        status
    }
}

const INHERITED_LAUNCH_ARG_PREFIXES: &[&str] = &["--remote-debugging-port", "--user-data-dir"];

/// 从主进程命令行中按白名单提取需要保留的启动参数（支持 `--flag=value` 与 `--flag value` 两种形式）
fn extract_allowlisted_launch_args(cmd: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    let mut i = 1; // 跳过 argv[0] 可执行文件路径
    while i < cmd.len() {
        let arg = cmd[i].trim();
        for prefix in INHERITED_LAUNCH_ARG_PREFIXES {
            if let Some(rest) = arg.strip_prefix(prefix) {
                if rest.starts_with('=') {
                    result.push(arg.to_string());
                    break;
                } else if rest.is_empty() && i + 1 < cmd.len() {
                    result.push(format!("{}={}", prefix, cmd[i + 1].trim()));
                    i += 1;
                    break;
                }
            }
        }
        i += 1;
    }
    result
}

/// 合并自动继承参数与显式配置参数，显式配置优先并按 flag 名称去重
fn merge_launch_args(inherited: Vec<String>, configured: Vec<String>) -> Vec<String> {
    let flag_key =
        |arg: &str| -> String { arg.split('=').next().unwrap_or(arg).trim().to_string() };

    let configured_clean: Vec<String> = configured
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let configured_keys: std::collections::HashSet<String> = configured_clean
        .iter()
        .filter(|a| a.starts_with("--"))
        .map(|a| flag_key(a))
        .collect();

    let mut merged: Vec<String> = inherited
        .into_iter()
        .filter(|a| !configured_keys.contains(&flag_key(a)))
        .collect();

    for arg in configured_clean {
        if !merged.contains(&arg) {
            merged.push(arg);
        }
    }
    merged
}

#[cfg(test)]
mod launch_args_tests {
    use super::*;

    #[test]
    fn extracts_allowlisted_flags_only() {
        let cmd = vec![
            "/Applications/Antigravity.app/Contents/MacOS/Antigravity".to_string(),
            "--remote-debugging-port=9222".to_string(),
            "--type=renderer".to_string(),
            "--user-data-dir".to_string(),
            "/tmp/ag-profile".to_string(),
            "--enable-crashpad".to_string(),
        ];
        assert_eq!(
            extract_allowlisted_launch_args(&cmd),
            vec![
                "--remote-debugging-port=9222".to_string(),
                "--user-data-dir=/tmp/ag-profile".to_string(),
            ]
        );
    }

    #[test]
    fn configured_args_override_inherited_by_flag_key() {
        let inherited = vec![
            "--remote-debugging-port=9222".to_string(),
            "--user-data-dir=/tmp/a".to_string(),
        ];
        let configured = vec![
            "--remote-debugging-port=9333".to_string(),
            "--lang=en".to_string(),
        ];
        assert_eq!(
            merge_launch_args(inherited, configured),
            vec![
                "--user-data-dir=/tmp/a".to_string(),
                "--remote-debugging-port=9333".to_string(),
                "--lang=en".to_string(),
            ]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsStr;

    fn collect_envs(cmd: &std::process::Command) -> HashMap<String, Option<String>> {
        cmd.get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect()
    }

    #[test]
    fn apply_executor_env_injects_and_removes_cleanly() {
        let mut enabled_cmd = std::process::Command::new("antigravity");
        SwitchEngine::apply_executor_env_with_key(
            &mut enabled_cmd,
            Some("http://127.0.0.1:43126"),
            None,
        );
        let envs = collect_envs(&enabled_cmd);
        assert_eq!(
            envs.get("CLOUD_CODE_URL").and_then(|v| v.as_deref()),
            Some("http://127.0.0.1:43126")
        );
        assert_eq!(
            envs.get("GOOGLE_GEMINI_BASE_URL")
                .and_then(|v| v.as_deref()),
            Some("http://127.0.0.1:43126")
        );
        assert_eq!(
            envs.get("AICODE_ENDPOINT_URL").and_then(|v| v.as_deref()),
            Some("http://127.0.0.1:43126")
        );
        assert_eq!(
            envs.get("GEMINI_API_KEY").and_then(|v| v.as_deref()),
            Some(EXECUTOR_GEMINI_API_KEY_PLACEHOLDER)
        );

        let mut user_key_cmd = std::process::Command::new("antigravity");
        SwitchEngine::apply_executor_env_with_key(
            &mut user_key_cmd,
            Some("http://127.0.0.1:43126"),
            Some("user-real-gemini-key"),
        );
        assert!(!collect_envs(&user_key_cmd).contains_key("GEMINI_API_KEY"));

        let mut disabled_cmd = std::process::Command::new("antigravity");
        SwitchEngine::apply_executor_env_with_key(
            &mut disabled_cmd,
            None,
            Some(EXECUTOR_GEMINI_API_KEY_PLACEHOLDER),
        );
        let removed = collect_envs(&disabled_cmd);
        assert_eq!(removed.get("CLOUD_CODE_URL"), Some(&None));
        assert_eq!(removed.get("GOOGLE_GEMINI_BASE_URL"), Some(&None));
        assert_eq!(removed.get("AICODE_ENDPOINT_URL"), Some(&None));
        assert_eq!(removed.get("GEMINI_API_KEY"), Some(&None));

        let mut preserve_user_key_off = std::process::Command::new("antigravity");
        SwitchEngine::apply_executor_env_with_key(
            &mut preserve_user_key_off,
            None,
            Some("user-real-gemini-key"),
        );
        assert!(!collect_envs(&preserve_user_key_off).contains_key("GEMINI_API_KEY"));
        let _ = OsStr::new("");
    }
}
