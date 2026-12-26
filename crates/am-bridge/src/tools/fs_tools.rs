//! 文件系统工具：列出 / glob / 搜索 / 读取 / 改写 / 删除 / 快照管理。

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{bool_arg, ok, str_arg, tool_schema, u64_arg, ToolContext, ToolOutput};
use crate::checkpoint::{atomic_write, ChangeAction};
use crate::security::{ensure_writable, redact_secrets, resolve_workspace_path};

/// 单次 `files_read` 的默认行数（原先 800 行一次，单次回包过大）。
const DEFAULT_READ_LINES: usize = 200;
/// 单次 `files_read` 的硬上限：即使模型显式要求更多行也要收敛。
const MAX_READ_LINES: usize = 800;
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
/// 单文件默认/最大返回字符数（防止超长行把单次结果撑爆）。
const DEFAULT_READ_MAX_CHARS: usize = 24_000;
const MAX_READ_MAX_CHARS: usize = 48_000;
/// 批量读取：最多文件数、单项默认行数、整批总行数与总字符预算。
const MAX_BATCH_READ_FILES: usize = 8;
const DEFAULT_BATCH_ITEM_LINES: usize = 150;
const MAX_BATCH_READ_LINES: usize = 1_000;
const MAX_BATCH_READ_CHARS: usize = 36_000;
/// 搜索单行预览上限与整次搜索输出预算。
const MAX_SEARCH_LINE_CHARS: usize = 300;
const MAX_SEARCH_TOTAL_CHARS: usize = 16_000;
/// 大纲工具：默认/最大符号数、批量文件数、单项输出字符上限。
const DEFAULT_OUTLINE_MAX_SYMBOLS: usize = 150;
const MAX_OUTLINE_SYMBOLS: usize = 300;
const MAX_OUTLINE_FILES: usize = 6;
const MAX_OUTLINE_LINE_CHARS: usize = 120;
const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 100;
const MAX_GLOB_RESULTS: usize = 200;

fn rel_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn build_walker(root: &Path) -> ignore::WalkBuilder {
    let mut b = ignore::WalkBuilder::new(root);
    b.hidden(false)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .parents(false)
        .follow_links(false);
    b
}

// ---------------- 定义 ----------------

pub fn def_workspace_info() -> Value {
    tool_schema(
        "workspace_info",
        "工作区概览",
        "返回工作区目录树摘要、Git 分支与变更统计、当前安全档位。新接手仓库时先调用它。",
        json!({
            "max_depth": {"type": "integer", "minimum": 1, "maximum": 6, "description": "目录树最大深度，默认 2"},
            "max_entries": {"type": "integer", "minimum": 10, "maximum": 200, "description": "最多返回条目数，默认 60"}
        }),
        vec![],
    )
}

pub fn def_files_list() -> Value {
    tool_schema(
        "files_list",
        "列出目录",
        "列出工作区内某个目录下的文件与子目录（自动跳过 .git/.venv/node_modules 等）。",
        json!({
            "path": {"type": "string", "description": "相对工作区的目录路径，留空表示根目录"},
            "limit": {"type": "integer", "minimum": 1, "maximum": 500}
        }),
        vec![],
    )
}

pub fn def_files_glob() -> Value {
    tool_schema(
        "files_glob",
        "按通配符查找文件",
        "按 glob 模式（如 **/*.rs、src/**/*.ts）列出匹配的文件相对路径。支持花括号展开（**/*.{ts,tsx}、**/*.{docx,pdf}）与字符类（[0-9]、[!a]），一次调用即可覆盖多种扩展名。",
        json!({
            "pattern": {"type": "string", "description": "glob 模式，支持 * ** ? []"},
            "max_results": {"type": "integer", "minimum": 1, "maximum": 200}
        }),
        vec!["pattern"],
    )
}

pub fn def_files_search() -> Value {
    tool_schema(
        "files_search",
        "全文搜索",
        "基于 ripgrep 同源的 Rust 引擎在工作区内做正则全文搜索，尊重 .gitignore。",
        json!({
            "pattern": {"type": "string", "description": "正则表达式"},
            "path": {"type": "string", "description": "限定搜索的子目录（可选）"},
            "glob": {"type": "string", "description": "限定文件类型，如 *.rs 或 **/*.md（可选）"},
            "case_sensitive": {"type": "boolean", "description": "是否区分大小写，默认 false"},
            "context_lines": {"type": "integer", "minimum": 0, "maximum": 3, "description": "上下文行数，默认 0"},
            "output_mode": {"type": "string", "enum": ["content", "files_with_matches", "count"], "description": "输出模式，默认 content"},
            "max_results": {"type": "integer", "minimum": 1, "maximum": 100, "description": "最多返回多少条，默认 30"}
        }),
        vec!["pattern"],
    )
}

pub fn def_files_read() -> Value {
    tool_schema(
        "files_read",
        "读取文本文件",
        "读取纯文本文件内容（单次默认 200 行、上限 800 行，默认最多 24000 字符，自动带行号）。可用 files 数组一次批量读取多个文件（上限 8 个），比逐文件调用更省轮次。",
        json!({
            "path": {"type": "string", "description": "相对工作区的文件路径"},
            "start_line": {"type": "integer", "minimum": 1, "description": "起始行（1 基，默认 1）"},
            "end_line": {"type": "integer", "minimum": 1, "description": "结束行（含，默认 start+199，最多 800 行）"},
            "line_numbers": {"type": "boolean", "description": "是否显示行号，默认 true"},
            "max_chars": {"type": "integer", "minimum": 500, "maximum": 48000, "description": "本次最多返回字符数，默认 24000"},
            "files": {
                "type": "array",
                "maxItems": 8,
                "description": "批量模式：一次读取多个文件切片（上限 8 个），共享总行数与字符预算",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "start_line": {"type": "integer", "minimum": 1},
                        "end_line": {"type": "integer", "minimum": 1},
                        "line_numbers": {"type": "boolean"}
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }
            }
        }),
        vec![],
    )
}

pub fn def_files_outline() -> Value {
    tool_schema(
        "files_outline",
        "文件结构大纲",
        "列出文件中符号的精确行号（Markdown 标题、Rust/TS/JS/Python/Go/Java 的类与函数、TOML/YAML/JSON 的顶层键），不返回正文。大文件先用它定位，再用 files_read 精准读片段（单次 path，或用 paths 批量处理最多 6 个文件）。",
        json!({
            "path": {"type": "string", "description": "相对工作区的文件路径"},
            "paths": {
                "type": "array",
                "maxItems": 6,
                "items": {"type": "string"},
                "description": "批量模式：一次提取多个文件的大纲（上限 6 个）"
            },
            "max_symbols": {"type": "integer", "minimum": 1, "maximum": 300, "description": "每个文件最多返回多少条符号，默认 150"}
        }),
        vec![],
    )
}

