use super::SwitchEngine;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const KEYRING_SERVICE: &str = "gemini";
const KEYRING_LEGACY_ACCOUNT: &str = "antigravity";
const KEYRING_UNIFIED_ACCOUNT: &str = "antigravity-unified";
const UNIFIED_SESSION_FLAG_FILE: &str = "antigravity-unified-session";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyringCredential {
    pub refresh_token: Option<String>,
    pub email: Option<String>,
    pub auth_method: Option<String>,
    pub unified: bool,
}

#[cfg(target_os = "windows")]
mod win_cred {
    #![allow(clippy::upper_case_acronyms)]

    use std::ffi::c_void;

    pub(super) const CRED_TYPE_GENERIC: u32 = 1;
    pub(super) const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

    #[repr(C)]
    pub(super) struct FILETIME {
        pub(super) dw_low_date_time: u32,
        pub(super) dw_high_date_time: u32,
    }

    #[repr(C)]
    pub(super) struct CREDENTIALW {
        pub(super) flags: u32,
        pub(super) cred_type: u32,
        pub(super) target_name: *const u16,
        pub(super) comment: *const u16,
        pub(super) last_written: FILETIME,
        pub(super) credential_blob_size: u32,
        pub(super) credential_blob: *const u8,
        pub(super) persist: u32,
        pub(super) attribute_count: u32,
        pub(super) attributes: *const c_void,
        pub(super) target_alias: *const u16,
        pub(super) user_name: *const u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        pub(super) fn CredReadW(
            target_name: *const u16,
            type_: u32,
            flags: u32,
            credential: *mut *mut CREDENTIALW,
        ) -> i32;
        pub(super) fn CredWriteW(credential: *const CREDENTIALW, flags: u32) -> i32;
        pub(super) fn CredDeleteW(target_name: *const u16, type_: u32, flags: u32) -> i32;
        pub(super) fn CredFree(buffer: *mut c_void);
    }
}

pub(super) fn uses_unified_app_keyring(version: &str) -> bool {
    crate::version::compare_version(version, "2.40.0") != std::cmp::Ordering::Less
}

#[cfg(test)]
pub(super) fn requires_unified_app_keyring(
    version: Option<&str>,
    marker_exists: bool,
    _scope_exists: bool,
) -> bool {
    // Only ~/.gemini/antigravity-unified-session indicates an active unified session.
    // credential-user-scope is a language_server session cache present since 2.34+ and on
    // unmigrated 2.40.0 installs that still use legacy gemini/antigravity credentials.
    if !marker_exists {
        return false;
    }
    version.map(uses_unified_app_keyring).unwrap_or(true)
}

pub(super) fn is_unified_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k == crate::auth::BUILTIN_GCP_CLIENT_KEY
        || k == crate::auth::BUILTIN_UNIFIED_CLIENT_KEY
        || k.contains("unified")
        || k.contains("gcp")
        || k.contains("vertex")
}

pub fn is_unified_compatible_account(account: &crate::types::Account) -> bool {
    account.token.is_unified_compatible()
}

fn effective_unified_channel(
    account: &crate::types::Account,
) -> Option<&crate::types::ChannelTokenInfo> {
    let primary_key = account
        .token
        .oauth_client_key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(|k| k.to_ascii_lowercase());
    if primary_key.as_deref().is_some_and(is_unified_key) {
        return None;
    }
    let channels = account.token.channel_tokens.as_ref()?;
    channels
        .get(crate::auth::BUILTIN_UNIFIED_CLIENT_KEY)
        .or_else(|| channels.get(crate::auth::BUILTIN_GCP_CLIENT_KEY))
        .or_else(|| {
            channels
                .iter()
                .find(|(k, _)| is_unified_key(k))
                .map(|(_, v)| v)
        })
}

pub(super) fn unified_app_payload(raw: &str, account: &crate::types::Account) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let raw = raw.trim();
    let encoded = raw.starts_with("go-keyring-base64:");
    let decoded = if let Some(value) = raw.strip_prefix("go-keyring-base64:") {
        String::from_utf8(STANDARD.decode(value.trim())?)?
    } else {
        raw.to_owned()
    };
    let mut value: serde_json::Value = serde_json::from_str(&decoded)?;
    let object = value
        .as_object_mut()
        .context("Unified credential is not an object")?;
    let token = object
        .get_mut("token")
        .and_then(|v| v.as_object_mut())
        .context("Unified credential has no token object")?;
    let effective_channel = effective_unified_channel(account);
    let raw_expiry = effective_channel
        .and_then(|c| c.expiry_timestamp)
        .or(account.token.expiry_timestamp)
        .unwrap_or_else(|| chrono::Utc::now().timestamp() + 3600);
    let expiry = if raw_expiry > 10_000_000_000 {
        raw_expiry / 1000
    } else {
        raw_expiry
    };
    let expiry = chrono::DateTime::from_timestamp(expiry, 0)
        .context("Invalid token expiry")?
        .to_rfc3339_opts(chrono::SecondsFormat::Micros, true);
    let access_token = effective_channel
        .map(|c| c.access_token.as_str())
        .unwrap_or(account.token.access_token.as_str());
    let refresh_token = effective_channel
        .map(|c| c.refresh_token.as_str())
        .unwrap_or(account.token.refresh_token.as_str());
    let id_token = effective_channel
        .and_then(|c| c.id_token.as_deref())
        .or(account.token.id_token.as_deref());
    token.insert("access_token".into(), access_token.into());
    token.insert("refresh_token".into(), refresh_token.into());
    token.insert("token_type".into(), "Bearer".into());
    token.insert("expiry".into(), expiry.into());
    token.insert("expires_in".into(), 3599.into());
    object.insert("id_token_email".into(), account.email.clone().into());
    object.insert("id_token".into(), serde_json::to_value(id_token)?);
    let json = serde_json::to_string(&value)?;
    Ok(if encoded {
        format!("go-keyring-base64:{}", STANDARD.encode(json))
    } else {
        json
    })
}

