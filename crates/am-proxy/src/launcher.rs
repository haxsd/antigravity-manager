use crate::types::{ProxyError, TargetApp};
use std::path::PathBuf;
use std::process::Command;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Windows GUI 进程派生辅助子进程时强制隐藏控制台窗口，杜绝 conhost / Windows Terminal 闪烁弹窗
#[cfg(target_os = "windows")]
fn hide_console_window(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

/// 默认绕过本地回环与内网地址（完整覆盖 localhost / 127.0.0.0/8 / 局域网 / <-loopback>，彻底杜绝 Webview 走代理报错）
pub const DEFAULT_NO_PROXY: &str =
    "localhost,127.0.0.1,::1,127.0.0.0/8,10.0.0.0/8,192.168.0.0/16,172.16.0.0/12,*.local";

/// Chromium / Electron `--proxy-bypass-list` 使用分号分隔，确保免 TUN 模式下渲染进程（如 Plugins 市场）走代理同时绕过本地回环与内网
pub const DEFAULT_CHROMIUM_PROXY_BYPASS_LIST: &str =
    "localhost;127.0.0.1;::1;127.0.0.0/8;10.0.0.0/8;192.168.0.0/16;172.16.0.0/12;*.local";

/// 生成 Electron / Chromium 代理启动参数（解决免 TUN 模式下 Electron 渲染进程忽略 HTTP_PROXY 导致 Plugins 等不加载的问题）
pub fn build_chromium_proxy_args(proxy_http_url: &str) -> Vec<String> {
    vec![
        format!("--proxy-server={proxy_http_url}"),
        format!("--proxy-bypass-list={DEFAULT_CHROMIUM_PROXY_BYPASS_LIST}"),
    ]
}

/// 生成跨平台通用的代理环境变量集合（同时覆盖 Electron、Node.js 22+ fetch、Go/Rust language_server）
pub fn build_proxy_env(proxy_http_url: &str) -> Vec<(String, String)> {
    vec![
        ("HTTP_PROXY".into(), proxy_http_url.into()),
        ("HTTPS_PROXY".into(), proxy_http_url.into()),
        ("ALL_PROXY".into(), proxy_http_url.into()),
        ("http_proxy".into(), proxy_http_url.into()),
        ("https_proxy".into(), proxy_http_url.into()),
        ("all_proxy".into(), proxy_http_url.into()),
        ("NO_PROXY".into(), DEFAULT_NO_PROXY.into()),
        ("no_proxy".into(), DEFAULT_NO_PROXY.into()),
        ("NODE_USE_ENV_PROXY".into(), "1".into()),
    ]
}

/// 解析 Windows 卸载注册表 `DisplayIcon` 字符串为可执行文件路径（兼容引号、`,` 图标索引与含逗号路径）
pub fn parse_windows_display_icon_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let unquoted = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        rest[..end].trim()
    } else {
        trimmed
    };
    let candidate = if let Some((path_part, idx_part)) = unquoted.rsplit_once(',') {
        let idx = idx_part.trim();
        let digits = idx
            .strip_prefix('+')
            .or_else(|| idx.strip_prefix('-'))
            .unwrap_or(idx);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            path_part
        } else {
            unquoted
        }
    } else {
        unquoted
    };
    let cleaned = candidate.trim();
    if cleaned.is_empty() {
        return None;
    }
    if cleaned.to_ascii_lowercase().ends_with(".exe") {
        Some(PathBuf::from(cleaned))
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
mod win_reg {
    use std::ffi::c_void;
    use std::ptr;

    const HKEY_CURRENT_USER: isize = (-2147483647i32) as isize;
    const RRF_RT_REG_SZ: u32 = 0x0000_0002;
    const RRF_RT_REG_EXPAND_SZ: u32 = 0x0000_0004;
    const ERROR_SUCCESS: i32 = 0;
    const SUBKEY: &str =
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\121a0be4-63bd-531e-acf8-fc3924c7e984";
    const VALUE_NAME: &str = "DisplayIcon";
    const MAX_VALUE_BYTES: u32 = 64 * 1024;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_subkey: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read_hkcu_display_icon() -> Option<String> {
        let subkey = to_wide_nul(SUBKEY);
        let value = to_wide_nul(VALUE_NAME);
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;

        let mut cb_data: u32 = 0;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut cb_data,
            )
        };
        if status != ERROR_SUCCESS || cb_data == 0 || cb_data > MAX_VALUE_BYTES {
            return None;
        }

        let mut buf = vec![0u16; (cb_data as usize).div_ceil(2)];
        let mut actual_bytes = cb_data;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value.as_ptr(),
                flags,
                ptr::null_mut(),
                buf.as_mut_ptr() as *mut c_void,
                &mut actual_bytes,
            )
        };
        if status != ERROR_SUCCESS || actual_bytes == 0 {
            return None;
        }
        let written_units = ((actual_bytes as usize).min(buf.len() * 2)) / 2;
        let raw = String::from_utf16_lossy(&buf[..written_units]);
        let trimmed = raw.trim_end_matches('\0');
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

