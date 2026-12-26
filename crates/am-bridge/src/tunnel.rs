//! Tailscale 安装检测、Funnel 启停、Cloudflare Quick Tunnel 管理与公网连通探活。

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TunnelStatus {
    pub installed: bool,
    pub backend_state: String,
    pub dns_name: Option<String>,
    pub public_url: Option<String>,
    pub funnel_active: bool,
    pub funnel_target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EnableFunnelResult {
    pub ok: bool,
    #[serde(default)]
    pub pending_approval: bool,
    pub activation_url: Option<String>,
    pub message: String,
    pub status: TunnelStatus,
}

/// 受管 Tailscale Funnel 浏览器审批状态快照（供前端实时展示与取消）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunnelActivationSnapshot {
    /// "idle" | "starting" | "awaiting_approval" | "completed" | "failed"
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

impl Default for FunnelActivationSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            activation_url: None,
            message: None,
            started_at: None,
            expires_at: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PublicProbeResult {
    pub reachable: bool,
    pub status_code: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

/// 当前生效的公网入口通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TunnelProvider {
    #[default]
    None,
    TailscaleFunnel,
    CloudflaredQuick,
    ManualOverride,
}

impl TunnelProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::TailscaleFunnel => "tailscale_funnel",
            Self::CloudflaredQuick => "cloudflared_quick",
            Self::ManualOverride => "manual_override",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuickTunnelStatus {
    pub installed: bool,
    pub managed_bin_path: Option<String>,
    pub running: bool,
    pub downloading: bool,
    pub public_url: Option<String>,
    pub target_port: Option<u16>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StartQuickTunnelResult {
    pub ok: bool,
    pub public_url: Option<String>,
    pub downloaded: bool,
    pub message: String,
    pub status: QuickTunnelStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TunnelHealthSnapshot {
    /// "idle" | "warming" | "healthy" | "degraded" | "reconnecting" | "offline"
    pub state: String,
    /// "none" | "tailscale_funnel" | "cloudflared_quick" | "manual_override"
    pub provider: String,
    pub public_url: Option<String>,
    pub last_checked_at: Option<i64>,
    pub last_ok_at: Option<i64>,
    pub latency_ms: Option<u64>,
    pub consecutive_failures: u32,
    pub reconnect_attempts: u32,
    pub last_reconnect_at: Option<i64>,
    pub last_error: Option<String>,
    pub activation_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_until: Option<i64>,
}

impl Default for TunnelHealthSnapshot {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            provider: "none".to_string(),
            public_url: None,
            last_checked_at: None,
            last_ok_at: None,
            latency_ms: None,
            consecutive_failures: 0,
            reconnect_attempts: 0,
            last_reconnect_at: None,
            last_error: None,
            activation_url: None,
            grace_until: None,
        }
    }
}

/// 运行中的 cloudflared Quick Tunnel 子进程句柄。
pub struct QuickTunnelHandle {
    child: Child,
    public_url: String,
    port: u16,
    drain_tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl QuickTunnelHandle {
    pub fn public_url(&self) -> &str {
        &self.public_url
    }

    pub fn target_port(&self) -> u16 {
        self.port
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub async fn stop_async(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        for task in self.drain_tasks.drain(..) {
            task.abort();
        }
    }

    pub fn stop_blocking(mut self) {
        let _ = self.child.start_kill();
        for task in self.drain_tasks.drain(..) {
            task.abort();
        }
    }
}

/// 在 PATH 与常见安装位置中查找 tailscale 可执行文件。
pub fn find_tailscale_bin() -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "tailscale.exe"
    } else {
        "tailscale"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let fixed: Vec<PathBuf> = if cfg!(windows) {
        let mut paths = Vec::new();
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            paths.push(PathBuf::from(pf).join("Tailscale").join("tailscale.exe"));
        }
        if let Some(pf86) = std::env::var_os("ProgramFiles(x86)") {
            paths.push(PathBuf::from(pf86).join("Tailscale").join("tailscale.exe"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            paths.push(PathBuf::from(local).join("Tailscale").join("tailscale.exe"));
        }
        paths.push(PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"));
        paths.push(PathBuf::from(
            r"C:\Program Files (x86)\Tailscale\tailscale.exe",
        ));
        paths
    } else if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/Applications/Tailscale.app/Contents/MacOS/Tailscale"),
            PathBuf::from("/usr/local/bin/tailscale"),
        ]
    } else {
        vec![
            PathBuf::from("/usr/bin/tailscale"),
            PathBuf::from("/usr/local/bin/tailscale"),
        ]
    };
    fixed.into_iter().find(|p| p.is_file())
}

const MAX_CAPTURE_BYTES: usize = 128 * 1024;

async fn read_stream_capped<R: AsyncRead + Unpin>(mut reader: R, cap: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if buf.len() < cap {
                    let take = (cap - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
        }
    }
    buf
}

/// 执行一次性命令并带超时强杀回收，防止 Windows 下因 Future 被 drop 留下孤儿进程。
pub(crate) async fn run_command_with_timeout(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let stdout_task = tokio::spawn(async move {
        match stdout {
            Some(s) => read_stream_capped(s, MAX_CAPTURE_BYTES).await,
            None => Vec::new(),
        }
    });
    let stderr_task = tokio::spawn(async move {
        match stderr {
            Some(s) => read_stream_capped(s, MAX_CAPTURE_BYTES).await,
            None => Vec::new(),
        }
    });

    match tokio::time::timeout(timeout, child.wait()).await {
        Ok(Ok(_status)) => {
            let stdout_bytes = tokio::time::timeout(Duration::from_secs(2), stdout_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let stderr_bytes = tokio::time::timeout(Duration::from_secs(2), stderr_task)
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_default();
            let mut text = String::from_utf8_lossy(&stdout_bytes).into_owned();
            text.push_str(&String::from_utf8_lossy(&stderr_bytes));
            Ok(text)
        }
        Ok(Err(e)) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            Err(e.to_string())
        }
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            stdout_task.abort();
            stderr_task.abort();
            Err("tailscale 命令超时".to_string())
        }
    }
}

async fn run_tailscale(args: &[&str], timeout: Duration) -> Result<String, String> {
    let bin = find_tailscale_bin().ok_or_else(|| "未安装 Tailscale".to_string())?;
    run_command_with_timeout(&bin, args, timeout).await
}

/// 探测 Tailscale 状态与 Funnel 映射。
/// 只要找到可执行文件即返回 `installed = true`，避免守护进程暂未就绪时前端继续误显示未安装。
pub async fn detect_tailscale(port: u16) -> Result<TunnelStatus, String> {
    if find_tailscale_bin().is_none() {
        return Ok(TunnelStatus {
            installed: false,
            backend_state: "not-installed".into(),
            ..Default::default()
        });
    }
    let mut out = TunnelStatus {
        installed: true,
        ..Default::default()
    };
    let status_json = match run_tailscale(&["status", "--json"], Duration::from_secs(8)).await {
        Ok(s) => s,
        Err(e) => {
            out.backend_state = "error".into();
            out.error = Some(e);
            return Ok(out);
        }
    };
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&status_json) {
        out.backend_state = v
            .get("BackendState")
            .and_then(|s| s.as_str())
            .unwrap_or("Unknown")
            .to_string();
        let dns = v
            .get("Self")
            .and_then(|s| s.get("DNSName"))
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .trim_end_matches('.')
            .to_string();
        if !dns.is_empty() {
            out.public_url = Some(format!("https://{dns}"));
            out.dns_name = Some(dns);
        }
    } else {
        out.backend_state = "unknown".into();
        let first_line = status_json
            .lines()
            .map(|l| l.trim())
            .find(|l| !l.is_empty())
            .map(|l| l.to_string());
        out.error =
            Some(first_line.unwrap_or_else(|| "无法解析 tailscale status 输出".to_string()));
    }
    if out.backend_state == "Running" {
        let funnel_text = run_tailscale(&["funnel", "status"], Duration::from_secs(8))
            .await
            .unwrap_or_default();
        let lowered = funnel_text.to_ascii_lowercase();
        let loopbacks = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        // 优先定位指向本端口的行（127.0.0.1 或 localhost）
        out.funnel_target = funnel_text
            .lines()
            .map(|l| l.trim())
            .find(|l| loopbacks.iter().any(|n| l.contains(n.as_str())))
            .map(|l| l.to_string());
        if out.funnel_target.is_none() {
            // 回填实际代理目标，便于 UI 发现端口不匹配
            out.funnel_target = funnel_text
                .lines()
                .map(|l| l.trim())
                .find(|l| l.contains("http://127.0.0.1:") || l.contains("http://localhost:"))
                .map(|l| l.to_string());
        }
        // 只有 Funnel 确实开启且指向本端口时才算活跃
        out.funnel_active = lowered.contains("funnel on")
            && out
                .funnel_target
                .as_deref()
                .map(|t| loopbacks.iter().any(|n| t.contains(n.as_str())))
                .unwrap_or(false);
    }
    Ok(out)
}

