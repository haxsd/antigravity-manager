//! 受限终端执行工具（仅 `power` 模式开放）。

use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};

use super::{bool_arg, ok, str_arg, tool_schema, u64_arg, ToolContext, ToolOutput};
use crate::security::{redact_secrets, resolve_workspace_path};

/// 单流输出上限（头尾共 16 KiB，兼顾开头信息与末尾报错）。
const MAX_OUTPUT_BYTES: usize = 16 * 1024;

pub fn def_shell_exec() -> Value {
    tool_schema(
        "shell_exec",
        "执行终端命令",
        "在工作区内执行一条终端命令（仅全能开发模式）。禁止纯等待/sleep，默认 30 秒超时。",
        json!({
            "command": {"type": "string", "description": "要执行的命令"},
            "cwd": {"type": "string", "description": "相对工作区的执行目录（可选）"},
            "timeout_sec": {"type": "integer", "minimum": 1, "maximum": 120, "description": "超时秒数，默认 30"},
            "allow_network": {"type": "boolean", "description": "保留字段，当前不拦截出网", "default": true}
        }),
        vec!["command"],
    )
}

/// 判断是否纯 sleep / 空等命令（防止浪费轮次）。
pub fn is_pure_sleep_command(cmd: &str) -> bool {
    let lowered = cmd.trim().to_ascii_lowercase();
    if lowered.is_empty() {
        return true;
    }
    let stripped = lowered
        .replace("start-sleep", "sleep")
        .replace("timeout /t", "sleep");
    let tokens: Vec<&str> = stripped
        .split([';', '&', '\n'])
        .filter_map(|part| {
            let p = part.trim();
            if p.is_empty() {
                None
            } else {
                Some(p)
            }
        })
        .collect();
    if tokens.is_empty() {
        return true;
    }
    tokens.iter().all(|t| {
        let t = t.trim();
        t.starts_with("sleep ")
            || t == "sleep"
            || t.starts_with("pause")
            || (t.starts_with("timeout ") && t.contains(':'))
    })
}

pub async fn shell_exec(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    if !ctx.profile.allows_shell() {
        return Err(format!(
            "当前安全档位（{}）不允许执行终端命令，请切换到「全能开发」模式",
            ctx.profile.as_str()
        ));
    }
    let root = ctx.workspace_or_err()?.clone();
    let command = str_arg(args, "command").ok_or("缺少 command")?;
    if command.trim().is_empty() {
        return Err("command 不能为空".into());
    }
    if is_pure_sleep_command(&command) {
        return Err("检测到纯等待/sleep 命令，请直接进行实际操作，不要空等".into());
    }
    let _ = bool_arg(args, "allow_network", true);
    let cwd_rel = str_arg(args, "cwd").unwrap_or_default();
    let cwd = resolve_workspace_path(&root, &cwd_rel, false).map_err(|e| e.to_string())?;
    if !cwd.is_dir() {
        return Err(format!("cwd 不是目录: {cwd_rel}"));
    }
    let timeout_sec = u64_arg(args, "timeout_sec", 30).clamp(1, 120);

    #[cfg(windows)]
    let mut cmd = {
        let mut c = tokio::process::Command::new("powershell.exe");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &command,
        ]);
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("/bin/sh");
        c.args(["-c", &command]);
        c
    };

    cmd.current_dir(&cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let started = std::time::Instant::now();
    let child = cmd.spawn().map_err(|e| format!("启动失败: {e}"))?;
    let pid = child.id();

    let output = match tokio::time::timeout(
        Duration::from_secs(timeout_sec),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("执行失败: {e}")),
        Err(_) => {
            kill_tree(pid).await;
            return Err(format!("命令执行超时（{timeout_sec}s），已终止进程树"));
        }
    };

    let mut stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let mut stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let out_truncated =
        truncate_utf8(&mut stdout, MAX_OUTPUT_BYTES) | truncate_utf8(&mut stderr, MAX_OUTPUT_BYTES);

    ok(json!({
        "command": command,
        "cwd": cwd_rel,
        "exit_code": output.status.code(),
        "success": output.status.success(),
        "duration_ms": started.elapsed().as_millis() as u64,
        "truncated": out_truncated,
        "stdout": redact_secrets(&stdout),
        "stderr": redact_secrets(&stderr),
    }))
}

