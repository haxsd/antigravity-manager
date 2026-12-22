//! 安全边界：工作区路径校验、敏感文件隔离与密钥脱敏。

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 安全档位（决定云端客户端可见的工具集合）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecurityProfile {
    ReadOnly,
    Standard,
    Power,
}

impl SecurityProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            SecurityProfile::ReadOnly => "readonly",
            SecurityProfile::Standard => "standard",
            SecurityProfile::Power => "power",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "readonly" | "read_only" | "read-only" => SecurityProfile::ReadOnly,
            "power" | "full" | "developer" => SecurityProfile::Power,
            _ => SecurityProfile::Standard,
        }
    }

    pub fn allows_write(self) -> bool {
        !matches!(self, SecurityProfile::ReadOnly)
    }

    pub fn allows_shell(self) -> bool {
        matches!(self, SecurityProfile::Power)
    }

    pub fn tool_count(self) -> usize {
        match self {
            SecurityProfile::ReadOnly => 8,
            SecurityProfile::Standard => 13,
            SecurityProfile::Power => 14,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PathError {
    #[error("工作区根目录不可用: {0}")]
    InvalidRoot(String),
    #[error("路径越界或非法: {0}")]
    Escape(String),
    #[error("已拦截敏感路径: {0}")]
    Sensitive(String),
    #[error("写入被拒绝: {0}")]
    WriteDenied(String),
}

/// 系统核心目录（仅对比工作区路径的首个层级，避免误杀 `<drive>:\dev\...` 这类普通目录）
#[cfg(windows)]
const OS_PROTECTED_ROOTS: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "system volume information",
    "$recycle.bin",
    "recovery",
    "perflogs",
];

#[cfg(any(not(windows), test))]
const POSIX_PROTECTED_ROOTS: &[&str] = &[
    "proc", "sys", "dev", "etc", "usr", "bin", "sbin", "boot", "library", "system",
];

fn normal_components_lower(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

/// 判定 POSIX 路径（规范化后的 `Component::Normal` 小写序列）是否位于受保护的系统目录中。
///
/// 在 macOS 上 `/tmp` -> `/private/tmp`、`$TMPDIR` -> `/private/var/folders/...` 经 `canonicalize()`
/// 后都会落入 `/private`。因此不能一刀切封禁 `private`，而是保留对 `/private` 本身、`/private/etc`、
/// `/private/var/db` 等系统目录的拦截，仅放行 `/private/tmp` 与 per-user 临时区 `/private/var/folders/<bucket>/...`。
#[cfg(any(not(windows), test))]
fn is_protected_posix_components(components: &[&str]) -> bool {
    let Some(&first) = components.first() else {
        return false;
    };
    if first == "private" {
        return match components.get(1).copied() {
            Some("tmp") => false,
            Some("var")
                if components.get(2).copied() == Some("folders") && components.len() >= 4 =>
            {
                false
            }
            _ => true,
        };
    }
    POSIX_PROTECTED_ROOTS.contains(&first)
}

fn is_protected_os_path(resolved: &Path) -> bool {
    let comps = normal_components_lower(resolved);
    #[cfg(windows)]
    {
        comps
            .first()
            .is_some_and(|first| OS_PROTECTED_ROOTS.contains(&first.as_str()))
    }
    #[cfg(not(windows))]
    {
        let refs: Vec<&str> = comps.iter().map(String::as_str).collect();
        is_protected_posix_components(&refs)
    }
}

/// 加密/密钥类扩展名（无条件拦截）
const SECRET_EXTS: &[&str] = &[
    "pem", "key", "p12", "pfx", "kdbx", "keystore", "jks", "ppk", "asc", "gpg", "der",
];

/// 安全的 .env 模板后缀（允许读取）
const SAFE_ENV_SUFFIXES: &[&str] = &[".example", ".sample", ".template", ".dist", ".defaults"];

const DENIED_FILE_NAMES: &[&str] = &[
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "known_hosts",
    ".netrc",
    ".npmrc",
    ".pypirc",
    "credentials",
    "credentials.json",
    "shadow",
];

const DENIED_DIR_NAMES: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "target",
    ".pytest_cache",
];

/// 校验并规范化工作区根目录。
///
/// 拒绝：不存在、非目录、磁盘根、用户主目录本身、系统核心目录。
pub fn validate_workspace_root(raw: &str) -> Result<PathBuf, PathError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PathError::InvalidRoot("工作区路径为空".into()));
    }
    if trimmed.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
        return Err(PathError::InvalidRoot("工作区路径包含控制字符".into()));
    }
    let cand = PathBuf::from(trimmed);
    let resolved = cand
        .canonicalize()
        .map_err(|e| PathError::InvalidRoot(format!("{trimmed}: {e}")))?;
    if !resolved.is_dir() {
        return Err(PathError::InvalidRoot(format!(
            "{} 不是目录",
            resolved.display()
        )));
    }
    if resolved.parent().is_none() {
        return Err(PathError::InvalidRoot(
            "不允许把磁盘根目录作为工作区".into(),
        ));
    }
    if let Some(home) = dirs::home_dir() {
        if let (Ok(h), Ok(r)) = (home.canonicalize(), resolved.canonicalize()) {
            if h == r {
                return Err(PathError::InvalidRoot(
                    "不允许把用户主目录本身作为工作区".into(),
                ));
            }
        }
    }
    if is_protected_os_path(&resolved) {
        return Err(PathError::InvalidRoot(format!(
            "{} 位于受保护的系统目录中",
            resolved.display()
        )));
    }
    Ok(resolved)
}

