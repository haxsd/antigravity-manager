//! 文件变更快照与回滚。
//!
//! 每次远端写入/修改/删除前，把目标文件的原始状态留存在
//! `<base_dir>/checkpoints/`，支持桌面端与 MCP 侧查看 Diff 并原子回滚。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::BridgeError;

const MAX_CHECKPOINTS: usize = 50;
const MAX_DIFF_HEAD_CHARS: usize = 24_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeAction {
    Create,
    Modify,
    Delete,
}

impl ChangeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeAction::Create => "create",
            ChangeAction::Modify => "modify",
            ChangeAction::Delete => "delete",
        }
    }
}

/// AI 改动完成后目标文件的状态，用于还原前检测用户是否又手动改过。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AfterState {
    /// 改动后文件存在，记录其 SHA-256
    Present { sha256: String },
    /// 改动后文件不存在（如 files_delete）
    Absent,
}

impl AfterState {
    /// 直接从内存字节计算 SHA-256，避免写入后再重读大文件。
    pub fn from_bytes(bytes: &[u8]) -> Self {
        AfterState::Present {
            sha256: hex::encode(Sha256::digest(bytes)),
        }
    }

    fn sha256(&self) -> Option<String> {
        match self {
            AfterState::Present { sha256 } => Some(sha256.clone()),
            AfterState::Absent => None,
        }
    }
}