pub fn def_files_patch() -> Value {
    tool_schema(
        "files_patch",
        "精确替换文件片段",
        "对文本文件做精确片段替换（保留原换行符与 BOM），修改前自动留存可回滚快照。支持单文件（path + edits）或批量多文件（files: [{path, edits}]，上限 10 个文件，一次审批改多文件）。所有文件先做全量内存预检；提交前对全部目标文件做 size + mtime + sha256 指纹 CAS 复核（若期间被外部进程修改则整体中止），并以「先写临时文件、再统一替换」的方式提交；任一文件失败会自动回滚本次已成功修改的前序文件。",
        json!({
            "path": {"type": "string", "description": "单文件模式：相对工作区的文件路径"},
            "edits": {
                "type": "array",
                "description": "单文件模式的替换列表，每项 target 必须在文件中恰好出现一次",
                "items": {
                    "type": "object",
                    "properties": {
                        "target": {"type": "string"},
                        "replacement": {"type": "string"}
                    },
                    "required": ["target", "replacement"],
                    "additionalProperties": false
                }
            },
            "files": {
                "type": "array",
                "description": "批量模式：一次提交多个文件的替换（上限 10 个文件），全部预检通过后才落盘",
                "maxItems": 10,
                "items": {
                    "type": "object",
                    "properties": {
                        "path": {"type": "string"},
                        "edits": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "target": {"type": "string"},
                                    "replacement": {"type": "string"}
                                },
                                "required": ["target", "replacement"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["path", "edits"],
                    "additionalProperties": false
                }
            }
        }),
        vec![],
    )
}

pub fn def_files_write() -> Value {
    tool_schema(
        "files_write",
        "写入文件",
        "创建或整体覆盖文本文件（上限 2 MiB），自动创建父目录，修改前留存快照。请勿用于 .docx/.pdf 等二进制文档，修改 Word 请用 files_patch_docx。",
        json!({
            "path": {"type": "string"},
            "content": {"type": "string"},
            "create_parents": {"type": "boolean", "description": "是否自动创建父目录，默认 true"}
        }),
        vec!["path", "content"],
    )
}

pub fn def_files_delete() -> Value {
    tool_schema(
        "files_delete",
        "删除文件",
        "删除工作区内的单个文件（不递归删除目录），删除前留存快照以便回滚。",
        json!({"path": {"type": "string"}}),
        vec!["path"],
    )
}

pub fn def_checkpoints_manage() -> Value {
    tool_schema(
        "checkpoints_manage",
        "变更快照管理",
        "查看或回滚文件变更快照（action=list/diff/restore）。",
        json!({
            "action": {"type": "string", "enum": ["list", "diff", "restore"]},
            "id": {"type": "string", "description": "快照 ID（diff/restore 必填）"},
            "force": {"type": "boolean", "description": "restore 时若文件在 AI 改动后又被改过会返回冲突；确认覆盖用户改动时才设为 true"},
            "limit": {"type": "integer", "minimum": 1, "maximum": 50}
        }),
        vec!["action"],
    )
}

// ---------------- 实现 ----------------

pub async fn workspace_info(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let max_depth = u64_arg(args, "max_depth", 2).clamp(1, 6) as usize;
    let max_entries = u64_arg(args, "max_entries", 60).clamp(10, 200) as usize;
    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let root_clone = root.clone();
    let tree = tokio::task::spawn_blocking(move || {
        let _p = permit;
        let mut entries: Vec<String> = Vec::new();
        let mut truncated = false;
        'outer: for result in build_walker(&root_clone).max_depth(Some(max_depth)).build() {
            let Ok(entry) = result else { continue };
            if entry.depth() == 0 {
                continue;
            }
            let rel = rel_display(&root_clone, entry.path());
            if crate::security::is_sensitive_rel_path(Path::new(&rel)) {
                continue;
            }
            if entries.len() >= max_entries {
                truncated = true;
                break 'outer;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            entries.push(if is_dir { format!("{rel}/") } else { rel });
        }
        (entries, truncated)
    })
    .await
    .map_err(|e| e.to_string())?;

    let git = git_summary(&root).await;
    ok(json!({
        "workspace": root.display().to_string(),
        "security_profile": ctx.profile.as_str(),
        "writes_paused": ctx.writes_paused,
        "tool_count": ctx.profile.tool_count(),
        "tree": tree.0,
        "tree_truncated": tree.1,
        "git": git,
    }))
}

async fn git_summary(root: &Path) -> Value {
    let mut branch_cmd = tokio::process::Command::new("git");
    branch_cmd
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(root);
    let mut status_cmd = tokio::process::Command::new("git");
    status_cmd.args(["status", "--porcelain"]).current_dir(root);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        branch_cmd.creation_flags(CREATE_NO_WINDOW);
        status_cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let branch = branch_cmd.output().await;
    let status = status_cmd.output().await;
    match (branch, status) {
        (Ok(b), Ok(s)) if b.status.success() => {
            let branch_name = String::from_utf8_lossy(&b.stdout).trim().to_string();
            let dirty = String::from_utf8_lossy(&s.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count();
            json!({"available": true, "branch": branch_name, "changed_files": dirty})
        }
        _ => json!({"available": false}),
    }
}

pub async fn files_list(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").unwrap_or_default();
    let limit = u64_arg(args, "limit", 200).clamp(1, 500) as usize;
    let target = resolve_workspace_path(&root, &rel, false).map_err(|e| e.to_string())?;
    if !target.is_dir() {
        return Err(format!("{} 不是目录", rel));
    }
    let mut items = Vec::new();
    for entry in std::fs::read_dir(&target).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel_child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{}/{}", rel.trim_end_matches('/'), name)
        };
        if crate::security::is_sensitive_rel_path(Path::new(&rel_child)) {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        items.push(json!({
            "name": name,
            "type": if meta.is_dir() { "dir" } else { "file" },
            "size": meta.len(),
            "modified": meta.modified().ok().and_then(|t| {
                t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
            }).unwrap_or(0),
        }));
        if items.len() >= limit {
            break;
        }
    }
    items.sort_by(|a, b| {
        let ad = a.get("type").and_then(|v| v.as_str()) == Some("dir");
        let bd = b.get("type").and_then(|v| v.as_str()) == Some("dir");
        bd.cmp(&ad).then_with(|| {
            a.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
        })
    });
    ok(json!({"path": rel, "count": items.len(), "entries": items}))
}

/**
 * 把 glob 主体转为正则源串（无锚点）。
 *
 * 支持 `*`、`**`、`?`、单层花括号展开 `{a,b}` 与字符类 `[0-9]` / `[!a]`。
 * 花括号只能出现在顶层（不允许嵌套，分支内部 `{` 按字面量处理），
 * 不闭合的花括号/字符类同样退回字面量转义，避免生成病态正则。
 */
fn glob_body_to_regex(chars: &[char], allow_brace: bool) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                if i + 1 < chars.len() && chars[i + 1] == '*' {
                    out.push_str(".*");
                    i += 2;
                    if i < chars.len() && chars[i] == '/' {
                        i += 1;
                    }
                    continue;
                }
                out.push_str("[^/]*");
            }
            '?' => out.push_str("[^/]"),
            '[' => match chars[i + 1..].iter().position(|c| *c == ']') {
                Some(offset) if offset > 0 => {
                    let body: String = chars[i + 1..i + 1 + offset].iter().collect();
                    out.push('[');
                    if let Some(rest) = body.strip_prefix('!') {
                        out.push('^');
                        out.push_str(&escape_char_class(rest));
                    } else {
                        out.push_str(&escape_char_class(&body));
                    }
                    out.push(']');
                    i += offset + 2;
                    continue;
                }
                _ => out.push_str("\\["),
            },
            '{' if allow_brace => match chars[i + 1..].iter().position(|c| *c == '}') {
                Some(offset) if offset > 0 => {
                    let body: Vec<char> = chars[i + 1..i + 1 + offset].to_vec();
                    let branches: Vec<&[char]> = body
                        .split(|c| *c == ',')
                        .filter(|b| !b.is_empty())
                        .collect();
                    if branches.len() > 1 {
                        out.push_str("(?:");
                        for (idx, branch) in branches.iter().enumerate() {
                            if idx > 0 {
                                out.push('|');
                            }
                            out.push_str(&glob_body_to_regex(branch, false));
                        }
                        out.push(')');
                        i += offset + 2;
                        continue;
                    }
                    out.push_str("\\{");
                }
                _ => out.push_str("\\{"),
            },
            '.' | '+' | '(' | ')' | '|' | '^' | '$' | ']' | '{' | '}' | '\\' => {
                out.push('\\');
                out.push(chars[i]);
            }
            other => out.push(other),
        }
        i += 1;
    }
    out
}