fn is_secret_file_name(name_lower: &str) -> bool {
    if DENIED_FILE_NAMES.contains(&name_lower) {
        return true;
    }
    if let Some(ext) = Path::new(name_lower).extension() {
        let ext = ext.to_string_lossy().to_ascii_lowercase();
        if SECRET_EXTS.contains(&ext.as_str()) {
            return true;
        }
    }
    // .env / .env.local / .env.production 等真实凭据文件
    if name_lower == ".env" {
        return true;
    }
    if let Some(rest) = name_lower.strip_prefix(".env.") {
        let safe = SAFE_ENV_SUFFIXES
            .iter()
            .any(|s| rest == s.trim_start_matches('.'));
        if !safe {
            return true;
        }
    }
    name_lower.ends_with(".env") && name_lower != ".env.example"
}

/// 判断某个相对路径是否应被隔离（敏感文件/目录）。
pub fn is_sensitive_rel_path(rel: &Path) -> bool {
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            let s = seg.to_string_lossy().to_ascii_lowercase();
            if s == ".git" {
                return true;
            }
            if DENIED_DIR_NAMES.contains(&s.as_str()) {
                return true;
            }
        }
    }
    if let Some(name) = rel.file_name() {
        let n = name.to_string_lossy().to_ascii_lowercase();
        if is_secret_file_name(&n) {
            return true;
        }
    }
    false
}

