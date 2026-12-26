//! 精简工具集：8 / 13 / 14 个工具按安全档位动态暴露。
//!
//! 所有重 IO 操作都经过 `io_semaphore` 限流，避免占满 `am-gui` 的紧凑阻塞线程池。

pub mod doc_tools;
pub mod fs_tools;
pub mod shell_tool;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::checkpoint::CheckpointStore;
use crate::security::SecurityProfile;
use crate::store::BridgeStore;

/// 工具执行上下文（每次调用时由 `BridgeManager` 构造）。
pub struct ToolContext {
    pub workspace: Option<PathBuf>,
    pub profile: SecurityProfile,
    pub writes_paused: bool,
    pub store: Arc<BridgeStore>,
    pub checkpoints: Arc<CheckpointStore>,
    pub io_semaphore: Arc<tokio::sync::Semaphore>,
}

impl ToolContext {
    pub fn workspace_or_err(&self) -> Result<&PathBuf, String> {
        self.workspace
            .as_ref()
            .ok_or_else(|| "尚未配置工作区目录，请先在桌面端「桥接」页签选择文件夹".to_string())
    }
}

/// 工具执行结果：普通文本，或多内容块（文本 + 图片等）。
#[derive(Debug)]
pub enum ToolOutput {
    Text(String),
    Blocks {
        content: Vec<Value>,
        summary: String,
    },
}

/// 工具定义（JSON Schema），按档位过滤。
pub fn tool_definitions(profile: SecurityProfile) -> Vec<Value> {
    let all = vec![
        // 只读组（readonly 档位即开放这 8 个）
        fs_tools::def_workspace_info(),
        fs_tools::def_files_list(),
        fs_tools::def_files_glob(),
        fs_tools::def_files_search(),
        fs_tools::def_files_outline(),
        fs_tools::def_files_read(),
        doc_tools::def_files_read_doc(),
        doc_tools::def_files_read_image(),
        // 写入组（standard 档位额外开放这 5 个，共 13 个）
        fs_tools::def_files_patch(),
        doc_tools::def_files_patch_docx(),
        fs_tools::def_files_write(),
        fs_tools::def_files_delete(),
        fs_tools::def_checkpoints_manage(),
        // 终端（仅 power 档位）
        shell_tool::def_shell_exec(),
    ];
    let keep = match profile {
        SecurityProfile::ReadOnly => 8,
        SecurityProfile::Standard => 13,
        SecurityProfile::Power => all.len(),
    };
    all.into_iter().take(keep).collect()
}

pub fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        "workspace_info"
            | "files_list"
            | "files_glob"
            | "files_search"
            | "files_outline"
            | "files_read"
            | "files_read_doc"
            | "files_read_image"
            | "files_patch"
            | "files_patch_docx"
            | "files_write"
            | "files_delete"
            | "checkpoints_manage"
            | "shell_exec"
    )
}