/// 字符类内容转义：只保留范围语义，避免 `\` 与 `]` 破坏正则。
fn escape_char_class(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '\\' | ']' | '^' => {
                out.push('\\');
                out.push(c);
            }
            other => out.push(other),
        }
    }
    out
}

fn glob_to_regex(pattern: &str) -> Result<regex::Regex, String> {
    let chars: Vec<char> = pattern.chars().collect();
    let body = glob_body_to_regex(&chars, true);
    regex::Regex::new(&format!("^(?:{body})$")).map_err(|e| e.to_string())
}

pub async fn files_glob(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let pattern = str_arg(args, "pattern").ok_or("缺少 pattern")?;
    let max_results = u64_arg(args, "max_results", 100).clamp(1, MAX_GLOB_RESULTS as u64) as usize;
    let matcher = glob_to_regex(&pattern)?;
    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let results = tokio::task::spawn_blocking(move || {
        let _p = permit;
        let mut hits = Vec::new();
        for result in build_walker(&root).build() {
            let Ok(entry) = result else { continue };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let rel = rel_display(&root, entry.path());
            if crate::security::is_sensitive_rel_path(Path::new(&rel)) {
                continue;
            }
            if matcher.is_match(&rel) {
                hits.push(rel);
                if hits.len() >= max_results {
                    break;
                }
            }
        }
        hits
    })
    .await
    .map_err(|e| e.to_string())?;
    ok(json!({"pattern": pattern, "count": results.len(), "files": results}))
}

pub async fn files_search(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let pattern = str_arg(args, "pattern").ok_or("缺少 pattern")?;
    let sub = str_arg(args, "path").unwrap_or_default();
    let glob = str_arg(args, "glob");
    let case_sensitive = bool_arg(args, "case_sensitive", false);
    let context_lines = u64_arg(args, "context_lines", 0).clamp(0, 3) as usize;
    let output_mode = str_arg(args, "output_mode").unwrap_or_else(|| "content".into());
    let max_results = u64_arg(args, "max_results", 30).clamp(1, MAX_SEARCH_RESULTS as u64) as usize;

    let base = resolve_workspace_path(&root, &sub, false).map_err(|e| e.to_string())?;
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());
    let regex_src = if case_sensitive {
        pattern.clone()
    } else {
        format!("(?i){pattern}")
    };
    let re = regex::Regex::new(&regex_src).map_err(|e| format!("正则语法错误: {e}"))?;
    let glob_re = match &glob {
        Some(g) => Some(glob_to_regex(g)?),
        None => None,
    };

    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let (mut payload, _total_matches, budget_exhausted) =
        tokio::task::spawn_blocking(move || {
        let _p = permit;
        let mut hits: Vec<Value> = Vec::new();
        let mut total_matches = 0usize;
        let mut files_with_matches: Vec<String> = Vec::new();
        let mut emitted_chars = 0usize;
        let mut budget_exhausted = false;
        'outer: for result in build_walker(&base).build() {
            let Ok(entry) = result else { continue };
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let rel = entry
                .path()
                .strip_prefix(&canon_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| rel_display(&base, entry.path()));
            if crate::security::is_sensitive_rel_path(Path::new(&rel)) {
                continue;
            }
            if let Some(gr) = &glob_re {
                if !gr.is_match(&rel) {
                    continue;
                }
            }
            let Ok(meta) = entry.metadata() else { continue };
            if meta.len() > MAX_READ_BYTES {
                continue;
            }
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let lines: Vec<&str> = text.lines().collect();
            let mut local = 0usize;
            for (idx, line) in lines.iter().enumerate() {
                if re.is_match(line) {
                    local += 1;
                    total_matches += 1;
                    if output_mode == "content" && hits.len() < max_results {
                        let start = idx.saturating_sub(context_lines);
                        let end = (idx + context_lines + 1).min(lines.len());
                        // 默认零上下文时只回 text；需要上下文时只回 context，避免同一行重复两次占额度。
                        let hit = if context_lines == 0 {
                            json!({
                                "path": rel,
                                "line": idx + 1,
                                "text": redact_secrets(&truncate_chars(line, MAX_SEARCH_LINE_CHARS)),
                            })
                        } else {
                            let snippet = lines[start..end]
                                .iter()
                                .enumerate()
                                .map(|(i, l)| {
                                    format!(
                                        "{}: {}",
                                        start + i + 1,
                                        redact_secrets(&truncate_chars(l, MAX_SEARCH_LINE_CHARS))
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            json!({"path": rel, "line": idx + 1, "context": snippet})
                        };
                        emitted_chars += hit.to_string().chars().count();
                        hits.push(hit);
                        if emitted_chars >= MAX_SEARCH_TOTAL_CHARS {
                            budget_exhausted = true;
                            break 'outer;
                        }
                    }
                    if hits.len() >= max_results && output_mode == "content" {
                        // 继续统计 count 模式无意义，直接结束
                        break 'outer;
                    }
                }
            }
            if local > 0 && !files_with_matches.contains(&rel) {
                files_with_matches.push(rel.clone());
            }
            if output_mode == "files_with_matches" && files_with_matches.len() >= max_results {
                break;
            }
            if output_mode == "count" && files_with_matches.len() >= max_results {
                break;
            }
        }
        let summary = match output_mode.as_str() {
            "files_with_matches" => json!({"mode": "files_with_matches", "files": files_with_matches}),
            "count" => json!({"mode": "count", "total_matches": total_matches, "files": files_with_matches.len()}),
            _ => json!({"mode": "content", "hits": hits}),
        };
        (summary, total_matches, budget_exhausted)
    })
    .await
    .map_err(|e| e.to_string())?;

    let truncated = budget_exhausted || hits_truncated(&payload, max_results);
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("pattern".into(), json!(pattern));
        obj.insert("truncated".into(), json!(truncated));
    }
    ok(payload)
}

fn hits_truncated(payload: &Value, max_results: usize) -> bool {
    payload
        .get("hits")
        .and_then(|h| h.as_array())
        .map(|a| a.len() >= max_results)
        .unwrap_or(false)
}

