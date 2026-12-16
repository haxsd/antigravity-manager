use crate::types::Account;
use anyhow::{Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SNAPSHOT_DEDUP_WINDOW_MS: i64 = 5 * 60 * 1000;
const MAX_QUOTA_SERIES_DEFAULT_HOURS: i64 = 24;
const MAX_QUOTA_SERIES_POINTS: usize = 240;
const DRAIN_MIN_GAP_MS: i64 = 60 * 1000;
const DRAIN_MAX_GAP_MS: i64 = 12 * 60 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchEventRecord {
    pub id: i64,
    pub ts_ms: i64,
    pub from_account_id: Option<String>,
    pub from_email: Option<String>,
    pub to_account_id: String,
    pub to_email: String,
    pub trigger: String,
    pub reason: Option<String>,
    pub success: bool,
    pub duration_ms: i64,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewSwitchEvent {
    pub ts_ms: i64,
    pub from_account_id: Option<String>,
    pub from_email: Option<String>,
    pub to_account_id: String,
    pub to_email: String,
    pub trigger: String,
    pub reason: Option<String>,
    pub success: bool,
    pub duration_ms: i64,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSnapshotPoint {
    pub ts_ms: i64,
    pub account_id: String,
    pub email: String,
    pub gemini_pct: Option<f64>,
    pub claude_pct: Option<f64>,
    pub is_rate_limited: bool,
}

#[derive(Debug, Clone)]
pub struct NewQuotaSnapshot {
    pub ts_ms: i64,
    pub account_id: String,
    pub email: String,
    pub gemini_pct: Option<f64>,
    pub claude_pct: Option<f64>,
    pub subscription_tier: Option<String>,
    pub is_rate_limited: bool,
    pub is_restricted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountOpsSummary {
    pub account_id: String,
    pub email: String,
    pub tier: String,
    pub is_restricted: bool,
    pub gemini_pct: Option<f64>,
    pub claude_pct: Option<f64>,
    pub earliest_reset_at: Option<i64>,
    pub switch_in_count: u64,
    pub auto_switch_out_count: u64,
    pub rate_limit_count: u64,
    pub gemini_drain_per_hour: Option<f64>,
    pub claude_drain_per_hour: Option<f64>,
    pub est_gemini_hours_left: Option<f64>,
    pub est_claude_hours_left: Option<f64>,
    pub snapshot_count: u64,
    pub last_snapshot_ts_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OpsAnalyticsReport {
    pub total_switches: u64,
    pub manual_switches: u64,
    pub smart_switches: u64,
    pub auto_switches: u64,
    pub failed_switches: u64,
    pub rate_limit_events: u64,
    pub avg_switch_duration_ms: u64,
    pub tracked_account_count: u64,
    pub recent_switches: Vec<SwitchEventRecord>,
    pub account_health: Vec<AccountOpsSummary>,
    pub quota_series: Vec<QuotaSnapshotPoint>,
}

pub struct OpsLedger {
    db_path: PathBuf,
}

impl OpsLedger {
    pub fn open(base_dir: &Path) -> Result<Self> {
        if !base_dir.exists() {
            std::fs::create_dir_all(base_dir)
                .with_context(|| format!("Failed to create ops ledger dir {:?}", base_dir))?;
        }
        let db_path = base_dir.join("ops_ledger.db");
        let conn = Self::connect(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS switch_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                from_account_id TEXT,
                from_email TEXT,
                to_account_id TEXT NOT NULL,
                to_email TEXT NOT NULL,
                trigger TEXT NOT NULL,
                reason TEXT,
                success INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                error_message TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_switch_events_ts ON switch_events(ts_ms DESC);
            CREATE TABLE IF NOT EXISTS quota_snapshots (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                account_id TEXT NOT NULL,
                email TEXT NOT NULL,
                gemini_pct REAL,
                claude_pct REAL,
                subscription_tier TEXT,
                is_rate_limited INTEGER NOT NULL DEFAULT 0,
                is_restricted INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_quota_snapshots_acc_ts ON quota_snapshots(account_id, ts_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_quota_snapshots_ts ON quota_snapshots(ts_ms DESC);",
        )?;
        Ok(Self { db_path })
    }

    fn connect(db_path: &Path) -> Result<Connection> {
        let conn = Connection::open(db_path)
            .with_context(|| format!("Failed to open ops ledger {:?}", db_path))?;
        conn.busy_timeout(Duration::from_millis(3000))?;
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
        Ok(conn)
    }

    pub fn record_switch(&self, event: &NewSwitchEvent) -> Result<i64> {
        let conn = Self::connect(&self.db_path)?;
        conn.execute(
            "INSERT INTO switch_events
             (ts_ms, from_account_id, from_email, to_account_id, to_email, trigger, reason, success, duration_ms, error_message)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                event.ts_ms,
                event.from_account_id,
                event.from_email,
                event.to_account_id,
                event.to_email,
                event.trigger,
                event.reason,
                if event.success { 1 } else { 0 },
                event.duration_ms,
                event.error_message,
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// 记录配额快照；若相同账号在 5 分钟内配额与状态未发生有效变化则去重跳过。
    pub fn record_quota_snapshot(&self, snap: &NewQuotaSnapshot) -> Result<bool> {
        let conn = Self::connect(&self.db_path)?;
        let latest: Option<(i64, Option<f64>, Option<f64>, i64, i64)> = conn
            .query_row(
                "SELECT ts_ms, gemini_pct, claude_pct, is_rate_limited, is_restricted
                 FROM quota_snapshots
                 WHERE account_id = ?1
                 ORDER BY ts_ms DESC
                 LIMIT 1",
                params![snap.account_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .ok();

        if let Some((prev_ts, prev_g, prev_c, prev_rl, prev_res)) = latest {
            if snap.ts_ms - prev_ts < SNAPSHOT_DEDUP_WINDOW_MS
                && snap.ts_ms >= prev_ts
                && quantize_half(prev_g) == quantize_half(snap.gemini_pct)
                && quantize_half(prev_c) == quantize_half(snap.claude_pct)
                && (prev_rl != 0) == snap.is_rate_limited
                && (prev_res != 0) == snap.is_restricted
            {
                return Ok(false);
            }
        }

        conn.execute(
            "INSERT INTO quota_snapshots
             (ts_ms, account_id, email, gemini_pct, claude_pct, subscription_tier, is_rate_limited, is_restricted)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                snap.ts_ms,
                snap.account_id,
                snap.email,
                snap.gemini_pct,
                snap.claude_pct,
                snap.subscription_tier,
                if snap.is_rate_limited { 1 } else { 0 },
                if snap.is_restricted { 1 } else { 0 },
            ],
        )?;
        Ok(true)
    }

    pub fn prune_older_than_days(&self, days: u32) -> Result<usize> {
        let cutoff_ms = chrono::Utc::now().timestamp_millis() - (days.max(1) as i64) * 86_400_000;
        let conn = Self::connect(&self.db_path)?;
        let deleted_switches = conn.execute(
            "DELETE FROM switch_events WHERE ts_ms < ?1",
            params![cutoff_ms],
        )?;
        let deleted_snapshots = conn.execute(
            "DELETE FROM quota_snapshots WHERE ts_ms < ?1",
            params![cutoff_ms],
        )?;
        Ok(deleted_switches + deleted_snapshots)
    }

    pub fn build_report(
        &self,
        accounts: &[Account],
        start_ts_ms: Option<i64>,
        end_ts_ms: Option<i64>,
    ) -> Result<OpsAnalyticsReport> {
        let conn = Self::connect(&self.db_path)?;

        let (where_sql, range_params): (&str, Vec<i64>) = match (start_ts_ms, end_ts_ms) {
            (Some(s), Some(e)) => ("WHERE ts_ms >= ?1 AND ts_ms <= ?2", vec![s, e]),
            (Some(s), None) => ("WHERE ts_ms >= ?1", vec![s]),
            (None, Some(e)) => ("WHERE ts_ms <= ?1", vec![e]),
            (None, None) => ("", vec![]),
        };

        // 1. 统计切号事件汇总
        let agg_sql = format!(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN trigger = 'manual' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN trigger = 'smart' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN trigger LIKE 'auto%' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN success = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN trigger = 'auto_rate_limit' THEN 1 ELSE 0 END), 0),
                COALESCE(AVG(CASE WHEN success = 1 THEN duration_ms END), 0)
             FROM switch_events {where_sql}"
        );

        let map_agg_row =
            |row: &rusqlite::Row<'_>| -> rusqlite::Result<(u64, u64, u64, u64, u64, u64, f64)> {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, i64>(3)? as u64,
                    row.get::<_, i64>(4)? as u64,
                    row.get::<_, i64>(5)? as u64,
                    row.get::<_, f64>(6)?,
                ))
            };

        let (
            total_switches,
            manual_switches,
            smart_switches,
            auto_switches,
            failed_switches,
            rate_limit_events,
            avg_switch_duration_ms,
        ) = match range_params.as_slice() {
            [] => conn.query_row(&agg_sql, [], map_agg_row)?,
            [s] => conn.query_row(&agg_sql, params![s], map_agg_row)?,
            [s, e, ..] => conn.query_row(&agg_sql, params![s, e], map_agg_row)?,
        };

        // 2. 最近 50 条切号事件
        let recent_sql = format!(
            "SELECT id, ts_ms, from_account_id, from_email, to_account_id, to_email, trigger, reason, success, duration_ms, error_message
             FROM switch_events {where_sql}
             ORDER BY ts_ms DESC, id DESC
             LIMIT 50"
        );
        let map_switch_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<SwitchEventRecord> {
            Ok(SwitchEventRecord {
                id: row.get(0)?,
                ts_ms: row.get(1)?,
                from_account_id: row.get(2)?,
                from_email: row.get(3)?,
                to_account_id: row.get(4)?,
                to_email: row.get(5)?,
                trigger: row.get(6)?,
                reason: row.get(7)?,
                success: row.get::<_, i64>(8)? != 0,
                duration_ms: row.get(9)?,
                error_message: row.get(10)?,
            })
        };

        let recent_switches: Vec<SwitchEventRecord> = match range_params.as_slice() {
            [] => {
                let mut stmt = conn.prepare(&recent_sql)?;
                let rows = stmt.query_map([], map_switch_row)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            }
            [s] => {
                let mut stmt = conn.prepare(&recent_sql)?;
                let rows = stmt.query_map(params![s], map_switch_row)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            }
            [s, e, ..] => {
                let mut stmt = conn.prepare(&recent_sql)?;
                let rows = stmt.query_map(params![s, e], map_switch_row)?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            }
        };

        // 3. 区间内按账号聚合切出/切入/限流频次
        let mut switch_in_map: HashMap<String, u64> = HashMap::new();
        let mut auto_out_map: HashMap<String, u64> = HashMap::new();
        let mut rate_limit_map: HashMap<String, u64> = HashMap::new();

        let acc_events_sql =
            format!("SELECT trigger, success, to_email, from_email FROM switch_events {where_sql}");
        {
            let mut stmt = conn.prepare(&acc_events_sql)?;
            let mut collect = |rows: &mut dyn Iterator<
                Item = rusqlite::Result<(String, i64, String, Option<String>)>,
            >|
             -> Result<()> {
                for r in rows {
                    let (trigger, success, to_email, from_email) = r?;
                    if success != 0 {
                        *switch_in_map.entry(to_email.to_lowercase()).or_insert(0) += 1;
                    }
                    if trigger.starts_with("auto") {
                        if let Some(ref from) = from_email {
                            *auto_out_map.entry(from.to_lowercase()).or_insert(0) += 1;
                        }
                        if trigger == "auto_rate_limit" {
                            let key = from_email
                                .unwrap_or_else(|| to_email.clone())
                                .to_lowercase();
                            *rate_limit_map.entry(key).or_insert(0) += 1;
                        }
                    }
                }
                Ok(())
            };
            match range_params.as_slice() {
                [] => {
                    let rows =
                        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                    collect(&mut rows.into_iter())?;
                }
                [s] => {
                    let rows = stmt.query_map(params![s], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                    collect(&mut rows.into_iter())?;
                }
                [s, e, ..] => {
                    let rows = stmt.query_map(params![s, e], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?;
                    collect(&mut rows.into_iter())?;
                }
            }
        }

        // 4. 读取时间窗内全部配额快照用于掉电速率与曲线
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (snap_start, snap_end) = match (start_ts_ms, end_ts_ms) {
            (Some(s), Some(e)) => (s, e),
            (Some(s), None) => (s, now_ms),
            (None, Some(e)) => (e - MAX_QUOTA_SERIES_DEFAULT_HOURS * 3_600_000, e),
            (None, None) => (now_ms - MAX_QUOTA_SERIES_DEFAULT_HOURS * 3_600_000, now_ms),
        };

        let mut snapshots: Vec<(i64, String, String, Option<f64>, Option<f64>, bool)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT ts_ms, account_id, email, gemini_pct, claude_pct, is_rate_limited
                 FROM quota_snapshots
                 WHERE ts_ms >= ?1 AND ts_ms <= ?2
                 ORDER BY ts_ms ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![snap_start, snap_end], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<f64>>(3)?,
                    row.get::<_, Option<f64>>(4)?,
                    row.get::<_, i64>(5)? != 0,
                ))
            })?;
            for r in rows {
                snapshots.push(r?);
            }
        }

        let mut per_account_snaps: HashMap<String, Vec<(i64, Option<f64>, Option<f64>, bool)>> =
            HashMap::new();
        let mut quota_series: Vec<QuotaSnapshotPoint> = Vec::new();
        for (ts_ms, account_id, email, g, c, rl) in &snapshots {
            per_account_snaps
                .entry(account_id.clone())
                .or_default()
                .push((*ts_ms, *g, *c, *rl));
            quota_series.push(QuotaSnapshotPoint {
                ts_ms: *ts_ms,
                account_id: account_id.clone(),
                email: email.clone(),
                gemini_pct: *g,
                claude_pct: *c,
                is_rate_limited: *rl,
            });
        }
        if quota_series.len() > MAX_QUOTA_SERIES_POINTS {
            let start = quota_series.len() - MAX_QUOTA_SERIES_POINTS;
            quota_series = quota_series.split_off(start);
        }

        // 5. 构建各账号健康与消耗节奏摘要
        let now_sec = chrono::Utc::now().timestamp();
        let now_ms_for_reset = now_ms;
        let mut account_health: Vec<AccountOpsSummary> = Vec::with_capacity(accounts.len());

        for acc in accounts {
            let snaps = per_account_snaps
                .get(&acc.id)
                .map(|v| v.as_slice())
                .unwrap_or(&[]);
            let (gemini_drain_per_hour, est_gemini_hours_left) = compute_drain_and_eta(
                snaps,
                |s| s.1,
                acc.quota.as_ref().and_then(|q| q.gemini_percentage),
            );
            let (claude_drain_per_hour, est_claude_hours_left) = compute_drain_and_eta(
                snaps,
                |s| s.2,
                acc.quota.as_ref().and_then(|q| q.claude_percentage),
            );

            let earliest_reset_sec = extract_earliest_future_reset(&acc.quota, now_sec);
            let earliest_reset_at = earliest_reset_sec
                .map(|s| s * 1000)
                .filter(|ts| *ts > now_ms_for_reset);
            let snap_rates = snaps.iter().filter(|s| s.3).count() as u64;
            let total_rate_limits = rate_limit_map
                .get(&acc.email.to_lowercase())
                .copied()
                .unwrap_or(0)
                + snap_rates;

            account_health.push(AccountOpsSummary {
                account_id: acc.id.clone(),
                email: acc.email.clone(),
                tier: acc
                    .quota
                    .as_ref()
                    .and_then(|q| q.subscription_tier.clone())
                    .unwrap_or_else(|| "FREE".to_string()),
                is_restricted: acc.is_restricted(),
                gemini_pct: acc.quota.as_ref().and_then(|q| q.gemini_percentage),
                claude_pct: acc.quota.as_ref().and_then(|q| q.claude_percentage),
                earliest_reset_at,
                switch_in_count: switch_in_map
                    .get(&acc.email.to_lowercase())
                    .copied()
                    .unwrap_or(0),
                auto_switch_out_count: auto_out_map
                    .get(&acc.email.to_lowercase())
                    .copied()
                    .unwrap_or(0),
                rate_limit_count: total_rate_limits,
                gemini_drain_per_hour,
                claude_drain_per_hour,
                est_gemini_hours_left,
                est_claude_hours_left,
                snapshot_count: snaps.len() as u64,
                last_snapshot_ts_ms: snaps.last().map(|s| s.0),
            });
        }

        account_health.sort_by(|a, b| {
            a.is_restricted
                .cmp(&b.is_restricted)
                .then_with(|| b.rate_limit_count.cmp(&a.rate_limit_count))
                .then_with(|| b.switch_in_count.cmp(&a.switch_in_count))
                .then_with(|| {
                    let a_min = min_quota(a.gemini_pct, a.claude_pct).unwrap_or(-1.0);
                    let b_min = min_quota(b.gemini_pct, b.claude_pct).unwrap_or(-1.0);
                    b_min
                        .partial_cmp(&a_min)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        let tracked_account_count = account_health
            .iter()
            .filter(|a| a.snapshot_count > 0 || a.switch_in_count > 0 || a.rate_limit_count > 0)
            .count() as u64;

        Ok(OpsAnalyticsReport {
            total_switches,
            manual_switches,
            smart_switches,
            auto_switches,
            failed_switches,
            rate_limit_events,
            avg_switch_duration_ms: avg_switch_duration_ms.round().max(0.0) as u64,
            tracked_account_count,
            recent_switches,
            account_health,
            quota_series,
        })
    }
}

fn quantize_half(v: Option<f64>) -> Option<i64> {
    v.filter(|x| x.is_finite())
        .map(|x| (x * 2.0).round() as i64)
}

fn min_quota(g: Option<f64>, c: Option<f64>) -> Option<f64> {
    match (g, c) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn extract_earliest_future_reset(
    quota: &Option<crate::types::QuotaSummary>,
    now_sec: i64,
) -> Option<i64> {
    let q = quota.as_ref()?;
    let mut earliest: Option<i64> = None;
    if let Some(groups) = &q.quota_groups {
        for g in groups {
            for b in &g.buckets {
                if let Some(rt) = b.reset_time.as_deref() {
                    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rt) {
                        let ts = dt.timestamp();
                        if ts > now_sec {
                            earliest = Some(earliest.map_or(ts, |e| e.min(ts)));
                        }
                    }
                }
            }
        }
    }
    for m in &q.models {
        if let Some(rt) = m.reset_time.as_deref() {
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rt) {
                let ts = dt.timestamp();
                if ts > now_sec {
                    earliest = Some(earliest.map_or(ts, |e| e.min(ts)));
                }
            }
        }
    }
    earliest
}

fn compute_drain_and_eta(
    snaps: &[(i64, Option<f64>, Option<f64>, bool)],
    pick: impl Fn(&(i64, Option<f64>, Option<f64>, bool)) -> Option<f64>,
    current_pct: Option<f64>,
) -> (Option<f64>, Option<f64>) {
    if snaps.len() < 2 {
        return (None, None);
    }
    let mut total_drop = 0.0_f64;
    let mut total_hours = 0.0_f64;

    for pair in snaps.windows(2) {
        let prev = pair[0];
        let cur = pair[1];
        let dt_ms = cur.0 - prev.0;
        if !(DRAIN_MIN_GAP_MS..=DRAIN_MAX_GAP_MS).contains(&dt_ms) {
            continue;
        }
        let (Some(p_val), Some(c_val)) = (pick(&prev), pick(&cur)) else {
            continue;
        };
        let drop = p_val - c_val;
        // 仅统计下降段；配额重置引起的上升跳变自动跳过
        if drop > 0.0 {
            total_drop += drop;
            total_hours += (dt_ms as f64) / 3_600_000.0;
        }
    }

    if total_drop < 0.5 || total_hours < (5.0 / 60.0) {
        return (None, None);
    }
    let rate = total_drop / total_hours;
    if !rate.is_finite() || rate <= 0.0 {
        return (None, None);
    }
    let rate_rounded = (rate * 100.0).round() / 100.0;
    let eta = match current_pct {
        Some(pct) if pct > 0.0 && rate_rounded > 0.1 => {
            Some((pct / rate_rounded * 10.0).round() / 10.0)
        }
        _ => None,
    };
    (Some(rate_rounded), eta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Account, QuotaSummary, TokenInfo};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "am_ops_log_test_{}_{}_{}",
            tag,
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_account(id: &str, email: &str, gemini: f64, claude: f64) -> Account {
        Account {
            id: id.to_string(),
            email: email.to_string(),
            name: None,
            token: TokenInfo::default(),
            device_profile: None,
            quota: Some(QuotaSummary {
                gemini_percentage: Some(gemini),
                claude_percentage: Some(claude),
                subscription_tier: Some("PRO".to_string()),
                raw_tier: None,
                is_forbidden: None,
                forbidden_reason: None,
                quota_groups: None,
                models: vec![],
                last_updated: Some(1_700_000_000),
                ..Default::default()
            }),
            tags: vec![],
            priority: Some(0),
            disabled: false,
            disabled_reason: None,
            disabled_at: None,
            banned: false,
            banned_reason: None,
            banned_at: None,
            banned_code: None,
            proxy_disabled: false,
            proxy_disabled_reason: None,
            proxy_disabled_at: None,
            manual_proxy_disabled: false,
            validation_blocked: false,
            validation_blocked_until: None,
            validation_url: None,
            ban_appeal_url: None,
            created_at: None,
            last_used: None,
        }
    }

    #[test]
    fn records_and_filters_switch_events_by_time_range() {
        let dir = temp_dir("events");
        let ledger = OpsLedger::open(&dir).unwrap();
        let base = 1_700_000_000_000_i64;

        ledger
            .record_switch(&NewSwitchEvent {
                ts_ms: base + 1_000,
                from_account_id: Some("a1".into()),
                from_email: Some("a@x.com".into()),
                to_account_id: "a2".into(),
                to_email: "b@x.com".into(),
                trigger: "manual".into(),
                reason: None,
                success: true,
                duration_ms: 420,
                error_message: None,
            })
            .unwrap();
        ledger
            .record_switch(&NewSwitchEvent {
                ts_ms: base + 20_000,
                from_account_id: Some("a2".into()),
                from_email: Some("b@x.com".into()),
                to_account_id: "a3".into(),
                to_email: "c@x.com".into(),
                trigger: "auto_rate_limit".into(),
                reason: Some("429".into()),
                success: false,
                duration_ms: 880,
                error_message: Some("quota exceeded".into()),
            })
            .unwrap();

        let all = ledger.build_report(&[], None, None).unwrap();
        assert_eq!(all.total_switches, 2);
        assert_eq!(all.manual_switches, 1);
        assert_eq!(all.auto_switches, 1);
        assert_eq!(all.failed_switches, 1);
        assert_eq!(all.rate_limit_events, 1);
        assert_eq!(all.recent_switches.len(), 2);
        assert_eq!(all.recent_switches[0].trigger, "auto_rate_limit");

        let early = ledger
            .build_report(&[], Some(base), Some(base + 5_000))
            .unwrap();
        assert_eq!(early.total_switches, 1);
        assert_eq!(early.recent_switches[0].to_email, "b@x.com");
    }

    #[test]
    fn dedups_quota_snapshots_within_five_minutes() {
        let dir = temp_dir("dedup");
        let ledger = OpsLedger::open(&dir).unwrap();
        let base = 1_700_000_000_000_i64;

        let snap = |ts_ms, gemini, claude| NewQuotaSnapshot {
            ts_ms,
            account_id: "acc1".into(),
            email: "a@x.com".into(),
            gemini_pct: gemini,
            claude_pct: claude,
            subscription_tier: Some("PRO".into()),
            is_rate_limited: false,
            is_restricted: false,
        };

        assert!(ledger
            .record_quota_snapshot(&snap(base, Some(80.0), Some(60.0)))
            .unwrap());
        // 2 分钟且值几乎相同（四舍五入 0.5 内一致）-> 去重
        assert!(!ledger
            .record_quota_snapshot(&snap(base + 120_000, Some(80.2), Some(60.1)))
            .unwrap());
        // 2 分钟但百分比明显下降 -> 写入
        assert!(ledger
            .record_quota_snapshot(&snap(base + 180_000, Some(75.0), Some(60.0)))
            .unwrap());
        // 超过 5 分钟即使值不变 -> 写入 (180s + 305s = 485s > 300s)
        assert!(ledger
            .record_quota_snapshot(&snap(base + 485_000, Some(75.0), Some(60.0)))
            .unwrap());
    }

    #[test]
    fn computes_drain_rate_ignoring_quota_reset_jumps() {
        let dir = temp_dir("drain");
        let ledger = OpsLedger::open(&dir).unwrap();
        let base = 1_700_000_000_000_i64;

        let snap = |ts_ms: i64, g: f64, c: f64| NewQuotaSnapshot {
            ts_ms,
            account_id: "acc1".into(),
            email: "a@x.com".into(),
            gemini_pct: Some(g),
            claude_pct: Some(c),
            subscription_tier: Some("PRO".into()),
            is_rate_limited: false,
            is_restricted: false,
        };

        // 0h: 80% -> 0.5h: 70% (10%/h) -> 1.0h: 100% (重置上升跳变，应忽略) -> 1.5h: 90% (再降 10%，20%/h)
        // 总有效下降 20%，总有效时长 1.0h => 20%/h；当前配额 50% => 预期可撑 2.5h
        ledger
            .record_quota_snapshot(&snap(base, 80.0, 40.0))
            .unwrap();
        ledger
            .record_quota_snapshot(&snap(base + 30 * 60_000, 70.0, 30.0))
            .unwrap();
        ledger
            .record_quota_snapshot(&snap(base + 60 * 60_000, 100.0, 100.0))
            .unwrap();
        ledger
            .record_quota_snapshot(&snap(base + 90 * 60_000, 90.0, 90.0))
            .unwrap();

        let acc = sample_account("acc1", "a@x.com", 50.0, 100.0);
        let report = ledger
            .build_report(&[acc], Some(base), Some(base + 2 * 3_600_000))
            .unwrap();
        let summary = &report.account_health[0];
        assert_eq!(summary.gemini_drain_per_hour, Some(20.0));
        assert_eq!(summary.est_gemini_hours_left, Some(2.5));
        // Claude: 40 -> 30 (-10, 0.5h) -> 100 (重置上升，忽略) -> 90 (-10, 0.5h) => 下降方向流量同算 20%/h
        assert_eq!(summary.claude_drain_per_hour, Some(20.0));
        assert_eq!(summary.snapshot_count, 4);
    }

    #[test]
    fn prune_removes_old_events_and_snapshots() {
        let dir = temp_dir("prune");
        let ledger = OpsLedger::open(&dir).unwrap();
        let old_ts = chrono::Utc::now().timestamp_millis() - 40 * 86_400_000;
        let fresh_ts = chrono::Utc::now().timestamp_millis();

        ledger
            .record_switch(&NewSwitchEvent {
                ts_ms: old_ts,
                from_account_id: None,
                from_email: None,
                to_account_id: "a2".into(),
                to_email: "b@x.com".into(),
                trigger: "manual".into(),
                reason: None,
                success: true,
                duration_ms: 100,
                error_message: None,
            })
            .unwrap();
        ledger
            .record_switch(&NewSwitchEvent {
                ts_ms: fresh_ts,
                from_account_id: None,
                from_email: None,
                to_account_id: "a2".into(),
                to_email: "b@x.com".into(),
                trigger: "manual".into(),
                reason: None,
                success: true,
                duration_ms: 100,
                error_message: None,
            })
            .unwrap();
        ledger
            .record_quota_snapshot(&NewQuotaSnapshot {
                ts_ms: old_ts,
                account_id: "a1".into(),
                email: "a@x.com".into(),
                gemini_pct: Some(80.0),
                claude_pct: Some(70.0),
                subscription_tier: None,
                is_rate_limited: false,
                is_restricted: false,
            })
            .unwrap();

        let removed = ledger.prune_older_than_days(30).unwrap();
        assert_eq!(removed, 2);
        let report = ledger.build_report(&[], None, None).unwrap();
        assert_eq!(report.total_switches, 1);
    }
}