/// 解析相对路径到绝对路径，并做完整边界校验。
///
/// - 路径不存在时直接返回拼接结果（父目录由调用方按需创建）；
/// - 拒绝 `..` 穿越、绝对路径注入、NTFS ADS（`file:stream`）、symlink 逃逸。
pub fn resolve_workspace_path(
    root: &Path,
    rel: &str,
    _for_write: bool,
) -> Result<PathBuf, PathError> {
    let raw = rel.trim();
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if raw.is_empty() {
        return Ok(canon_root);
    }
    if raw.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
        return Err(PathError::Escape("路径包含控制字符".into()));
    }
    let normalized_rel = raw.replace('\\', "/");
    // 拒绝 NTFS 备用数据流（盘符后出现冒号即视为 ADS）
    if normalized_rel.contains(':') {
        return Err(PathError::Escape(format!("拒绝 NTFS 数据流语法: {raw}")));
    }
    let rel_path = Path::new(&normalized_rel);
    if rel_path.is_absolute() {
        return Err(PathError::Escape(format!("不允许绝对路径: {raw}")));
    }
    // 逐级过滤：拒绝 `..`，跳过 `.`，其余正常拼接
    let mut clean_rel = PathBuf::new();
    for comp in rel_path.components() {
        match comp {
            Component::ParentDir => {
                return Err(PathError::Escape(format!("拒绝上级目录穿越: {raw}")));
            }
            Component::Prefix(_) | Component::RootDir => {
                return Err(PathError::Escape(format!("拒绝绝对路径: {raw}")));
            }
            Component::CurDir => {}
            Component::Normal(seg) => clean_rel.push(seg),
        }
    }
    if clean_rel.as_os_str().is_empty() {
        return Ok(canon_root);
    }
    if is_sensitive_rel_path(&clean_rel) {
        return Err(PathError::Sensitive(clean_rel.display().to_string()));
    }

    let joined = canon_root.join(&clean_rel);
    // 逐级检查已存在的祖先目录，杜绝 symlink / junction 逃逸
    if let Some(parent) = joined.parent() {
        let mut cursor = parent.to_path_buf();
        let mut missing_levels: Vec<PathBuf> = Vec::new();
        loop {
            if cursor.exists() {
                let real = cursor
                    .canonicalize()
                    .map_err(|e| PathError::Escape(format!("{}: {e}", cursor.display())))?;
                if !real.starts_with(&canon_root) {
                    return Err(PathError::Escape(format!(
                        "符号链接越界: {}",
                        real.display()
                    )));
                }
                break;
            }
            missing_levels.push(cursor.clone());
            match cursor.parent() {
                Some(p) if p.starts_with(&canon_root) => cursor = p.to_path_buf(),
                _ => break,
            }
        }
        let _ = missing_levels;
    }
    if joined.exists() {
        let real = joined
            .canonicalize()
            .map_err(|e| PathError::Escape(format!("{}: {e}", joined.display())))?;
        if !real.starts_with(&canon_root) {
            return Err(PathError::Escape(format!(
                "符号链接越界: {}",
                real.display()
            )));
        }
        return Ok(real);
    }
    Ok(joined)
}

/// 写入守卫：档位 + 暂停开关。
pub fn ensure_writable(profile: SecurityProfile, writes_paused: bool) -> Result<(), PathError> {
    if !profile.allows_write() {
        return Err(PathError::WriteDenied("当前为只读审计模式".into()));
    }
    if writes_paused {
        return Err(PathError::WriteDenied("写入已被紧急暂停".into()));
    }
    Ok(())
}

/// 常见密钥片段脱敏。
pub fn redact_secrets(input: &str) -> String {
    use once_cell_lite as cache;

    let mut out = cache::get("key", || {
        regex::Regex::new(
            r"(?x)
            (AIza[0-9A-Za-z\-_]{20,})            # Google API key
            | (sk-[A-Za-z0-9]{16,})              # OpenAI style
            | (gh[pousr]_[A-Za-z0-9]{16,})       # GitHub tokens
            | (xp-[A-Za-z0-9]{16,})              # misc tokens
            ",
        )
        .expect("redact regex")
    })
    .replace_all(input, "[REDACTED]")
    .into_owned();

    out = cache::get("bearer", || {
        regex::Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9\-._~+/]{12,}=*").expect("bearer regex")
    })
    .replace_all(&out, "${1}[REDACTED]")
    .into_owned();

    out = cache::get("privkey", || {
        regex::Regex::new(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----",
        )
        .expect("privkey regex")
    })
    .replace_all(&out, "[REDACTED PRIVATE KEY]")
    .into_owned();

    out
}