/// 按字符数截断（不切断 UTF-8），超长时追加 `...`。
fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let total = raw.chars().count();
    if total <= max_chars {
        return raw.to_string();
    }
    let mut out: String = raw.chars().take(max_chars).collect();
    out.push_str("...");
    out
}

pub async fn files_read(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();

    // 批量模式：一次读多个文件切片，共享行/字符预算，逐项错误隔离。
    if let Some(items) = args.get("files").and_then(|v| v.as_array()) {
        if items.is_empty() {
            return Err("files 不能为空".into());
        }
        if items.len() > MAX_BATCH_READ_FILES {
            return Err(format!(
                "files 最多 {MAX_BATCH_READ_FILES} 个文件（当前 {} 个）",
                items.len()
            ));
        }
        let default_line_numbers = bool_arg(args, "line_numbers", true);
        let jobs: Vec<(String, usize, usize, bool)> = items
            .iter()
            .map(|item| {
                let rel = item
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .ok_or("files[i].path 缺失")?;
                let start = u64_arg(item, "start_line", 1).max(1) as usize;
                let req_end = u64_arg(
                    item,
                    "end_line",
                    (start + DEFAULT_BATCH_ITEM_LINES - 1) as u64,
                ) as usize;
                let line_numbers = bool_arg(item, "line_numbers", default_line_numbers);
                Ok((rel, start, req_end, line_numbers))
            })
            .collect::<Result<_, String>>()?;

        let permit = ctx
            .io_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        let results = tokio::task::spawn_blocking(move || {
            let _p = permit;
            let mut results: Vec<Value> = Vec::new();
            let mut remaining_lines = MAX_BATCH_READ_LINES;
            let mut remaining_chars = MAX_BATCH_READ_CHARS;
            for (rel, start, req_end, line_numbers) in jobs {
                if remaining_lines == 0 || remaining_chars == 0 {
                    results.push(
                        json!({"ok": false, "path": rel, "error": "批量行数/字符预算已用尽"}),
                    );
                    continue;
                }
                match read_file_slice(
                    &root,
                    &rel,
                    start,
                    req_end,
                    (remaining_lines).min(MAX_READ_LINES),
                    remaining_chars.min(DEFAULT_READ_MAX_CHARS),
                    line_numbers,
                ) {
                    Ok(slice) => {
                        let consumed_lines = slice.returned_lines;
                        let consumed_chars = slice.content.chars().count();
                        remaining_lines = remaining_lines.saturating_sub(consumed_lines.max(1));
                        remaining_chars = remaining_chars.saturating_sub(consumed_chars);
                        let mut obj = slice.json;
                        if let Some(map) = obj.as_object_mut() {
                            map.insert("ok".into(), json!(true));
                        }
                        results.push(obj);
                    }
                    Err(msg) => {
                        results.push(json!({"ok": false, "path": rel, "error": msg}));
                    }
                }
            }
            results
        })
        .await
        .map_err(|e| e.to_string())?;
        return ok(json!({"count": results.len(), "files": results}));
    }

    let rel = str_arg(args, "path").ok_or("缺少 path（或使用 files 批量模式）")?;
    let start = u64_arg(args, "start_line", 1).max(1) as usize;
    let req_end = u64_arg(args, "end_line", (start + DEFAULT_READ_LINES - 1) as u64) as usize;
    let line_numbers = bool_arg(args, "line_numbers", true);
    let max_chars = u64_arg(args, "max_chars", DEFAULT_READ_MAX_CHARS as u64)
        .clamp(500, MAX_READ_MAX_CHARS as u64) as usize;
    let slice = read_file_slice(
        &root,
        &rel,
        start,
        req_end,
        MAX_READ_LINES,
        max_chars,
        line_numbers,
    )?;
    ok(slice.json)
}

struct ReadSlice {
    json: Value,
    returned_lines: usize,
    content: String,
}

/// 读取文件某个行区间，带行数与字符预算、紧凑行号前缀与字符串截断。
fn read_file_slice(
    root: &Path,
    rel: &str,
    start: usize,
    req_end: usize,
    max_lines: usize,
    max_chars: usize,
    line_numbers: bool,
) -> Result<ReadSlice, String> {
    let target = resolve_workspace_path(root, rel, false).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err(format!("{rel} 不是文本文件"));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(format!("文件过大（{} 字节），上限 2 MiB", meta.len()));
    }
    let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "文件不是 UTF-8 文本".to_string())?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return Ok(ReadSlice {
            json: json!({
                "path": rel,
                "total_lines": 0,
                "start_line": 0,
                "end_line": 0,
                "truncated": false,
                "content": "",
            }),
            returned_lines: 0,
            content: String::new(),
        });
    }
    let start = start.max(1);
    // 先 clamp 到 [start, start + max_lines - 1]，再 clamp 到文件末尾。
    let end = req_end
        .max(start)
        .min(start.saturating_add(max_lines.saturating_sub(1)));
    let end = end.min(total);
    let start = start.min(end);
    let slice = &lines[start.saturating_sub(1)..end];

    let mut body = String::new();
    let mut used_chars = 0usize;
    let mut actual_end = start.saturating_sub(1);
    let mut char_truncated = false;
    let mut returned_lines = 0usize;
    for (i, line) in slice.iter().enumerate() {
        let line_no = start + i;
        let rendered = if line_numbers {
            format!("{line_no}: {line}")
        } else {
            line.to_string()
        };
        let cost = rendered.chars().count() + usize::from(!body.is_empty());
        if used_chars + cost > max_chars && !body.is_empty() {
            char_truncated = true;
            break;
        }
        if !body.is_empty() {
            body.push('\n');
            used_chars += 1;
        }
        if used_chars + rendered.chars().count() > max_chars {
            // 首行本身就超预算：按字符安全截断，保留可读开头
            body.push_str(&truncate_chars(
                &rendered,
                max_chars.saturating_sub(used_chars),
            ));
            char_truncated = true;
            actual_end = line_no;
            returned_lines += 1;
            break;
        }
        body.push_str(&rendered);
        used_chars += rendered.chars().count();
        actual_end = line_no;
        returned_lines += 1;
    }
    if body.is_empty() {
        actual_end = end;
    }

    let has_more = actual_end < total || char_truncated;
    let content = redact_secrets(&body);
    let mut payload = json!({
        "path": rel,
        "total_lines": total,
        "start_line": start.min(total),
        "end_line": actual_end,
        "truncated": has_more,
        "content": content,
    });
    if let Some(map) = payload.as_object_mut() {
        if actual_end < total {
            map.insert("next_start_line".into(), json!(actual_end + 1));
        }
    }
    Ok(ReadSlice {
        json: payload,
        returned_lines,
        content,
    })
}

// ---------------- 文件大纲 ----------------