#[cfg(target_os = "macos")]
fn security_output(
    mut command: std::process::Command,
    input: Option<&[u8]>,
) -> Result<std::process::Output> {
    use std::io::Write;
    use std::process::Stdio;
    use std::sync::mpsc;
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().context("Failed to start security")?;
    if let Some(input) = input {
        child
            .stdin
            .take()
            .context("Missing security stdin")?
            .write_all(input)?;
    }
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => Ok(result?),
        Err(_) => {
            let _ = std::process::Command::new("kill")
                .args(["-9", &pid.to_string()])
                .status();
            anyhow::bail!("macOS Keychain operation timed out")
        }
    }
}

pub(super) fn sync_unified_with<F, W>(
    account: &crate::types::Account,
    marker_exists: bool,
    _credential_user_scope_exists: bool,
    read: F,
    write: W,
) -> Result<()>
where
    F: Fn() -> Result<Option<String>>,
    W: Fn(&str) -> Result<()>,
{
    if marker_exists && !is_unified_compatible_account(account) {
        tracing::warn!(
            "Account {} uses legacy personal OAuth channel; Antigravity 2.40+ may sign out after ~1h on unauthorized_client refresh; re-authorize via Unified OAuth",
            account.email
        );
    }
    let old = match read()? {
        Some(existing) => existing,
        None => {
            if !marker_exists {
                return Ok(());
            }
            let template = serde_json::json!({
                "auth_method": "consumer",
                "unified": true,
                "id_token_email": account.email,
                "token": {}
            })
            .to_string();
            #[cfg(target_os = "macos")]
            {
                use base64::{engine::general_purpose::STANDARD, Engine as _};
                format!("go-keyring-base64:{}", STANDARD.encode(template))
            }
            #[cfg(not(target_os = "macos"))]
            {
                template
            }
        }
    };
    let updated =
        unified_app_payload(&old, account).context("Unsupported unified credential format")?;
    write(&updated)?;
    let actual = read()?.context("Unified Keychain credential disappeared after writing")?;
    if actual.trim() != updated {
        anyhow::bail!("Unified Keychain credential verification failed");
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
pub(super) mod unified_linux_args {
    // Do not conflate the legacy CLI item with the Unified desktop item.
    pub(crate) const ATTRIBUTES: [&str; 4] =
        ["service", "gemini", "username", "antigravity-unified"];
    // Align with legacy #3418: login collection is preferred and read first.
    pub(crate) const LOGIN_COLLECTION: &str = "/org/freedesktop/secrets/collection/login";

    pub(crate) fn store_args(collection: Option<&str>) -> Vec<String> {
        let mut args = vec!["store".to_string()];
        if let Some(col) = collection {
            args.push(format!("--collection={}", col));
            args.push("--label=Password for 'antigravity-unified' on 'gemini'".to_string());
        } else {
            args.push("--label=Antigravity Unified".to_string());
        }
        args.extend(ATTRIBUTES.iter().map(|s| (*s).to_string()));
        args
    }

    pub(crate) fn lookup_args(collection: Option<&str>) -> Vec<String> {
        let mut args = vec!["lookup".to_string()];
        if let Some(col) = collection {
            args.push(format!("--collection={}", col));
        }
        args.extend(ATTRIBUTES.iter().map(|s| (*s).to_string()));
        args
    }

    pub(crate) fn lookup_with_fallback<F>(mut read_collection: F) -> Result<Option<String>, String>
    where
        F: FnMut(Option<&str>) -> Result<Option<String>, String>,
    {
        match read_collection(Some(LOGIN_COLLECTION)) {
            Ok(Some(val)) => Ok(Some(val)),
            Ok(None) => read_collection(None),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn store_with_fallback<F>(
        value: &str,
        mut write_collection: F,
    ) -> Result<Option<String>, String>
    where
        F: FnMut(Option<&str>, &str) -> Result<(), String>,
    {
        let login_res = write_collection(Some(LOGIN_COLLECTION), value);
        let default_res = write_collection(None, value);
        match (login_res, default_res) {
            (Err(err), Err(_)) => Err(err),
            (Err(warn), Ok(())) => Ok(Some(warn)),
            (Ok(()), _) => Ok(None),
        }
    }
}

impl SwitchEngine {
    pub(super) fn sync_unified_app_keyring(account: &crate::types::Account) -> Result<()> {
        let marker = dirs::home_dir()
            .map(|home| home.join(".gemini/antigravity-unified-session").exists())
            .unwrap_or(false);
        let version = match crate::version::get_antigravity_version() {
            Ok(version) => Some(version.short_version),
            Err(error) => {
                if marker {
                    tracing::warn!(
                        "Cannot determine Antigravity version while antigravity-unified-session marker exists; falling back to marker state: {}",
                        error
                    );
                }
                None
            }
        };
        let requires_unified = version
            .as_deref()
            .map(uses_unified_app_keyring)
            .unwrap_or(marker);
        if requires_unified {
            if let Some(home) = dirs::home_dir() {
                let marker_path = home.join(".gemini/antigravity-unified-session");
                if !marker_path.exists() {
                    if let Some(parent) = marker_path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(false)
                        .open(&marker_path);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            Self::sync_unified_app_keyring_in(account, requires_unified, false, None)
        }
        #[cfg(target_os = "windows")]
        {
            Self::sync_unified_app_keyring_windows(account, requires_unified)
        }
        #[cfg(target_os = "linux")]
        {
            Self::sync_unified_app_keyring_linux(account, requires_unified)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = (account, requires_unified);
            Ok(())
        }
    }

    #[cfg(target_os = "linux")]
    fn run_secret_tool(
        args: &[String],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<std::process::Output> {
        use std::io::Write;
        use std::sync::mpsc;
        let mut cmd = std::process::Command::new("secret-tool");
        cmd.args(args)
            .stdin(if stdin_bytes.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().context("Failed to spawn secret-tool")?;
        if let Some(bytes) = stdin_bytes {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(bytes);
            }
        }
        let child_pid = child.id();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &child_pid.to_string()])
                    .output();
                anyhow::bail!("secret-tool timed out after 10s (D-Bus unreachable)")
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn sync_unified_app_keyring_linux(account: &crate::types::Account, marker: bool) -> Result<()> {
        use unified_linux_args::{
            lookup_args, lookup_with_fallback, store_args, store_with_fallback, LOGIN_COLLECTION,
        };

        let read_one = |collection: Option<&str>| -> std::result::Result<Option<String>, String> {
            let args = lookup_args(collection);
            let output = Self::run_secret_tool(&args, None).map_err(|e| e.to_string())?;
            if output.status.success() {
                let raw = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
                let trimmed = raw.trim_end_matches(['\r', '\n']).to_string();
                return Ok(Some(trimmed));
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if output.status.code() == Some(1) && stderr.is_empty() {
                return Ok(None);
            }
            Err(if stderr.is_empty() {
                format!(
                    "secret-tool lookup failed with status {:?}",
                    output.status.code()
                )
            } else {
                stderr
            })
        };

        let read = || -> Result<Option<String>> {
            lookup_with_fallback(read_one).map_err(|e| anyhow::anyhow!(e))
        };

        let write_one =
            |collection: Option<&str>, value: &str| -> std::result::Result<(), String> {
                let args = store_args(collection);
                let output = Self::run_secret_tool(&args, Some(value.as_bytes()))
                    .map_err(|e| e.to_string())?;
                if output.status.success() {
                    Ok(())
                } else {
                    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                    Err(if stderr.is_empty() {
                        format!(
                            "secret-tool store failed with status {:?}",
                            output.status.code()
                        )
                    } else {
                        stderr
                    })
                }
            };

        let write = |value: &str| -> Result<()> {
            let login_warning =
                store_with_fallback(value, write_one).map_err(|e| anyhow::anyhow!(e))?;
            if let Some(warn) = login_warning {
                tracing::warn!(
                    "[Keyring] Linux login collection write notice ({}): {}",
                    LOGIN_COLLECTION,
                    warn
                );
            }
            Ok(())
        };

        sync_unified_with(account, marker, false, read, write)
    }

    #[cfg(target_os = "windows")]
    fn sync_unified_app_keyring_windows(
        account: &crate::types::Account,
        marker: bool,
    ) -> Result<()> {
        use crate::switcher::keyring::win_cred::{
            CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC, FILETIME,
        };
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;

        const ERROR_NOT_FOUND: i32 = 1168;

        let target = "gemini:antigravity-unified";
        let user = "antigravity-unified";
        let target_wide: Vec<u16> = std::ffi::OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let user_wide: Vec<u16> = std::ffi::OsStr::new(user)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let read = || -> Result<Option<String>> {
            let mut cred_ptr: *mut CREDENTIALW = ptr::null_mut();
            let ok =
                unsafe { CredReadW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NOT_FOUND) {
                    return Ok(None);
                }
                anyhow::bail!("Cannot read unified Windows credential: {}", err);
            }
            if cred_ptr.is_null() {
                return Ok(None);
            }
            let result = unsafe {
                let cred = &*cred_ptr;
                let bytes = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(
                        cred.credential_blob,
                        cred.credential_blob_size as usize,
                    )
                };
                String::from_utf8(bytes.to_vec())
                    .context("Unified Windows credential is not valid UTF-8")
            };
            unsafe {
                CredFree(cred_ptr as *mut std::ffi::c_void);
            }
            result.map(Some)
        };

        let write = |value: &str| -> Result<()> {
            let secret = value.as_bytes();
            let cred = CREDENTIALW {
                flags: 0,
                cred_type: CRED_TYPE_GENERIC,
                target_name: target_wide.as_ptr(),
                comment: ptr::null(),
                last_written: FILETIME {
                    dw_low_date_time: 0,
                    dw_high_date_time: 0,
                },
                credential_blob_size: secret.len() as u32,
                credential_blob: secret.as_ptr(),
                persist: CRED_PERSIST_LOCAL_MACHINE,
                attribute_count: 0,
                attributes: ptr::null(),
                target_alias: ptr::null(),
                user_name: user_wide.as_ptr(),
            };
            let ok = unsafe { CredWriteW(&cred, 0) };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                anyhow::bail!("Cannot update unified Windows credential: {}", err);
            }
            Ok(())
        };

        sync_unified_with(account, marker, false, read, write)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn sync_unified_app_keyring_in(
        account: &crate::types::Account,
        marker: bool,
        credential_user_scope: bool,
        keychain: Option<&std::path::Path>,
    ) -> Result<()> {
        let read = || -> Result<Option<String>> {
            let mut cmd = std::process::Command::new("security");
            cmd.args([
                "find-generic-password",
                "-s",
                "gemini",
                "-a",
                "antigravity-unified",
                "-w",
            ]);
            if let Some(path) = keychain {
                cmd.arg(path);
            }
            let output = security_output(cmd, None)?;
            if output.status.success() {
                return Ok(Some(String::from_utf8(output.stdout)?));
            }
            if output.status.code() == Some(44) {
                return Ok(None);
            }
            anyhow::bail!(
                "Cannot read unified Keychain credential (status {:?})",
                output.status.code()
            )
        };
        let write = |value: &str| -> Result<()> {
            let escaped = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\r', "")
                .replace('\n', "");
            let path = keychain
                .map(|p| {
                    format!(
                        " \"{}\"",
                        p.to_string_lossy()
                            .replace('\\', "\\\\")
                            .replace('"', "\\\"")
                    )
                })
                .unwrap_or_default();
            let input = format!(
                "add-generic-password -U -s \"gemini\" -a \"antigravity-unified\" -w \"{}\"{}\n",
                escaped, path
            );
            let mut cmd = std::process::Command::new("security");
            cmd.arg("-i");
            let output = security_output(cmd, Some(input.as_bytes()))?;
            if !output.status.success() {
                anyhow::bail!(
                    "Cannot update unified Keychain credential (status {:?})",
                    output.status.code()
                );
            }
            Ok(())
        };
        sync_unified_with(account, marker, credential_user_scope, read, write)
    }

    /// 返回指定 `~/.gemini` 目录下的 Unified Session 标志文件路径
    pub(super) fn unified_session_flag_path_in_dir(gemini_dir: &Path) -> PathBuf {
        gemini_dir.join(UNIFIED_SESSION_FLAG_FILE)
    }

    /// 判断 Antigravity 2.40.0+ 当前是否处于 Unified Login 槽位（`~/.gemini/antigravity-unified-session` 存在）
    pub fn is_unified_session_active() -> bool {
        dirs::home_dir()
            .map(|h| Self::unified_session_flag_path_in_dir(&h.join(".gemini")).exists())
            .unwrap_or(false)
    }

    /// 清除 `~/.gemini/antigravity-unified-session` 标志文件（best-effort）
    pub fn clear_unified_session_flag() {
        if let Some(home) = dirs::home_dir() {
            let _ = fs::remove_file(Self::unified_session_flag_path_in_dir(
                &home.join(".gemini"),
            ));
        }
    }

    /// 跨平台删除系统凭据库中的指定 `(service, account)` 条目（best-effort，条目不存在不报错）
    pub fn delete_keyring_entry(service: &str, account: &str) {
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("security")
                .args(["delete-generic-password", "-s", service, "-a", account])
                .output();
        }

        #[cfg(target_os = "windows")]
        {
            use crate::switcher::keyring::win_cred::{CredDeleteW, CRED_TYPE_GENERIC};
            use std::os::windows::ffi::OsStrExt;

            let target = format!("{}:{}", service, account);
            let target_wide: Vec<u16> = std::ffi::OsStr::new(&target)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                let _ = CredDeleteW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0);
            }
        }

        #[cfg(target_os = "linux")]
        {
            use std::sync::mpsc;

            if let Ok(child) = std::process::Command::new("secret-tool")
                .args(["clear", "service", service, "username", account])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                let child_pid = child.id();
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(child.wait_with_output());
                });
                if rx.recv_timeout(Duration::from_secs(5)).is_err() {
                    let _ = std::process::Command::new("kill")
                        .args(["-9", &child_pid.to_string()])
                        .output();
                }
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = (service, account);
        }
    }

    /// 写入系统凭据存储区 (macOS Keychain / Windows Credential Manager / Linux Secret Service)
    pub fn write_to_system_keyring(account: &crate::types::Account) -> Result<()> {
        let raw_expiry = account
            .token
            .expiry_timestamp
            .unwrap_or_else(|| chrono::Utc::now().timestamp() + 3600);
        let expiry_secs = if raw_expiry > 10_000_000_000 {
            raw_expiry / 1000
        } else {
            raw_expiry
        };
        let expiry_datetime =
            chrono::DateTime::from_timestamp(expiry_secs, 0).unwrap_or_else(|| chrono::Utc::now());
        let expiry_str = expiry_datetime.to_rfc3339_opts(chrono::SecondsFormat::Micros, true);

        let payload_json = serde_json::json!({
            "token": {
                "access_token": account.token.access_token,
                "token_type": "Bearer",
                "refresh_token": account.token.refresh_token,
                "expiry": expiry_str,
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token_email": account.email,
            "id_token": account.token.id_token
        });

        #[cfg(target_os = "macos")]
        {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            let encoded_payload = STANDARD.encode(payload_json.to_string());
            let full_keyring_value = format!("go-keyring-base64:{}", encoded_payload);

            // 删除旧凭据
            let _ = std::process::Command::new("security")
                .args([
                    "delete-generic-password",
                    "-s",
                    "gemini",
                    "-a",
                    "antigravity",
                ])
                .output();

            // 通过 `security -i` 的 stdin 管道写入新凭据，避免敏感 Token 暴露在进程命令行参数 (argv / ps) 中
            use std::io::Write;
            let mut child = std::process::Command::new("security")
                .arg("-i")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .context("Failed to spawn macOS security command")?;

            if let Some(mut stdin) = child.stdin.take() {
                let escaped = full_keyring_value
                    .replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\r', "")
                    .replace('\n', "");
                let cmd_line = format!(
                    "add-generic-password -U -s \"gemini\" -a \"antigravity\" -w \"{}\" -A\n",
                    escaped
                );
                let _ = stdin.write_all(cmd_line.as_bytes());
            }

            let output = child
                .wait_with_output()
                .context("Failed to wait for macOS security command")?;

            if !output.status.success() {
                let err = String::from_utf8_lossy(&output.stderr);
                tracing::warn!("[Keyring] macOS security command notice: {}", err.trim());
            }
        }

        #[cfg(target_os = "windows")]
        {
            use crate::switcher::keyring::win_cred::{
                CredDeleteW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
                CRED_TYPE_GENERIC, FILETIME,
            };
            use std::os::windows::ffi::OsStrExt;
            use std::ptr;

            let target = "gemini:antigravity";
            let user = "antigravity";
            let payload_str = payload_json.to_string();
            let secret = payload_str.as_bytes();

            let target_wide: Vec<u16> = std::ffi::OsStr::new(target)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let user_wide: Vec<u16> = std::ffi::OsStr::new(user)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();

            let cred = CREDENTIALW {
                flags: 0,
                cred_type: CRED_TYPE_GENERIC,
                target_name: target_wide.as_ptr(),
                comment: ptr::null(),
                last_written: FILETIME {
                    dw_low_date_time: 0,
                    dw_high_date_time: 0,
                },
                credential_blob_size: secret.len() as u32,
                credential_blob: secret.as_ptr(),
                persist: CRED_PERSIST_LOCAL_MACHINE,
                attribute_count: 0,
                attributes: ptr::null(),
                target_alias: ptr::null(),
                user_name: user_wide.as_ptr(),
            };

            unsafe {
                let _ = CredDeleteW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0);
                if CredWriteW(&cred, 0) == 0 {
                    let err = std::io::Error::last_os_error();
                    tracing::warn!("[Keyring] Windows CredWriteW failed: {}", err);
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            use std::io::Write;
            use std::sync::mpsc;

            let payload_bytes = payload_json.to_string().into_bytes();
            let store_to_collection = |collection_opt: Option<&str>| -> Result<()> {
                let mut cmd = std::process::Command::new("secret-tool");
                cmd.arg("store");
                if let Some(col) = collection_opt {
                    cmd.arg(format!("--collection={}", col));
                    cmd.arg("--label=Password for 'antigravity' on 'gemini'");
                } else {
                    cmd.arg("--label=gemini");
                }
                cmd.args(["service", "gemini", "username", "antigravity"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped());

                let mut child = cmd.spawn().context("Failed to spawn secret-tool")?;
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(&payload_bytes);
                }
                let child_pid = child.id();
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(child.wait_with_output());
                });

                match rx.recv_timeout(Duration::from_secs(10)) {
                    Ok(Ok(output)) if output.status.success() => Ok(()),
                    Ok(Ok(output)) => {
                        let err = String::from_utf8_lossy(&output.stderr);
                        anyhow::bail!("secret-tool failed: {}", err.trim())
                    }
                    Ok(Err(e)) => Err(e.into()),
                    Err(_) => {
                        let _ = std::process::Command::new("kill")
                            .args(["-9", &child_pid.to_string()])
                            .output();
                        anyhow::bail!("secret-tool store timed out after 10s (D-Bus unreachable)")
                    }
                }
            };

            if let Err(e) = store_to_collection(Some("/org/freedesktop/secrets/collection/login")) {
                tracing::warn!("[Keyring] Linux login collection write notice: {}", e);
            }
            if let Err(e) = store_to_collection(None) {
                tracing::warn!("[Keyring] Linux default collection write notice: {}", e);
            }
        }

        Ok(())
    }

    /// 写入本地文件凭据回退：仅写入 `jetski-standalone-oauth-token`
    pub fn write_to_file_credentials(account: &crate::types::Account) -> Result<()> {
        let home = dirs::home_dir().context("No home dir")?;
        Self::write_to_file_credentials_in_dir(&home.join(".gemini"), account)
    }

    pub(super) fn write_to_file_credentials_in_dir(
        gemini_dir: &std::path::Path,
        account: &crate::types::Account,
    ) -> Result<()> {
        if !gemini_dir.exists() {
            let _ = fs::create_dir_all(gemini_dir);
        }

        let effective_channel = effective_unified_channel(account);
        let is_unified = is_unified_compatible_account(account);
        let raw_expiry = effective_channel
            .and_then(|c| c.expiry_timestamp)
            .or(account.token.expiry_timestamp)
            .unwrap_or_else(|| chrono::Utc::now().timestamp() + 3600);
        let expiry_secs = if raw_expiry > 10_000_000_000 {
            raw_expiry / 1000
        } else {
            raw_expiry
        };
        let expiry_datetime =
            chrono::DateTime::from_timestamp(expiry_secs, 0).unwrap_or_else(|| chrono::Utc::now());
        let expiry_str = expiry_datetime.to_rfc3339_opts(chrono::SecondsFormat::Micros, true);

        let access_token = effective_channel
            .map(|c| c.access_token.as_str())
            .unwrap_or(account.token.access_token.as_str());
        let refresh_token = effective_channel
            .map(|c| c.refresh_token.as_str())
            .unwrap_or(account.token.refresh_token.as_str());
        let id_token = effective_channel
            .and_then(|c| c.id_token.as_deref())
            .or(account.token.id_token.as_deref());

        // 1. jetski-standalone-oauth-token (经典版与 IDE 语言服务独立降级回退)
        let mut jetski_payload = serde_json::json!({
            "token": {
                "access_token": access_token,
                "token_type": "Bearer",
                "refresh_token": refresh_token,
                "expiry": expiry_str,
                "expires_in": 3599
            },
            "auth_method": "consumer",
            "id_token_email": account.email,
            "id_token": id_token
        });
        if is_unified {
            if let Some(obj) = jetski_payload.as_object_mut() {
                obj.insert("unified".to_string(), serde_json::Value::Bool(true));
            }
        }
        // 经典版与 IDE 语言服务独立降级回退
        let standalone_token_path = gemini_dir.join("jetski-standalone-oauth-token");
        let _ = crate::storage::atomic_write_secure(
            &standalone_token_path,
            &serde_json::to_string_pretty(&jetski_payload)?,
        );

        Ok(())
    }
    /// 热切号文件凭据落盘保障（Fixes #4026 对齐主分支）
    ///
    /// 在热切号路径终止 language_server 子进程之前调用，确认
    /// `~/.gemini/jetski-standalone-oauth-token` 已被操作系统真实持久化并可读。
    pub fn ensure_file_credentials_flushed(account: &crate::types::Account) {
        let gemini_dir = match dirs::home_dir() {
            Some(h) => h.join(".gemini"),
            None => return,
        };
        let token_path = gemini_dir.join("jetski-standalone-oauth-token");

        let verified = fs::read_to_string(&token_path)
            .ok()
            .filter(|s| !s.is_empty() && s.contains(&account.email))
            .is_some();

        if !verified {
            tracing::warn!("[Desktop] Hot switch: jetski-standalone-oauth-token not yet flushed; retrying write before kill.");
            let _ = Self::write_to_file_credentials(account);
            std::thread::sleep(Duration::from_millis(100));
        } else {
            tracing::info!(
                "[Desktop] Hot switch: jetski-standalone-oauth-token confirmed flushed for {}; safe to terminate language_server.",
                account.email
            );
        }
    }

    /// 清理指定目录集合下的陈旧会话 scope 与登录状态缓存（纯路径版本，便于单测）
    pub(super) fn clean_stale_session_caches_in_dirs(gemini_dir: &Path, app_data_dirs: &[PathBuf]) {
        let clean_dir = |dir: &Path| {
            if !dir.exists() {
                return;
            }
            let _ = fs::remove_file(dir.join("credential-user-scope"));
            let _ = fs::remove_file(dir.join("needs-auth-cache.json"));
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            if name.starts_with("needs-auth-cache-") {
                                let _ = fs::remove_file(&path);
                            }
                        }
                    }
                }
            }
        };

        clean_dir(gemini_dir);
        clean_dir(&gemini_dir.join("antigravity"));
        for app_dir in app_data_dirs {
            clean_dir(app_dir);
        }
    }

    /// 清理 2.34.0+ / 2.40.0+ 客户端在会话切换时的陈旧缓存（解决 Issue #4026 及 Unified 槽位残留根因）
    pub fn clean_stale_session_caches() {
        if let Some(home) = dirs::home_dir() {
            let gemini_dir = home.join(".gemini");
            let app_data_dirs = Self::collect_classic_app_data_dirs();
            Self::clean_stale_session_caches_in_dirs(&gemini_dir, &app_data_dirs);
        }
    }

    /// 从 JWT `id_token` 的 payload 段安全提取 `email` 声明（无网络调用、无验签需求）
    pub fn extract_email_from_jwt(jwt: &str) -> Option<String> {
        use base64::{engine::general_purpose, Engine as _};
        let payload_b64 = jwt.trim().split('.').nth(1)?;
        let decoded = general_purpose::URL_SAFE_NO_PAD
            .decode(payload_b64)
            .or_else(|_| general_purpose::URL_SAFE.decode(payload_b64))
            .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(payload_b64))
            .or_else(|_| general_purpose::STANDARD.decode(payload_b64))
            .ok()?;
        let val: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
        val.get("email")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.contains('@'))
            .map(|s| s.to_string())
    }

    /// 解析 Keyring / OAuth JSON 载荷及其元数据 (`auth_method` / `unified`)
    pub fn parse_credential_metadata(raw: &str) -> Option<KeyringCredential> {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let json_str = if let Some(b64) = trimmed.strip_prefix("go-keyring-base64:") {
            let bytes = STANDARD.decode(b64.trim()).ok()?;
            String::from_utf8(bytes).ok()?
        } else {
            trimmed.to_string()
        };

        let val: serde_json::Value = serde_json::from_str(&json_str).ok()?;
        let refresh_token = val
            .get("token")
            .and_then(|t| t.get("refresh_token"))
            .and_then(|v| v.as_str())
            .or_else(|| val.get("refresh_token").and_then(|v| v.as_str()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let email = val
            .get("id_token_email")
            .and_then(|v| v.as_str())
            .or_else(|| val.get("email").and_then(|v| v.as_str()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                val.get("id_token")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        val.get("token")
                            .and_then(|t| t.get("id_token"))
                            .and_then(|v| v.as_str())
                    })
                    .and_then(Self::extract_email_from_jwt)
            });

        let auth_method = val
            .get("auth_method")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let unified = val
            .get("unified")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        if refresh_token.is_none() && email.is_none() {
            return None;
        }
        Some(KeyringCredential {
            refresh_token,
            email,
            auth_method,
            unified,
        })
    }

    /// 解析 Keyring / OAuth JSON 载荷中的 `(refresh_token, email)`
    pub fn parse_credential_payload(raw: &str) -> Option<(Option<String>, Option<String>)> {
        let cred = Self::parse_credential_metadata(raw)?;
        Some((cred.refresh_token, cred.email))
    }

    /// 跨平台读取系统级钥匙串/凭据管理器中指定 `(service, account)` 的 `(refresh_token, email)`
    /// - macOS: Keychain (`security find-generic-password -s <service> -a <account> -w`)
    /// - Windows: Credential Manager (`CredReadW("<service>:<account>")`)
    /// - Linux: Secret Service (`secret-tool lookup service <service> username <account>`, 带 5s 超时保护)
    pub fn read_keyring_entry_metadata(service: &str, account: &str) -> Option<KeyringCredential> {
        #[cfg(target_os = "macos")]
        {
            let output = std::process::Command::new("security")
                .args(["find-generic-password", "-s", service, "-a", account, "-w"])
                .output()
                .ok()?;
            if !output.status.success() {
                return None;
            }
            let raw = String::from_utf8_lossy(&output.stdout);
            return Self::parse_credential_metadata(&raw);
        }

        #[cfg(target_os = "windows")]
        {
            use crate::switcher::keyring::win_cred::{
                CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
            };
            use std::os::windows::ffi::OsStrExt;
            use std::ptr;

            let target = format!("{}:{}", service, account);
            let target_wide: Vec<u16> = std::ffi::OsStr::new(&target)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut cred_ptr: *mut CREDENTIALW = ptr::null_mut();
            unsafe {
                if CredReadW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) != 0
                    && !cred_ptr.is_null()
                {
                    let cred = &*cred_ptr;
                    let slice = std::slice::from_raw_parts(
                        cred.credential_blob,
                        cred.credential_blob_size as usize,
                    );
                    let raw = String::from_utf8_lossy(slice).into_owned();
                    CredFree(cred_ptr as *mut std::ffi::c_void);
                    return Self::parse_credential_metadata(&raw);
                }
            }
            None
        }

        #[cfg(target_os = "linux")]
        {
            use std::sync::mpsc;

            let lookup_raw = |collection: Option<&str>| -> Option<std::result::Result<String, ()>> {
                let mut args = vec!["lookup".to_string()];
                if let Some(col) = collection {
                    args.push(format!("--collection={}", col));
                }
                args.extend([
                    "service".to_string(),
                    service.to_string(),
                    "username".to_string(),
                    account.to_string(),
                ]);
                let mut cmd = std::process::Command::new("secret-tool");
                cmd.args(&args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped());
                let child = cmd.spawn().ok()?;
                let child_pid = child.id();
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(child.wait_with_output());
                });
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(Ok(output)) if output.status.success() => {
                        Some(Ok(String::from_utf8_lossy(&output.stdout).into_owned()))
                    }
                    Ok(Ok(output)) if output.status.code() == Some(1) => {
                        let _ = output;
                        None
                    }
                    Ok(Ok(_)) => Some(Err(())),
                    Ok(Err(_)) => Some(Err(())),
                    Err(_) => {
                        let _ = std::process::Command::new("kill")
                            .args(["-9", &child_pid.to_string()])
                            .output();
                        Some(Err(()))
                    }
                }
            };

            match lookup_raw(Some(unified_linux_args::LOGIN_COLLECTION)) {
                Some(Ok(raw)) => return Self::parse_credential_metadata(&raw),
                Some(Err(())) => return None,
                None => {
                    if let Some(raw) = lookup_raw(None).and_then(|res| res.ok()) {
                        return Self::parse_credential_metadata(&raw);
                    }
                }
            }
            return None;
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = (service, account);
            None
        }
    }

    pub fn read_keyring_entry(
        service: &str,
        account: &str,
    ) -> Option<(Option<String>, Option<String>)> {
        Self::read_keyring_entry_metadata(service, account)
            .map(|cred| (cred.refresh_token, cred.email))
    }

    /// 按 slottedTokenStorage 槽位优先级读取系统凭据（纯函数，便于单测隔离系统 Keyring）
    pub(super) fn read_system_keyring_credential_with<F>(
        unified_active: bool,
        reader: F,
    ) -> Option<(Option<String>, Option<String>)>
    where
        F: Fn(&str, &str) -> Option<(Option<String>, Option<String>)>,
    {
        if unified_active {
            reader(KEYRING_SERVICE, KEYRING_UNIFIED_ACCOUNT)
                .or_else(|| reader(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT))
        } else {
            reader(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT)
        }
    }

    /// 跨平台读取系统级钥匙串/凭据管理器中当前活跃槽位的 `(refresh_token, email)`
    /// 当 `~/.gemini/antigravity-unified-session` 存在时优先读取 `gemini:antigravity-unified`，
    /// 否则仅读取 `gemini:antigravity`（对齐 Antigravity 2.40.0 `slottedTokenStorage`）。
    pub fn read_system_keyring_credential() -> Option<(Option<String>, Option<String>)> {
        Self::read_system_keyring_credential_with(
            Self::is_unified_session_active(),
            Self::read_keyring_entry,
        )
    }

    /// 读取 Legacy 槽位 (`gemini` / `antigravity`) 的 `(refresh_token, email)`
    pub fn read_legacy_system_keyring_credential() -> Option<(Option<String>, Option<String>)> {
        Self::read_keyring_entry(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT)
    }

    /// 读取 Unified 槽位 (`gemini` / `antigravity-unified`) 的 `(refresh_token, email)`
    pub fn read_unified_system_keyring_credential() -> Option<(Option<String>, Option<String>)> {
        Self::read_keyring_entry(KEYRING_SERVICE, KEYRING_UNIFIED_ACCOUNT)
    }

    /// 跨平台读取系统级钥匙串/凭据管理器中当前活跃槽位的凭据与元数据
    pub fn read_system_keyring_metadata() -> Option<KeyringCredential> {
        if Self::is_unified_session_active() {
            Self::read_keyring_entry_metadata(KEYRING_SERVICE, KEYRING_UNIFIED_ACCOUNT).or_else(
                || Self::read_keyring_entry_metadata(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT),
            )
        } else {
            Self::read_keyring_entry_metadata(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT)
        }
    }

    /// 读取 Legacy 槽位 (`gemini` / `antigravity`) 的凭据与元数据
    pub fn read_legacy_system_keyring_metadata() -> Option<KeyringCredential> {
        Self::read_keyring_entry_metadata(KEYRING_SERVICE, KEYRING_LEGACY_ACCOUNT)
    }

    /// 读取 Unified 槽位 (`gemini` / `antigravity-unified`) 的凭据与元数据
    pub fn read_unified_system_keyring_metadata() -> Option<KeyringCredential> {
        Self::read_keyring_entry_metadata(KEYRING_SERVICE, KEYRING_UNIFIED_ACCOUNT)
    }

    /// 读取桌面端文件凭据回退 `~/.gemini/jetski-standalone-oauth-token` 的凭据与元数据
    pub fn read_jetski_standalone_metadata() -> Option<KeyringCredential> {
        let home = dirs::home_dir()?;
        let path = home.join(".gemini").join("jetski-standalone-oauth-token");
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                return Self::parse_credential_metadata(&content);
            }
        }
        None
    }

    /// 读取桌面端文件凭据回退 `~/.gemini/jetski-standalone-oauth-token`（当系统 Keyring 不可用或被拒访问时使用）
    pub fn read_jetski_standalone_credential() -> Option<(Option<String>, Option<String>)> {
        let home = dirs::home_dir()?;
        let path = home.join(".gemini").join("jetski-standalone-oauth-token");
        if path.exists() {
            if let Ok(content) = fs::read_to_string(&path) {
                return Self::parse_credential_payload(&content);
            }
        }
        None
    }
}