/// `tailscale funnel --bg` 初步等待结果：完成、等待浏览器批准（持有子进程）或超时（子进程已强杀）。
pub enum FunnelBeginOutcome {
    Completed {
        output: String,
    },
    AwaitingApproval {
        activation_url: String,
        child: Box<Child>,
        drain_tasks: Vec<tokio::task::JoinHandle<()>>,
    },
    TimedOut {
        partial_output: String,
    },
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && matches!(chars.peek(), Some('[')) {
            chars.next();
            while let Some(&next) = chars.peek() {
                chars.next();
                if ('@'..='~').contains(&next) {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// 从文本中提取 Tailscale Funnel 授权 URL。
/// 流式读取（`eof = false`）时只有遇到明确终止符才认定 URL 已完整，避免 chunk 截断。
pub fn extract_complete_activation_url(text: &str, eof: bool) -> Option<String> {
    let cleaned = strip_ansi(text);
    const PREFIX: &str = "https://login.tailscale.com/";
    let start = cleaned.find(PREFIX)?;
    let tail = &cleaned[start..];
    let mut end = tail.len();
    let mut found_terminator = false;
    for (idx, ch) in tail.char_indices() {
        if ch.is_whitespace() || matches!(ch, '"' | '\'' | '<' | '>' | ')' | ']') {
            end = idx;
            found_terminator = true;
            break;
        }
    }
    if !eof && !found_terminator {
        return None;
    }
    let candidate = tail[..end].trim_end_matches(['.', ',', ';', ':', ')', ']', '>']);
    if candidate.len() <= PREFIX.len() {
        return None;
    }
    Some(candidate.to_string())
}

pub fn extract_activation_url(text: &str) -> Option<String> {
    extract_complete_activation_url(text, true)
}

async fn read_chunks<R: AsyncRead + Unpin>(mut reader: R, tx: mpsc::Sender<Vec<u8>>) {
    let mut buf = [0u8; 2048];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).await.is_err() {
                    break;
                }
            }
        }
    }
}