pub async fn files_outline(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let max_symbols = u64_arg(args, "max_symbols", DEFAULT_OUTLINE_MAX_SYMBOLS as u64)
        .clamp(1, MAX_OUTLINE_SYMBOLS as u64) as usize;

    let targets: Vec<String> = if let Some(paths) = args.get("paths").and_then(|v| v.as_array()) {
        if paths.is_empty() {
            return Err("paths 不能为空".into());
        }
        if paths.len() > MAX_OUTLINE_FILES {
            return Err(format!(
                "paths 最多 {MAX_OUTLINE_FILES} 个文件（当前 {} 个）",
                paths.len()
            ));
        }
        paths
            .iter()
            .map(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .ok_or_else(|| "paths[i] 必须是字符串".to_string())
            })
            .collect::<Result<_, String>>()?
    } else {
        vec![str_arg(args, "path").ok_or("缺少 path（或使用 paths 批量模式）")?]
    };

    let permit = ctx
        .io_semaphore
        .clone()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    let results = tokio::task::spawn_blocking(move || {
        let _p = permit;
        let mut results: Vec<Value> = Vec::new();
        for rel in targets {
            let outcome = resolve_workspace_path(&root, &rel, false).and_then(|target| {
                let meta = std::fs::metadata(&target)
                    .map_err(|e| crate::security::PathError::Escape(format!("{rel}: {e}")))?;
                if !meta.is_file() {
                    return Err(crate::security::PathError::Escape(format!(
                        "{rel} 不是文件"
                    )));
                }
                if meta.len() > MAX_READ_BYTES {
                    return Err(crate::security::PathError::Escape(format!(
                        "{rel}: 文件过大（{} 字节），上限 2 MiB",
                        meta.len()
                    )));
                }
                Ok(target)
            });
            let target = match outcome {
                Ok(t) => t,
                Err(e) => {
                    results.push(json!({"ok": false, "path": rel, "error": e.to_string()}));
                    continue;
                }
            };
            let Ok(bytes) = std::fs::read(&target) else {
                results.push(json!({"ok": false, "path": rel, "error": "读取失败"}));
                continue;
            };
            let Ok(text) = String::from_utf8(bytes) else {
                results.push(json!({"ok": false, "path": rel, "error": "文件不是 UTF-8 文本"}));
                continue;
            };
            let total_lines = text.lines().count();
            let (outline, truncated) = extract_outline_lines(&target, &text, max_symbols);
            results.push(json!({
                "ok": true,
                "path": rel,
                "total_lines": total_lines,
                "count": outline.len(),
                "truncated": truncated,
                "outline": outline,
            }));
        }
        results
    })
    .await
    .map_err(|e| e.to_string())?;

    if args.get("paths").is_some() {
        return ok(json!({"count": results.len(), "files": results}));
    }
    let mut single = results.into_iter().next().unwrap_or(Value::Null);
    if single.get("ok").and_then(|v| v.as_bool()) != Some(true) {
        let msg = single
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("大纲提取失败")
            .to_string();
        return Err(msg);
    }
    if let Some(map) = single.as_object_mut() {
        map.remove("ok");
    }
    ok(single)
}

/// 根据扩展名提取文件大纲（符号 + 精确行号），不返回正文。
pub(crate) fn extract_outline_lines(
    path: &Path,
    text: &str,
    max_symbols: usize,
) -> (Vec<String>, bool) {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let mut items: Vec<String> = Vec::new();
    let mut truncated = false;
    let mut fence: Option<&'static str> = None;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw.trim_start();
        let indent = raw.len() - trimmed.len();

        // Markdown 围栏代码块内部不作为结构
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = if trimmed.starts_with("```") {
                "```"
            } else {
                "~~~"
            };
            fence = match fence {
                Some(open) if open == marker => None,
                None => Some(marker),
                other => other,
            };
            continue;
        }
        if fence.is_some() {
            continue;
        }

        let is_marker = match ext.as_str() {
            "md" | "mdx" | "markdown" => is_markdown_heading(trimmed),
            "rs" => is_rust_decl(trimmed),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "vue" | "svelte" => is_js_decl(trimmed),
            "py" | "pyi" => is_python_decl(trimmed),
            "go" => trimmed.starts_with("func ") || trimmed.starts_with("type "),
            "java" | "kt" | "kts" | "cs" | "scala" | "swift" => is_class_like_decl(trimmed),
            "toml" | "ini" | "cfg" => trimmed.starts_with('[') && trimmed.contains(']'),
            "yaml" | "yml" => indent == 0 && yaml_top_key(trimmed),
            "json" => json_top_key(trimmed),
            _ => {
                is_markdown_heading(trimmed)
                    || is_python_decl(trimmed)
                    || is_js_decl(trimmed)
                    || is_rust_decl(trimmed)
            }
        };
        if !is_marker {
            continue;
        }
        if items.len() >= max_symbols {
            truncated = true;
            break;
        }
        let display = truncate_chars(trimmed, MAX_OUTLINE_LINE_CHARS);
        items.push(redact_secrets(&format!("L{line_no}: {display}")));
    }
    (items, truncated)
}

fn is_markdown_heading(trimmed: &str) -> bool {
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes) && trimmed.chars().nth(hashes).is_some_and(|c| c == ' ')
}

fn is_rust_decl(trimmed: &str) -> bool {
    let mut rest = trimmed;
    loop {
        let next = [
            "pub(crate) ",
            "pub(super) ",
            "pub ",
            "async ",
            "unsafe ",
            "const ",
            "default ",
            "extern ",
            "\"C\" ",
        ]
        .iter()
        .find_map(|p| rest.strip_prefix(p));
        match next {
            Some(r) => rest = r.trim_start(),
            None => break,
        }
    }
    [
        "mod ",
        "struct ",
        "enum ",
        "trait ",
        "impl ",
        "impl<",
        "fn ",
        "type ",
        "macro_rules!",
    ]
    .iter()
    .any(|kw| rest.starts_with(kw))
}

fn is_js_decl(trimmed: &str) -> bool {
    let rest = trimmed
        .strip_prefix("export ")
        .unwrap_or(trimmed)
        .trim_start();
    let rest = [
        "default ",
        "async ",
        "abstract ",
        "declare ",
        "const ",
        "let ",
        "var ",
    ]
    .iter()
    .find_map(|p| rest.strip_prefix(p))
    .unwrap_or(rest)
    .trim_start();
    let looks_decl = [
        "class ",
        "interface ",
        "type ",
        "enum ",
        "function ",
        "namespace ",
    ]
    .iter()
    .any(|kw| rest.starts_with(kw));
    // 顶层 `const X = ...` / `X: ... = ...` 之类的导出常量也记录
    let export_const = trimmed.starts_with("export const ")
        || trimmed.starts_with("export let ")
        || trimmed.starts_with("export var ");
    looks_decl || export_const
}

fn is_python_decl(trimmed: &str) -> bool {
    let rest = trimmed
        .strip_prefix("async ")
        .unwrap_or(trimmed)
        .trim_start();
    rest.starts_with("def ") || rest.starts_with("class ")
}

fn is_class_like_decl(trimmed: &str) -> bool {
    let mut rest = trimmed;
    loop {
        let next = [
            "public ",
            "private ",
            "protected ",
            "internal ",
            "static ",
            "final ",
            "abstract ",
            "open ",
            "data ",
            "sealed ",
            "override ",
            "suspend ",
            "export ",
            "default ",
        ]
        .iter()
        .find_map(|p| rest.strip_prefix(p));
        match next {
            Some(r) => rest = r.trim_start(),
            None => break,
        }
    }
    [
        "class ",
        "interface ",
        "enum ",
        "record ",
        "struct ",
        "object ",
        "trait ",
        "func ",
        "fun ",
    ]
    .iter()
    .any(|kw| rest.starts_with(kw))
}