/// 按字节上限截断字符串，保证不会切断 UTF-8 字符边界。返回是否发生了截断。
///
/// 超限时保留「开头 25% + 截断提示 + 末尾 75%」：编译/测试报错通常在末尾，
/// 只留头部会让模型误判结果并反复重跑命令。
pub fn truncate_utf8(s: &mut String, max_bytes: usize) -> bool {
    if s.len() <= max_bytes {
        return false;
    }
    let marker_budget = max_bytes / 8;
    let head_budget = max_bytes / 4;
    let tail_budget = max_bytes
        .saturating_sub(head_budget)
        .saturating_sub(marker_budget);
    if tail_budget == 0 || marker_budget < 24 {
        // 预算过小：退回安全头部截断
        let idx = floor_char_boundary(s, max_bytes);
        s.truncate(idx);
        return true;
    }
    let head_end = floor_char_boundary(s, head_budget);
    let tail_start = ceil_char_boundary(s, s.len().saturating_sub(tail_budget));
    if tail_start <= head_end {
        let idx = floor_char_boundary(s, max_bytes);
        s.truncate(idx);
        return true;
    }
    let dropped = tail_start - head_end;
    let marker = format!("\n... [truncated {dropped} bytes] ...\n");
    let mut out = String::with_capacity(max_bytes);
    if marker.len() <= marker_budget {
        out.push_str(&s[..head_end]);
        out.push_str(&marker);
        out.push_str(&s[tail_start..]);
    } else {
        out.push_str(&s[..floor_char_boundary(s, max_bytes.saturating_sub(tail_budget))]);
        out.push_str(&s[tail_start..]);
    }
    *s = out;
    true
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

async fn kill_tree(pid: Option<u32>) {
    let Some(pid) = pid else { return };
    #[cfg(windows)]
    {
        let mut c = tokio::process::Command::new("taskkill");
        c.args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
        let _ = tokio::time::timeout(Duration::from_secs(5), c.status()).await;
    }
    #[cfg(not(windows))]
    {
        let _ = tokio::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .status()
            .await;
    }
    // Windows 下 taskkill /T 已递归结束；Unix 侧为单进程 kill。
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_utf8_handles_multibyte_cjk() {
        let mut s = String::from("中文中文中文");
        let changed = truncate_utf8(&mut s, 7);
        assert!(changed);
        assert_eq!(s, "中文");
        let mut short = String::from("ok");
        assert!(!truncate_utf8(&mut short, 16));
        assert_eq!(short, "ok");
    }

    #[test]
    fn truncate_utf8_keeps_head_and_tail() {
        let mut s = format!(
            "START-OUTPUT\n{}\nthread 'main' panicked: test failed at line 42\n",
            "x".repeat(50_000)
        );
        let changed = truncate_utf8(&mut s, 4096);
        assert!(changed);
        assert!(s.len() <= 4096, "actual {}", s.len());
        assert!(s.starts_with("START-OUTPUT"));
        assert!(s.contains("[truncated"));
        assert!(s.trim_end().ends_with("test failed at line 42"));
    }

    #[test]
    fn sleep_commands_are_rejected() {
        assert!(is_pure_sleep_command("sleep 5"));
        assert!(is_pure_sleep_command("Start-Sleep -Seconds 10"));
        assert!(is_pure_sleep_command("timeout /t 30"));
        assert!(is_pure_sleep_command("pause"));
        assert!(is_pure_sleep_command("   "));
        assert!(!is_pure_sleep_command("cargo test"));
        assert!(!is_pure_sleep_command("sleep 1; ls"));
    }
}