/// 流式启动命令并在发现授权链接后立刻返回存活子进程句柄（供上层受管等待浏览器批准）。
pub(crate) async fn begin_command_for_activation(
    bin: &Path,
    args: &[&str],
    initial_wait: Duration,
) -> Result<FunnelBeginOutcome, String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "stdout 不可用".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "stderr 不可用".to_string())?;

    let (chunk_tx, mut chunk_rx) = mpsc::channel::<Vec<u8>>(64);
    let mut stdout_task = Some(tokio::spawn(read_chunks(stdout, chunk_tx.clone())));
    let mut stderr_task = Some(tokio::spawn(read_chunks(stderr, chunk_tx.clone())));
    drop(chunk_tx);

    const MAX_ACCUM: usize = 64 * 1024;
    let mut accumulated = Vec::with_capacity(4096);
    let deadline = tokio::time::Instant::now() + initial_wait;

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            let partial_text = String::from_utf8_lossy(&accumulated).into_owned();
            if let Some(url) = extract_complete_activation_url(&partial_text, true) {
                let channel_drain =
                    tokio::spawn(async move { while chunk_rx.recv().await.is_some() {} });
                let mut drain_tasks = vec![channel_drain];
                if let Some(t) = stdout_task.take() {
                    drain_tasks.push(t);
                }
                if let Some(t) = stderr_task.take() {
                    drain_tasks.push(t);
                }
                return Ok(FunnelBeginOutcome::AwaitingApproval {
                    activation_url: url,
                    child: Box::new(child),
                    drain_tasks,
                });
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            if let Some(t) = stdout_task.take() {
                t.abort();
            }
            if let Some(t) = stderr_task.take() {
                t.abort();
            }
            return Ok(FunnelBeginOutcome::TimedOut {
                partial_output: partial_text,
            });
        }

        match tokio::time::timeout(remaining, chunk_rx.recv()).await {
            Ok(Some(bytes)) => {
                if accumulated.len() < MAX_ACCUM {
                    let take = (MAX_ACCUM - accumulated.len()).min(bytes.len());
                    accumulated.extend_from_slice(&bytes[..take]);
                }
                let text = String::from_utf8_lossy(&accumulated);
                if let Some(url) = extract_complete_activation_url(&text, false) {
                    let channel_drain =
                        tokio::spawn(async move { while chunk_rx.recv().await.is_some() {} });
                    let mut drain_tasks = vec![channel_drain];
                    if let Some(t) = stdout_task.take() {
                        drain_tasks.push(t);
                    }
                    if let Some(t) = stderr_task.take() {
                        drain_tasks.push(t);
                    }
                    return Ok(FunnelBeginOutcome::AwaitingApproval {
                        activation_url: url,
                        child: Box::new(child),
                        drain_tasks,
                    });
                }
            }
            Ok(None) => {
                match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
                    Ok(_) => {}
                    Err(_) => {
                        let _ = child.kill().await;
                        let _ = child.wait().await;
                    }
                }
                if let Some(t) = stdout_task.take() {
                    t.abort();
                }
                if let Some(t) = stderr_task.take() {
                    t.abort();
                }
                return Ok(FunnelBeginOutcome::Completed {
                    output: String::from_utf8_lossy(&accumulated).into_owned(),
                });
            }
            Err(_) => continue,
        }
    }
}