fn yaml_top_key(trimmed: &str) -> bool {
    if trimmed.starts_with('-') || trimmed.starts_with('#') {
        return false;
    }
    match trimmed.find(':') {
        Some(pos) if pos > 0 => !trimmed[..pos].contains(' '),
        _ => false,
    }
}

fn json_top_key(trimmed: &str) -> bool {
    trimmed.starts_with("\"") && trimmed[1..].contains("\":")
}

fn detect_newline(raw: &[u8]) -> &'static str {
    if raw.windows(2).any(|w| w == b"\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// 文件指纹：用于写入前 compare-and-swap，避免覆盖外部进程的新修改。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileFingerprint {
    pub size: u64,
    pub mtime_nanos: Option<u128>,
    pub sha256: String,
}

/// 计算文件当前指纹（size + mtime + sha256）。
pub(crate) fn compute_fingerprint(path: &Path) -> Result<FileFingerprint, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|e| format!("{}: 读取文件属性失败: {e}", path.display()))?;
    let mtime_nanos = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok().map(|d| d.as_nanos()));
    let bytes =
        std::fs::read(path).map_err(|e| format!("{}: 读取文件内容失败: {e}", path.display()))?;
    let digest = Sha256::digest(&bytes);
    Ok(FileFingerprint {
        size: metadata.len(),
        mtime_nanos,
        sha256: hex::encode(digest),
    })
}

/// 单个文件的预检结果（尚未写盘）。
struct PreparedPatch {
    rel: String,
    target: PathBuf,
    final_text: String,
    edits: usize,
    fingerprint: FileFingerprint,
}

/// 预检阶段读取到的原文件（保存内容以便提交失败时恢复旧实体）。
struct StagedPatch {
    tmp_path: PathBuf,
}

fn cleanup_staged(staged: &[StagedPatch]) {
    for item in staged {
        let _ = std::fs::remove_file(&item.tmp_path);
    }
}

/// 阶段一：为全部目标预写同目录临时文件（不触碰任何原文件）。
fn stage_prepared_patches(prepared: &[PreparedPatch]) -> Result<Vec<StagedPatch>, String> {
    let mut staged: Vec<StagedPatch> = Vec::with_capacity(prepared.len());
    for p in prepared {
        let parent = p
            .target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let file_name = p
            .target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let tmp_path = parent.join(format!(
            ".am-patch-{}-{}.tmp",
            file_name,
            uuid::Uuid::new_v4().simple()
        ));
        let write_res = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(p.final_text.as_bytes())?;
            file.sync_all()
        })();
        match write_res {
            Ok(()) => staged.push(StagedPatch { tmp_path }),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp_path);
                cleanup_staged(&staged);
                return Err(format!("预写 {} 临时文件失败: {e}", p.rel));
            }
        }
    }
    Ok(staged)
}

/// 阶段二：对全部目标做全量 CAS 指纹复核，任一变化即整体中止。
fn verify_fingerprints(prepared: &[PreparedPatch]) -> Result<(), String> {
    for p in prepared {
        let current = compute_fingerprint(&p.target)?;
        if current != p.fingerprint {
            return Err(format!(
                "{}: 预检后文件已被外部修改（size/mtime/sha256 变化），已中止写入以免覆盖新内容；请重新读取后再提交",
                p.rel
            ));
        }
    }
    Ok(())
}

/// 纯内存预检：解析路径、读取原文、校验全部 target 唯一命中，并演练生成最终文本。
fn prepare_patch(root: &Path, rel: &str, edits: &[Value]) -> Result<PreparedPatch, String> {
    if edits.is_empty() {
        return Err(format!("{rel}: edits 不能为空"));
    }
    let target = resolve_workspace_path(root, rel, true).map_err(|e| e.to_string())?;
    let fingerprint = compute_fingerprint(&target).map_err(|e| format!("{rel}: 读取失败: {e}"))?;
    let original_bytes = std::fs::read(&target).map_err(|e| format!("{rel}: 读取失败: {e}"))?;
    let newline = detect_newline(&original_bytes);
    let mut text =
        String::from_utf8(original_bytes).map_err(|_| format!("{rel}: 文件不是 UTF-8 文本"))?;
    let had_bom = text.starts_with('\u{feff}');
    if had_bom {
        text = text.trim_start_matches('\u{feff}').to_string();
    }
    for (idx, edit) in edits.iter().enumerate() {
        let target_text = edit.get("target").and_then(|v| v.as_str()).unwrap_or("");
        let replacement = edit
            .get("replacement")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if target_text.is_empty() {
            return Err(format!("{rel}: 第 {} 条 edit 的 target 为空", idx + 1));
        }
        let occurrences = text.matches(target_text).count();
        if occurrences != 1 {
            return Err(format!(
                "{rel}: 第 {} 条 edit 的 target 出现 {occurrences} 次（必须恰好 1 次）",
                idx + 1
            ));
        }
        text = text.replacen(target_text, replacement, 1);
    }
    let normalized = if newline == "\r\n" {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.replace("\r\n", "\n")
    };
    let final_text = if had_bom {
        format!("\u{feff}{normalized}")
    } else {
        normalized
    };
    Ok(PreparedPatch {
        rel: rel.to_string(),
        target,
        final_text,
        edits: edits.len(),
        fingerprint,
    })
}

/// 阶段二：先 staging 再全量 CAS 复核，最后逐个建快照、再复核指纹并提交；
/// 任一文件失败时清理剩余临时文件，并逆序回滚已成功写入的文件。
fn commit_prepared_patches(
    checkpoints: &crate::checkpoint::CheckpointStore,
    root: &Path,
    prepared: &[PreparedPatch],
    writer: impl Fn(&Path, &[u8]) -> std::io::Result<()>,
) -> Result<Vec<Value>, String> {
    let staged = stage_prepared_patches(prepared)?;
    if let Err(err) = verify_fingerprints(prepared) {
        cleanup_staged(&staged);
        return Err(err);
    }

    let mut results: Vec<Value> = Vec::new();
    let mut applied: Vec<String> = Vec::new();
    let mut failure: Option<String> = None;

    for (idx, p) in prepared.iter().enumerate() {
        let outcome = compute_fingerprint(&p.target)
            .and_then(|current| {
                if current != p.fingerprint {
                    Err(format!(
                        "{}: 预检后文件已被外部修改（size/mtime/sha256 变化），已中止写入",
                        p.rel
                    ))
                } else {
                    Ok(())
                }
            })
            .and_then(|_| {
                checkpoints
                    .create(root, &p.target, &p.rel, ChangeAction::Modify)
                    .map_err(|e| e.to_string())
            })
            .and_then(|checkpoint| {
                if let Err(e) = writer(&p.target, p.final_text.as_bytes()) {
                    let _ = checkpoints.discard(&checkpoint.id);
                    return Err(format!("写入 {} 失败: {e}", p.rel));
                }
                record_after_state_best_effort(
                    checkpoints,
                    &checkpoint.id,
                    crate::checkpoint::AfterState::from_bytes(p.final_text.as_bytes()),
                );
                Ok(checkpoint)
            });

        match outcome {
            Ok(checkpoint) => {
                applied.push(checkpoint.id.clone());
                results.push(json!({
                    "path": p.rel,
                    "edits_applied": p.edits,
                    "checkpoint_id": checkpoint.id,
                    "new_size": p.final_text.len(),
                }));
                if let Some(rest) = staged.get(idx..) {
                    if let Some(current) = rest.first() {
                        let _ = std::fs::remove_file(&current.tmp_path);
                    }
                }
            }
            Err(err) => {
                cleanup_staged(&staged[idx..]);
                failure = Some(err);
                break;
            }
        }
    }

    if let Some(err) = failure {
        let mut rollback_failures: Vec<String> = Vec::new();
        for id in applied.iter().rev() {
            // 自动回滚本次刚写入的文件，无需冲突检查；回滚成功后清理快照避免残留
            match checkpoints.restore(root, id, true) {
                Ok(_) => {
                    let _ = checkpoints.discard(id);
                }
                Err(e) => rollback_failures.push(format!("{id}: {e}")),
            }
        }
        let rolled_back = applied.len() - rollback_failures.len();
        let mut msg = format!("{err}；已自动回滚 {rolled_back} 个先前已修改的文件");
        if !rollback_failures.is_empty() {
            msg.push_str(&format!(
                "，但以下快照回滚失败，请手动检查：{}",
                rollback_failures.join("; ")
            ));
        }
        return Err(msg);
    }

    Ok(results)
}

