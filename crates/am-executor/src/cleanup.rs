//! 清理 `~/.gemini/config/config.json` 中残留的自定义执行模型槽位配置（底层实现统一托管在 `am_core::switcher::cleanup`）。

use std::path::Path;

pub use am_core::switcher::{
    antigravity_user_config_path, has_residual_executor_config, has_residual_executor_config_at,
    is_custom_model_marker,
};

use crate::state::ExecutorError;

pub fn cleanup_custom_executor_settings() -> Result<bool, ExecutorError> {
    am_core::switcher::cleanup_custom_executor_settings().map_err(ExecutorError::Io)
}

pub fn cleanup_custom_executor_settings_at(path: &Path) -> Result<bool, ExecutorError> {
    am_core::switcher::cleanup_custom_executor_settings_at(path).map_err(ExecutorError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use std::fs;

    #[test]
    fn recognizes_custom_model_markers_only() {
        assert!(is_custom_model_marker("MODEL_PLACEHOLDER_M334"));
        assert!(is_custom_model_marker("MODEL_PLACEHOLDER_M336"));
        assert!(is_custom_model_marker("MODEL_PLACEHOLDER_M738"));
        assert!(is_custom_model_marker("am-exec/deepseek-chat"));
        assert!(is_custom_model_marker("am-exec-primary"));
        assert!(is_custom_model_marker("haxsd/abc-max"));
        assert!(is_custom_model_marker("byom/gpt-5"));
        assert!(is_custom_model_marker("oplus/test"));

        assert!(!is_custom_model_marker("MODEL_PLACEHOLDER_M0"));
        assert!(!is_custom_model_marker("MODEL_PLACEHOLDER_M18"));
        assert!(!is_custom_model_marker("MODEL_PLACEHOLDER_M333"));
        assert!(!is_custom_model_marker("MODEL_PLACEHOLDER_M532"));
        assert!(!is_custom_model_marker("MODEL_PLACEHOLDER_M537"));
        assert!(!is_custom_model_marker("gemini-4-neon-high"));
        assert!(!is_custom_model_marker("claude-sonnet-5-5"));
        assert!(!is_custom_model_marker(""));
    }

    #[test]
    fn cleanup_removes_residual_custom_executor_and_preserves_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let original = json!({
            "sidecars": {
                "swarm/swarm_board": {
                    "projectId": "proj-1",
                    "resolvedPermissions": {},
                    "schemaVersion": 1
                }
            },
            "userSettings": {
                "artifactReviewMode": "ARTIFACT_REVIEW_MODE_TURBO",
                "orchestratorExecutorModel": "MODEL_PLACEHOLDER_M336",
                "orchestratorModel": "MODEL_PLACEHOLDER_M532",
                "customAlias": "am-exec/deepseek-flash",
                "themeMode": "THEME_MODE_DARK"
            }
        });
        fs::write(&path, serde_json::to_string_pretty(&original).unwrap()).unwrap();

        assert!(has_residual_executor_config_at(&path));
        assert!(cleanup_custom_executor_settings_at(&path).unwrap());
        assert!(!has_residual_executor_config_at(&path));
        assert!(!cleanup_custom_executor_settings_at(&path).unwrap());

        let updated: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(updated["userSettings"]
            .get("orchestratorExecutorModel")
            .is_none());
        assert!(updated["userSettings"].get("customAlias").is_none());
        assert_eq!(
            updated["userSettings"]["orchestratorModel"],
            "MODEL_PLACEHOLDER_M532"
        );
        assert_eq!(updated["userSettings"]["themeMode"], "THEME_MODE_DARK");
        assert_eq!(
            updated["sidecars"]["swarm/swarm_board"]["projectId"],
            "proj-1"
        );
    }

    #[test]
    fn cleanup_handles_custom_key_strings_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.json");
        assert!(!has_residual_executor_config_at(&missing));
        assert!(!cleanup_custom_executor_settings_at(&missing).unwrap());

        let path = dir.path().join("config.json");
        fs::write(
            &path,
            serde_json::to_string(&json!({
                "userSettings": {
                    "orchestratorExecutorModel": "am-exec/deepseek-reasoner"
                }
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(has_residual_executor_config_at(&path));
        assert!(cleanup_custom_executor_settings_at(&path).unwrap());
        assert!(!has_residual_executor_config_at(&path));
    }
}