/// 读取目标路径当前状态（使用 `symlink_metadata`，避免漏检删后新建的悬空符号链接）。
fn current_state(path: &Path) -> Result<AfterState, BridgeError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AfterState::Absent),
        Err(e) => return Err(e.into()),
    };
    let is_regular_file = if meta.file_type().is_symlink() {
        path.is_file()
    } else {
        meta.is_file()
    };
    if is_regular_file {
        let bytes = std::fs::read(path)?;
        Ok(AfterState::from_bytes(&bytes))
    } else {
        // 被替换成目录或悬空符号链接等非文件：视为与记录不一致
        Ok(AfterState::Present {
            sha256: "not-a-file".into(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictReason {
    /// AI 改完后文件又被修改
    Modified,
    /// AI 改完后文件被删除
    Deleted,
    /// AI 删除后文件又被重新创建
    Recreated,
}

/// 还原冲突：磁盘当前内容与 AI 改完后的记录不一致，默认拒绝静默覆盖。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreConflict {
    pub id: String,
    pub path: String,
    pub reason: ConflictReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_sha256: Option<String>,
}

impl std::fmt::Display for RestoreConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = match self.reason {
            ConflictReason::Modified => "又被修改过",
            ConflictReason::Deleted => "已被删除",
            ConflictReason::Recreated => "又被重新创建",
        };
        write!(
            f,
            "{} 在 AI 改动后{what}，为避免覆盖你的改动已拒绝还原；确认覆盖请强制还原（force）",
            self.path
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointMeta {
    pub id: String,
    pub action: ChangeAction,
    #[serde(default)]
    pub workspace_root: Option<String>,
    pub abs_path: String,
    pub rel_path: String,
    pub existed: bool,
    pub original_size: u64,
    pub created_at: i64,
    /// AI 改动完成后的文件状态；旧版快照没有该字段，还原时跳过冲突检查
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_state: Option<AfterState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointSummary {
    pub id: String,
    pub action: ChangeAction,
    pub rel_path: String,
    pub existed: bool,
    pub original_size: u64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointDiff {
    pub id: String,
    pub rel_path: String,
    pub action: ChangeAction,
    pub diff: String,
    pub truncated: bool,
}

/// 快照 ID 白名单校验：只允许 ASCII 字母数字、`-`、`_`，防止路径穿越。
pub fn validate_checkpoint_id(id: &str) -> Result<(), BridgeError> {
    let ok = !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(BridgeError::Invalid(format!("非法快照 ID: {id}")))
    }
}

/// 快照库
pub struct CheckpointStore {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl CheckpointStore {
    pub fn open(base_dir: &Path) -> Result<Self, BridgeError> {
        let dir = base_dir.join("checkpoints");
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            lock: Mutex::new(()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 修改文件前调用：留存原始内容并绑定所属工作区（若文件不存在则记录 `existed=false`）。
    pub fn create(
        &self,
        workspace_root: &Path,
        abs_path: &Path,
        rel_path: &str,
        action: ChangeAction,
    ) -> Result<CheckpointMeta, BridgeError> {
        let _guard = self.lock();
        let canon_ws = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        let id = format!(
            "{}-{}",
            chrono::Utc::now().format("%Y%m%d%H%M%S"),
            uuid::Uuid::new_v4().simple()
        );
        let existed = abs_path.is_file();
        let mut original_size = 0u64;
        if existed {
            let bytes = std::fs::read(abs_path)?;
            original_size = bytes.len() as u64;
            std::fs::write(self.dir.join(format!("{id}.bak")), &bytes)?;
        }
        let meta = CheckpointMeta {
            id: id.clone(),
            action,
            workspace_root: Some(canon_ws.to_string_lossy().into_owned()),
            abs_path: abs_path.to_string_lossy().into_owned(),
            rel_path: rel_path.to_string(),
            existed,
            original_size,
            created_at: chrono::Utc::now().timestamp(),
            after_state: None,
        };
        atomic_write(
            &self.dir.join(format!("{id}.meta.json")),
            &serde_json::to_vec_pretty(&meta)?,
        )?;
        self.prune_locked()?;
        Ok(meta)
    }

    /// 写入/删除完成后调用：直接写入已知的改动后状态（原子覆写元数据）。
    pub fn record_after_state(&self, id: &str, state: AfterState) -> Result<(), BridgeError> {
        let _guard = self.lock();
        let mut meta = self.load_meta(id)?;
        meta.after_state = Some(state);
        atomic_write(
            &self.dir.join(format!("{id}.meta.json")),
            &serde_json::to_vec_pretty(&meta)?,
        )?;
        Ok(())
    }

    /// 写入/删除完成后调用：读取目标文件并记录改完后的状态（SHA-256 或已不存在）。
    pub fn record_after(&self, id: &str, target: &Path) -> Result<(), BridgeError> {
        self.record_after_state(id, current_state(target)?)
    }

    /// 清理孤儿快照（如写入/删除失败或自动回滚完成后）。
    pub fn discard(&self, id: &str) -> Result<(), BridgeError> {
        validate_checkpoint_id(id)?;
        let _guard = self.lock();
        for suffix in [".meta.json", ".bak"] {
            match std::fs::remove_file(self.dir.join(format!("{id}{suffix}"))) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn verify_meta_in_workspace(
        meta: &CheckpointMeta,
        current_ws: &Path,
    ) -> Result<PathBuf, BridgeError> {
        let canon_ws = current_ws
            .canonicalize()
            .unwrap_or_else(|_| current_ws.to_path_buf());
        if let Some(saved_ws) = meta.workspace_root.as_deref() {
            let saved_path = Path::new(saved_ws);
            let canon_saved = saved_path
                .canonicalize()
                .unwrap_or_else(|_| saved_path.to_path_buf());
            if canon_saved != canon_ws {
                return Err(BridgeError::Invalid(
                    "快照不属于当前工作区，已拒绝访问".into(),
                ));
            }
        } else {
            // 兼容旧版未记录 workspace_root 的快照：校验其原绝对路径必须在当前工作区内
            let abs = Path::new(&meta.abs_path);
            let canon_abs = abs.canonicalize().unwrap_or_else(|_| abs.to_path_buf());
            if !canon_abs.starts_with(&canon_ws) {
                return Err(BridgeError::Invalid(
                    "旧快照目标路径不在当前工作区内，已拒绝访问".into(),
                ));
            }
        }
        crate::security::resolve_workspace_path(&canon_ws, &meta.rel_path, true)
            .map_err(|e| BridgeError::Invalid(format!("快照路径校验失败: {e}")))
    }

    fn load_meta(&self, id: &str) -> Result<CheckpointMeta, BridgeError> {
        validate_checkpoint_id(id)?;
        let path = self.dir.join(format!("{id}.meta.json"));
        let raw =
            std::fs::read(&path).map_err(|_| BridgeError::NotFound(format!("快照不存在: {id}")))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    /// 列出属于当前工作区的变更快照（未选择工作区时返回空列表）。
    pub fn list(
        &self,
        current_ws: Option<&Path>,
        limit: usize,
    ) -> Result<Vec<CheckpointSummary>, BridgeError> {
        let Some(ws) = current_ws else {
            return Ok(Vec::new());
        };
        let _guard = self.lock();
        let mut items: Vec<CheckpointMeta> = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".meta.json") {
                if let Ok(raw) = std::fs::read(entry.path()) {
                    if let Ok(meta) = serde_json::from_slice::<CheckpointMeta>(&raw) {
                        let _ = id;
                        if Self::verify_meta_in_workspace(&meta, ws).is_ok() {
                            items.push(meta);
                        }
                    }
                }
            }
        }
        items.sort_by_key(|m| std::cmp::Reverse(m.created_at));
        Ok(items
            .into_iter()
            .take(limit.clamp(1, MAX_CHECKPOINTS))
            .map(|m| CheckpointSummary {
                id: m.id,
                action: m.action,
                rel_path: m.rel_path,
                existed: m.existed,
                original_size: m.original_size,
                created_at: m.created_at,
            })
            .collect())
    }

    /// 生成快照与当前磁盘状态的统一 Diff（强校验当前工作区归属）。
    pub fn diff(&self, current_ws: &Path, id: &str) -> Result<CheckpointDiff, BridgeError> {
        let meta = self.load_meta(id)?;
        let verified_target = Self::verify_meta_in_workspace(&meta, current_ws)?;
        let before = if meta.existed {
            std::fs::read(self.dir.join(format!("{id}.bak"))).unwrap_or_default()
        } else {
            Vec::new()
        };
        let after = std::fs::read(&verified_target).unwrap_or_default();

        let before_text = String::from_utf8(before.clone());
        let after_text = String::from_utf8(after.clone());

        let (diff, truncated) = match (before_text, after_text) {
            (Ok(b), Ok(a)) => render_truncated_diff(&meta.rel_path, &b, &a),
            _ => {
                let lower = meta.rel_path.to_ascii_lowercase();
                if lower.ends_with(".docx") || lower.ends_with(".docm") {
                    if let (Ok(b), Ok(a)) = (
                        crate::tools::doc_tools::extract_docx_bytes(&before, true),
                        crate::tools::doc_tools::extract_docx_bytes(&after, true),
                    ) {
                        render_truncated_diff(&meta.rel_path, &b, &a)
                    } else {
                        (
                            format!(
                                "[binary] {}: {} bytes -> {} bytes",
                                meta.rel_path,
                                before.len(),
                                after.len()
                            ),
                            false,
                        )
                    }
                } else {
                    (
                        format!(
                            "[binary] {}: {} bytes -> {} bytes",
                            meta.rel_path,
                            before.len(),
                            after.len()
                        ),
                        false,
                    )
                }
            }
        };
        Ok(CheckpointDiff {
            id: meta.id,
            rel_path: meta.rel_path,
            action: meta.action,
            diff,
            truncated,
        })
    }

    /// 原子回滚到快照状态（强校验当前工作区归属，防止跨工作区覆盖）。
    ///
    /// `force = false` 时先比对磁盘当前状态与 AI 改完后的记录：不一致（用户又改过 / 删过 /
    /// 重建过）则返回 [`BridgeError::RestoreConflict`]，不做任何写入。旧快照无记录时照常还原。
    pub fn restore(
        &self,
        current_ws: &Path,
        id: &str,
        force: bool,
    ) -> Result<CheckpointMeta, BridgeError> {
        let _guard = self.lock();
        let meta = self.load_meta(id)?;
        let target = Self::verify_meta_in_workspace(&meta, current_ws)?;
        if !force {
            if let Some(expected) = &meta.after_state {
                let current = current_state(&target)?;
                if &current != expected {
                    let reason = match (expected, &current) {
                        (AfterState::Present { .. }, AfterState::Absent) => ConflictReason::Deleted,
                        (AfterState::Absent, _) => ConflictReason::Recreated,
                        _ => ConflictReason::Modified,
                    };
                    return Err(BridgeError::RestoreConflict(Box::new(RestoreConflict {
                        id: meta.id.clone(),
                        path: meta.rel_path.clone(),
                        reason,
                        expected_sha256: expected.sha256(),
                        current_sha256: current.sha256(),
                    })));
                }
            }
        }
        if meta.existed {
            let backup_path = self.dir.join(format!("{id}.bak"));
            let bytes = std::fs::read(&backup_path)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            atomic_write(&target, &bytes)?;
        } else if target.exists() || std::fs::symlink_metadata(&target).is_ok() {
            std::fs::remove_file(&target)?;
        }
        Ok(meta)
    }

    fn prune_locked(&self) -> Result<(), BridgeError> {
        let mut metas: Vec<(i64, String)> = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".meta.json") {
                let created = entry
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .map(|t| {
                        t.duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs() as i64)
                            .unwrap_or(0)
                    })
                    .unwrap_or(0);
                metas.push((created, id.to_string()));
            }
        }
        if metas.len() <= MAX_CHECKPOINTS {
            return Ok(());
        }
        metas.sort_by_key(|m| std::cmp::Reverse(m.0));
        for (_, id) in metas.into_iter().skip(MAX_CHECKPOINTS) {
            let _ = std::fs::remove_file(self.dir.join(format!("{id}.meta.json")));
            let _ = std::fs::remove_file(self.dir.join(format!("{id}.bak")));
        }
        Ok(())
    }
}

/// 原子写入：先写临时文件再 rename。
pub fn atomic_write(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string()),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::write(&tmp, bytes)?;
    match std::fs::rename(&tmp, target) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 截断过长的文本 Diff。
fn render_truncated_diff(rel_path: &str, before: &str, after: &str) -> (String, bool) {
    let rendered = render_simple_diff(rel_path, before, after);
    let truncated = rendered.chars().count() > MAX_DIFF_HEAD_CHARS;
    let mut out: String = rendered.chars().take(MAX_DIFF_HEAD_CHARS).collect();
    if truncated {
        out.push_str("\n... [diff truncated]");
    }
    (out, truncated)
}

/// 简化的行级 Diff（不做 LCS，仅按行做前缀/后缀裁剪，输出可读摘要）。
pub fn render_simple_diff(rel_path: &str, before: &str, after: &str) -> String {
    if before == after {
        return format!("--- {rel_path}\n+++ {rel_path}\n(no changes)");
    }
    let before_lines: Vec<&str> = before.lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();

    let mut prefix = 0usize;
    while prefix < before_lines.len()
        && prefix < after_lines.len()
        && before_lines[prefix] == after_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (before_lines.len() - prefix)
        && suffix < (after_lines.len() - prefix)
        && before_lines[before_lines.len() - 1 - suffix]
            == after_lines[after_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx_start = prefix.saturating_sub(3);
    let mut out = String::new();
    out.push_str(&format!("--- {rel_path}\n+++ {rel_path}\n"));
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        ctx_start + 1,
        before_lines.len().saturating_sub(ctx_start),
        ctx_start + 1,
        after_lines.len().saturating_sub(ctx_start)
    ));
    for line in &before_lines[ctx_start..prefix] {
        out.push_str("  ");
        out.push_str(line);
        out.push('\n');
    }
    for line in &before_lines[prefix..before_lines.len() - suffix] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &after_lines[prefix..after_lines.len() - suffix] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    let tail_end = before_lines.len().min(after_lines.len());
    let tail_from = tail_end - suffix;
    for line in &before_lines[tail_from..tail_end] {
        out.push_str("  ");
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_modify_restore_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("a.txt");
        std::fs::write(&file, "original\n").unwrap();

        let meta = store
            .create(&work, &file, "a.txt", ChangeAction::Modify)
            .unwrap();
        assert!(meta.existed);
        std::fs::write(&file, "changed\nline2\n").unwrap();

        let diff = store.diff(&work, &meta.id).unwrap();
        assert!(diff.diff.contains("-original"));
        assert!(diff.diff.contains("+changed"));

        store.restore(&work, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");
        assert_eq!(store.list(Some(&work), 10).unwrap().len(), 1);
    }

    fn setup_modified(dir: &Path) -> (CheckpointStore, PathBuf, PathBuf, CheckpointMeta) {
        let store = CheckpointStore::open(dir).unwrap();
        let work = dir.join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("a.txt");
        std::fs::write(&file, "original\n").unwrap();
        let meta = store
            .create(&work, &file, "a.txt", ChangeAction::Modify)
            .unwrap();
        std::fs::write(&file, "ai edit\n").unwrap();
        store.record_after(&meta.id, &file).unwrap();
        (store, work, file, meta)
    }

    #[test]
    fn restore_without_conflict_after_recorded_hash() {
        let dir = tempfile::tempdir().unwrap();
        let (store, work, file, meta) = setup_modified(dir.path());
        store.restore(&work, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");
    }

    #[test]
    fn restore_blocks_when_user_modified_after_ai() {
        let dir = tempfile::tempdir().unwrap();
        let (store, work, file, meta) = setup_modified(dir.path());
        std::fs::write(&file, "user edit\n").unwrap();
        match store.restore(&work, &meta.id, false) {
            Err(BridgeError::RestoreConflict(c)) => {
                assert_eq!(c.path, "a.txt");
                assert_eq!(c.reason, ConflictReason::Modified);
                assert!(c.expected_sha256.is_some() && c.current_sha256.is_some());
                assert_ne!(c.expected_sha256, c.current_sha256);
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        // 未做任何写入
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "user edit\n");
    }

    #[test]
    fn restore_blocks_when_user_deleted_after_ai() {
        let dir = tempfile::tempdir().unwrap();
        let (store, work, file, meta) = setup_modified(dir.path());
        std::fs::remove_file(&file).unwrap();
        match store.restore(&work, &meta.id, false) {
            Err(BridgeError::RestoreConflict(c)) => {
                assert_eq!(c.reason, ConflictReason::Deleted);
                assert!(c.current_sha256.is_none());
            }
            other => panic!("expected conflict, got {other:?}"),
        }
        assert!(!file.exists());
    }

    #[test]
    fn restore_blocks_when_deleted_file_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("d.txt");
        std::fs::write(&file, "keep\n").unwrap();
        let meta = store
            .create(&work, &file, "d.txt", ChangeAction::Delete)
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        store.record_after(&meta.id, &file).unwrap();
        std::fs::write(&file, "new by user\n").unwrap();
        match store.restore(&work, &meta.id, false) {
            Err(BridgeError::RestoreConflict(c)) => assert_eq!(c.reason, ConflictReason::Recreated),
            other => panic!("expected conflict, got {other:?}"),
        }
        std::fs::remove_file(&file).unwrap();
        store.restore(&work, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep\n");
    }

    #[test]
    fn force_restore_overrides_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let (store, work, file, meta) = setup_modified(dir.path());
        std::fs::write(&file, "user edit\n").unwrap();
        assert!(store.restore(&work, &meta.id, false).is_err());
        store.restore(&work, &meta.id, true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");
    }

    #[test]
    fn legacy_checkpoint_without_after_state_restores() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("a.txt");
        std::fs::write(&file, "original\n").unwrap();
        let meta = store
            .create(&work, &file, "a.txt", ChangeAction::Modify)
            .unwrap();
        // 模拟旧版快照：元数据里没有 after_state 字段
        let meta_path = store.dir().join(format!("{}.meta.json", meta.id));
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
        raw.as_object_mut().unwrap().remove("after_state");
        std::fs::write(&meta_path, serde_json::to_vec(&raw).unwrap()).unwrap();
        std::fs::write(&file, "whatever\n").unwrap();
        store.restore(&work, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");
    }

    #[test]
    fn restore_deletes_newly_created_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("new.txt");
        let meta = store
            .create(&work, &file, "new.txt", ChangeAction::Create)
            .unwrap();
        assert!(!meta.existed);
        std::fs::write(&file, "hello").unwrap();
        store.restore(&work, &meta.id, false).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn invalid_checkpoint_id_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        assert!(validate_checkpoint_id("").is_err());
        assert!(validate_checkpoint_id("../foo").is_err());
        assert!(validate_checkpoint_id("a/b").is_err());
        assert!(validate_checkpoint_id("a\\b").is_err());
        assert!(validate_checkpoint_id(&"x".repeat(81)).is_err());
        assert!(store.diff(&work, "../../etc/passwd").is_err());
        assert!(validate_checkpoint_id("20260101-abc_DEF").is_ok());
    }

    #[test]
    fn diff_marks_binary() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("b.bin");
        std::fs::write(&file, [0u8, 159, 146, 150]).unwrap();
        let meta = store
            .create(&work, &file, "b.bin", ChangeAction::Modify)
            .unwrap();
        std::fs::write(&file, [1u8, 2, 3]).unwrap();
        let diff = store.diff(&work, &meta.id).unwrap();
        assert!(diff.diff.contains("[binary]"));
    }

    #[test]
    fn diff_renders_readable_text_for_docx() {
        use std::io::Write;
        let make_docx = |body: &str| {
            let mut buf = std::io::Cursor::new(Vec::new());
            {
                let mut zw = zip::ZipWriter::new(&mut buf);
                let opts: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
                zw.start_file("word/document.xml", opts).unwrap();
                let xml = format!(
                    r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>{body}</w:t></w:r></w:p></w:body></w:document>"#
                );
                zw.write_all(xml.as_bytes()).unwrap();
                zw.finish().unwrap();
            }
            buf.into_inner()
        };

        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("paper.docx");
        std::fs::write(&file, make_docx("初稿内容")).unwrap();
        let meta = store
            .create(&work, &file, "paper.docx", ChangeAction::Modify)
            .unwrap();
        std::fs::write(&file, make_docx("修订后内容")).unwrap();
        let diff = store.diff(&work, &meta.id).unwrap();
        assert!(!diff.diff.contains("[binary]"));
        assert!(diff.diff.contains("-初稿内容"));
        assert!(diff.diff.contains("+修订后内容"));
    }

    #[test]
    fn cross_workspace_checkpoint_is_isolated_and_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let ws1 = dir.path().join("ws1");
        let ws2 = dir.path().join("ws2");
        std::fs::create_dir_all(&ws1).unwrap();
        std::fs::create_dir_all(&ws2).unwrap();

        let f1 = ws1.join("secret.txt");
        std::fs::write(&f1, "v1").unwrap();
        let meta = store
            .create(&ws1, &f1, "secret.txt", ChangeAction::Modify)
            .unwrap();
        std::fs::write(&f1, "v2").unwrap();

        // 切到 ws2 后：list 为空，diff / restore 均报错且 ws1 文件不被修改
        assert!(store.list(None, 10).unwrap().is_empty());
        assert!(store.list(Some(&ws2), 10).unwrap().is_empty());
        assert!(store.diff(&ws2, &meta.id).is_err());
        assert!(store.restore(&ws2, &meta.id, false).is_err());
        assert_eq!(std::fs::read_to_string(&f1).unwrap(), "v2");

        // 切回 ws1 可正常恢复
        assert_eq!(store.list(Some(&ws1), 10).unwrap().len(), 1);
        store.restore(&ws1, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&f1).unwrap(), "v1");
    }

    #[test]
    fn discard_removes_checkpoint_files() {
        let dir = tempfile::tempdir().unwrap();
        let (store, work, _file, meta) = setup_modified(dir.path());
        assert_eq!(store.list(Some(&work), 10).unwrap().len(), 1);
        store.discard(&meta.id).unwrap();
        assert!(store.list(Some(&work), 10).unwrap().is_empty());
        assert!(!store.dir().join(format!("{}.meta.json", meta.id)).exists());
        assert!(!store.dir().join(format!("{}.bak", meta.id)).exists());
        // 幂等清理不存在的快照不报错
        store.discard(&meta.id).unwrap();
    }

    #[test]
    fn record_after_state_works_without_reread() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("mem.txt");
        std::fs::write(&file, "v1").unwrap();
        let meta = store
            .create(&work, &file, "mem.txt", ChangeAction::Modify)
            .unwrap();
        std::fs::write(&file, "v2").unwrap();
        store
            .record_after_state(&meta.id, AfterState::from_bytes(b"v2"))
            .unwrap();
        store.restore(&work, &meta.id, false).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v1");
    }

    #[test]
    fn restore_blocks_when_deleted_file_replaced_by_dir() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("x.txt");
        std::fs::write(&file, "keep").unwrap();
        let meta = store
            .create(&work, &file, "x.txt", ChangeAction::Delete)
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        store
            .record_after_state(&meta.id, AfterState::Absent)
            .unwrap();
        std::fs::create_dir(&file).unwrap();
        match store.restore(&work, &meta.id, false) {
            Err(BridgeError::RestoreConflict(c)) => assert_eq!(c.reason, ConflictReason::Recreated),
            other => panic!("expected recreated conflict, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn restore_blocks_dangling_symlink_and_force_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("new.txt");
        let meta = store
            .create(&work, &file, "new.txt", ChangeAction::Create)
            .unwrap();
        std::fs::write(&file, "ai").unwrap();
        store
            .record_after_state(&meta.id, AfterState::from_bytes(b"ai"))
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(work.join("missing-target"), &file).unwrap();
        match store.restore(&work, &meta.id, false) {
            Err(BridgeError::RestoreConflict(c)) => assert_eq!(c.reason, ConflictReason::Modified),
            other => panic!("expected modified conflict for dangling symlink, got {other:?}"),
        }
        store.restore(&work, &meta.id, true).unwrap();
        assert!(std::fs::symlink_metadata(&file).is_err());
    }
}
