//! 清理 `~/.gemini/config/config.json` 中残留的自定义执行模型槽位配置。

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

const CUSTOM_PREFIXES: [&str; 5] = ["am-exec/", "am-exec-", "haxsd/", "byom/", "oplus/"];

/// 判断模型标识是否属于第三方自定义模型或自定义槽位（避开官方使用的 `0..=333` 与 `400..=737`）
pub fn is_custom_model_marker(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "am-exec-primary"
        || CUSTOM_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
    {
        return true;
    }
    if let Some(rest) = trimmed.strip_prefix("MODEL_PLACEHOLDER_M") {
        if let Ok(slot) = rest.parse::<u32>() {
            return (334..=399).contains(&slot) || (738..=1650).contains(&slot);
        }
    }
    false
}

/// 返回 Antigravity 桌面客户端共享用户配置路径 `~/.gemini/config/config.json`
pub fn antigravity_user_config_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| home.join(".gemini").join("config").join("config.json"))
}

/// 检查默认配置文件是否存在自定义执行模型残留
pub fn has_residual_executor_config() -> bool {
    antigravity_user_config_path()
        .as_deref()
        .is_some_and(has_residual_executor_config_at)
}

/// 检查指定路径配置是否存在自定义执行模型残留
pub fn has_residual_executor_config_at(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    ["userSettings", "user_settings", "settings"]
        .iter()
        .filter_map(|k| doc.get(*k))
        .any(contains_custom_marker_recursive)
}

/// 清理默认 `~/.gemini/config/config.json` 中指向自定义模型的执行器配置键
pub fn cleanup_custom_executor_settings() -> std::io::Result<bool> {
    let Some(path) = antigravity_user_config_path() else {
        return Ok(false);
    };
    cleanup_custom_executor_settings_at(&path)
}

/// 清理指定路径配置文件中指向自定义模型的执行器配置键，保留其余全部字段
pub fn cleanup_custom_executor_settings_at(path: &Path) -> std::io::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(false);
    }
    let mut doc: Value = serde_json::from_str(&raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let mut changed = false;
    for key in ["userSettings", "user_settings", "settings"] {
        if let Some(section) = doc.get_mut(key) {
            if strip_custom_markers_recursive(section) {
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(false);
    }
    let formatted = format!(
        "{}\n",
        serde_json::to_string_pretty(&doc)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?
    );
    atomic_write_file(path, &formatted)?;
    Ok(true)
}

fn contains_custom_marker_recursive(val: &Value) -> bool {
    match val {
        Value::String(s) => is_custom_model_marker(s),
        Value::Object(map) => map.values().any(contains_custom_marker_recursive),
        Value::Array(arr) => arr.iter().any(contains_custom_marker_recursive),
        _ => false,
    }
}

fn strip_custom_markers_recursive(val: &mut Value) -> bool {
    match val {
        Value::Object(map) => {
            let mut changed = false;
            let keys_to_remove: Vec<String> = map
                .iter()
                .filter(|(_, v)| v.as_str().is_some_and(is_custom_model_marker))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys_to_remove {
                map.remove(&key);
                changed = true;
            }
            for child in map.values_mut() {
                if strip_custom_markers_recursive(child) {
                    changed = true;
                }
            }
            changed
        }
        Value::Array(arr) => {
            let before = arr.len();
            arr.retain(|item| !item.as_str().is_some_and(is_custom_model_marker));
            let mut changed = arr.len() != before;
            for item in arr.iter_mut() {
                if strip_custom_markers_recursive(item) {
                    changed = true;
                }
            }
            changed
        }
        _ => false,
    }
}

fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp_path = parent.join(format!(".{file_name}.am-exec.tmp"));
    fs::write(&tmp_path, content.as_bytes())?;
    match fs::rename(&tmp_path, path) {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            if let Err(write_err) = fs::write(path, content.as_bytes()) {
                let _ = fs::remove_file(&tmp_path);
                return Err(std::io::Error::new(
                    write_err.kind(),
                    format!("{rename_err}; fallback write failed: {write_err}"),
                ));
            }
            let _ = fs::remove_file(&tmp_path);
            Ok(())
        }
    }
}
