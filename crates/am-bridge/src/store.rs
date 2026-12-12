//! SQLite 存储：OAuth 客户端 / 授权码 / Token / 配对码 / 审计日志。
//!
//! 所有敏感值（配对码、授权码、Token）在库中只保存 SHA-256 哈希，
//! 明文仅在生成的一瞬间返回给前端。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::state::BridgeError;

pub const PAIRING_CODE_TTL_SECS: i64 = 120;
pub const AUTH_CODE_TTL_SECS: i64 = 60;
pub const ACCESS_TOKEN_TTL_SECS: i64 = 3600;
pub const REFRESH_TOKEN_TTL_SECS: i64 = 30 * 24 * 3600;
const AUDIT_KEEP_ROWS: i64 = 300;

/// Crockford Base32（排除 I/L/O/U），用于生成易读配对码。
const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn sha256_hex(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.as_bytes());
    hex::encode(hasher.finalize())
}

fn random_token(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    rand::thread_rng().fill(&mut buf[..]);
    hex::encode(buf)
}

/// 生成 `XXXX-XXXX` 形式的配对码明文。
pub fn generate_pairing_code_plain() -> String {
    let mut rng = rand::thread_rng();
    let mut chars = String::with_capacity(8);
    for _ in 0..8 {
        let idx = rng.gen_range(0..CROCKFORD.len());
        chars.push(CROCKFORD[idx] as char);
    }
    format!("{}-{}", &chars[0..4], &chars[4..8])
}

