//! Tailscale 安装检测、Funnel 启停与公网连通探活。

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TunnelStatus {
    pub installed: bool,
    pub backend_state: String,
    pub dns_name: Option<String>,
    pub public_url: Option<String>,
    pub funnel_active: bool,
    pub funnel_target: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EnableFunnelResult {
    pub ok: bool,
    pub activation_url: Option<String>,
    pub message: String,
    pub status: TunnelStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PublicProbeResult {
    pub reachable: bool,
    pub status_code: Option<u16>,
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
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
        vec![
            PathBuf::from(r"C:\Program Files\Tailscale\tailscale.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Tailscale\tailscale.exe"),
        ]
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

async fn run_tailscale(args: &[&str], timeout: Duration) -> Result<String, String> {
    let bin = find_tailscale_bin().ok_or_else(|| "未安装 Tailscale".to_string())?;
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| "tailscale 命令超时".to_string())?
        .map_err(|e| e.to_string())?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(text)
}

/// 探测 Tailscale 状态与 Funnel 映射。
pub async fn detect_tailscale(port: u16) -> Result<TunnelStatus, String> {
    if find_tailscale_bin().is_none() {
        return Ok(TunnelStatus {
            installed: false,
            backend_state: "not-installed".into(),
            ..Default::default()
        });
    }
    let status_json = run_tailscale(&["status", "--json"], Duration::from_secs(8)).await?;
    let mut out = TunnelStatus {
        installed: true,
        ..Default::default()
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
    }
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
    Ok(out)
}

/// 启用 Funnel（首次可能需要用户点击激活链接）。
pub async fn enable_funnel(port: u16) -> Result<EnableFunnelResult, String> {
    if find_tailscale_bin().is_none() {
        return Ok(EnableFunnelResult {
            ok: false,
            message: "未安装 Tailscale，请先安装并登录".into(),
            ..Default::default()
        });
    }
    let port_str = port.to_string();
    let text = match run_tailscale(&["funnel", "--bg", &port_str], Duration::from_secs(12)).await {
        Ok(t) => t,
        Err(e) => {
            let status = detect_tailscale(port).await.unwrap_or_default();
            return Ok(EnableFunnelResult {
                ok: false,
                message: e,
                status,
                ..Default::default()
            });
        }
    };
    if let Some(url) = extract_activation_url(&text) {
        let status = detect_tailscale(port).await.unwrap_or_default();
        return Ok(EnableFunnelResult {
            ok: false,
            activation_url: Some(url),
            message: "请在浏览器中点击链接，为本机开启 Tailscale Funnel".into(),
            status,
        });
    }
    let status = detect_tailscale(port).await.unwrap_or_default();
    let ok = status.funnel_active;
    Ok(EnableFunnelResult {
        ok,
        message: if ok {
            "Funnel 已启用".to_string()
        } else {
            text.lines()
                .map(|l| l.trim())
                .find(|l| !l.is_empty())
                .unwrap_or("Funnel 启用失败")
                .to_string()
        },
        status,
        ..Default::default()
    })
}

/// 关闭 Funnel 的 443 映射。
pub async fn disable_funnel() -> Result<String, String> {
    run_tailscale(&["funnel", "--https=443", "off"], Duration::from_secs(10)).await
}

pub fn extract_activation_url(text: &str) -> Option<String> {
    let start = text.find("https://login.tailscale.com/")?;
    let tail = &text[start..];
    let end = tail
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '<')
        .unwrap_or(tail.len());
    Some(tail[..end].to_string())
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
    fn missing_bin_does_not_panic() {
        let _ = find_tailscale_bin();
    }
}