/// 未知工具报错，附上当前档位下编辑距离最近的可用工具名（差距过大或输入过长则不提示）。
fn unknown_tool_message(name: &str, profile: SecurityProfile) -> String {
    let char_len = name.chars().count();
    if char_len == 0 || char_len > 48 {
        return format!("未知工具: {name}");
    }
    let needle = name.to_ascii_lowercase();
    let closest = tool_definitions(profile)
        .iter()
        .filter_map(|d| d.get("name").and_then(|v| v.as_str()).map(str::to_string))
        .map(|candidate| (edit_distance(&needle, &candidate), candidate))
        .min_by_key(|(dist, _)| *dist)
        .filter(|(dist, _)| *dist <= (char_len / 3).max(3));
    match closest {
        Some((_, candidate)) => format!("未知工具: {name}，你是不是想调用 {candidate}？"),
        None => format!("未知工具: {name}"),
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// 统一工具分发入口。
pub async fn call_tool(ctx: &ToolContext, name: &str, args: &Value) -> Result<ToolOutput, String> {
    if !is_known_tool(name) {
        return Err(unknown_tool_message(name, ctx.profile));
    }
    let allowed = tool_definitions(ctx.profile)
        .iter()
        .any(|d| d.get("name").and_then(|v| v.as_str()) == Some(name));
    if !allowed {
        return Err(format!(
            "当前安全档位（{}）不开放工具: {name}",
            ctx.profile.as_str()
        ));
    }
    match name {
        "workspace_info" => fs_tools::workspace_info(ctx, args).await,
        "files_list" => fs_tools::files_list(ctx, args).await,
        "files_glob" => fs_tools::files_glob(ctx, args).await,
        "files_search" => fs_tools::files_search(ctx, args).await,
        "files_outline" => fs_tools::files_outline(ctx, args).await,
        "files_read" => fs_tools::files_read(ctx, args).await,
        "files_read_doc" => doc_tools::files_read_doc(ctx, args).await,
        "files_read_image" => doc_tools::files_read_image(ctx, args).await,
        "files_patch" => fs_tools::files_patch(ctx, args).await,
        "files_patch_docx" => doc_tools::files_patch_docx(ctx, args).await,
        "files_write" => fs_tools::files_write(ctx, args).await,
        "files_delete" => fs_tools::files_delete(ctx, args).await,
        "checkpoints_manage" => fs_tools::checkpoints_manage(ctx, args).await,
        "shell_exec" => shell_tool::shell_exec(ctx, args).await,
        _ => Err(format!("未知工具: {name}")),
    }
}

/// 通用工具返回：成功时把结构化结果序列化为紧凑 JSON 文本。
///
/// 紧凑格式可显著减少云端模型上下文体积（Gemini 网页端每轮都会重发历史工具结果）。
pub(crate) fn ok(value: Value) -> Result<ToolOutput, String> {
    serde_json::to_string(&value)
        .map(ToolOutput::Text)
        .map_err(|e| e.to_string())
}

/// 多内容块返回（文本 + 原生图片等）。
pub(crate) fn ok_blocks(content: Vec<Value>, summary: String) -> Result<ToolOutput, String> {
    Ok(ToolOutput::Blocks { content, summary })
}

/// 构造标准 MCP 工具 schema。
pub(crate) fn tool_schema(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: Vec<&str>,
) -> Value {
    // 精准的只读注解：仅真正无副作用的工具标 readOnlyHint，便于云端客户端自动放行、免弹窗
    let readonly = matches!(
        name,
        "workspace_info"
            | "files_list"
            | "files_glob"
            | "files_search"
            | "files_outline"
            | "files_read"
            | "files_read_doc"
            | "files_read_image"
    );
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": {
            "title": title,
            "readOnlyHint": readonly,
            "destructiveHint": matches!(name, "files_write" | "files_delete" | "shell_exec"),
            "idempotentHint": readonly,
            "openWorldHint": false
        }
    })
}

pub(crate) fn str_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

pub(crate) fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

pub(crate) fn u64_arg(args: &Value, key: &str, default: u64) -> u64 {
    args.get(key).and_then(|v| v.as_u64()).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_tool_suggests_closest_name() {
        let msg = unknown_tool_message("file_read", SecurityProfile::Standard);
        assert!(msg.contains("files_read"), "{msg}");
        let upper = unknown_tool_message("FILES_READ", SecurityProfile::Standard);
        assert!(upper.contains("files_read"), "{upper}");
        // power 专属工具不在 readonly 档位的提示范围内
        let msg = unknown_tool_message("shell_exe", SecurityProfile::ReadOnly);
        assert!(!msg.contains("shell_exec"), "{msg}");
        assert_eq!(
            unknown_tool_message("totally_unrelated_xyz", SecurityProfile::Power),
            "未知工具: totally_unrelated_xyz"
        );
        let long_name = "x".repeat(200);
        assert_eq!(
            unknown_tool_message(&long_name, SecurityProfile::Power),
            format!("未知工具: {long_name}")
        );
    }
}
