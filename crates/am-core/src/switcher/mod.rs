pub mod cleanup;
pub mod coordinator;
pub mod disclaimer;
mod ide_db;
mod keyring;
pub use keyring::KeyringCredential;
mod process;
pub mod protobuf;

pub use cleanup::{
    antigravity_user_config_path, cleanup_custom_executor_settings,
    cleanup_custom_executor_settings_at, has_residual_executor_config,
    has_residual_executor_config_at, is_custom_model_marker,
};
pub use process::EXECUTOR_GEMINI_API_KEY_PLACEHOLDER;

use anyhow::Result;
use std::time::Duration;

/// 辅助判断字符串是否属于 Antigravity IDE (定制版 VS Code 架构)
pub fn is_antigravity_ide_str(s: &str) -> bool {
    let lower = s.to_lowercase();
    [
        "antigravity ide",
        "antigravity-ide",
        "antigravity_ide",
        "antigravityide",
        "antigravity.ide",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub struct SwitchEngine;

impl SwitchEngine {
    /// 执行针对特定单一目标或全部目标的切换 (各宿主完全解耦、独立调度)
    pub fn switch(account: &crate::types::Account, force_restart: bool) -> Result<()> {
        Self::switch_classic_app(account, force_restart)?;
        Ok(())
    }

    /// 判定 Classic App 是否允许走热切号（仅杀 language_server）。
    /// Antigravity 2.0+（Electron Hub 架构）热杀 language_server 会触发崩溃计数与跨端口状态不完整，
    /// 导致模型列表/Orchestrator 设置异常，因此 2.0+ 与版本未知时统一走完整重启。
    pub(super) fn should_use_hot_switch(force_restart: bool, short_version: Option<&str>) -> bool {
        if force_restart {
            return false;
        }
        match short_version {
            Some(v) => crate::version::compare_version(v, "2.0.0") == std::cmp::Ordering::Less,
            None => false,
        }
    }

    fn restart_host(
        host: &'static str,
        account: &crate::types::Account,
        stop: fn(),
        launch: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        stop();
        if Self::wait_for_classic_app_exit(5) {
            // 额外缓冲 200ms 给 OS 释放 Electron lockfile 与文件句柄
            std::thread::sleep(Duration::from_millis(200));
        } else {
            tracing::warn!(
                "[Classic] Timed out waiting for {} processes to exit; proceeding with credential re-assert and relaunch.",
                host
            );
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = Self::apply_host_credentials(host, account, false);
        Self::ensure_file_credentials_flushed(account);
        Self::clean_stale_session_caches();
        if Self::get_executor_gateway_endpoint().is_none() {
            let _ = cleanup::cleanup_custom_executor_settings();
        }
        launch()
    }

    /// 切换 Antigravity 原生独立客户端
    pub fn switch_classic_app(account: &crate::types::Account, force_restart: bool) -> Result<()> {
        tracing::info!(
            "[Classic] Switching Antigravity Classic to {}",
            account.email
        );

        // 1. 全链路凭据预写：设备指纹 + app_storage.json + state.vscdb + Keyring + 文件凭据回退
        Self::apply_host_credentials("Antigravity", account, false)?;

        // 2. 杀子进程前严格落盘保障 (Fixes #4026)
        Self::ensure_file_credentials_flushed(account);

        // 3. 清理旧会话 scope 缓存，防止 2.34.0+ 重启 language_server 时校验 scope 冲突
        Self::clean_stale_session_caches();

        // 4. 探查运行状态与版本
        let launch = Self::application_launcher("Antigravity")?;
        let running = Self::is_classic_running();
        let version_res = crate::version::get_antigravity_version();

        let allow_hot_switch = Self::should_use_hot_switch(
            force_restart,
            version_res.as_ref().ok().map(|v| v.short_version.as_str()),
        );
        if running && !allow_hot_switch {
            tracing::info!(
                "[Classic] Full restart selected for {} (version: {:?}, force_restart: {}) to ensure clean model list and settings initialization.",
                account.email,
                version_res.as_ref().ok().map(|v| v.short_version.as_str()),
                force_restart
            );
        }

        if running && allow_hot_switch {
            // 热切换：仅终止属于经典版的 language_server 子进程
            let killed_pids = match Self::kill_classic_language_server_and_get_pids() {
                Ok(pids) if !pids.is_empty() => pids,
                _ => Vec::new(),
            };

            if !killed_pids.is_empty() {
                tracing::info!(
                    "[Classic] Hot switch: terminated {} language_server subprocess(es) (PIDs: {:?}); supervisor will respawn child.",
                    killed_pids.len(),
                    killed_pids
                );
                // 杀后全量补写凭据（best-effort）：消除几十毫秒竞态中旧子进程回写 Keyring/SQLite 的可能
                std::thread::sleep(Duration::from_millis(100));
                if let Err(e) = Self::apply_host_credentials("Antigravity", account, false) {
                    tracing::warn!(
                        "[Classic] Hot switch: post-kill credential re-assert warning ({}); pre-kill write remains in place.",
                        e
                    );
                }
                Self::clean_stale_session_caches();

                // 敏捷 100ms 快速轮询，第一时间感知 supervisor 重新拉起的 language_server (Fixes #4026 对齐主分支)
                if Self::wait_for_classic_language_server_respawn_excluding(15, &killed_pids) {
                    tracing::info!("[Classic] Hot switch verified: language_server respawned successfully with new account.");
                    return Ok(());
                }

                tracing::warn!("[Classic] Language server did not respawn within timeout; falling back to full restart.");
                return Self::restart_host("Antigravity", account, Self::kill_classic_app, launch);
            } else {
                tracing::warn!(
                    "[Classic] No language_server subprocess found; performing full restart."
                );
                return Self::restart_host("Antigravity", account, Self::kill_classic_app, launch);
            }
        } else if running && !allow_hot_switch {
            // 完整重启路径
            return Self::restart_host("Antigravity", account, Self::kill_classic_app, launch);
        } else {
            // 未运行，冷启动前确保关闭执行器开关时不带入残留自定义槽位
            if Self::get_executor_gateway_endpoint().is_none() {
                let _ = cleanup::cleanup_custom_executor_settings();
            }
            launch()?;
        }

        Ok(())
    }

    /// 按当前运行时环境变量状态（开启或关闭执行模型网关）重拉起 Antigravity 桌面端
    pub fn relaunch_classic_app() -> Result<()> {
        let launch = Self::application_launcher("Antigravity")?;
        if Self::is_classic_running() {
            Self::kill_classic_app();
            if Self::wait_for_classic_app_exit(5) {
                std::thread::sleep(Duration::from_millis(200));
            } else {
                tracing::warn!(
                    "[Classic] Timed out waiting for Antigravity processes to exit during relaunch; proceeding."
                );
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        Self::clean_stale_session_caches();
        if Self::get_executor_gateway_endpoint().is_none() {
            let _ = cleanup::cleanup_custom_executor_settings();
        }
        launch()
    }

    // =========================================================================
    // 精准进程判定、展开与热重载
    // =========================================================================
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Account, TokenInfo};
    use base64::{engine::general_purpose, Engine as _};
    use rusqlite::Connection;
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;

    fn make_test_account(email: &str, project_id: Option<&str>, is_gcp_tos: bool) -> Account {
        let json = serde_json::json!({
            "id": "acc-test",
            "email": email,
            "name": "Test User",
            "token": TokenInfo {
                access_token: "ya29.test-access".to_string(),
                refresh_token: "1//test-refresh".to_string(),
                expires_in: Some(3600),
                token_type: Some("Bearer".to_string()),
                expiry_timestamp: Some(1_900_000_000),
                project_id: project_id.map(str::to_string),
                id_token: Some("eyJ.test.id".to_string()),
                oauth_client_key: None,
                is_gcp_tos: Some(is_gcp_tos),
                channel_tokens: None,
            }
        });
        serde_json::from_value(json).expect("valid test account")
    }

    #[test]
    fn inject_sqlite_state_syncs_auth_state_onboarding_and_clears_enterprise_pref() {
        let db_path =
            std::env::temp_dir().join(format!("am-core-switcher-{}.vscdb", uuid::Uuid::new_v4()));
        {
            let conn = Connection::open(&db_path).expect("create temp db");
            conn.execute(
                "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
                [],
            )
            .expect("create ItemTable");
            conn.execute(
                "INSERT INTO ItemTable (key, value) VALUES ('jetskiStateSync.agentManagerInitState', 'stale-user')",
                [],
            )
            .expect("insert stale init state");
        }

        // 1. 写入带企业 project_id 与 GCP TOS 的账号
        let corp_account = make_test_account("corp@company.com", Some("corp-proj-123"), true);
        SwitchEngine::inject_sqlite_state(&db_path, &corp_account).expect("inject corp account");

        {
            let conn = Connection::open(&db_path).expect("reopen db");
            let oauth_b64: String = conn
                .query_row(
                    "SELECT value FROM ItemTable WHERE key = 'antigravityUnifiedStateSync.oauthToken'",
                    [],
                    |r| r.get(0),
                )
                .expect("oauthToken exists");
            let topic = general_purpose::STANDARD
                .decode(&oauth_b64)
                .expect("valid base64");
            let topic_lossy = String::from_utf8_lossy(&topic);
            assert!(topic_lossy.contains("authStateWithContextSentinelKey"));
            assert!(topic_lossy.contains("oauthTokenInfoSentinelKey"));
            assert!(topic_lossy.contains("\"state\":\"signedIn\""));
            assert!(topic_lossy.contains("corp-proj-123"));

            let agy_user: String = conn
                .query_row(
                    "SELECT value FROM ItemTable WHERE key = 'agy.onboarding.lastLoginUsername'",
                    [],
                    |r| r.get(0),
                )
                .expect("agy onboarding username");
            assert_eq!(agy_user, "corp@company.com");

            let agy_tos: String = conn
                .query_row(
                    "SELECT value FROM ItemTable WHERE key = 'agy.onboarding.lastLoginIsGcpTos'",
                    [],
                    |r| r.get(0),
                )
                .expect("agy onboarding tos");
            assert_eq!(agy_tos, "true");

            let stale_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM ItemTable WHERE key = 'jetskiStateSync.agentManagerInitState'",
                    [],
                    |r| r.get(0),
                )
                .expect("count stale init state");
            assert_eq!(stale_count, 0);

            let ent_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM ItemTable WHERE key = 'antigravityUnifiedStateSync.enterprisePreferences'",
                    [],
                    |r| r.get(0),
                )
                .expect("count enterprise pref");
            assert_eq!(ent_count, 1);
        }

        // 2. 切换至无 project_id 的个人账号，验证企业偏好被清理且条款键更新
        let personal_account = make_test_account("user@gmail.com", None, false);
        SwitchEngine::inject_sqlite_state(&db_path, &personal_account)
            .expect("inject personal account");

        {
            let conn = Connection::open(&db_path).expect("reopen db");
            let ent_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM ItemTable WHERE key = 'antigravityUnifiedStateSync.enterprisePreferences'",
                    [],
                    |r| r.get(0),
                )
                .expect("count enterprise pref after personal switch");
            assert_eq!(ent_count, 0);

            let jetski_user: String = conn
                .query_row(
                    "SELECT value FROM ItemTable WHERE key = 'jetski.onboarding.lastLoginUsername'",
                    [],
                    |r| r.get(0),
                )
                .expect("jetski onboarding username");
            assert_eq!(jetski_user, "user@gmail.com");

            let jetski_tos: String = conn
                .query_row(
                    "SELECT value FROM ItemTable WHERE key = 'jetski.onboarding.lastLoginIsGcpTos'",
                    [],
                    |r| r.get(0),
                )
                .expect("jetski onboarding tos");
            assert_eq!(jetski_tos, "false");
        }

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn process_matchers_isolate_classic_ide_helpers_and_language_server() {
        let fake_pid = std::process::id().wrapping_add(1000);

        // macOS / Windows / Linux 经典版识别
        assert!(SwitchEngine::is_classic_process(
            fake_pid,
            "antigravity",
            "/applications/antigravity.app/contents/macos/antigravity",
            "/applications/antigravity.app/contents/macos/antigravity"
        ));
        assert!(SwitchEngine::is_classic_process(
            fake_pid,
            "antigravity.exe",
            "c:\\users\\me\\appdata\\local\\programs\\antigravity\\antigravity.exe",
            "antigravity.exe"
        ));
        assert!(SwitchEngine::is_classic_process(
            fake_pid,
            "antigravity",
            "/opt/antigravity/antigravity",
            "/opt/antigravity/antigravity"
        ));

        // 严格排除 IDE 与管理器自身
        assert!(!SwitchEngine::is_classic_process(
            fake_pid,
            "antigravity ide",
            "/applications/antigravity ide.app/contents/macos/antigravity ide",
            ""
        ));
        assert!(!SwitchEngine::is_classic_process(
            fake_pid,
            "am-gui",
            "/usr/local/bin/am-gui",
            "am-gui"
        ));
        assert!(!SwitchEngine::is_classic_process(
            std::process::id(),
            "antigravity",
            "/applications/antigravity.app/contents/macos/antigravity",
            ""
        ));

        // Helper 与语言服务精准分类
        assert!(SwitchEngine::is_helper_process(
            "antigravity helper",
            "--type=renderer",
            ""
        ));
        assert!(SwitchEngine::is_helper_process(
            "language_server_macos_arm",
            "",
            ""
        ));
        assert!(!SwitchEngine::is_helper_process(
            "antigravity",
            "/applications/antigravity.app/contents/macos/antigravity",
            ""
        ));

        assert!(SwitchEngine::is_language_server_process(
            "language_server_macos_arm",
            "",
            "",
            false
        ));
        assert!(!SwitchEngine::is_language_server_process(
            "agy",
            "/usr/bin/agy",
            "",
            false
        ));
        assert!(SwitchEngine::is_language_server_process(
            "agy",
            "/usr/bin/agy",
            "",
            true
        ));
    }

    #[test]
    fn extract_user_data_dir_supports_equals_and_separate_flag() {
        let args_eq = vec![
            OsString::from("Antigravity"),
            OsString::from("--user-data-dir=/tmp/custom-agy-profile"),
        ];
        assert_eq!(
            SwitchEngine::extract_user_data_dir_from_cmd(&args_eq),
            Some(PathBuf::from("/tmp/custom-agy-profile"))
        );

        let args_sep = vec![
            OsString::from("Antigravity"),
            OsString::from("--user-data-dir"),
            OsString::from("/tmp/another-profile"),
        ];
        assert_eq!(
            SwitchEngine::extract_user_data_dir_from_cmd(&args_sep),
            Some(PathBuf::from("/tmp/another-profile"))
        );
    }

    #[test]
    fn file_credentials_write_only_standalone_token() {
        let tmp_dir =
            std::env::temp_dir().join(format!("am-core-cli-iso-{}", uuid::Uuid::new_v4()));
        let acc = make_test_account("desktop@example.com", Some("proj-1"), false);

        // 只写 jetski-standalone-oauth-token，不产生任何 CLI 体系凭据文件
        SwitchEngine::write_to_file_credentials_in_dir(&tmp_dir, &acc)
            .expect("write desktop credentials");
        assert!(tmp_dir.join("jetski-standalone-oauth-token").exists());
        assert!(!tmp_dir.join("oauth_creds.json").exists());
        assert!(!tmp_dir.join("google_accounts.json").exists());
        assert!(!tmp_dir
            .join("antigravity-cli/antigravity-oauth-token")
            .exists());
        assert!(!tmp_dir.join("antigravity/active_account.json").exists());

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn unified_session_reads_unified_slot_first_and_falls_back_to_legacy() {
        let mock_both = |service: &str, account: &str| match (service, account) {
            ("gemini", "antigravity-unified") => Some((
                Some("rt-unified".to_string()),
                Some("unified@gmail.com".to_string()),
            )),
            ("gemini", "antigravity") => Some((
                Some("rt-legacy".to_string()),
                Some("legacy@gmail.com".to_string()),
            )),
            _ => None,
        };
        assert_eq!(
            SwitchEngine::read_system_keyring_credential_with(true, mock_both),
            Some((
                Some("rt-unified".to_string()),
                Some("unified@gmail.com".to_string())
            ))
        );

        let mock_legacy_only = |service: &str, account: &str| match (service, account) {
            ("gemini", "antigravity") => Some((
                Some("rt-legacy".to_string()),
                Some("legacy@gmail.com".to_string()),
            )),
            _ => None,
        };
        assert_eq!(
            SwitchEngine::read_system_keyring_credential_with(true, mock_legacy_only),
            Some((
                Some("rt-legacy".to_string()),
                Some("legacy@gmail.com".to_string())
            ))
        );
    }

    #[test]
    fn legacy_session_ignores_stale_unified_slot() {
        let mock_both = |service: &str, account: &str| match (service, account) {
            ("gemini", "antigravity-unified") => Some((
                Some("rt-unified".to_string()),
                Some("unified@gmail.com".to_string()),
            )),
            ("gemini", "antigravity") => Some((
                Some("rt-legacy".to_string()),
                Some("legacy@gmail.com".to_string()),
            )),
            _ => None,
        };
        assert_eq!(
            SwitchEngine::read_system_keyring_credential_with(false, mock_both),
            Some((
                Some("rt-legacy".to_string()),
                Some("legacy@gmail.com".to_string())
            ))
        );

        let mock_unified_only = |service: &str, account: &str| match (service, account) {
            ("gemini", "antigravity-unified") => Some((
                Some("rt-unified".to_string()),
                Some("unified@gmail.com".to_string()),
            )),
            _ => None,
        };
        assert_eq!(
            SwitchEngine::read_system_keyring_credential_with(false, mock_unified_only),
            None
        );
    }

    #[test]
    fn parse_credential_payload_handles_unified_payload_without_id_token() {
        let unified_json = serde_json::json!({
            "auth_method": "consumer",
            "unified": true,
            "writer_id": "writer-uuid-test",
            "id_token_email": "unified@gmail.com",
            "token": {
                "access_token": "ya29.unified-access",
                "refresh_token": "1//unified-refresh",
                "token_type": "Bearer",
                "expiry": "2026-12-13T10:00:00Z"
            }
        })
        .to_string();

        assert_eq!(
            SwitchEngine::parse_credential_payload(&unified_json),
            Some((
                Some("1//unified-refresh".to_string()),
                Some("unified@gmail.com".to_string())
            ))
        );
    }

    #[test]
    fn parse_credential_metadata_preserves_unified_and_enterprise_metadata() {
        use super::KeyringCredential;

        let unified_json = serde_json::json!({
            "auth_method": "consumer",
            "unified": true,
            "writer_id": "writer-uuid-test",
            "id_token_email": "unified@gmail.com",
            "token": {
                "access_token": "ya29.unified-access",
                "refresh_token": "1//unified-refresh",
                "token_type": "Bearer",
                "expiry": "2026-12-13T10:00:00Z"
            }
        })
        .to_string();

        assert_eq!(
            SwitchEngine::parse_credential_metadata(&unified_json),
            Some(KeyringCredential {
                refresh_token: Some("1//unified-refresh".to_string()),
                email: Some("unified@gmail.com".to_string()),
                auth_method: Some("consumer".to_string()),
                unified: true,
            })
        );

        let encoded = format!(
            "go-keyring-base64:{}",
            general_purpose::STANDARD.encode(&unified_json)
        );
        let parsed_encoded =
            SwitchEngine::parse_credential_metadata(&encoded).expect("parse encoded payload");
        assert_eq!(parsed_encoded.auth_method.as_deref(), Some("consumer"));
        assert!(parsed_encoded.unified);
        assert_eq!(
            parsed_encoded.refresh_token.as_deref(),
            Some("1//unified-refresh")
        );

        let enterprise_json = serde_json::json!({
            "auth_method": "enterprise",
            "id_token_email": "corp@example.com",
            "token": {
                "refresh_token": "1//ent-refresh",
                "token_type": "Bearer"
            }
        })
        .to_string();
        assert_eq!(
            SwitchEngine::parse_credential_metadata(&enterprise_json),
            Some(KeyringCredential {
                refresh_token: Some("1//ent-refresh".to_string()),
                email: Some("corp@example.com".to_string()),
                auth_method: Some("enterprise".to_string()),
                unified: false,
            })
        );
    }

    #[test]
    fn clean_stale_session_caches_preserves_unified_flag_and_clears_scope_and_wildcard_auth_caches()
    {
        let root = std::env::temp_dir().join(format!("am-core-cache-{}", uuid::Uuid::new_v4()));
        let gemini_dir = root.join(".gemini");
        let agy_dir = gemini_dir.join("antigravity");
        let app_data_dir = root.join("AppData/Roaming/Antigravity");
        fs::create_dir_all(&agy_dir).expect("create .gemini/antigravity");
        fs::create_dir_all(&app_data_dir).expect("create AppData/Antigravity");

        let unified_flag = SwitchEngine::unified_session_flag_path_in_dir(&gemini_dir);
        let gemini_scope = gemini_dir.join("credential-user-scope");
        let app_scope = app_data_dir.join("credential-user-scope");
        let agy_auth_cache = agy_dir.join("needs-auth-cache.json");
        let wildcard_auth_cache = app_data_dir.join("needs-auth-cache-u123.json");
        let preserved_storage = app_data_dir.join("app_storage.json");

        for f in [
            &unified_flag,
            &gemini_scope,
            &app_scope,
            &agy_auth_cache,
            &wildcard_auth_cache,
            &preserved_storage,
        ] {
            fs::write(f, "test").expect("write test fixture");
        }

        SwitchEngine::clean_stale_session_caches_in_dirs(
            &gemini_dir,
            std::slice::from_ref(&app_data_dir),
        );

        assert!(
            unified_flag.exists(),
            "Unified 槽位现采用原地更新策略，不能清除 antigravity-unified-session 标志"
        );
        assert!(!gemini_scope.exists());
        assert!(!app_scope.exists());
        assert!(!agy_auth_cache.exists());
        assert!(!wildcard_auth_cache.exists());
        assert!(preserved_storage.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unified_app_keyring_sync_preserves_metadata_and_rejects_failed_writes() {
        use super::keyring::{
            requires_unified_app_keyring, sync_unified_with, unified_app_payload,
        };
        use std::cell::RefCell;

        assert!(!requires_unified_app_keyring(Some("2.39.9"), true, true));
        assert!(requires_unified_app_keyring(Some("2.40.0"), true, false));
        assert!(requires_unified_app_keyring(None, true, false));
        assert!(!requires_unified_app_keyring(Some("2.40.0"), false, true));

        let mut acc = make_test_account("next@example.com", Some("proj-9"), false);
        acc.token.oauth_client_key = Some("antigravity_unified".to_string());
        let original = serde_json::json!({
            "auth_method": "consumer",
            "unified": true,
            "writer_id": "writer-uuid-test",
            "custom_meta": {"keep": true},
            "id_token_email": "old@example.com",
            "token": {
                "access_token": "ya29.old",
                "refresh_token": "1//old",
                "token_type": "Bearer",
                "expiry": "2020-01-01T00:00:00Z"
            }
        })
        .to_string();

        let updated = unified_app_payload(&original, &acc).expect("update raw json payload");
        let parsed: serde_json::Value = serde_json::from_str(&updated).expect("valid json");
        assert_eq!(parsed["auth_method"], "consumer");
        assert_eq!(parsed["unified"], true);
        assert_eq!(parsed["writer_id"], "writer-uuid-test");
        assert_eq!(parsed["custom_meta"]["keep"], true);
        assert_eq!(parsed["id_token_email"], "next@example.com");
        assert_eq!(parsed["token"]["access_token"], "ya29.test-access");
        assert_eq!(parsed["token"]["refresh_token"], "1//test-refresh");
        assert_eq!(parsed["token"]["token_type"], "Bearer");
        assert_eq!(parsed["token"]["expires_in"], 3599);

        // go-keyring-base64 格式须保持原编码前缀
        let encoded_old = format!(
            "go-keyring-base64:{}",
            general_purpose::STANDARD.encode(&original)
        );
        let encoded_new = unified_app_payload(&encoded_old, &acc).expect("update encoded payload");
        assert!(encoded_new.starts_with("go-keyring-base64:"));
        let decoded_new = String::from_utf8(
            general_purpose::STANDARD
                .decode(encoded_new.trim_start_matches("go-keyring-base64:"))
                .unwrap(),
        )
        .unwrap();
        assert!(decoded_new.contains("writer-uuid-test"));

        // 写入并可读回校验一致
        let storage = RefCell::new(Some(original.clone()));
        sync_unified_with(
            &acc,
            false,
            false,
            || Ok(storage.borrow().clone()),
            |v| {
                *storage.borrow_mut() = Some(v.to_string());
                Ok(())
            },
        )
        .expect("sync succeeds and verifies");
        assert!(storage
            .borrow()
            .as_deref()
            .unwrap()
            .contains("next@example.com"));

        // marker 存在但槽位缺失时自动按平台格式重建
        let rebuilt = RefCell::new(None);
        sync_unified_with(
            &acc,
            true,
            false,
            || Ok(rebuilt.borrow().clone()),
            |value| {
                *rebuilt.borrow_mut() = Some(value.to_owned());
                Ok(())
            },
        )
        .expect("missing slot with marker rebuilds template");
        let rebuilt_val = rebuilt.borrow().clone().expect("rebuilt payload");
        #[cfg(target_os = "macos")]
        assert!(rebuilt_val.starts_with("go-keyring-base64:"));
        #[cfg(not(target_os = "macos"))]
        assert!(!rebuilt_val.starts_with("go-keyring-base64:"));
        let rebuilt_json_str = if let Some(b64) = rebuilt_val.strip_prefix("go-keyring-base64:") {
            String::from_utf8(general_purpose::STANDARD.decode(b64).unwrap()).unwrap()
        } else {
            rebuilt_val.clone()
        };
        let rebuilt_json: serde_json::Value = serde_json::from_str(&rebuilt_json_str).unwrap();
        assert_eq!(rebuilt_json["unified"], true);
        assert_eq!(rebuilt_json["token"]["access_token"], "ya29.test-access");

        // 双通道优先选用 channel_tokens 中的 Unified 令牌
        let mut dual_acc = make_test_account("dual@example.com", Some("aicode-consumers"), false);
        dual_acc.token.oauth_client_key = Some("antigravity".to_string());
        dual_acc.token.access_token = "ya29.legacy".to_string();
        dual_acc.token.refresh_token = "1//legacy".to_string();
        let mut channels = std::collections::HashMap::new();
        channels.insert(
            "antigravity_unified".to_string(),
            crate::types::ChannelTokenInfo {
                access_token: "ya29.unified-ch".to_string(),
                refresh_token: "1//unified-ch".to_string(),
                expiry_timestamp: Some(1_950_000_000),
                id_token: Some("unified-id".to_string()),
                is_gcp_tos: Some(false),
                ..Default::default()
            },
        );
        dual_acc.token.channel_tokens = Some(channels);
        let dual_updated = unified_app_payload(&original, &dual_acc).expect("dual channel payload");
        let dual_parsed: serde_json::Value = serde_json::from_str(&dual_updated).unwrap();
        assert_eq!(dual_parsed["token"]["access_token"], "ya29.unified-ch");
        assert_eq!(dual_parsed["token"]["refresh_token"], "1//unified-ch");

        // 未知格式必须拒绝覆写
        assert!(sync_unified_with(
            &acc,
            false,
            false,
            || Ok(Some("{}".to_string())),
            |_| { Ok(()) }
        )
        .is_err());

        // 写入未生效（读回不一致）必须报错
        let fake = RefCell::new(Some(original));
        assert!(
            sync_unified_with(&acc, false, false, || Ok(fake.borrow().clone()), |_| Ok(()))
                .is_err()
        );
    }

    #[test]
    fn file_credentials_sets_unified_flag_only_for_unified_accounts() {
        let dir = std::env::temp_dir().join(format!("am-core-file-cred-{}", uuid::Uuid::new_v4()));
        let mut unified = make_test_account("u@example.com", Some("aicode-consumers"), false);
        unified.token.oauth_client_key = Some("antigravity_unified".to_string());
        SwitchEngine::write_to_file_credentials_in_dir(&dir, &unified).expect("write unified");
        let raw = fs::read_to_string(dir.join("jetski-standalone-oauth-token")).expect("read file");
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.get("unified").and_then(|v| v.as_bool()), Some(true));

        let mut legacy = make_test_account("l@example.com", None, false);
        legacy.token.oauth_client_key = Some("antigravity".to_string());
        SwitchEngine::write_to_file_credentials_in_dir(&dir, &legacy).expect("write legacy");
        let raw_legacy = fs::read_to_string(dir.join("jetski-standalone-oauth-token")).unwrap();
        let parsed_legacy: serde_json::Value = serde_json::from_str(&raw_legacy).unwrap();
        assert!(parsed_legacy.get("unified").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_unified_secret_service_args_and_fallback_semantics() {
        use super::keyring::unified_linux_args::{
            lookup_args, lookup_with_fallback, store_args, store_with_fallback, LOGIN_COLLECTION,
        };

        let s_args = store_args(Some(LOGIN_COLLECTION));
        assert_eq!(s_args[0], "store");
        assert!(s_args.contains(&format!("--collection={}", LOGIN_COLLECTION)));
        assert!(s_args.contains(&"service".to_string()));
        assert!(s_args.contains(&"gemini".to_string()));
        assert!(s_args.contains(&"username".to_string()));
        assert!(s_args.contains(&"antigravity-unified".to_string()));

        let l_args = lookup_args(None);
        assert_eq!(l_args[0], "lookup");
        assert!(!l_args.iter().any(|a| a.starts_with("--collection")));
        assert!(l_args.contains(&"antigravity-unified".to_string()));

        // login 命中直接返回
        assert_eq!(
            lookup_with_fallback(|col| match col {
                Some(c) if c == LOGIN_COLLECTION => Ok(Some("from-login".to_string())),
                None => Ok(Some("from-default".to_string())),
                _ => Ok(None),
            }),
            Ok(Some("from-login".to_string()))
        );

        // login clean miss (Ok(None)) 时回退默认 collection
        assert_eq!(
            lookup_with_fallback(|col| match col {
                Some(c) if c == LOGIN_COLLECTION => Ok(None),
                None => Ok(Some("from-default".to_string())),
                _ => Ok(None),
            }),
            Ok(Some("from-default".to_string()))
        );

        // login 操作错误直接传播，不伪装成 clean miss
        assert_eq!(
            lookup_with_fallback(|col| match col {
                Some(c) if c == LOGIN_COLLECTION => Err("dbus error".to_string()),
                None => Ok(Some("should-not-read".to_string())),
                _ => Ok(None),
            }),
            Err("dbus error".to_string())
        );

        // 双写：login 失败但默认成功 → Ok(Some(warn))
        let mut writes = Vec::new();
        let res = store_with_fallback("secret", |col, val| {
            writes.push((col.map(str::to_string), val.to_string()));
            if col == Some(LOGIN_COLLECTION) {
                Err("login fail".to_string())
            } else {
                Ok(())
            }
        });
        assert_eq!(res, Ok(Some("login fail".to_string())));
        assert_eq!(writes.len(), 2);

        // 双写都失败 → Err
        let both_fail = store_with_fallback("secret", |_, _| Err("fail".to_string()));
        assert_eq!(both_fail, Err("fail".to_string()));
    }

    #[test]
    fn hot_switch_disabled_for_v2_and_unknown_versions() {
        assert!(!SwitchEngine::should_use_hot_switch(false, Some("2.40.0")));
        assert!(!SwitchEngine::should_use_hot_switch(false, Some("2.34.0")));
        assert!(!SwitchEngine::should_use_hot_switch(false, Some("2.0.0")));
        assert!(!SwitchEngine::should_use_hot_switch(false, None));
        assert!(!SwitchEngine::should_use_hot_switch(true, Some("1.16.5")));
        assert!(SwitchEngine::should_use_hot_switch(false, Some("1.16.5")));
    }

    #[test]
    fn sync_app_storage_onboarding_file_writes_atomically_and_preserves_other_keys() {
        let dir =
            std::env::temp_dir().join(format!("am-core-app-storage-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("app_storage.json");
        fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "zoomLevel": "1.1",
                "themeMode": "dark"
            }))
            .unwrap(),
        )
        .expect("write fixture");

        assert!(SwitchEngine::sync_app_storage_onboarding_file(
            &path,
            "user@example.com",
            true
        ));

        let updated: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(updated["zoomLevel"], "1.1");
        assert_eq!(updated["themeMode"], "dark");
        assert_eq!(
            updated["agy.onboarding.lastLoginUsername"],
            "user@example.com"
        );
        assert_eq!(updated["agy.onboarding.lastLoginIsGcpTos"], "true");
        assert_eq!(
            updated["jetski.onboarding.lastLoginUsername"],
            "user@example.com"
        );
        assert_eq!(updated["jetski.onboarding.lastLoginIsGcpTos"], "true");
        assert_eq!(updated["ide-install-wizard-shown"], "true");

        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "unexpected temp files: {:?}",
            leftovers
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