pub async fn files_patch(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    ensure_writable(ctx.profile, ctx.writes_paused).map_err(|e| e.to_string())?;
    let root = ctx.workspace_or_err()?.clone();

    // 解析入参：批量 files 模式，或单文件 path + edits 模式
    let mut jobs: Vec<(String, Vec<Value>)> = Vec::new();
    if let Some(items) = args.get("files").and_then(|v| v.as_array()) {
        if items.is_empty() {
            return Err("files 不能为空".into());
        }
        if items.len() > 10 {
            return Err("files 最多 10 个文件（避免单次改动过大）".into());
        }
        for item in items {
            let rel = item
                .get("path")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .ok_or("files[i].path 缺失")?;
            let edits = item
                .get("edits")
                .and_then(|v| v.as_array())
                .ok_or("files[i].edits 缺失")?
                .clone();
            jobs.push((rel, edits));
        }
    } else {
        let rel = str_arg(args, "path").ok_or("缺少 path（或使用 files 批量模式）")?;
        let edits = args
            .get("edits")
            .and_then(|v| v.as_array())
            .ok_or("缺少 edits 数组")?
            .clone();
        jobs.push((rel, edits));
    }

    // 阶段一：纯内存预检（不写盘、不建快照），并拒绝重复路径
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut prepared: Vec<PreparedPatch> = Vec::new();
    for (rel, edits) in &jobs {
        let patch = prepare_patch(&root, rel, edits)?;
        if !seen.insert(patch.target.clone()) {
            return Err(format!(
                "files 中存在重复路径: {rel}（同一路径只能出现一次，请合并为同一条 edits）"
            ));
        }
        prepared.push(patch);
    }

    // 阶段二：全部预检通过后才依次落盘；任一写入失败自动回滚已改文件
    let results = commit_prepared_patches(&ctx.checkpoints, &root, &prepared, atomic_write)?;

    if results.len() == 1 {
        return ok(results.into_iter().next().unwrap_or(Value::Null));
    }
    ok(json!({"files_updated": results.len(), "results": results}))
}