/// 从 Windows HKCU 卸载注册表项读取官方 NSIS 安装的 `DisplayIcon` 可执行文件路径
#[cfg(target_os = "windows")]
pub fn locate_windows_uninstall_executable() -> Option<PathBuf> {
    let raw = win_reg::read_hkcu_display_icon()?;
    let path = parse_windows_display_icon_path(&raw)?;
    path.is_file().then_some(path)
}

/// 解析目标应用在当前操作系统的可执行文件路径
pub fn resolve_target_binary(target: TargetApp) -> Result<PathBuf, ProxyError> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates: Vec<PathBuf> = vec![PathBuf::from(
            "/Applications/Antigravity.app/Contents/MacOS/Antigravity",
        )];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("Applications/Antigravity.app/Contents/MacOS/Antigravity"));
        }
        for p in candidates {
            if p.exists() {
                return Ok(p);
            }
        }
        Err(ProxyError::AppNotFound(target.to_string()))
    }

    #[cfg(target_os = "windows")]
    {
        let local_app = dirs::data_local_dir().unwrap_or_default();
        let prog_files = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let prog_files_x86 = std::env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));

        let mut candidates: Vec<PathBuf> = vec![
            local_app.join(r"Programs\antigravity\Antigravity.exe"),
            local_app.join(r"Programs\Antigravity\Antigravity.exe"),
            prog_files.join(r"Antigravity\Antigravity.exe"),
            prog_files_x86.join(r"Antigravity\Antigravity.exe"),
        ];
        for p in candidates.drain(..) {
            if p.exists() {
                return Ok(p);
            }
        }

        if let Some(exe) = locate_windows_uninstall_executable() {
            return Ok(exe);
        }

        // 兜底：若用户自定义安装到非默认盘符（如 D:\...）且进程正在运行，直接从进程表反查真实 EXE 路径
        {
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
            let expected = "Antigravity.exe";
            let mut sys = System::new();
            sys.refresh_processes_specifics(ProcessesToUpdate::All, ProcessRefreshKind::new());
            let matched_pids: Vec<sysinfo::Pid> = sys
                .processes()
                .iter()
                .filter_map(|(&pid, p)| {
                    p.name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(expected)
                        .then_some(pid)
                })
                .collect();
            if !matched_pids.is_empty() {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&matched_pids),
                    ProcessRefreshKind::new().with_exe(UpdateKind::OnlyIfNotSet),
                );
                for pid in matched_pids {
                    if let Some(exe) = sys.process(pid).and_then(|p| p.exe()) {
                        if exe.exists() {
                            return Ok(exe.to_path_buf());
                        }
                    }
                }
            }
        }

        Err(ProxyError::AppNotFound(target.to_string()))
    }

    #[cfg(target_os = "linux")]
    {
        let candidates: Vec<PathBuf> = vec![
            PathBuf::from("/usr/bin/antigravity"),
            PathBuf::from("/usr/local/bin/antigravity"),
            PathBuf::from("/opt/Antigravity/antigravity"),
        ];
        for p in candidates {
            if p.exists() {
                return Ok(p);
            }
        }
        Err(ProxyError::AppNotFound(target.to_string()))
    }
}

