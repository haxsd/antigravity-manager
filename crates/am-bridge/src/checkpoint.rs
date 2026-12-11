//! 文件变更快照与回滚。
//!
//! 每次远端写入/修改/删除前，把目标文件的原始状态留存在
//! `<base_dir>/checkpoints/`，支持桌面端与 MCP 侧查看 Diff 并原子回滚。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointMeta {
    pub id: String,
    pub action: ChangeAction,
    pub abs_path: String,
    pub rel_path: String,
    pub existed: bool,
    pub original_size: u64,
    pub created_at: i64,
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

    /// 修改文件前调用：留存原始内容（若文件不存在则记录 `existed=false`）。
    pub fn create(
        &self,
        abs_path: &Path,
        rel_path: &str,
        action: ChangeAction,
    ) -> Result<CheckpointMeta, BridgeError> {
        let _guard = self.lock();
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
            abs_path: abs_path.to_string_lossy().into_owned(),
            rel_path: rel_path.to_string(),
            existed,
            original_size,
            created_at: chrono::Utc::now().timestamp(),
        };
        std::fs::write(
            self.dir.join(format!("{id}.meta.json")),
            serde_json::to_vec_pretty(&meta)?,
        )?;
        self.prune_locked()?;
        Ok(meta)
    }

    fn load_meta(&self, id: &str) -> Result<CheckpointMeta, BridgeError> {
        validate_checkpoint_id(id)?;
        let path = self.dir.join(format!("{id}.meta.json"));
        let raw =
            std::fs::read(&path).map_err(|_| BridgeError::NotFound(format!("快照不存在: {id}")))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<CheckpointSummary>, BridgeError> {
        let _guard = self.lock();
        let mut items: Vec<CheckpointMeta> = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".meta.json") {
                if let Ok(raw) = std::fs::read(entry.path()) {
                    if let Ok(meta) = serde_json::from_slice::<CheckpointMeta>(&raw) {
                        let _ = id;
                        items.push(meta);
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

    /// 生成快照与当前磁盘状态的统一 Diff。
    pub fn diff(&self, id: &str) -> Result<CheckpointDiff, BridgeError> {
        let meta = self.load_meta(id)?;
        let before = if meta.existed {
            std::fs::read(self.dir.join(format!("{id}.bak"))).unwrap_or_default()
        } else {
            Vec::new()
        };
        let after = std::fs::read(&meta.abs_path).unwrap_or_default();

        let before_text = String::from_utf8(before.clone());
        let after_text = String::from_utf8(after.clone());

        let (diff, truncated) = match (before_text, after_text) {
            (Ok(b), Ok(a)) => {
                let rendered = render_simple_diff(&meta.rel_path, &b, &a);
                let truncated = rendered.chars().count() > MAX_DIFF_HEAD_CHARS;
                let mut out: String = rendered.chars().take(MAX_DIFF_HEAD_CHARS).collect();
                if truncated {
                    out.push_str("\n... [diff truncated]");
                }
                (out, truncated)
            }
            _ => (
                format!(
                    "[binary] {}: {} bytes -> {} bytes",
                    meta.rel_path,
                    before.len(),
                    after.len()
                ),
                false,
            ),
        };
        Ok(CheckpointDiff {
            id: meta.id,
            rel_path: meta.rel_path,
            action: meta.action,
            diff,
            truncated,
        })
    }

    /// 原子回滚到快照状态。
    pub fn restore(&self, id: &str) -> Result<CheckpointMeta, BridgeError> {
        let _guard = self.lock();
        let meta = self.load_meta(id)?;
        let target = PathBuf::from(&meta.abs_path);
        if meta.existed {
            let backup_path = self.dir.join(format!("{id}.bak"));
            let bytes = std::fs::read(&backup_path)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            atomic_write(&target, &bytes)?;
        } else if target.exists() {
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

        let meta = store.create(&file, "a.txt", ChangeAction::Modify).unwrap();
        assert!(meta.existed);
        std::fs::write(&file, "changed\nline2\n").unwrap();

        let diff = store.diff(&meta.id).unwrap();
        assert!(diff.diff.contains("-original"));
        assert!(diff.diff.contains("+changed"));

        store.restore(&meta.id).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");
        assert_eq!(store.list(10).unwrap().len(), 1);
    }

    #[test]
    fn restore_deletes_newly_created_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        let work = dir.path().join("ws");
        std::fs::create_dir_all(&work).unwrap();
        let file = work.join("new.txt");
        let meta = store
            .create(&file, "new.txt", ChangeAction::Create)
            .unwrap();
        assert!(!meta.existed);
        std::fs::write(&file, "hello").unwrap();
        store.restore(&meta.id).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn invalid_checkpoint_id_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = CheckpointStore::open(dir.path()).unwrap();
        assert!(validate_checkpoint_id("").is_err());
        assert!(validate_checkpoint_id("../foo").is_err());
        assert!(validate_checkpoint_id("a/b").is_err());
        assert!(validate_checkpoint_id("a\\b").is_err());
        assert!(validate_checkpoint_id(&"x".repeat(81)).is_err());
        assert!(store.diff("../../etc/passwd").is_err());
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
        let meta = store.create(&file, "b.bin", ChangeAction::Modify).unwrap();
        std::fs::write(&file, [1u8, 2, 3]).unwrap();
        let diff = store.diff(&meta.id).unwrap();
        assert!(diff.diff.contains("[binary]"));
    }
}
