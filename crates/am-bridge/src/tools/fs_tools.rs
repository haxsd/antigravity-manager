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

const MAX_READ_LINES: usize = 800;
const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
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
        "按 glob 模式（如 **/*.rs、src/**/*.ts）列出匹配的文件相对路径。",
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
        "读取纯文本文件内容（单次最多 800 行，自动带行号）。",
        json!({
            "path": {"type": "string", "description": "相对工作区的文件路径"},
            "start_line": {"type": "integer", "minimum": 1, "description": "起始行（1 基，默认 1）"},
            "end_line": {"type": "integer", "minimum": 1, "description": "结束行（含，默认 start+799）"},
            "line_numbers": {"type": "boolean", "description": "是否显示行号，默认 true"}
        }),
        vec!["path"],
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

fn glob_to_regex(pattern: &str) -> Result<regex::Regex, String> {
    let mut out = String::from("^");
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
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
            '.' | '+' | '(' | ')' | '|' | '^' | '$' | '[' | ']' | '{' | '}' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            other => out.push(other),
        }
        i += 1;
    }
    out.push('$');
    regex::Regex::new(&out).map_err(|e| e.to_string())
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
    let (mut payload, _total_matches) = tokio::task::spawn_blocking(move || {
        let _p = permit;
        let mut hits: Vec<Value> = Vec::new();
        let mut total_matches = 0usize;
        let mut files_with_matches: Vec<String> = Vec::new();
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
                        let snippet = lines[start..end]
                            .iter()
                            .enumerate()
                            .map(|(i, l)| format!("{}: {}", start + i + 1, redact_secrets(l)))
                            .collect::<Vec<_>>()
                            .join("\n");
                        hits.push(json!({
                            "path": rel,
                            "line": idx + 1,
                            "text": redact_secrets(line),
                            "context": snippet,
                        }));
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
        (summary, total_matches)
    })
    .await
    .map_err(|e| e.to_string())?;

    let truncated = hits_truncated(&payload, max_results);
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

pub async fn files_read(ctx: &ToolContext, args: &Value) -> Result<ToolOutput, String> {
    let root = ctx.workspace_or_err()?.clone();
    let rel = str_arg(args, "path").ok_or("缺少 path")?;
    let start = u64_arg(args, "start_line", 1).max(1) as usize;
    let end = u64_arg(args, "end_line", (start + MAX_READ_LINES - 1) as u64) as usize;
    let line_numbers = bool_arg(args, "line_numbers", true);
    let target = resolve_workspace_path(&root, &rel, false).map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&target).map_err(|e| e.to_string())?;
    if meta.len() > MAX_READ_BYTES {
        return Err(format!("文件过大（{} 字节），上限 2 MiB", meta.len()));
    }
    let bytes = std::fs::read(&target).map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "文件不是 UTF-8 文本".to_string())?;
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if total == 0 {
        return ok(json!({
            "path": rel,
            "total_lines": 0,
            "start_line": 0,
            "end_line": 0,
            "truncated": false,
            "content": "",
        }));
    }
    let end = end.min(total);
    let start = start.min(end);
    let slice = &lines[start.saturating_sub(1)..end];
    let body = if line_numbers {
        slice
            .iter()
            .enumerate()
            .map(|(i, l)| format!("{:>6}\t{}", start + i, l))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        slice.join("\n")
    };
    ok(json!({
        "path": rel,
        "total_lines": total,
        "start_line": start,
        "end_line": end,
        "truncated": end < total,
        "content": redact_secrets(&body),
    }))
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
                writer(&p.target, p.final_text.as_bytes())
                    .map_err(|e| format!("写入 {} 失败: {e}", p.rel))?;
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
            if let Err(e) = checkpoints.restore(root, id) {
                rollback_failures.push(format!("{id}: {e}"));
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
    atomic_write(&target, content.as_bytes()).map_err(|e| e.to_string())?;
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
    std::fs::remove_file(&target).map_err(|e| e.to_string())?;
    ok(json!({"path": rel, "deleted": true, "checkpoint_id": checkpoint.id}))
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
            let meta = ctx
                .checkpoints
                .restore(&root, &id)
                .map_err(|e| e.to_string())?;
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
}