/// 启动 `tailscale funnel --bg <port>` 并流式等待授权链接或完成。
pub async fn begin_funnel_enable(
    port: u16,
    initial_wait: Duration,
) -> Result<FunnelBeginOutcome, String> {
    let bin = find_tailscale_bin().ok_or_else(|| "未安装 Tailscale".to_string())?;
    let port_str = port.to_string();
    begin_command_for_activation(&bin, &["funnel", "--bg", &port_str], initial_wait).await
}

/// 启用 Funnel（首次可能需要用户点击激活链接）。
/// 无状态包装：若子进程仍在等待批准会立刻强杀回收，由上层受管流程按需接管。
pub async fn enable_funnel(port: u16) -> Result<EnableFunnelResult, String> {
    if find_tailscale_bin().is_none() {
        return Ok(EnableFunnelResult {
            ok: false,
            message: "未安装 Tailscale，请先安装并登录".into(),
            ..Default::default()
        });
    }
    match begin_funnel_enable(port, Duration::from_secs(12)).await {
        Ok(FunnelBeginOutcome::AwaitingApproval {
            activation_url,
            mut child,
            drain_tasks,
        }) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            for task in drain_tasks {
                task.abort();
            }
            let status = detect_tailscale(port).await.unwrap_or_default();
            Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: Some(activation_url),
                message: "请在浏览器中点击链接，为本机开启 Tailscale Funnel".into(),
                status,
            })
        }
        Ok(FunnelBeginOutcome::Completed { output }) => {
            if let Some(url) = extract_complete_activation_url(&output, true) {
                let status = detect_tailscale(port).await.unwrap_or_default();
                return Ok(EnableFunnelResult {
                    ok: false,
                    pending_approval: false,
                    activation_url: Some(url),
                    message: "请在浏览器中点击链接，为本机开启 Tailscale Funnel".into(),
                    status,
                });
            }
            let status = detect_tailscale(port).await.unwrap_or_default();
            let ok = status.funnel_active;
            Ok(EnableFunnelResult {
                ok,
                pending_approval: false,
                message: if ok {
                    "Funnel 已启用".to_string()
                } else {
                    output
                        .lines()
                        .map(|l| l.trim())
                        .find(|l| !l.is_empty())
                        .unwrap_or("Funnel 启用失败")
                        .to_string()
                },
                status,
                ..Default::default()
            })
        }
        Ok(FunnelBeginOutcome::TimedOut { partial_output }) => {
            let status = detect_tailscale(port).await.unwrap_or_default();
            let detail = partial_output
                .lines()
                .map(|l| l.trim())
                .find(|l| !l.is_empty());
            let message = match detail {
                Some(line) => format!("tailscale 命令超时（已自动清理子进程）: {line}"),
                None => "tailscale 命令超时（已自动清理子进程）".to_string(),
            };
            Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: None,
                message,
                status,
            })
        }
        Err(e) => {
            let status = detect_tailscale(port).await.unwrap_or_default();
            Ok(EnableFunnelResult {
                ok: false,
                pending_approval: false,
                activation_url: None,
                message: e,
                status,
            })
        }
    }
}

/// 关闭 Funnel 的 443 映射。
pub async fn disable_funnel() -> Result<String, String> {
    run_tailscale(&["funnel", "--https=443", "off"], Duration::from_secs(10)).await
}

/// 受管 cloudflared 可执行文件落盘路径：`<base_dir>/bin/cloudflared[.exe]`。
pub fn managed_cloudflared_path(base_dir: &Path) -> PathBuf {
    let exe = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    base_dir.join("bin").join(exe)
}