pub async fn files_write(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    ensure_writable(ctx.profile, ctx.writes_paused).map_err(|e| e.to_string())?;
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or("缺少 content")?
        .to_string();
    if content.len() > MAX_WRITE_BYTES {
        return Err(format!("内容过大（{} 字节），上限 2 MiB", content.len()));
    }
    let create_parents = bool_arg(args, "create_parents", true);
    let target = resolve_workspace_path(&root, &rel, true).map_err(|e| e.to_string())?;
    let existed = target.exists();
    if create_parents {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let action = if existed {
        ChangeAction::Modify
    } else {
        ChangeAction::Create
    };
    let checkpoint = ctx
        .checkpoints
        .create(&root, &target, &rel, action)
        .map_err(|e| e.to_string())?;
    if let Err(e) = atomic_write(&target, content.as_bytes()) {
        let _ = ctx.checkpoints.discard(&checkpoint.id);
        return Err(e.to_string());
    }
    record_after_state_best_effort(
        &ctx.checkpoints,
        &checkpoint.id,
        crate::checkpoint::AfterState::from_bytes(content.as_bytes()),
    );
    ok(json!({
        "path": rel,
        "bytes_written": content.len(),
        "created": !existed,
        "checkpoint_id": checkpoint.id,
    }))
}

pub async fn files_delete(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    ensure_writable(ctx.profile, ctx.writes_paused).map_err(|e| e.to_string())?;
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let target = resolve_workspace_path(&root, &rel, true).map_err(|e| e.to_string())?;
    if target.is_dir() {
        return Err("files_delete 只能删除单个文件，不支持递归删除目录".into());
    }
    let checkpoint = ctx
        .checkpoints
        .create(&root, &target, &rel, ChangeAction::Delete)
        .map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::remove_file(&target) {
        let _ = ctx.checkpoints.discard(&checkpoint.id);
        return Err(e.to_string());
    }
    record_after_state_best_effort(
        &ctx.checkpoints,
        &checkpoint.id,
        crate::checkpoint::AfterState::Absent,
    );
    ok(json!({"path": rel, "deleted": true, "checkpoint_id": checkpoint.id}))
}

/// 写入/删除后记录改完后的状态；失败只记日志（该快照还原时退化为不做冲突检查）。
pub(crate) fn record_after_state_best_effort(
    checkpoints: &crate::checkpoint::CheckpointStore,
    id: &str,
    state: crate::checkpoint::AfterState,
) {
    if let Err(e) = checkpoints.record_after_state(id, state) {
        tracing::warn!("记录快照 {id} 改动后哈希失败: {e}");
    }
}

pub async fn checkpoints_manage(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let action = str_arg(args, "action").unwrap_or_else(|| "list".into());
    match action.as_str() {
        "list" => {
            let limit = u64_arg(args, "limit", 20).clamp(1, 50) as usize;
            let items = ctx
                .checkpoints
                .list(Some(&root), limit)
                .map_err(|e| e.to_string())?;
            ok(json!({"checkpoints": items}))
        }
        "diff" => {
            let id = str_arg(args, "id").ok_or("缺少 id")?;
            let diff = ctx
                .checkpoints
                .diff(&root, &id)
                .map_err(|e| e.to_string())?;
            ok(json!(diff))
        }
        "restore" => {
            ensure_writable(ctx.profile, ctx.writes_paused).map_err(|e| e.to_string())?;
            let id = str_arg(args, "id").ok_or("缺少 id")?;
            let force = bool_arg(args, "force", false);
            let meta = ctx
                .checkpoints
                .restore(&root, &id, force)
                .map_err(|e| match e {
                    crate::state::BridgeError::RestoreConflict(c) => json!({
                        "error": "restore_conflict",
                        "message": c.to_string(),
                        "conflicts": [*c],
                        "hint": "先向用户确认是否覆盖其手动改动；确认后带 force=true 重试",
                    })
                    .to_string(),
                    other => other.to_string(),
                })?;
            ok(json!({"restored": true, "id": meta.id, "path": meta.rel_path}))
        }
        other => Err(format!("不支持的 action: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(dir: &Path, name: &str, text: &str) -> PreparedPatch {
        let target = dir.join(name);
        if !target.exists() {
            std::fs::write(&target, "original").unwrap();
        }
        let fingerprint = compute_fingerprint(&target).unwrap();
        PreparedPatch {
            rel: name.to_string(),
            target,
            final_text: text.to_string(),
            edits: 1,
            fingerprint,
        }
    }

    #[test]
    fn commit_prepared_patches_rejects_overwritten_file_after_precheck() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::checkpoint::CheckpointStore::open(&dir.path().join("data")).unwrap();

        let batch = vec![
            prepared(&root, "a.txt", "a-new"),
            prepared(&root, "b.txt", "b-new"),
        ];

        // 模拟用户在编辑器里刚保存了新内容
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(root.join("b.txt"), "external edit").unwrap();

        let err = commit_prepared_patches(&store, &root, &batch, atomic_write).unwrap_err();
        assert!(err.contains("已被外部修改"), "unexpected: {err}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "original"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "external edit"
        );
        assert!(store.list(Some(&root), 10).unwrap().is_empty());
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".am-patch-"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files left behind");
    }

    #[test]
    fn commit_prepared_patches_leaves_no_temp_files_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::checkpoint::CheckpointStore::open(&dir.path().join("data")).unwrap();
        let batch = vec![
            prepared(&root, "a.txt", "first-new"),
            prepared(&root, "b.txt", "second-new"),
        ];

        let err = commit_prepared_patches(&store, &root, &batch, |path, bytes| {
            if path.ends_with("b.txt") {
                return Err(std::io::Error::other("disk full"));
            }
            std::fs::write(path, bytes)
        })
        .unwrap_err();
        assert!(err.contains("写入 b.txt 失败"), "unexpected: {err}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "original"
        );
        let leftovers: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".am-patch-"))
            .collect();
        assert!(leftovers.is_empty(), "temporary files left behind");
    }

    #[test]
    fn commit_prepared_patches_rolls_back_earlier_files_on_writer_failure() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::checkpoint::CheckpointStore::open(&dir.path().join("data")).unwrap();

        let batch = vec![
            prepared(&root, "a.txt", "first-new"),
            prepared(&root, "b.txt", "second-new"),
        ];

        let err = commit_prepared_patches(&store, &root, &batch, |path, bytes| {
            if path.ends_with("b.txt") {
                return Err(std::io::Error::other("disk full"));
            }
            std::fs::write(path, bytes)
        })
        .unwrap_err();

        assert!(err.contains("写入 b.txt 失败"), "unexpected: {err}");
        assert!(err.contains("已自动回滚 1 个"), "unexpected: {err}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "original"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "original"
        );
        assert!(
            store.list(Some(&root), 10).unwrap().is_empty(),
            "写入失败与自动回滚后不应残留孤儿快照"
        );
    }

    #[test]
    fn commit_prepared_patches_writes_all_files_when_no_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::checkpoint::CheckpointStore::open(&dir.path().join("data")).unwrap();
        let batch = vec![
            prepared(&root, "a.txt", "first-new"),
            prepared(&root, "b.txt", "second-new"),
        ];

        let results = commit_prepared_patches(&store, &root, &batch, atomic_write).unwrap();

        assert_eq!(results.len(), 2);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "first-new"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "second-new"
        );
        assert_eq!(store.list(Some(&root), 10).unwrap().len(), 2);
    }

    #[test]
    fn glob_supports_brace_expansion_and_char_classes() {
        let re = glob_to_regex("**/*.{docx,pdf,png}").unwrap();
        assert!(re.is_match("docs/论文.docx"));
        assert!(re.is_match("a/b/c.pdf"));
        assert!(re.is_match("x.png"));
        assert!(!re.is_match("x.txt"));

        let re = glob_to_regex("src/**/*.{ts,tsx}").unwrap();
        assert!(re.is_match("src/a/b/c.ts"));
        assert!(re.is_match("src/c.tsx"));
        assert!(!re.is_match("lib/c.ts"));

        let re = glob_to_regex("item_[0-9].txt").unwrap();
        assert!(re.is_match("item_3.txt"));
        assert!(!re.is_match("item_x.txt"));

        let re = glob_to_regex("item_[!a].txt").unwrap();
        assert!(re.is_match("item_b.txt"));
        assert!(!re.is_match("item_a.txt"));

        // 不闭合的花括号 / 字符类只退化为字面量，不产生病态正则
        assert!(glob_to_regex("a{b").is_ok());
        assert!(glob_to_regex("a[b").is_ok());
        assert!(glob_to_regex("{}").is_ok());
    }

    #[test]
    fn outline_extracts_markdown_and_skips_fenced_code() {
        let text =
            "# 标题一\n\n```rust\n# 这是注释不是标题\nfn hidden() {}\n```\n\n## 小节\n### 三级\n";
        let (items, truncated) =
            extract_outline_lines(Path::new("notes.md"), text, DEFAULT_OUTLINE_MAX_SYMBOLS);
        assert!(!truncated);
        assert_eq!(items.len(), 3, "实际: {items:?}");
        assert!(items[0].starts_with("L1: # 标题一"));
        assert!(items[1].starts_with("L8: ## 小节"), "实际: {items:?}");
        assert!(items[2].starts_with("L9: ### 三级"), "实际: {items:?}");
    }

    #[test]
    fn outline_extracts_code_symbols_with_line_numbers() {
        let rust = "use std::io;\n\npub struct Foo {\n    a: u8,\n}\n\nimpl Foo {\n    pub async fn bar(&self) {}\n}\n\nfn baz() {}\n";
        let (items, _) = extract_outline_lines(Path::new("a.rs"), rust, 10);
        assert!(items.iter().any(|l| l.starts_with("L3: pub struct Foo")));
        assert!(items.iter().any(|l| l.starts_with("L7: impl Foo")));
        assert!(items.iter().any(|l| l.starts_with("L8: pub async fn bar")));
        assert!(items.iter().any(|l| l.starts_with("L11: fn baz")));

        let ts = "export interface A {}\nconst x = 1;\nexport const y = 2;\nclass B {}\n";
        let (items, _) = extract_outline_lines(Path::new("a.ts"), ts, 10);
        assert!(items
            .iter()
            .any(|l| l.starts_with("L1: export interface A")));
        assert!(items.iter().any(|l| l.starts_with("L3: export const y")));
        assert!(items.iter().any(|l| l.starts_with("L4: class B")));
        assert_eq!(items.len(), 3);

        let py = "import os\n\nclass Svc:\n    async def run(self):\n        pass\n";
        let (items, _) = extract_outline_lines(Path::new("a.py"), py, 10);
        assert!(items.iter().any(|l| l.starts_with("L3: class Svc")));
        assert!(items.iter().any(|l| l.starts_with("L4: async def run")));
    }

    #[test]
    fn outline_respects_symbol_budget() {
        let text: String = (1..=40).map(|i| format!("# H{i}\n")).collect();
        let (items, truncated) = extract_outline_lines(Path::new("a.md"), &text, 5);
        assert_eq!(items.len(), 5);
        assert!(truncated);
    }
}