/// 极简全局正则缓存（避免为引入 once_cell 增加依赖）。
pub mod once_cell_lite {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    pub fn get<F>(key: &str, build: F) -> regex::Regex
    where
        F: FnOnce() -> regex::Regex,
    {
        static CACHE: OnceLock<Mutex<HashMap<String, regex::Regex>>> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = guard.get(key) {
            return r.clone();
        }
        let built = build();
        guard.insert(key.to_string(), built.clone());
        built
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("am-bridge-sec-{}-{}", name, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rejects_parent_traversal_and_absolute() {
        let root = temp_root("traversal");
        assert!(resolve_workspace_path(&root, "../etc/passwd", false).is_err());
        assert!(resolve_workspace_path(&root, "C:/Windows/win.ini", false).is_err());
        assert!(resolve_workspace_path(&root, "src/../../x", false).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn env_templates_allowed_but_real_env_blocked() {
        let root = temp_root("env");
        assert!(resolve_workspace_path(&root, ".env", false).is_err());
        assert!(resolve_workspace_path(&root, ".env.local", false).is_err());
        assert!(resolve_workspace_path(&root, ".env.production", false).is_err());
        assert!(resolve_workspace_path(&root, ".env.example", false).is_ok());
        assert!(resolve_workspace_path(&root, ".env.sample", false).is_ok());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn secret_extensions_and_ssh_dir_blocked() {
        let root = temp_root("secret");
        assert!(resolve_workspace_path(&root, "deploy/key.pem", false).is_err());
        assert!(resolve_workspace_path(&root, ".ssh/id_rsa", false).is_err());
        assert!(resolve_workspace_path(&root, ".git/config", false).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn ampersand_and_cjk_paths_are_supported() {
        let base = temp_root("amp");
        let root = base.join("haxsd&java");
        std::fs::create_dir_all(root.join("论文")).unwrap();
        let ws = validate_workspace_root(root.to_string_lossy().as_ref()).unwrap();
        let p = resolve_workspace_path(&ws, "论文/说明.md", false).unwrap();
        assert!(p.starts_with(&ws));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn ntfs_ads_rejected() {
        let root = temp_root("ads");
        assert!(resolve_workspace_path(&root, "notes.txt:secret", false).is_err());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn profile_tool_counts() {
        assert_eq!(SecurityProfile::ReadOnly.tool_count(), 8);
        assert_eq!(SecurityProfile::Standard.tool_count(), 13);
        assert_eq!(SecurityProfile::Power.tool_count(), 14);
        assert_eq!(SecurityProfile::parse("POWER"), SecurityProfile::Power);
        assert_eq!(
            SecurityProfile::parse("whatever"),
            SecurityProfile::Standard
        );
    }

    #[test]
    fn redaction_masks_known_secrets() {
        let raw = "key=AIzaSyABCDEFGHIJKLMNOPQRSTUV123456 and Bearer abcdefghijklmnopqrstuvwxyz";
        let red = redact_secrets(raw);
        assert!(!red.contains("AIzaSyABCDEFGHIJKLMNOPQRSTUV123456"));
        assert!(red.contains("[REDACTED]"));
    }

    #[test]
    fn write_guard_honours_profile_and_pause() {
        assert!(ensure_writable(SecurityProfile::ReadOnly, false).is_err());
        assert!(ensure_writable(SecurityProfile::Standard, true).is_err());
        assert!(ensure_writable(SecurityProfile::Standard, false).is_ok());
        assert!(ensure_writable(SecurityProfile::Power, false).is_ok());
    }

    #[test]
    fn posix_protected_roots_guard_private_except_temp_roots() {
        // 系统根目录及其子目录必须继续拦截
        for blocked in [
            &["private"][..],
            &["private", "etc"][..],
            &["private", "var"][..],
            &["private", "var", "db"][..],
            &["private", "var", "root"][..],
            &["private", "var", "folders"][..],
            &["etc", "passwd"][..],
            &["usr", "bin"][..],
            &["library", "preferences"][..],
            &["system", "library"][..],
        ] {
            assert!(
                is_protected_posix_components(blocked),
                "expected blocked posix path: {:?}",
                blocked
            );
        }

        // macOS 标准临时区与普通用户目录必须放行
        for allowed in [
            &["private", "tmp"][..],
            &["private", "tmp", "my-ws"][..],
            &["private", "var", "folders", "jn", "h2s6", "T", "ws"][..],
            &["users", "dev", "project"][..],
            &["home", "dev", "project"][..],
            &["tmp", "work"][..],
        ] {
            assert!(
                !is_protected_posix_components(allowed),
                "expected allowed posix path: {:?}",
                allowed
            );
        }
    }
}