/// 查找 cloudflared：优先受管路径，其次 PATH，最后常见安装路径。
pub fn find_cloudflared_bin(base_dir: &Path) -> Option<PathBuf> {
    let managed = managed_cloudflared_path(base_dir);
    if is_non_empty_file(&managed) {
        return Some(managed);
    }
    let exe = if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe);
            if is_non_empty_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    let fixed: Vec<PathBuf> = if cfg!(windows) {
        let mut v = vec![
            PathBuf::from(r"C:\Program Files\cloudflared\cloudflared.exe"),
            PathBuf::from(r"C:\Program Files (x86)\cloudflared\cloudflared.exe"),
        ];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            v.push(
                PathBuf::from(local)
                    .join("cloudflared")
                    .join("cloudflared.exe"),
            );
        }
        v
    } else if cfg!(target_os = "macos") {
        vec![
            PathBuf::from("/opt/homebrew/bin/cloudflared"),
            PathBuf::from("/usr/local/bin/cloudflared"),
        ]
    } else {
        vec![
            PathBuf::from("/usr/bin/cloudflared"),
            PathBuf::from("/usr/local/bin/cloudflared"),
        ]
    };
    fixed.into_iter().find(|p| is_non_empty_file(p))
}

fn is_non_empty_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// 映射官方 cloudflared 下载地址，返回 `(url, 是否为 tar.gz)`。
pub fn cloudflared_download_spec() -> Result<(&'static str, bool), String> {
    const BASE: &str = "https://github.com/cloudflare/cloudflared/releases/latest/download/";
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-windows-amd64.exe"
            ),
            false,
        )),
        ("windows", "x86") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-windows-386.exe"
            ),
            false,
        )),
        ("linux", "x86_64") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-linux-amd64"
            ),
            false,
        )),
        ("linux", "aarch64") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-linux-arm64"
            ),
            false,
        )),
        ("macos", "aarch64") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-darwin-arm64.tgz"
            ),
            true,
        )),
        ("macos", "x86_64") => Ok((
            concat!(
                "https://github.com/cloudflare/cloudflared/releases/latest/download/",
                "cloudflared-darwin-amd64.tgz"
            ),
            true,
        )),
        (os, arch) => Err(format!(
            "当前平台({os}/{arch})暂不支持自动下载 cloudflared，请手动安装 {BASE} 对应版本并加入 PATH"
        )),
    }
}

/// 确保 cloudflared 可用；若本地受管路径未下载则从官方 GitHub Releases 按需下载。
pub async fn ensure_cloudflared_bin(base_dir: &Path) -> Result<(PathBuf, bool), String> {
    if let Some(existing) = find_cloudflared_bin(base_dir) {
        return Ok((existing, false));
    }
    let (url, is_tgz) = cloudflared_download_spec()?;
    let bin_dir = base_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).map_err(|e| format!("创建 cloudflared 下载目录失败: {e}"))?;
    let dest = managed_cloudflared_path(base_dir);
    let tmp_name = if is_tgz {
        "cloudflared.download.tgz.tmp"
    } else {
        "cloudflared.download.tmp"
    };
    let tmp = bin_dir.join(tmp_name);

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(180))
        .user_agent("Antigravity-Manager/cloudflared-downloader")
        .build()
        .map_err(|e| format!("初始化下载客户端失败: {e}"))?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("下载 cloudflared 失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载 cloudflared 失败: HTTP {}", resp.status()));
    }

    // 流式分块写入临时文件，避免一次性占用大块内存；使用阻塞写线程兼容未启用 tokio fs feature 的环境。
    let tmp_for_writer = tmp.clone();
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
    let writer = tokio::task::spawn_blocking(move || -> Result<u64, String> {
        use std::io::Write;
        let mut file =
            std::fs::File::create(&tmp_for_writer).map_err(|e| format!("创建临时文件失败: {e}"))?;
        let mut total = 0u64;
        while let Some(chunk) = rx.blocking_recv() {
            file.write_all(&chunk)
                .map_err(|e| format!("写入临时文件失败: {e}"))?;
            total += chunk.len() as u64;
        }
        file.flush().map_err(|e| format!("刷新临时文件失败: {e}"))?;
        Ok(total)
    });

    let mut download_err: Option<String> = None;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if tx.send(chunk.to_vec()).await.is_err() {
                    download_err = Some("写入 cloudflared 临时文件失败".to_string());
                    break;
                }
            }
            Ok(None) => break,
            Err(e) => {
                download_err = Some(format!("下载 cloudflared 流中断: {e}"));
                break;
            }
        }
    }
    drop(tx);
    let written = writer
        .await
        .map_err(|e| format!("cloudflared 下载写入任务异常: {e}"))??;
    if let Some(err) = download_err {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    if written < 1_000_000 {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cloudflared 下载内容异常（仅 {written} 字节）"));
    }

    if is_tgz {
        let tmp_str = tmp.to_string_lossy().into_owned();
        let bin_dir_str = bin_dir.to_string_lossy().into_owned();
        let status = Command::new("tar")
            .args(["-xzf", &tmp_str, "-C", &bin_dir_str, "cloudflared"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .await
            .map_err(|e| format!("解压 cloudflared 失败: {e}"))?;
        let _ = std::fs::remove_file(&tmp);
        if !status.success() {
            return Err(format!(
                "解压 cloudflared 失败（tar 退出码 {:?}）",
                status.code()
            ));
        }
        if !is_non_empty_file(&dest) {
            return Err("解压后未找到 cloudflared 可执行文件".to_string());
        }
    } else {
        if dest.exists() {
            let _ = std::fs::remove_file(&dest);
        }
        std::fs::rename(&tmp, &dest).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("保存 cloudflared 失败: {e}")
        })?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
    }
    Ok((dest, true))
}