/// 归一并校验配对码输入（大小写、连字符、易混淆字符）。
pub fn normalize_pairing_code(raw: &str) -> Option<String> {
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .map(|c| match c {
            'I' | 'L' => '1',
            'O' => '0',
            'U' => 'V',
            other => other,
        })
        .collect();
    if compact.len() != 8 || !compact.chars().all(|c| CROCKFORD.contains(&(c as u8))) {
        return None;
    }
    Some(compact)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthGrant {
    pub family_id: String,
    pub client_id: String,
    pub client_name: String,
    pub redirect_host: String,
    pub alias: Option<String>,
    pub created_at: i64,
    pub last_seen_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: i64,
    pub tool_name: String,
    pub summary: String,
    pub ok: bool,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairingCodeRecord {
    pub code: String,
    pub expires_at: i64,
}

/// 已消费授权码的中间数据：(client_id, redirect_uri, code_challenge, method, family_id)
pub type ConsumedAuthCode = (String, String, String, String, String);

/// 授权码校验-消费结果：只有全部参数校验通过才会真正标记 used
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthCodeConsumeResult {
    Consumed { family_id: String },
    InvalidOrExpired,
    ClientMismatch,
    RedirectMismatch,
    PkceFailed,
}

/// 动态客户端注册上限
pub const MAX_OAUTH_CLIENTS: i64 = 200;
/// 无活跃授权时允许清理的客户端最小年龄（秒）
const STALE_CLIENT_TTL_SECS: i64 = 30 * 24 * 3600;

/// 桥接存储（线程安全，内部串行化 SQLite 访问）。
pub struct BridgeStore {
    conn: Mutex<Connection>,
}

impl BridgeStore {
    /// 打开/创建 `<base_dir>/bridge.db`。
    pub fn open(base_dir: &Path) -> Result<Self, BridgeError> {
        std::fs::create_dir_all(base_dir)?;
        let db_path: PathBuf = base_dir.join("bridge.db");
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS oauth_clients(
                 client_id TEXT PRIMARY KEY,
                 client_name TEXT NOT NULL,
                 redirect_uris TEXT NOT NULL,
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS oauth_codes(
                 code_hash TEXT PRIMARY KEY,
                 client_id TEXT NOT NULL,
                 redirect_uri TEXT NOT NULL,
                 code_challenge TEXT NOT NULL,
                 code_challenge_method TEXT NOT NULL DEFAULT 'S256',
                 family_id TEXT NOT NULL,
                 expires_at INTEGER NOT NULL,
                 used INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS oauth_grants(
                 family_id TEXT PRIMARY KEY,
                 client_id TEXT NOT NULL,
                 client_name TEXT NOT NULL,
                 redirect_host TEXT NOT NULL,
                 alias TEXT,
                 created_at INTEGER NOT NULL,
                 last_seen_at INTEGER NOT NULL,
                 revoked INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS oauth_tokens(
                 token_hash TEXT PRIMARY KEY,
                 token_type TEXT NOT NULL,
                 family_id TEXT NOT NULL,
                 expires_at INTEGER NOT NULL,
                 revoked INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_tokens_family ON oauth_tokens(family_id);
             CREATE TABLE IF NOT EXISTS pairing_codes(
                 code_hash TEXT PRIMARY KEY,
                 expires_at INTEGER NOT NULL,
                 used INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS audit_logs(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 ts INTEGER NOT NULL,
                 tool_name TEXT NOT NULL,
                 summary TEXT NOT NULL,
                 ok INTEGER NOT NULL,
                 duration_ms INTEGER NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---------- 配对码 ----------

    /// 生成一个 2 分钟有效、一次性使用的配对码，返回明文。
    pub fn issue_pairing_code(&self) -> Result<PairingCodeRecord, BridgeError> {
        let now = chrono::Utc::now().timestamp();
        let plain = generate_pairing_code_plain();
        let compact = normalize_pairing_code(&plain)
            .ok_or_else(|| BridgeError::Internal("pairing code generation failed".into()))?;
        let hash = sha256_hex(&compact);
        let conn = self.lock();
        // 顺手清理过期记录
        conn.execute(
            "DELETE FROM pairing_codes WHERE expires_at < ?1",
            params![now],
        )?;
        conn.execute(
            "INSERT INTO pairing_codes(code_hash, expires_at, used, created_at) VALUES (?1, ?2, 0, ?3)",
            params![hash, now + PAIRING_CODE_TTL_SECS, now],
        )?;
        Ok(PairingCodeRecord {
            code: plain,
            expires_at: now + PAIRING_CODE_TTL_SECS,
        })
    }

    /// 消费配对码：成功返回 true 并标记已用（原子）。
    pub fn consume_pairing_code(&self, raw: &str) -> Result<bool, BridgeError> {
        let compact = match normalize_pairing_code(raw) {
            Some(c) => c,
            None => return Ok(false),
        };
        let hash = sha256_hex(&compact);
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE pairing_codes SET used = 1
             WHERE code_hash = ?1 AND used = 0 AND expires_at > ?2",
            params![hash, now],
        )?;
        Ok(affected == 1)
    }

    // ---------- OAuth 客户端 ----------

    pub fn register_client(
        &self,
        client_name: &str,
        redirect_uris: &[String],
    ) -> Result<String, BridgeError> {
        let client_id = format!("amb_{}", random_token(12));
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM oauth_clients", [], |r| r.get(0))?;
        if count >= MAX_OAUTH_CLIENTS {
            // 先回收长期未授权且无活跃 grant 的客户端，仍超限则拒绝注册
            conn.execute(
                "DELETE FROM oauth_clients
                 WHERE created_at < ?1
                   AND client_id NOT IN (SELECT client_id FROM oauth_grants WHERE revoked = 0)",
                params![now - STALE_CLIENT_TTL_SECS],
            )?;
            let remaining: i64 =
                conn.query_row("SELECT COUNT(*) FROM oauth_clients", [], |r| r.get(0))?;
            if remaining >= MAX_OAUTH_CLIENTS {
                return Err(BridgeError::Invalid(format!(
                    "too many registered oauth clients (limit {}), please revoke unused grants first",
                    MAX_OAUTH_CLIENTS
                )));
            }
        }
        conn.execute(
            "INSERT INTO oauth_clients(client_id, client_name, redirect_uris, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![client_id, client_name, serde_json::to_string(redirect_uris)?, now],
        )?;
        Ok(client_id)
    }

    pub fn client_meta(
        &self,
        client_id: &str,
    ) -> Result<Option<(String, Vec<String>)>, BridgeError> {
        let conn = self.lock();
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT client_name, redirect_uris FROM oauth_clients WHERE client_id = ?1",
                params![client_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((name, uris)) => {
                let parsed: Vec<String> = serde_json::from_str(&uris).unwrap_or_default();
                Ok(Some((name, parsed)))
            }
            None => Ok(None),
        }
    }

    // ---------- 授权码 ----------

    /// 签发授权码，返回明文 code。
    #[allow(clippy::too_many_arguments)]
    pub fn issue_auth_code(
        &self,
        client_id: &str,
        redirect_uri: &str,
        code_challenge: &str,
        code_challenge_method: &str,
        family_id: &str,
    ) -> Result<String, BridgeError> {
        let plain = random_token(24);
        let hash = sha256_hex(&plain);
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO oauth_codes(code_hash, client_id, redirect_uri, code_challenge, code_challenge_method, family_id, expires_at, used)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
            params![hash, client_id, redirect_uri, code_challenge, code_challenge_method, family_id, now + AUTH_CODE_TTL_SECS],
        )?;
        Ok(plain)
    }

    /// 校验并原子消费授权码，返回 (client_id, redirect_uri, code_challenge, method, family_id)。
    pub fn consume_auth_code(&self, code: &str) -> Result<Option<ConsumedAuthCode>, BridgeError> {
        let hash = sha256_hex(code);
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        let row: Option<ConsumedAuthCode> = conn
            .query_row(
                "SELECT client_id, redirect_uri, code_challenge, code_challenge_method, family_id
                 FROM oauth_codes WHERE code_hash = ?1 AND used = 0 AND expires_at > ?2",
                params![hash, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if row.is_some() {
            conn.execute(
                "UPDATE oauth_codes SET used = 1 WHERE code_hash = ?1",
                params![hash],
            )?;
        }
        Ok(row)
    }

    /// 校验全部参数后原子消费授权码：校验失败不消耗 code（避免攻击者烧掉合法客户端的 code）
    pub fn verify_and_consume_auth_code(
        &self,
        code: &str,
        client_id: &str,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<AuthCodeConsumeResult, BridgeError> {
        let hash = sha256_hex(code);
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        let row: Option<(String, String, String, String)> = conn
            .query_row(
                "SELECT client_id, redirect_uri, code_challenge, family_id
                 FROM oauth_codes WHERE code_hash = ?1 AND used = 0 AND expires_at > ?2",
                params![hash, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((stored_client, stored_redirect, challenge, family_id)) = row else {
            return Ok(AuthCodeConsumeResult::InvalidOrExpired);
        };
        if !client_id.trim().is_empty() && client_id != stored_client {
            return Ok(AuthCodeConsumeResult::ClientMismatch);
        }
        if !redirect_uri.trim().is_empty() && redirect_uri != stored_redirect {
            return Ok(AuthCodeConsumeResult::RedirectMismatch);
        }
        if !verify_pkce_s256(code_verifier, &challenge) {
            return Ok(AuthCodeConsumeResult::PkceFailed);
        }
        let affected = conn.execute(
            "UPDATE oauth_codes SET used = 1 WHERE code_hash = ?1 AND used = 0",
            params![hash],
        )?;
        if affected == 1 {
            Ok(AuthCodeConsumeResult::Consumed { family_id })
        } else {
            Ok(AuthCodeConsumeResult::InvalidOrExpired)
        }
    }

    // ---------- 授权家族与 Token ----------

    /// 批准授权，建立 grant 家族。
    pub fn create_grant(
        &self,
        client_id: &str,
        client_name: &str,
        redirect_host: &str,
    ) -> Result<String, BridgeError> {
        let family_id = format!("fam_{}", random_token(10));
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO oauth_grants(family_id, client_id, client_name, redirect_host, alias, created_at, last_seen_at, revoked)
             VALUES (?1, ?2, ?3, ?4, ?2, ?5, ?5, 0)",
            params![family_id, client_id, client_name, redirect_host, now],
        )?;
        Ok(family_id)
    }

    /// 为家族签发 access + refresh token，返回明文。
    pub fn issue_tokens(&self, family_id: &str) -> Result<(String, String), BridgeError> {
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        Self::issue_tokens_on_conn(&conn, family_id, now)
    }

    fn issue_tokens_on_conn(
        conn: &Connection,
        family_id: &str,
        now: i64,
    ) -> Result<(String, String), BridgeError> {
        let access = random_token(32);
        let refresh = random_token(32);
        conn.execute(
            "INSERT INTO oauth_tokens(token_hash, token_type, family_id, expires_at, revoked, created_at)
             VALUES (?1, 'access', ?2, ?3, 0, ?4)",
            params![sha256_hex(&access), family_id, now + ACCESS_TOKEN_TTL_SECS, now],
        )?;
        conn.execute(
            "INSERT INTO oauth_tokens(token_hash, token_type, family_id, expires_at, revoked, created_at)
             VALUES (?1, 'refresh', ?2, ?3, 0, ?4)",
            params![sha256_hex(&refresh), family_id, now + REFRESH_TOKEN_TTL_SECS, now],
        )?;
        Ok((access, refresh))
    }

    /// 校验 access token，成功返回 family_id 并刷新 grant 活跃时间。
    pub fn validate_access_token(&self, token: &str) -> Result<Option<String>, BridgeError> {
        let hash = sha256_hex(token);
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        let family: Option<String> = conn
            .query_row(
                "SELECT family_id FROM oauth_tokens
                 WHERE token_hash = ?1 AND token_type = 'access' AND revoked = 0 AND expires_at > ?2",
                params![hash, now],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(fam) = &family {
            conn.execute(
                "UPDATE oauth_grants SET last_seen_at = ?1 WHERE family_id = ?2 AND revoked = 0",
                params![now, fam],
            )?;
            let revoked: Option<i64> = conn
                .query_row(
                    "SELECT revoked FROM oauth_grants WHERE family_id = ?1",
                    params![fam],
                    |r| r.get(0),
                )
                .optional()?;
            if revoked.unwrap_or(1) != 0 {
                return Ok(None);
            }
        }
        Ok(family)
    }

    /// 使用 refresh token 轮换：成功返回 (family_id, new_access, new_refresh)。
    /// 全程在单个 SQLite IMMEDIATE 事务内原子完成；若检测到已作废 refresh 被重放，则吊销整个家族。
    pub fn rotate_refresh_token(
        &self,
        refresh: &str,
    ) -> Result<Option<(String, String, String)>, BridgeError> {
        let hash = sha256_hex(refresh);
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let row: Option<(String, i64, i64)> = tx
            .query_row(
                "SELECT family_id, revoked, expires_at FROM oauth_tokens
                 WHERE token_hash = ?1 AND token_type = 'refresh'",
                params![hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (family_id, revoked, expires_at) = match row {
            Some(v) => v,
            None => return Ok(None),
        };
        if revoked != 0 {
            // 重放已作废的 refresh token：在同一事务内吊销整族（含所有 access/refresh）
            tx.execute(
                "UPDATE oauth_grants SET revoked = 1 WHERE family_id = ?1",
                params![family_id],
            )?;
            tx.execute(
                "UPDATE oauth_tokens SET revoked = 1 WHERE family_id = ?1",
                params![family_id],
            )?;
            tx.commit()?;
            return Ok(None);
        }
        if expires_at <= now {
            return Ok(None);
        }
        let still_active: Option<i64> = tx
            .query_row(
                "SELECT revoked FROM oauth_grants WHERE family_id = ?1",
                params![family_id],
                |r| r.get(0),
            )
            .optional()?;
        if still_active.unwrap_or(1) != 0 {
            return Ok(None);
        }
        tx.execute(
            "UPDATE oauth_tokens SET revoked = 1 WHERE token_hash = ?1",
            params![hash],
        )?;
        let (access, refresh_new) = Self::issue_tokens_on_conn(&tx, &family_id, now)?;
        tx.commit()?;
        Ok(Some((family_id, access, refresh_new)))
    }

    pub fn list_grants(&self) -> Result<Vec<OAuthGrant>, BridgeError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT family_id, client_id, client_name, redirect_host, alias, created_at, last_seen_at
             FROM oauth_grants WHERE revoked = 0 ORDER BY last_seen_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(OAuthGrant {
                family_id: r.get(0)?,
                client_id: r.get(1)?,
                client_name: r.get(2)?,
                redirect_host: r.get(3)?,
                alias: r.get(4)?,
                created_at: r.get(5)?,
                last_seen_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn revoke_grant(&self, family_id: &str) -> Result<bool, BridgeError> {
        let conn = self.lock();
        let affected = conn.execute(
            "UPDATE oauth_grants SET revoked = 1 WHERE family_id = ?1 AND revoked = 0",
            params![family_id],
        )?;
        conn.execute(
            "UPDATE oauth_tokens SET revoked = 1 WHERE family_id = ?1",
            params![family_id],
        )?;
        Ok(affected > 0)
    }

    pub fn revoke_all_grants(&self) -> Result<usize, BridgeError> {
        let conn = self.lock();
        let affected = conn.execute("UPDATE oauth_grants SET revoked = 1 WHERE revoked = 0", [])?;
        conn.execute("UPDATE oauth_tokens SET revoked = 1", [])?;
        Ok(affected)
    }

    // ---------- 审计 ----------

    pub fn record_audit(
        &self,
        tool_name: &str,
        summary: &str,
        ok: bool,
        duration_ms: i64,
    ) -> Result<(), BridgeError> {
        let now = chrono::Utc::now().timestamp();
        let conn = self.lock();
        conn.execute(
            "INSERT INTO audit_logs(ts, tool_name, summary, ok, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![now, tool_name, summary, if ok { 1 } else { 0 }, duration_ms],
        )?;
        conn.execute(
            "DELETE FROM audit_logs WHERE id <= (SELECT MAX(id) FROM audit_logs) - ?1",
            params![AUDIT_KEEP_ROWS],
        )?;
        Ok(())
    }

    pub fn list_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, BridgeError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, ts, tool_name, summary, ok, duration_ms FROM audit_logs ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(AuditEntry {
                id: r.get(0)?,
                ts: r.get(1)?,
                tool_name: r.get(2)?,
                summary: r.get(3)?,
                ok: r.get::<_, i64>(4)? != 0,
                duration_ms: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

/// PKCE S256 校验。
pub fn verify_pkce_s256(code_verifier: &str, expected_challenge: &str) -> bool {
    if expected_challenge.is_empty() {
        return true; // 无 challenge 时（兼容不支持 PKCE 的旧客户端）
    }
    let mut hasher = Sha256::new();
    hasher.update(code_verifier.as_bytes());
    let digest = hasher.finalize();
    use base64::Engine;
    let computed = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
    constant_time_eq(computed.as_bytes(), expected_challenge.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (BridgeStore, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = BridgeStore::open(dir.path()).unwrap();
        (store, dir)
    }

    #[test]
    fn pairing_code_is_single_use_and_normalized() {
        let (s, _d) = store();
        let rec = s.issue_pairing_code().unwrap();
        let lowercase = rec.code.to_ascii_lowercase();
        assert!(s.consume_pairing_code(&lowercase).unwrap());
        assert!(!s.consume_pairing_code(&rec.code).unwrap());
        assert!(!s.consume_pairing_code("ZZZZ-ZZZZ").unwrap());
    }

    #[test]
    fn auth_code_and_pkce_roundtrip() {
        let (s, _d) = store();
        let verifier = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUV";
        let mut h = Sha256::new();
        h.update(verifier.as_bytes());
        use base64::Engine;
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(h.finalize());

        let code = s
            .issue_auth_code("client", "https://x/cb", &challenge, "S256", "fam_x")
            .unwrap();
        let consumed = s.consume_auth_code(&code).unwrap().expect("code valid");
        assert_eq!(consumed.0, "client");
        assert!(verify_pkce_s256(verifier, &consumed.2));
        assert!(!verify_pkce_s256("wrong-verifier", &consumed.2));
        assert!(
            s.consume_auth_code(&code).unwrap().is_none(),
            "code is single use"
        );
    }

    #[test]
    fn access_token_validates_and_revocation_blocks() {
        let (s, _d) = store();
        let fam = s
            .create_grant("c1", "Google", "oauth-redirect.googleusercontent.com")
            .unwrap();
        let (access, refresh) = s.issue_tokens(&fam).unwrap();
        assert_eq!(
            s.validate_access_token(&access).unwrap().as_deref(),
            Some(fam.as_str())
        );
        assert_eq!(s.list_grants().unwrap().len(), 1);
        assert!(s.revoke_grant(&fam).unwrap());
        assert!(s.validate_access_token(&access).unwrap().is_none());
        assert!(s.rotate_refresh_token(&refresh).unwrap().is_none());
        assert!(s.list_grants().unwrap().is_empty());
    }

    #[test]
    fn refresh_rotation_and_replay_detection() {
        let (s, _d) = store();
        let fam = s.create_grant("c1", "Google", "host").unwrap();
        let (_a1, r1) = s.issue_tokens(&fam).unwrap();
        let rotated = s.rotate_refresh_token(&r1).unwrap().expect("rotate ok");
        let (_fam2, new_access, new_refresh) = rotated;
        assert!(s.validate_access_token(&new_access).unwrap().is_some());
        // 重放旧 refresh 应导致整族吊销
        assert!(s.rotate_refresh_token(&r1).unwrap().is_none());
        assert!(s.validate_access_token(&new_access).unwrap().is_none());
        assert!(s.rotate_refresh_token(&new_refresh).unwrap().is_none());
    }

    #[test]
    fn grant_needs_valid_access_preconditions() {
        let (s, _d) = store();
        // 无 grant 的 access token 应视为无效
        assert!(s.validate_access_token("deadbeef").unwrap().is_none());
    }

    #[test]
    fn concurrent_refresh_rotation_is_atomic_and_replay_revokes_family() {
        let (s, _d) = store();
        let s = std::sync::Arc::new(s);
        let fam = s.create_grant("c1", "Google", "host").unwrap();
        let (_a1, r1) = s.issue_tokens(&fam).unwrap();

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut handles = Vec::new();
        for _ in 0..2 {
            let store_c = std::sync::Arc::clone(&s);
            let bar_c = std::sync::Arc::clone(&barrier);
            let tok = r1.clone();
            handles.push(std::thread::spawn(move || {
                bar_c.wait();
                store_c.rotate_refresh_token(&tok).unwrap()
            }));
        }
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let successes: Vec<_> = results.into_iter().flatten().collect();
        assert_eq!(
            successes.len(),
            1,
            "并发轮换同一个 refresh 最多只能有一次成功"
        );

        // 第二个并发请求触发重放检测后，整个家族和刚签发的新 access 也已被吊销
        let (_fam_id, winner_access, winner_refresh) = &successes[0];
        assert!(s.validate_access_token(winner_access).unwrap().is_none());
        assert!(s.rotate_refresh_token(winner_refresh).unwrap().is_none());
        assert!(s.list_grants().unwrap().is_empty());
    }
}