/// 以外部注入模式启动目标应用（零侵入原应用包，100% 免疫官方更新）
pub fn launch_with_proxy(
    target: TargetApp,
    proxy_http_url: &str,
    extra_args: &[String],
) -> Result<u32, ProxyError> {
    let bin = resolve_target_binary(target)?;

    graceful_terminate_root_host(target);

    #[cfg(target_os = "windows")]
    let mut cmd = {
        let is_batch_shim = bin
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
            .unwrap_or(false);
        if is_batch_shim {
            let mut c = Command::new("cmd");
            hide_console_window(&mut c);
            c.arg("/C").arg(&bin);
            c
        } else {
            Command::new(&bin)
        }
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = Command::new(&bin);
    for (k, v) in build_proxy_env(proxy_http_url) {
        cmd.env(k, v);
    }
    cmd.args(build_chromium_proxy_args(proxy_http_url));
    cmd.args(extra_args);
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let child = cmd.spawn()?;
    Ok(child.id())
}

/// 仅定位目标宿主的主进程根 PID 发送 SIGTERM 并等待优雅退出（绝不粗暴 pkill 子进程破坏 Webview）
fn graceful_terminate_root_host(_target: TargetApp) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let snapshot = Command::new("ps")
            .args(["-eo", "pid=,command="])
            .output()
            .ok();
        let Some(out) = snapshot.as_ref() else {
            return;
        };
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut root_pids = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            let Some((pid_str, cmd_str)) = trimmed.split_once(char::is_whitespace) else {
                continue;
            };
            let cmd = cmd_str.trim();
            // 严格跳过所有 Helper / Renderer / Utility / Node Worker 进程
            if cmd.contains("--type=")
                || cmd.contains("--crashpad")
                || cmd.contains("Helper")
                || cmd.contains("sidecar_sdk")
                || cmd.contains("--ms-enable-electron-run-as-node")
            {
                continue;
            }
            let matched = cmd.contains("Antigravity.app/Contents/MacOS/Antigravity")
                || cmd.ends_with("/antigravity");
            if matched {
                if let Ok(pid) = pid_str.trim().parse::<u32>() {
                    root_pids.push(pid);
                }
            }
        }

        if root_pids.is_empty() {
            return;
        }

        for &pid in &root_pids {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }

        for _ in 0..28 {
            let any_alive = root_pids.iter().any(|&pid| {
                Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
            });
            if !any_alive {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }

    #[cfg(target_os = "windows")]
    {
        let img = "Antigravity.exe";
        let script = format!(
            "$procs = Get-Process -Name '{}' -ErrorAction SilentlyContinue; foreach ($p in $procs) {{ if ($p.MainWindowHandle -ne 0) {{ [void]$p.CloseMainWindow(); [void]$p.WaitForExit(2200) }} }}",
            img.trim_end_matches(".exe")
        );
        let mut cmd = Command::new("powershell");
        hide_console_window(&mut cmd);
        let _ = cmd
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// 目标应用当前运行状态与免 TUN 代理注入检测结果
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct AppRuntimeStatus {
    pub running: bool,
    pub proxy_active: bool,
    pub proxy_url: Option<String>,
}

/// 检测目标应用是否正在运行，以及是否处于免 TUN 代理注入状态
pub fn get_app_runtime_status(target: TargetApp) -> AppRuntimeStatus {
    runtime_statuses([target])
        .into_iter()
        .next()
        .unwrap_or_default()
}

pub fn runtime_statuses<const N: usize>(targets: [TargetApp; N]) -> [AppRuntimeStatus; N] {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let snapshot = Command::new("ps")
        .args(["-axo", "pid=,command="])
        .output()
        .ok();
    #[cfg(target_os = "windows")]
    let mut sys = {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let mut sys = System::new();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, ProcessRefreshKind::new());
        sys
    };
    targets.map(|_target| {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let needle = if cfg!(target_os = "macos") {
                "Antigravity.app/Contents/MacOS/Antigravity"
            } else {
                "antigravity"
            };

            let Some(out) = snapshot.as_ref() else {
                return AppRuntimeStatus::default();
            };
            let text = String::from_utf8_lossy(&out.stdout);
            let mut pids = Vec::new();
            for line in text.lines() {
                let trimmed = line.trim();
                if trimmed.contains(needle) && !trimmed.contains("--type=") {
                    // Linux 下排除 antigravity-ide / antigravity-manager / am-gui 误匹配经典版 Antigravity
                    #[cfg(target_os = "linux")]
                    if _target == TargetApp::AntigravityApp {
                        let lower = trimmed.to_ascii_lowercase();
                        if lower.contains("antigravity-ide")
                            || lower.contains("antigravity ide")
                            || lower.contains("antigravity-manager")
                            || lower.contains("am-gui")
                        {
                            continue;
                        }
                    }
                    if let Some(pid_str) = trimmed.split_whitespace().next() {
                        if let Ok(pid) = pid_str.parse::<u32>() {
                            pids.push(pid);
                        }
                    }
                }
            }
            if pids.is_empty() {
                return AppRuntimeStatus::default();
            }

            for pid in pids {
                #[cfg(target_os = "linux")]
                if let Ok(raw) = std::fs::read(format!("/proc/{}/environ", pid)) {
                    for entry in raw.split(|&b| b == 0) {
                        let s = String::from_utf8_lossy(entry);
                        if let Some(val) = s
                            .strip_prefix("HTTP_PROXY=")
                            .or_else(|| s.strip_prefix("HTTPS_PROXY="))
                            .or_else(|| s.strip_prefix("http_proxy="))
                        {
                            if !val.trim().is_empty() {
                                return AppRuntimeStatus {
                                    running: true,
                                    proxy_active: true,
                                    proxy_url: Some(val.trim().to_string()),
                                };
                            }
                        }
                    }
                }

                #[cfg(target_os = "macos")]
                if let Ok(env_out) = Command::new("ps")
                    .args(["eww", "-p", &pid.to_string()])
                    .output()
                {
                    let env_text = String::from_utf8_lossy(&env_out.stdout);
                    for token in env_text.split_whitespace() {
                        if let Some(val) = token
                            .strip_prefix("HTTP_PROXY=")
                            .or_else(|| token.strip_prefix("HTTPS_PROXY="))
                            .or_else(|| token.strip_prefix("http_proxy="))
                        {
                            if !val.trim().is_empty() {
                                return AppRuntimeStatus {
                                    running: true,
                                    proxy_active: true,
                                    proxy_url: Some(val.trim().to_string()),
                                };
                            }
                        }
                    }
                }
            }

            return AppRuntimeStatus {
                running: true,
                proxy_active: false,
                proxy_url: None,
            };
        }

        #[cfg(target_os = "windows")]
        {
            use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};

            let target_names: &[&str] = &["Antigravity.exe", "Antigravity"];

            // 第一阶段：使用 NtQuerySystemInformation 轻量获取全量进程名（零子进程、零控制台弹窗、零多余 OpenProcess）
            let matching_pids: Vec<sysinfo::Pid> = sys
                .processes()
                .iter()
                .filter_map(|(&pid, proc_)| {
                    let name = proc_.name().to_string_lossy();
                    if target_names
                        .iter()
                        .any(|expected| name.eq_ignore_ascii_case(expected))
                    {
                        Some(pid)
                    } else {
                        None
                    }
                })
                .collect();

            if matching_pids.is_empty() {
                return AppRuntimeStatus::default();
            }

            // 第二阶段：仅对命中的宿主进程按需拉取 cmd + environ，探测免 TUN 代理注入状态
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&matching_pids),
                ProcessRefreshKind::new()
                    .with_cmd(UpdateKind::OnlyIfNotSet)
                    .with_environ(UpdateKind::OnlyIfNotSet),
            );

            for pid in matching_pids {
                let Some(proc_) = sys.process(pid) else {
                    continue;
                };
                let is_helper = proc_
                    .cmd()
                    .iter()
                    .any(|arg| arg.to_string_lossy().contains("--type="));
                if is_helper {
                    continue;
                }
                for entry in proc_.environ() {
                    let s = entry.to_string_lossy();
                    if let Some((key, val)) = s.split_once('=') {
                        if (key.eq_ignore_ascii_case("HTTP_PROXY")
                            || key.eq_ignore_ascii_case("HTTPS_PROXY"))
                            && !val.trim().is_empty()
                        {
                            return AppRuntimeStatus {
                                running: true,
                                proxy_active: true,
                                proxy_url: Some(val.trim().to_string()),
                            };
                        }
                    }
                }
            }

            return AppRuntimeStatus {
                running: true,
                proxy_active: false,
                proxy_url: None,
            };
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        AppRuntimeStatus::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_chromium_proxy_args_includes_proxy_and_bypass_list() {
        let args = build_chromium_proxy_args("http://127.0.0.1:17890");
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "--proxy-server=http://127.0.0.1:17890");
        assert!(args[1].starts_with("--proxy-bypass-list="));
        assert!(args[1].contains("localhost"));
        assert!(args[1].contains("127.0.0.1"));
    }

    #[test]
    fn parses_windows_display_icon_path_variants() {
        assert_eq!(
            parse_windows_display_icon_path(r"D:\Apps\Antigravity\Antigravity.exe,0"),
            Some(PathBuf::from(r"D:\Apps\Antigravity\Antigravity.exe"))
        );
        assert_eq!(
            parse_windows_display_icon_path(r#""D:\Apps\Antigravity\Antigravity.exe",0"#),
            Some(PathBuf::from(r"D:\Apps\Antigravity\Antigravity.exe"))
        );
        assert_eq!(
            parse_windows_display_icon_path(r#""D:\Apps\Antigravity\Antigravity.exe,0""#),
            Some(PathBuf::from(r"D:\Apps\Antigravity\Antigravity.exe"))
        );
        assert_eq!(
            parse_windows_display_icon_path(r#""D:\Apps,Inc\Antigravity\Antigravity.exe",-1"#),
            Some(PathBuf::from(r"D:\Apps,Inc\Antigravity\Antigravity.exe"))
        );
        assert_eq!(
            parse_windows_display_icon_path(r"D:\Apps\Antigravity\Antigravity.exe"),
            Some(PathBuf::from(r"D:\Apps\Antigravity\Antigravity.exe"))
        );
        assert_eq!(parse_windows_display_icon_path(""), None);
        assert_eq!(parse_windows_display_icon_path("   "), None);
        assert_eq!(
            parse_windows_display_icon_path(r"D:\Apps\Antigravity\icon.ico,0"),
            None
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn reads_hkcu_uninstall_display_icon_when_present() {
        let detected = locate_windows_uninstall_executable();
        println!(
            "HKCU DisplayIcon exe: {:?}",
            detected.as_ref().and_then(|p| p.file_name())
        );
        if let Some(path) = detected {
            assert!(path.is_file());
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            assert!(name.eq_ignore_ascii_case("Antigravity.exe"));
        }
    }
}