/// 从 cloudflared 输出中提取 `https://<subdomain>.trycloudflare.com`。
pub fn extract_trycloudflare_url(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("https://") {
        let start = search_from + rel + "https://".len();
        let tail = &lower[start..];
        let end = tail
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '.'))
            .unwrap_or(tail.len());
        let host = &tail[..end];
        if let Some(sub) = host.strip_suffix(".trycloudflare.com") {
            if !sub.is_empty()
                && !sub.starts_with('-')
                && !sub.ends_with('-')
                && sub.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            {
                return Some(format!("https://{host}"));
            }
        }
        search_from = start;
    }
    None
}

async fn read_lines<R: AsyncRead + Unpin>(
    reader: R,
    tx: mpsc::Sender<(bool, String)>,
    is_err: bool,
) {
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if tx.send((is_err, line)).await.is_err() {
            break;
        }
    }
}

/// 拉起 `cloudflared tunnel --url http://127.0.0.1:<port> --no-autoupdate` 并等待临时域名输出。
pub async fn spawn_quick_tunnel(bin: &Path, port: u16) -> Result<QuickTunnelHandle, String> {
    let url_arg = format!("http://127.0.0.1:{port}");
    let mut cmd = Command::new(bin);
    cmd.args(["tunnel", "--url", &url_arg, "--no-autoupdate"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 cloudflared 失败: {e}"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "cloudflared stdout 不可用".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "cloudflared stderr 不可用".to_string())?;

    let (line_tx, mut line_rx) = mpsc::channel::<(bool, String)>(64);
    let stderr_task = tokio::spawn(read_lines(stderr, line_tx.clone(), true));
    let stdout_task = tokio::spawn(read_lines(stdout, line_tx.clone(), false));
    drop(line_tx);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
    let mut recent: Vec<String> = Vec::new();
    let mut found_url: Option<String> = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, line_rx.recv()).await {
            Ok(Some((_is_err, line))) => {
                recent.push(line.clone());
                if recent.len() > 10 {
                    recent.remove(0);
                }
                if let Some(url) = extract_trycloudflare_url(&line) {
                    found_url = Some(url);
                    break;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    stderr_task.abort();
                    stdout_task.abort();
                    return Err(format!(
                        "cloudflared 提前退出 ({:?}): {}",
                        status.code(),
                        recent.join(" | ")
                    ));
                }
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }

    let Some(public_url) = found_url else {
        let _ = child.kill().await;
        let _ = child.wait().await;
        stderr_task.abort();
        stdout_task.abort();
        let diag = if recent.is_empty() {
            "未输出隧道地址".to_string()
        } else {
            recent.join(" | ")
        };
        return Err(format!("等待 cloudflared 临时隧道地址超时: {diag}"));
    };

    // 保留通道消费任务，防止 stdout/stderr 管道写满阻塞 cloudflared。
    let channel_drain = tokio::spawn(async move { while line_rx.recv().await.is_some() {} });
    let drain_tasks = vec![stderr_task, stdout_task, channel_drain];
    Ok(QuickTunnelHandle {
        child,
        public_url,
        port,
        drain_tasks,
    })
}

/// 探测公网 `/health` 端点。
pub async fn probe_public_health(base: &str) -> PublicProbeResult {
    let url = format!("{}/health", base.trim_end_matches('/'));
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return PublicProbeResult {
                error: Some(e.to_string()),
                ..Default::default()
            }
        }
    };
    let started = Instant::now();
    match client.get(&url).send().await {
        Ok(resp) => PublicProbeResult {
            reachable: resp.status().is_success(),
            status_code: Some(resp.status().as_u16()),
            latency_ms: Some(started.elapsed().as_millis() as u64),
            error: None,
        },
        Err(e) => PublicProbeResult {
            reachable: false,
            status_code: None,
            latency_ms: Some(started.elapsed().as_millis() as u64),
            error: Some(e.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_url_is_extracted() {
        let text = "To enable Funnel, visit: https://login.tailscale.com/f/funnel?node=abc&x=1\nThen retry";
        assert_eq!(
            extract_activation_url(text).as_deref(),
            Some("https://login.tailscale.com/f/funnel?node=abc&x=1")
        );
        assert_eq!(extract_activation_url("no url here"), None);
    }

    #[test]
    fn extract_complete_activation_url_handles_chunks_ansi_and_trailing_punctuation() {
        // 流式 chunk 截断在 URL 中途且无终止符时，不应误判为完整 URL
        assert_eq!(
            extract_complete_activation_url(
                "To enable Funnel, visit: https://login.tailscale.com/f/funnel?node=ab",
                false
            ),
            None
        );
        // 遇到终止符后立即可提取
        assert_eq!(
            extract_complete_activation_url(
                "To enable Funnel, visit: https://login.tailscale.com/f/funnel?node=abc&x=1\n",
                false
            )
            .as_deref(),
            Some("https://login.tailscale.com/f/funnel?node=abc&x=1")
        );
        // 清洗 ANSI 序列与括号/句末标点
        assert_eq!(
            extract_complete_activation_url(
                "\x1b[1mVisit:\x1b[0m (https://login.tailscale.com/f/funnel?node=abc).",
                false
            )
            .as_deref(),
            Some("https://login.tailscale.com/f/funnel?node=abc")
        );
        // eof 兜底允许无终止符，但拒绝空路径
        assert_eq!(
            extract_complete_activation_url(
                "visit https://login.tailscale.com/f/funnel?node=nolf",
                true
            )
            .as_deref(),
            Some("https://login.tailscale.com/f/funnel?node=nolf")
        );
        assert_eq!(
            extract_complete_activation_url("https://login.tailscale.com/", true),
            None
        );
    }

    #[cfg(test)]
    fn script_command(script: &str) -> (PathBuf, Vec<String>) {
        #[cfg(windows)]
        {
            (
                PathBuf::from("powershell.exe"),
                vec![
                    "-NoProfile".to_string(),
                    "-NonInteractive".to_string(),
                    "-Command".to_string(),
                    script.to_string(),
                ],
            )
        }
        #[cfg(not(windows))]
        {
            (
                PathBuf::from("sh"),
                vec!["-c".to_string(), script.to_string()],
            )
        }
    }

    #[tokio::test]
    async fn begin_command_streams_activation_url_and_child_can_be_reaped() {
        let script = if cfg!(windows) {
            "[Console]::Out.WriteLine('https://login.tailscale.com/f/funnel?node=test123'); Start-Sleep -Seconds 30"
        } else {
            "printf '%s\\n' 'https://login.tailscale.com/f/funnel?node=test123'; exec sleep 30"
        };
        let (bin, args) = script_command(script);
        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();

        let started = Instant::now();
        let outcome = begin_command_for_activation(&bin, &args_ref, Duration::from_secs(10))
            .await
            .expect("begin_command_for_activation should spawn");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(3),
            "should capture URL immediately without waiting for 30s sleep, elapsed={elapsed:?}"
        );
        match outcome {
            FunnelBeginOutcome::AwaitingApproval {
                activation_url,
                mut child,
                drain_tasks,
            } => {
                assert_eq!(
                    activation_url,
                    "https://login.tailscale.com/f/funnel?node=test123"
                );
                let _ = child.kill().await;
                let _ = child.wait().await;
                for task in drain_tasks {
                    task.abort();
                }
                assert!(
                    matches!(child.try_wait(), Ok(Some(_))),
                    "child process must be reaped after kill+wait"
                );
            }
            other => panic!(
                "expected AwaitingApproval, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[tokio::test]
    async fn begin_command_captures_url_without_newline_at_deadline() {
        let script = if cfg!(windows) {
            "[Console]::Out.Write('https://login.tailscale.com/f/funnel?node=nolf'); Start-Sleep -Seconds 30"
        } else {
            "printf '%s' 'https://login.tailscale.com/f/funnel?node=nolf'; exec sleep 30"
        };
        let (bin, args) = script_command(script);
        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();

        let outcome = begin_command_for_activation(&bin, &args_ref, Duration::from_secs(3))
            .await
            .expect("begin_command_for_activation should spawn");
        match outcome {
            FunnelBeginOutcome::AwaitingApproval {
                activation_url,
                mut child,
                drain_tasks,
            } => {
                assert_eq!(
                    activation_url,
                    "https://login.tailscale.com/f/funnel?node=nolf"
                );
                let _ = child.kill().await;
                let _ = child.wait().await;
                for task in drain_tasks {
                    task.abort();
                }
            }
            other => panic!(
                "expected AwaitingApproval at deadline, got {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    #[tokio::test]
    async fn timeout_kills_blocked_command_promptly() {
        let script = if cfg!(windows) {
            "Start-Sleep -Seconds 30"
        } else {
            "exec sleep 30"
        };
        let (bin, args) = script_command(script);
        let args_ref: Vec<&str> = args.iter().map(|s| s.as_str()).collect();

        let started = Instant::now();
        let res = run_command_with_timeout(&bin, &args_ref, Duration::from_millis(400)).await;
        assert!(res.is_err(), "blocked command should time out");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "timeout should return promptly after killing child, elapsed={:?}",
            started.elapsed()
        );

        let started2 = Instant::now();
        let outcome = begin_command_for_activation(&bin, &args_ref, Duration::from_millis(400))
            .await
            .expect("spawn should succeed");
        assert!(
            matches!(outcome, FunnelBeginOutcome::TimedOut { .. }),
            "blocked command without URL should return TimedOut"
        );
        assert!(
            started2.elapsed() < Duration::from_secs(3),
            "begin_command timeout should return promptly, elapsed={:?}",
            started2.elapsed()
        );
    }

    #[test]
    fn missing_bin_does_not_panic() {
        let _ = find_tailscale_bin();
        let _ = find_cloudflared_bin(Path::new("__nonexistent_am_base__"));
    }

    #[test]
    fn trycloudflare_url_is_extracted_and_validated() {
        assert_eq!(
            extract_trycloudflare_url(
                "2026-12-21T10:00:00Z INF |  https://calm-river-1234.trycloudflare.com  |"
            )
            .as_deref(),
            Some("https://calm-river-1234.trycloudflare.com")
        );
        assert_eq!(
            extract_trycloudflare_url("visit https://AbC-123.trycloudflare.com/now").as_deref(),
            Some("https://abc-123.trycloudflare.com")
        );
        assert_eq!(
            extract_trycloudflare_url("http://calm-river-1234.trycloudflare.com"),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("https://calm-river-1234.example.com"),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("https://-bad.trycloudflare.com"),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("https://bad-.trycloudflare.com"),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("https://a.trycloudflare.com.evil.test"),
            None
        );
    }

    #[test]
    fn cloudflared_download_spec_points_to_official_release() {
        match cloudflared_download_spec() {
            Ok((url, _is_tgz)) => {
                assert!(
                    url.starts_with(
                        "https://github.com/cloudflare/cloudflared/releases/latest/download/"
                    ),
                    "unexpected url: {url}"
                );
            }
            Err(err) => {
                // 当前测试平台应命中预置映射；避免在非常见平台误报
                assert!(err.contains("cloudflared"), "unexpected err: {err}");
            }
        }
    }

    #[test]
    fn managed_cloudflared_bin_takes_priority() {
        let dir = tempfile::tempdir().unwrap();
        let managed = managed_cloudflared_path(dir.path());
        std::fs::create_dir_all(managed.parent().unwrap()).unwrap();
        std::fs::write(&managed, b"fake-cloudflared-binary").unwrap();
        assert_eq!(find_cloudflared_bin(dir.path()), Some(managed));
    }

    #[tokio::test]
    async fn probe_public_health_handles_200_and_503() {
        async fn spawn_server(code: u16) -> String {
            use axum::{routing::get, Router};
            let app = Router::new().route(
                "/health",
                get(move || async move {
                    (
                        axum::http::StatusCode::from_u16(code).unwrap(),
                        "test-health",
                    )
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                let _ = axum::serve(listener, app).await;
            });
            format!("http://127.0.0.1:{}", addr.port())
        }

        let ok_base = spawn_server(200).await;
        let ok = probe_public_health(&ok_base).await;
        assert!(ok.reachable, "200 should be reachable: {ok:?}");
        assert_eq!(ok.status_code, Some(200));

        let bad_base = spawn_server(503).await;
        let bad = probe_public_health(&bad_base).await;
        assert!(!bad.reachable, "503 should not be reachable");
        assert_eq!(bad.status_code, Some(503));
    }
}
