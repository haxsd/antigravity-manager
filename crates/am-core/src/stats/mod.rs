mod conv_db;
mod local_report;
pub mod models;
pub mod realtime;

pub use local_report::*;
pub use models::*;
pub use realtime::*;

use crate::storage::StorageManager;
use am_local_usage::antigravity::{map_physical_model, transcript};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// 本地会话根目录。默认只扫描 Classic App（`~/.gemini/antigravity`）。
/// 已裁剪的 IDE / CLI 宿主目录仅在显式设置 `AM_INCLUDE_LEGACY_HOST_STATS=1`
/// 时参与统计（用于历史数据迁移/核对），避免默认扫描无关且可能重复的数据。
fn session_roots(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    let include_legacy = std::env::var("AM_INCLUDE_LEGACY_HOST_STATS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let names: &[&str] = if include_legacy {
        &["antigravity", "antigravity-ide", "antigravity-cli"]
    } else {
        &["antigravity"]
    };
    names.iter().map(|name| home.join(".gemini").join(name))
}

#[derive(Default)]
pub(crate) struct SessionFiles {
    pub db: PathBuf,
    pub transcript: PathBuf,
}

pub(crate) fn discover_sessions(home: &Path) -> HashMap<String, SessionFiles> {
    let mut sessions: HashMap<String, SessionFiles> = HashMap::new();
    for root in session_roots(home) {
        for entry in root
            .join("conversations")
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("db") {
                continue;
            }
            if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
                let files = sessions.entry(id.to_owned()).or_default();
                if files.db.as_os_str().is_empty()
                    || conv_db::effective_db_mtime_ms(&path)
                        > conv_db::effective_db_mtime_ms(&files.db)
                {
                    files.db = path;
                }
            }
        }
        for entry in root
            .join("brain")
            .read_dir()
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path().join(".system_generated/logs/transcript.jsonl");
            if let Ok(time) = path.metadata().and_then(|m| m.modified()) {
                let files = sessions
                    .entry(entry.file_name().to_string_lossy().into_owned())
                    .or_default();
                if files
                    .transcript
                    .metadata()
                    .and_then(|m| m.modified())
                    .map_or(true, |old| time > old)
                {
                    files.transcript = path;
                }
            }
        }
    }
    sessions
}

pub struct StatsEngine;

struct TranscriptTurn {
    host: String,
    conv_id: String,
    step_index: u64,
    created_at_ts: i64,
    hour: u8,
    time_str: String,
    model: String,
    physical_model: String,
    is_downgraded: bool,
    input_tokens: u64,
    output_tokens: u64,
    cache_tokens: u64,
    thinking_tokens: u64,
    duration_ms: u64,
    streaming_duration_ms: u64,
    ttft_ms: u64,
    tps: f64,
    context_used_tokens: u64,
    context_budget_tokens: u64,
}

#[derive(Default)]
struct ModelAgg {
    turns: u64,
    input: u64,
    output: u64,
    cache: u64,
    thinking: u64,
    measured_output: u64,
    measured_duration_ms: u64,
    measured_turns: u64,
    peak_tps: f64,
    ttft_sum: u64,
    ttft_cnt: u64,
    physical_model: String,
    is_downgraded: bool,
    ws_tokens: HashMap<String, u64>,
}

#[derive(Default)]
struct WorkspaceAgg {
    path: String,
    steps: u64,
    tokens: u64,
    estimated_cost_usd: f64,
    convs: HashSet<String>,
    last_active: String,
    titles: Vec<String>,
    model_tokens: HashMap<String, u64>,
}

impl StatsEngine {
    /// 轻量统计本地已记录总请求数（优先读取原生 conversations/*.db 并复用文件级缓存，回退 transcript.jsonl）
    pub fn count_total_requests() -> u64 {
        let Some(home) = dirs::home_dir() else {
            return 0;
        };
        Self::count_requests_in(&home)
    }

    fn count_requests_in(home: &Path) -> u64 {
        let sessions = discover_sessions(home);
        let mut total = 0u64;
        let mut cold_parsed = 0usize;
        for files in sessions.values() {
            let db_path = &files.db;
            if db_path.exists() {
                if let Some((cached, was_cold)) = conv_db::load_or_parse_conversation_db(&db_path)
                    .filter(|(db, _)| !db.turns.is_empty() || !files.transcript.is_file())
                {
                    total += cached.turns.len() as u64;
                    if was_cold {
                        cold_parsed += 1;
                    }
                    continue;
                }
            }
            let transcript_path = &files.transcript;
            let Ok(meta) = transcript_path.metadata() else {
                continue;
            };
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            if let Some((cached, was_cold)) =
                transcript::load_or_parse_transcript_file(&transcript_path, mtime_ms, meta.len())
            {
                total += cached.turns.len() as u64;
                if was_cold {
                    cold_parsed += 1;
                }
            }
        }

        if cold_parsed >= 2 {
            crate::runtime::trim_process_memory();
        }
        total
    }

    /// 全量历史分析报告（默认不限起止时间）
    pub fn generate_master_report(storage: &StorageManager) -> Result<MasterAnalyticsReport> {
        Self::generate_report_in_range(storage, None, None)
    }

    /// 支持任意时间窗口 `[start_ts_ms, end_ts_ms]` 的高精度多维分析引擎（全量保留窗口内真实请求流水）
    pub fn generate_report_in_range(
        storage: &StorageManager,
        start_ts_ms: Option<i64>,
        end_ts_ms: Option<i64>,
    ) -> Result<MasterAnalyticsReport> {
        let home = match dirs::home_dir() {
            Some(h) => h,
            None => return Ok(MasterAnalyticsReport::default()),
        };

        Self::report_for_home(storage, &home, start_ts_ms, end_ts_ms)
    }

    fn report_for_home(
        storage: &StorageManager,
        home: &Path,
        start_ts_ms: Option<i64>,
        end_ts_ms: Option<i64>,
    ) -> Result<MasterAnalyticsReport> {
        let is_unbounded = start_ts_ms.is_none() && end_ts_ms.is_none();
        let in_range = |ts_ms: i64| -> bool {
            if let Some(s) = start_ts_ms {
                if ts_ms < s {
                    return false;
                }
            }
            if let Some(e) = end_ts_ms {
                if ts_ms > e {
                    return false;
                }
            }
            true
        };

        let gemini_dir = home.join(".gemini/antigravity");
        let sessions = discover_sessions(&home);
        let active_account_path = gemini_dir.join("active_account.json");

        let mut report = MasterAnalyticsReport::default();

        // 1. 采集本地账号池
        let accounts = storage.list_full_accounts().unwrap_or_default();
        let account_map: HashMap<_, _> = accounts
            .iter()
            .map(|account| (account.email.as_str(), account))
            .collect();

        // 读取当前活跃宿主真实账号
        let mut active_ide_email =
            crate::switcher::SwitchEngine::extract_refresh_token_from_sqlite("Antigravity IDE")
                .and_then(|rt| {
                    accounts
                        .iter()
                        .find(|a| a.token.refresh_token.trim() == rt.trim())
                        .map(|a| a.email.clone())
                })
                .or_else(|| {
                    crate::switcher::SwitchEngine::read_account_from_sqlite("Antigravity IDE")
                })
                .or_else(|| {
                    crate::switcher::SwitchEngine::read_system_keyring_credential().and_then(
                        |(rt_opt, em_opt)| {
                            rt_opt
                                .and_then(|rt| {
                                    accounts
                                        .iter()
                                        .find(|a| a.token.refresh_token.trim() == rt.trim())
                                        .map(|a| a.email.clone())
                                })
                                .or(em_opt)
                        },
                    )
                })
                .unwrap_or_default();

        if active_ide_email.is_empty() && active_account_path.exists() {
            if let Ok(content) = std::fs::read_to_string(&active_account_path) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(em) = v.get("email").and_then(|e| e.as_str()) {
                        active_ide_email = em.to_string();
                    }
                }
            }
        }
        // 无法识别活跃账号时保留为空，后续归因为“未识别账号”，
        // 不再回退到账号池首个账号（避免把用量错误归给某个真实账号）。

        // 2. 从 conversation_summaries.db 提取会话元数据映射
        let mut active_session_id = String::new();
        let mut active_session_title = String::new();
        let mut active_workspace = String::new();
        let mut active_step_count = 0u64;
        let mut active_last_mod = String::new();
        let mut active_last_user_input = String::new();

        // conv_id -> (title, steps, last_mod, last_input, ws_name, ws_path, nesting_depth, is_running)
        let mut conv_meta: HashMap<
            String,
            (String, u64, String, String, String, String, i64, bool),
        > = HashMap::new();
        let mut running_sessions_now = 0u64;
        let antigravity_projects = Self::load_antigravity_projects(home);
        let mut parent_map: HashMap<String, String> = HashMap::new();

        for root in session_roots(&home) {
            let conv_db_path = root.join("conversation_summaries.db");
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            if let Ok(conn) = Connection::open_with_flags(&conv_db_path, flags) {
                let mut columns: HashSet<String> = HashSet::new();
                if let Ok(mut pragma_stmt) =
                    conn.prepare("PRAGMA table_info(conversation_summaries)")
                {
                    if let Ok(col_rows) = pragma_stmt.query_map([], |row| row.get::<_, String>(1)) {
                        for col in col_rows.flatten() {
                            columns.insert(col);
                        }
                    }
                }
                let project_id_expr = if columns.contains("project_id") {
                    "COALESCE(project_id, '')"
                } else {
                    "''"
                };
                let parent_id_expr = if columns.contains("parent_conversation_id") {
                    "COALESCE(parent_conversation_id, '')"
                } else {
                    "''"
                };
                let sql = format!(
                    "SELECT conversation_id, title, step_count, last_modified_time, last_user_input_time, workspace_uris, \
                     COALESCE(nesting_depth, 0), COALESCE(status, ''), {project_id_expr}, {parent_id_expr} \
                     FROM conversation_summaries ORDER BY last_modified_time DESC"
                );
                if let Ok(mut stmt) = conn.prepare(&sql) {
                    let rows = stmt.query_map([], |row| {
                        let id: String = row.get(0)?;
                        let title: String = row.get(1)?;
                        let steps: i64 = row.get(2)?;
                        let last_mod: String = row.get(3)?;
                        let last_input: String = row.get(4).unwrap_or_default();
                        let uris: String = row.get(5).unwrap_or_default();
                        let depth: i64 = row.get(6).unwrap_or(0);
                        let status: String = row.get(7).unwrap_or_default();
                        let project_id: String = row.get(8).unwrap_or_default();
                        let parent_id: String = row.get(9).unwrap_or_default();
                        Ok((
                            id,
                            title,
                            steps.max(0) as u64,
                            last_mod,
                            last_input,
                            uris,
                            depth,
                            status == "CASCADE_RUN_STATUS_RUNNING",
                            project_id,
                            parent_id,
                        ))
                    });

                    if let Ok(mapped_rows) = rows {
                        for item in mapped_rows.flatten() {
                            let (
                                id,
                                title,
                                steps,
                                last_mod,
                                last_input,
                                uris,
                                depth,
                                is_running,
                                project_id,
                                parent_id,
                            ) = item;
                            let pid = project_id.trim();
                            if pid != "outside-of-project" && !parent_id.trim().is_empty() {
                                parent_map.insert(id.clone(), parent_id.trim().to_string());
                            }
                            if conv_meta.get(&id).is_some_and(|old| old.2 >= last_mod) {
                                continue;
                            }
                            if conv_meta.get(&id).is_some_and(|old| old.7) {
                                running_sessions_now -= 1;
                            }
                            if is_running {
                                running_sessions_now += 1;
                            }

                            let uri_ws_name = Self::extract_workspace_name(&uris);
                            let uri_ws_path = Self::extract_workspace_path(&uris);
                            let (ws_name, ws_path) = if !pid.is_empty()
                                && pid != "outside-of-project"
                            {
                                if let Some((proj_name, proj_path)) = antigravity_projects.get(pid)
                                {
                                    let final_path = if !uri_ws_path.is_empty() {
                                        uri_ws_path
                                    } else {
                                        proj_path.clone()
                                    };
                                    (proj_name.clone(), final_path)
                                } else {
                                    (uri_ws_name, uri_ws_path)
                                }
                            } else {
                                (uri_ws_name, uri_ws_path)
                            };

                            if active_session_id.is_empty() || last_mod > active_last_mod {
                                active_session_id = id.clone();
                                active_session_title = title.clone();
                                active_workspace = ws_name.clone();
                                active_step_count = steps;
                                active_last_mod = last_mod.clone();
                                active_last_user_input = last_input.clone();
                            }

                            conv_meta.insert(
                                id,
                                (
                                    title, steps, last_mod, last_input, ws_name, ws_path, depth,
                                    is_running,
                                ),
                            );
                        }
                    }
                }
            }
        }

        // 子会话若缺少有效工作区/项目归属，沿 parent_conversation_id 链向上继承（最多 8 层防环）
        for (conv_id, parent_id) in &parent_map {
            let needs_inherit = conv_meta
                .get(conv_id)
                .map(|m| m.4.is_empty() || m.4 == "default")
                .unwrap_or(false);
            if !needs_inherit {
                continue;
            }
            let mut cursor = parent_id.as_str();
            let mut visited: HashSet<&str> = HashSet::new();
            let mut inherited: Option<(String, String)> = None;
            for _ in 0..8 {
                if !visited.insert(cursor) {
                    break;
                }
                let Some(parent_meta) = conv_meta.get(cursor) else {
                    break;
                };
                if !parent_meta.4.is_empty() && parent_meta.4 != "default" {
                    inherited = Some((parent_meta.4.clone(), parent_meta.5.clone()));
                    break;
                }
                let Some(next_parent) = parent_map.get(cursor) else {
                    break;
                };
                cursor = next_parent.as_str();
            }
            if let Some((p_name, p_path)) = inherited {
                if let Some(meta) = conv_meta.get_mut(conv_id) {
                    meta.4 = p_name;
                    meta.5 = p_path;
                }
            }
        }
        if let Some(active_meta) = conv_meta.get(&active_session_id) {
            active_workspace = active_meta.4.clone();
        }

        // 3. 优先扫描原生 conversations/*.db（纳秒级 TTFT/流式耗时/精确思考 Token/规范模型名/上下文水位），
        //    对无 `.db` 或打开失败的会话自动回退 brain/*/transcript.jsonl
        let mut turns: Vec<TranscriptTurn> = Vec::new();
        let mut model_aggs: HashMap<String, ModelAgg> = HashMap::new();
        let mut ws_aggs: HashMap<String, WorkspaceAgg> = HashMap::new();
        let mut tool_totals: HashMap<String, (u64, u64)> = HashMap::new();
        let mut active_convs_in_range: HashSet<String> = HashSet::new();
        let mut host_steps: HashMap<&str, HashMap<String, u64>> = HashMap::new();
        let mut total_steps_in_range = 0u64;
        let mut user_prompt_count_in_range = 0u64;
        let mut checkpoint_count_in_range = 0u64;
        let mut total_tool_exec_ms = 0u64;
        let mut api_errors: Vec<ApiErrorEvent> = Vec::new();
        let mut session_contexts: Vec<SessionContextItem> = Vec::new();
        let mut hourly_heatmap = vec![0u32; 24];

        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        struct TurnFingerprint {
            host: &'static str,
            step_index: u64,
            created_at_ts: i64,
            model: String,
            input_tokens: u64,
            cache_tokens: u64,
            output_tokens: u64,
        }

        #[derive(Default)]
        struct TurnDedupTracker {
            seen: HashMap<TurnFingerprint, (String, String)>,
        }

        impl TurnDedupTracker {
            fn resolve_workspace(
                &self,
                ws_name: &str,
                ws_path: &str,
                fingerprints: &[TurnFingerprint],
            ) -> (String, String) {
                if ws_name != "default" {
                    return (ws_name.to_string(), ws_path.to_string());
                }
                for fp in fingerprints {
                    if let Some((parent_ws, parent_path)) = self.seen.get(fp) {
                        if parent_ws != "default" {
                            return (parent_ws.clone(), parent_path.clone());
                        }
                    }
                }
                (ws_name.to_string(), ws_path.to_string())
            }

            /// 判断当前会话是否应启用分叉前缀去重：
            /// 1) 命中了有名工作区主会话（非 default）的记录；或
            /// 2) 与已见会话共享至少 2 条前缀指纹（避免两个独立单轮会话碰巧同时间戳同 token 被误删）。
            fn should_dedup_session(&self, fingerprints: &[TurnFingerprint]) -> bool {
                let mut overlap_count = 0usize;
                for fp in fingerprints {
                    if let Some((parent_ws, _)) = self.seen.get(fp) {
                        if parent_ws != "default" {
                            return true;
                        }
                        overlap_count += 1;
                        if overlap_count >= 2 {
                            return true;
                        }
                    }
                }
                false
            }

            /// Returns `true` if this turn should be skipped as a duplicated forked-prefix step.
            fn check_and_record(
                &mut self,
                fp: TurnFingerprint,
                ws_name: &str,
                ws_path: &str,
                dedup_enabled: bool,
            ) -> bool {
                if dedup_enabled && self.seen.contains_key(&fp) {
                    return true;
                }
                self.seen
                    .entry(fp)
                    .or_insert_with(|| (ws_name.to_string(), ws_path.to_string()));
                false
            }
        }

        let mut cold_parsed_files = 0usize;
        let live_db_paths = sessions.values().map(|s| s.db.clone()).collect();
        let live_transcript_paths: HashSet<_> =
            sessions.values().map(|s| s.transcript.clone()).collect();

        // 优先处理在 conversation_summaries.db 中有明确工作区映射的主会话，再处理 default 副本会话，
        // 确保分叉/副本历史前缀去重时优先保留主会话归属，并支持分叉后新增步骤继承原工作区。
        let mut ordered_sessions: Vec<(&String, &SessionFiles)> = sessions.iter().collect();
        ordered_sessions.sort_by(|(id_a, _), (id_b, _)| {
            let has_ws_a = conv_meta
                .get(*id_a)
                .map(|m| !m.4.is_empty() && m.4 != "default")
                .unwrap_or(false);
            let has_ws_b = conv_meta
                .get(*id_b)
                .map(|m| !m.4.is_empty() && m.4 != "default")
                .unwrap_or(false);
            has_ws_b.cmp(&has_ws_a).then_with(|| id_a.cmp(id_b))
        });

        let mut dedup_tracker = TurnDedupTracker::default();
        let mut inherited_workspaces: HashMap<String, String> = HashMap::new();

        for (conv_id, files) in ordered_sessions {
            let conv_id = conv_id.clone();
            let meta_ref = conv_meta.get(&conv_id);
            let ws_name = meta_ref
                .map(|m| m.4.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".to_string());
            let ws_path = meta_ref
                .map(|m| m.5.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ws_name.clone());
            let conv_title = meta_ref
                .map(|m| m.0.clone())
                .unwrap_or_else(|| "IDE 任务会话".to_string());

            let db_path = files.db.clone();
            let mut loaded_from_db = false;

            if db_path.exists() {
                let eff_mtime = conv_db::effective_db_mtime_ms(&db_path);
                if let Some(min_ts) = start_ts_ms {
                    if eff_mtime > 0 && eff_mtime < min_ts - 60_000 {
                        continue;
                    }
                }
                if let Some((cached, was_cold)) = conv_db::load_or_parse_conversation_db(&db_path)
                    .filter(|(db, _)| !db.turns.is_empty() || !files.transcript.is_file())
                {
                    loaded_from_db = true;
                    if was_cold {
                        cold_parsed_files += 1;
                    }

                    let db_fps: Vec<TurnFingerprint> = cached
                        .turns
                        .iter()
                        .map(|t| TurnFingerprint {
                            host: "app",
                            step_index: t.step_index,
                            created_at_ts: t.created_at_ts,
                            model: t.requested_model.clone(),
                            input_tokens: t.input_tokens,
                            cache_tokens: t.cache_tokens,
                            output_tokens: t.output_tokens,
                        })
                        .collect();
                    let (eff_ws_name, eff_ws_path) =
                        dedup_tracker.resolve_workspace(&ws_name, &ws_path, &db_fps);
                    if eff_ws_name != ws_name {
                        inherited_workspaces.insert(conv_id.clone(), eff_ws_name.clone());
                    }

                    for &step_ts_ms in &cached.step_timestamps {
                        if in_range(step_ts_ms) {
                            *host_steps
                                .entry("app")
                                .or_default()
                                .entry(eff_ws_name.clone())
                                .or_default() += 1;
                            total_steps_in_range += 1;
                            active_convs_in_range.insert(conv_id.clone());
                        }
                    }

                    for &ts_ms in &cached.user_prompt_timestamps {
                        if in_range(ts_ms) {
                            user_prompt_count_in_range += 1;
                        }
                    }

                    let mut conv_checkpoints_in_range = 0u64;
                    for &ts_ms in &cached.checkpoint_timestamps {
                        if in_range(ts_ms) {
                            checkpoint_count_in_range += 1;
                            conv_checkpoints_in_range += 1;
                        }
                    }

                    for &(ts_ms, exec_ms) in &cached.tool_exec_durations {
                        if in_range(ts_ms) {
                            total_tool_exec_ms = total_tool_exec_ms.saturating_add(exec_ms);
                        }
                    }

                    for err in &cached.api_errors {
                        if in_range(err.step_ts_ms) {
                            api_errors.push(ApiErrorEvent {
                                timestamp: err.step_ts_ms,
                                time_str: err.time_str.clone(),
                                code: err.code.clone(),
                                model: err.model.clone(),
                                workspace_name: eff_ws_name.clone(),
                                session_title: conv_title.clone(),
                                conversation_id: conv_id.clone(),
                                message: err.message.clone(),
                            });
                        }
                    }

                    for tstep in &cached.tool_steps {
                        if in_range(tstep.step_ts_ms) {
                            for tname in &tstep.tools {
                                let entry = tool_totals.entry(tname.clone()).or_insert((0, 0));
                                entry.0 += 1;
                                if tstep.is_err {
                                    entry.1 += 1;
                                }
                            }
                        }
                    }

                    let db_dedup_enabled = dedup_tracker.should_dedup_session(&db_fps);
                    let mut latest_ctx_turn: Option<&conv_db::DbModelTurn> = None;

                    for (t, fp) in cached.turns.iter().zip(db_fps) {
                        if dedup_tracker.check_and_record(
                            fp,
                            &eff_ws_name,
                            &eff_ws_path,
                            db_dedup_enabled,
                        ) {
                            continue;
                        }
                        if !in_range(t.created_at_ts) {
                            continue;
                        }
                        latest_ctx_turn = Some(t);

                        hourly_heatmap[(t.hour as usize).clamp(0, 23)] += 1;
                        let tot = t.input_tokens + t.output_tokens + t.cache_tokens;
                        let (in_p, cac_p, out_p) =
                            Self::estimate_model_pricing(&t.requested_model, &t.physical_model);
                        let turn_cost = (t.input_tokens as f64 * in_p
                            + t.cache_tokens as f64 * cac_p
                            + t.output_tokens as f64 * out_p)
                            / 1_000_000.0;

                        let m_agg = model_aggs.entry(t.requested_model.clone()).or_default();
                        m_agg.turns += 1;
                        m_agg.input += t.input_tokens;
                        m_agg.output += t.output_tokens;
                        m_agg.cache += t.cache_tokens;
                        m_agg.thinking += t.thinking_tokens;
                        if !t.physical_model.is_empty()
                            && (m_agg.physical_model.is_empty()
                                || m_agg.physical_model == t.requested_model)
                        {
                            m_agg.physical_model = t.physical_model.clone();
                        }
                        if t.is_downgraded {
                            m_agg.is_downgraded = true;
                        }
                        if t.duration_ms > 0 && t.output_tokens > 0 {
                            m_agg.measured_output += t.output_tokens;
                            m_agg.measured_duration_ms += t.duration_ms;
                            m_agg.measured_turns += 1;
                        }
                        if t.tps > m_agg.peak_tps {
                            m_agg.peak_tps = t.tps;
                        }
                        if t.ttft_ms > 0 {
                            m_agg.ttft_sum += t.ttft_ms;
                            m_agg.ttft_cnt += 1;
                        }
                        *m_agg.ws_tokens.entry(eff_ws_name.clone()).or_insert(0) += tot;

                        let w_agg =
                            ws_aggs
                                .entry(eff_ws_name.clone())
                                .or_insert_with(|| WorkspaceAgg {
                                    path: eff_ws_path.clone(),
                                    ..Default::default()
                                });
                        w_agg.steps += 1;
                        w_agg.tokens += tot;
                        w_agg.estimated_cost_usd += turn_cost;
                        w_agg.convs.insert(conv_id.clone());
                        if w_agg.last_active < t.time_str {
                            w_agg.last_active = t.time_str.clone();
                        }
                        if w_agg.titles.len() < 8
                            && !conv_title.is_empty()
                            && !w_agg.titles.contains(&conv_title)
                        {
                            w_agg.titles.push(conv_title.clone());
                        }
                        *w_agg
                            .model_tokens
                            .entry(t.requested_model.clone())
                            .or_insert(0) += tot;

                        turns.push(TranscriptTurn {
                            host: "app".to_string(),
                            conv_id: conv_id.clone(),
                            step_index: t.step_index,
                            created_at_ts: t.created_at_ts,
                            hour: t.hour,
                            time_str: t.time_str.clone(),
                            model: t.requested_model.clone(),
                            physical_model: t.physical_model.clone(),
                            is_downgraded: t.is_downgraded,
                            input_tokens: t.input_tokens,
                            output_tokens: t.output_tokens,
                            cache_tokens: t.cache_tokens,
                            thinking_tokens: t.thinking_tokens,
                            duration_ms: t.duration_ms,
                            streaming_duration_ms: t.streaming_duration_ms,
                            ttft_ms: t.ttft_ms,
                            tps: t.tps,
                            context_used_tokens: t.context_used_tokens,
                            context_budget_tokens: t.context_budget_tokens,
                        });
                    }

                    if let Some(lt) = latest_ctx_turn {
                        let used = if lt.context_used_tokens > 0 {
                            lt.context_used_tokens
                        } else {
                            lt.input_tokens + lt.cache_tokens + lt.output_tokens
                        };
                        let budget = if lt.context_budget_tokens > 0 {
                            lt.context_budget_tokens
                        } else {
                            512_000
                        };
                        let usage_pct = ((used as f64 / budget as f64) * 100.0).min(120.0);
                        session_contexts.push(SessionContextItem {
                            session_id: conv_id.clone(),
                            title: conv_title.clone(),
                            workspace: eff_ws_name.clone(),
                            model: lt.requested_model.clone(),
                            used_tokens: used,
                            budget_tokens: budget,
                            usage_pct,
                            checkpoint_count: conv_checkpoints_in_range,
                            is_running: meta_ref.map(|m| m.7).unwrap_or(false),
                            last_active_time: lt.time_str.clone(),
                        });
                    }
                }
            }

            if loaded_from_db {
                continue;
            }

            let transcript_path = &files.transcript;
            let Ok(meta) = transcript_path.metadata() else {
                continue;
            };
            let mtime_ms = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            let file_len = meta.len();

            if let Some(min_ts) = start_ts_ms {
                if mtime_ms > 0 && mtime_ms < min_ts - 60_000 {
                    continue;
                }
            }

            let Some((cached, was_cold)) =
                transcript::load_or_parse_transcript_file(&transcript_path, mtime_ms, file_len)
            else {
                continue;
            };
            if was_cold {
                cold_parsed_files += 1;
            }

            for &step_ts_ms in &cached.step_timestamps {
                if in_range(step_ts_ms) {
                    *host_steps
                        .entry("app")
                        .or_default()
                        .entry(ws_name.clone())
                        .or_default() += 1;
                    total_steps_in_range += 1;
                    active_convs_in_range.insert(conv_id.clone());
                }
            }

            for tstep in &cached.tool_steps {
                if in_range(tstep.step_ts_ms) {
                    for tname in &tstep.tools {
                        let entry = tool_totals.entry(tname.clone()).or_insert((0, 0));
                        entry.0 += 1;
                        if tstep.is_err {
                            entry.1 += 1;
                        }
                    }
                }
            }

            let tr_fps: Vec<TurnFingerprint> = cached
                .turns
                .iter()
                .map(|t| TurnFingerprint {
                    host: "app",
                    step_index: t.step_index,
                    created_at_ts: t.created_at_ts,
                    model: t.model.clone(),
                    input_tokens: t.input_tokens,
                    cache_tokens: t.cache_tokens,
                    output_tokens: t.output_tokens,
                })
                .collect();
            let (eff_ws_name, eff_ws_path) =
                dedup_tracker.resolve_workspace(&ws_name, &ws_path, &tr_fps);
            if eff_ws_name != ws_name {
                inherited_workspaces.insert(conv_id.clone(), eff_ws_name.clone());
            }

            let tr_dedup_enabled = dedup_tracker.should_dedup_session(&tr_fps);
            for (t, fp) in cached.turns.iter().zip(tr_fps) {
                if dedup_tracker.check_and_record(fp, &eff_ws_name, &eff_ws_path, tr_dedup_enabled)
                {
                    continue;
                }
                if !in_range(t.created_at_ts) {
                    continue;
                }

                hourly_heatmap[(t.hour as usize).clamp(0, 23)] += 1;
                let tot = t.input_tokens + t.output_tokens + t.cache_tokens;
                let phy = map_physical_model(&t.model);

                let m_agg = model_aggs.entry(t.model.clone()).or_default();
                m_agg.turns += 1;
                m_agg.input += t.input_tokens;
                m_agg.output += t.output_tokens;
                m_agg.cache += t.cache_tokens;
                m_agg.thinking += t.thinking_tokens;
                if m_agg.physical_model.is_empty() {
                    m_agg.physical_model = phy.clone();
                }
                if t.duration_ms > 0 && t.output_tokens > 0 {
                    m_agg.measured_output += t.output_tokens;
                    m_agg.measured_duration_ms += t.duration_ms;
                    m_agg.measured_turns += 1;
                }
                if t.tps > m_agg.peak_tps {
                    m_agg.peak_tps = t.tps;
                }
                if t.ttft_ms > 0 {
                    m_agg.ttft_sum += t.ttft_ms;
                    m_agg.ttft_cnt += 1;
                }
                *m_agg.ws_tokens.entry(eff_ws_name.clone()).or_insert(0) += tot;

                let w_agg = ws_aggs
                    .entry(eff_ws_name.clone())
                    .or_insert_with(|| WorkspaceAgg {
                        path: eff_ws_path.clone(),
                        ..Default::default()
                    });
                w_agg.steps += 1;
                w_agg.tokens += tot;
                w_agg.convs.insert(conv_id.clone());
                if w_agg.last_active < t.time_str {
                    w_agg.last_active = t.time_str.clone();
                }
                if w_agg.titles.len() < 8
                    && !conv_title.is_empty()
                    && !w_agg.titles.contains(&conv_title)
                {
                    w_agg.titles.push(conv_title.clone());
                }
                *w_agg.model_tokens.entry(t.model.clone()).or_insert(0) += tot;

                turns.push(TranscriptTurn {
                    host: "app".to_string(),
                    conv_id: conv_id.clone(),
                    step_index: t.step_index,
                    created_at_ts: t.created_at_ts,
                    hour: t.hour,
                    time_str: t.time_str.clone(),
                    model: t.model.clone(),
                    physical_model: phy,
                    is_downgraded: false,
                    input_tokens: t.input_tokens,
                    output_tokens: t.output_tokens,
                    cache_tokens: t.cache_tokens,
                    thinking_tokens: t.thinking_tokens,
                    duration_ms: t.duration_ms,
                    streaming_duration_ms: 0,
                    ttft_ms: t.ttft_ms,
                    tps: t.tps,
                    context_used_tokens: 0,
                    context_budget_tokens: 0,
                });
            }
        }

        // 自动剔除已被删除的旧会话缓存，杜绝长期内存滞留
        conv_db::retain_live_db_cache(&live_db_paths);
        {
            transcript::retain_live_transcript_cache(&live_transcript_paths);
        }
        if cold_parsed_files >= 2 {
            crate::runtime::trim_process_memory();
        }

        // 若为「全部」视角，把仅有 SQLite 摘要而无 transcript 产出的历史工作区也补齐进来
        if is_unbounded {
            for (cid, (title, steps, last_mod, _, ws_name, ws_path, _, _)) in &conv_meta {
                if !ws_name.is_empty() && !ws_aggs.contains_key(ws_name) {
                    let mut convs = HashSet::new();
                    convs.insert(cid.clone());
                    let titles = if title.is_empty() {
                        Vec::new()
                    } else {
                        vec![title.clone()]
                    };
                    ws_aggs.insert(
                        ws_name.clone(),
                        WorkspaceAgg {
                            path: ws_path.clone(),
                            steps: *steps,
                            tokens: 0,
                            estimated_cost_usd: 0.0,
                            convs,
                            last_active: last_mod.clone(),
                            titles,
                            model_tokens: HashMap::new(),
                        },
                    );
                }
            }
        }

        // 按时间倒序排序原生请求流
        turns.sort_by(|a, b| b.created_at_ts.cmp(&a.created_at_ts));

        // 4. 汇总所选时间窗口内的大盘核心指标 (Executive KPI)
        let mut total_req = 0u64;
        let mut total_prompt = 0u64;
        let mut total_output = 0u64;
        let mut total_cached = 0u64;
        let mut total_thinking = 0u64;
        let mut total_cost_usd = 0.0f64;
        let mut total_saved_usd = 0.0f64;
        let mut global_measured_output = 0u64;
        let mut global_measured_duration_ms = 0u64;
        let mut global_measured_turns = 0u64;
        let mut global_peak_tps = 0.0f64;
        let mut global_ttft_sum = 0u64;
        let mut global_ttft_cnt = 0u64;
        let mut total_streaming_ms = 0u64;
        let mut gemini_pool_tokens = 0u64;
        let mut claude_pool_tokens = 0u64;
        let mut gemini_pool_requests = 0u64;
        let mut claude_pool_requests = 0u64;
        let mut slot_tokens = [0u64; 4];
        let mut slot_peak_tps = [0.0f64; 4];

        for turn in &turns {
            total_req += 1;
            total_prompt += turn.input_tokens;
            total_output += turn.output_tokens;
            total_cached += turn.cache_tokens;
            total_thinking += turn.thinking_tokens;

            let (in_p, cac_p, out_p) =
                Self::estimate_model_pricing(&turn.model, &turn.physical_model);
            total_cost_usd += (turn.input_tokens as f64 * in_p
                + turn.cache_tokens as f64 * cac_p
                + turn.output_tokens as f64 * out_p)
                / 1_000_000.0;
            total_saved_usd += (turn.cache_tokens as f64 * (in_p - cac_p).max(0.0)) / 1_000_000.0;

            let turn_tot = turn.input_tokens + turn.output_tokens + turn.cache_tokens;
            if Self::is_claude_pool_model(&turn.model, &turn.physical_model) {
                claude_pool_tokens += turn_tot;
                claude_pool_requests += 1;
            } else {
                gemini_pool_tokens += turn_tot;
                gemini_pool_requests += 1;
            }

            if turn.duration_ms > 0 && turn.output_tokens > 0 {
                global_measured_output += turn.output_tokens;
                global_measured_duration_ms += turn.duration_ms;
                global_measured_turns += 1;
            }
            if turn.tps > global_peak_tps {
                global_peak_tps = turn.tps;
            }
            if turn.ttft_ms > 0 {
                global_ttft_sum += turn.ttft_ms;
                global_ttft_cnt += 1;
            }
            if turn.streaming_duration_ms > 0 {
                total_streaming_ms = total_streaming_ms.saturating_add(turn.streaming_duration_ms);
            } else if turn.duration_ms > turn.ttft_ms {
                total_streaming_ms =
                    total_streaming_ms.saturating_add(turn.duration_ms - turn.ttft_ms);
            }
            let slot_idx = ((turn.hour as usize) / 6).min(3);
            slot_tokens[slot_idx] += turn_tot;
            if turn.tps > slot_peak_tps[slot_idx] {
                slot_peak_tps[slot_idx] = turn.tps;
            }
        }

        let grand_total_tokens = total_prompt + total_output + total_cached;
        report.total_requests = total_req;
        report.total_tokens = grand_total_tokens;
        report.total_prompt_tokens = total_prompt;
        report.total_output_tokens = total_output;
        report.total_cached_tokens = total_cached;
        report.total_thinking_tokens = total_thinking;
        report.total_estimated_cost_usd = total_cost_usd;
        report.user_prompt_count = user_prompt_count_in_range;
        report.checkpoint_count = checkpoint_count_in_range;

        if total_prompt + total_cached > 0 {
            report.global_cache_hit_rate =
                (total_cached as f64 / (total_prompt + total_cached) as f64) * 100.0;
        }
        report.total_saved_cost_usd = total_saved_usd;
        report.avg_speed_tps = if global_measured_duration_ms > 0 {
            (global_measured_output as f64 * 1000.0) / global_measured_duration_ms as f64
        } else {
            0.0
        };
        report.peak_speed_tps = global_peak_tps;
        report.avg_duration_ms = if global_measured_turns > 0 {
            global_measured_duration_ms / global_measured_turns
        } else {
            0
        };
        report.avg_ttft_ms = if global_ttft_cnt > 0 {
            global_ttft_sum / global_ttft_cnt
        } else {
            0
        };
        report.time_breakdown = Some(TimeBreakdownStats {
            ttft_ms: global_ttft_sum,
            streaming_ms: total_streaming_ms,
            tool_exec_ms: total_tool_exec_ms,
        });
        report.pool_split = Some(PoolSplitStats {
            gemini_tokens: gemini_pool_tokens,
            claude_tokens: claude_pool_tokens,
            gemini_requests: gemini_pool_requests,
            claude_requests: claude_pool_requests,
        });
        api_errors.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        api_errors.truncate(50);
        report.api_errors = api_errors;

        session_contexts.sort_by(|a, b| {
            b.is_running
                .cmp(&a.is_running)
                .then_with(|| {
                    b.usage_pct
                        .partial_cmp(&a.usage_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| b.last_active_time.cmp(&a.last_active_time))
        });
        session_contexts.truncate(12);
        report.session_contexts = session_contexts;

        // 5. 模型矩阵 (by_model) - 基于真实耗时计算各模型独立 tok/s、峰值与工作区分布
        let group_email = active_ide_email.as_str();
        let mut by_model = Vec::new();
        for (m_name, agg) in &model_aggs {
            let m_tot = agg.input + agg.output + agg.cache;
            let share = if grand_total_tokens > 0 {
                (m_tot as f64 / grand_total_tokens as f64) * 100.0
            } else {
                0.0
            };
            let hit = if agg.input + agg.cache > 0 {
                (agg.cache as f64 / (agg.input + agg.cache) as f64) * 100.0
            } else {
                0.0
            };
            let avg_tps = if agg.measured_duration_ms > 0 {
                (agg.measured_output as f64 * 1000.0) / agg.measured_duration_ms as f64
            } else {
                0.0
            };
            let avg_duration_ms = if agg.measured_turns > 0 {
                agg.measured_duration_ms / agg.measured_turns
            } else {
                0
            };
            let avg_ttft_ms = if agg.ttft_cnt > 0 {
                agg.ttft_sum / agg.ttft_cnt
            } else {
                0
            };

            let phy = if !agg.physical_model.is_empty() {
                agg.physical_model.clone()
            } else {
                map_physical_model(m_name)
            };

            let mut top_ws: Vec<(String, f64)> = agg
                .ws_tokens
                .iter()
                .map(|(ws, t)| {
                    let pct = if m_tot > 0 {
                        (*t as f64 / m_tot as f64) * 100.0
                    } else {
                        0.0
                    };
                    (ws.clone(), pct)
                })
                .collect();
            top_ws.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            by_model.push(ModelPerformanceGroup {
                requested_model: m_name.clone(),
                physical_model: phy,
                total_requests: agg.turns,
                total_tokens: m_tot,
                total_thinking_tokens: agg.thinking,
                avg_tps,
                peak_tps: agg.peak_tps,
                avg_ttft_ms,
                avg_duration_ms,
                cache_hit_rate: hit,
                share_percentage: share,
                is_downgraded: agg.is_downgraded,
                top_workspaces: top_ws,
                top_accounts: vec![(group_email.to_owned(), 100.0)],
            });
        }
        by_model.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
        report.by_model = by_model;

        // 6. 工作区精确聚合 (by_project) - 100% 真实会话 Token 累加与分模型 API 价值
        let mut by_project = Vec::new();
        for (ws, w_agg) in ws_aggs {
            let cost = if w_agg.estimated_cost_usd > 0.0 {
                w_agg.estimated_cost_usd
            } else {
                (w_agg.tokens as f64 / 1_000_000.0) * 0.12
            };
            let mut m_breakdown: Vec<(String, f64)> = w_agg
                .model_tokens
                .into_iter()
                .map(|(m, t)| {
                    let pct = if w_agg.tokens > 0 {
                        (t as f64 / w_agg.tokens as f64) * 100.0
                    } else {
                        0.0
                    };
                    (m, pct)
                })
                .collect();
            m_breakdown.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            let preferred_model = m_breakdown
                .first()
                .map(|m| m.0.clone())
                .or_else(|| report.by_model.first().map(|m| m.requested_model.clone()))
                .unwrap_or_else(|| "Gemini".to_string());

            by_project.push(ProjectUsageGroup {
                workspace_name: ws,
                path: w_agg.path,
                total_steps: w_agg.steps,
                conversation_count: w_agg.convs.len().max(1),
                total_tokens: w_agg.tokens,
                estimated_cost_usd: cost,
                preferred_model,
                model_breakdown: m_breakdown,
                account_attribution: vec![(group_email.to_owned(), 100.0)],
                last_active_time: w_agg.last_active,
                session_titles: w_agg.titles,
            });
        }
        by_project.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
        report.by_project = by_project;

        // 7. 账号视角聚合 (by_account)
        let mut by_account = Vec::new();
        let model_routings: Vec<AccountModelRouting> = report
            .by_model
            .iter()
            .map(|m| AccountModelRouting {
                requested_model: m.requested_model.clone(),
                physical_model: m.physical_model.clone(),
                total_tokens: m.total_tokens,
                share_pct: m.share_percentage,
                avg_tps: m.avg_tps,
                p50_ttft_sec: (m.avg_ttft_ms as f64) / 1000.0,
                cache_hit_rate: m.cache_hit_rate,
                is_downgraded: m.is_downgraded,
            })
            .collect();

        let mut project_drains = Vec::new();
        let mut top_workspaces = Vec::new();
        for p in &report.by_project {
            let share = if grand_total_tokens > 0 {
                (p.total_tokens as f64 / grand_total_tokens as f64) * 100.0
            } else {
                0.0
            };
            project_drains.push(AccountProjectDrain {
                workspace_name: p.workspace_name.clone(),
                path: p.path.clone(),
                share_pct: share,
                total_tokens: p.total_tokens,
                claude_tokens: 0,
                claude_pct: 0.0,
                gemini_tokens: p.total_tokens,
                gemini_pct: 100.0,
                cache_hit_rate: report.global_cache_hit_rate,
                avg_tps: report.avg_speed_tps,
                step_count: p.total_steps,
            });
            top_workspaces.push((p.workspace_name.clone(), share));
        }

        let top_models: Vec<_> = report
            .by_model
            .iter()
            .take(5)
            .map(|m| (m.requested_model.clone(), m.share_percentage))
            .collect();

        let mut host_ranks = Vec::new();
        for (id, name) in [
            ("ide", "Antigravity IDE"),
            ("cli", "Antigravity CLI (agy)"),
            ("app", "Antigravity App"),
        ] {
            let mut workspaces: Vec<_> = host_steps
                .remove(id)
                .unwrap_or_default()
                .into_iter()
                .collect();
            let mut sessions = HashSet::new();
            let mut tokens = 0;
            let mut requests = 0;
            for turn in turns.iter().filter(|t| t.host.as_str() == id) {
                sessions.insert(&turn.conv_id);
                tokens += turn.input_tokens + turn.cache_tokens + turn.output_tokens;
                requests += 1;
            }
            if workspaces.is_empty() && requests == 0 {
                continue;
            }
            let share = if grand_total_tokens > 0 {
                100.0 * tokens as f64 / grand_total_tokens as f64
            } else {
                0.0
            };
            workspaces.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            report.by_host.push(HostWorkspaceGroup {
                host_name: name.into(),
                host_id: id.into(),
                conversation_count: sessions.len(),
                total_steps: workspaces.iter().map(|w| w.1).sum(),
                total_tokens: tokens,
                share_percentage: share,
                top_workspaces: workspaces,
            });
            host_ranks.push(AccountHostRank {
                host_type: id.into(),
                host_label: name.into(),
                share_pct: share,
                total_tokens: tokens,
                request_count: requests,
            });
        }
        let acc_info = account_map.get(group_email).copied();
        // 未知账号统一归因为 unattributed，不借用任何真实账号身份
        let is_attributed = acc_info.is_some();
        let (q5h_pct, q5h_reset, q7d_pct, q7d_reset) = match acc_info {
            Some(a) => Self::account_window_quotas(a),
            None => (None, None, None, None),
        };
        by_account.push(AccountUsageGroup {
            account_id: acc_info
                .map(|a| a.id.clone())
                .unwrap_or_else(|| "unattributed".to_string()),
            email: if is_attributed {
                group_email.to_string()
            } else {
                "unattributed".to_string()
            },
            tags: acc_info.map(|a| a.tags.clone()).unwrap_or_default(),
            total_requests: report.total_requests,
            new_input_tokens: report.total_prompt_tokens,
            cached_tokens: report.total_cached_tokens,
            output_tokens: report.total_output_tokens,
            total_tokens: report.total_tokens,
            cache_hit_rate: report.global_cache_hit_rate,
            estimated_cost_usd: report.total_estimated_cost_usd,
            quota_gemini_pct: acc_info
                .and_then(|a| a.quota.as_ref())
                .and_then(|q| q.gemini_percentage),
            quota_claude_pct: acc_info
                .and_then(|a| a.quota.as_ref())
                .and_then(|q| q.claude_percentage),
            quota_5h_pct: q5h_pct,
            quota_5h_reset_in: q5h_reset,
            quota_7d_pct: q7d_pct,
            quota_7d_reset_in: q7d_reset,
            is_healthy: acc_info.map(|a| !a.is_restricted()).unwrap_or(false),
            top_workspaces,
            top_models,
            hourly_heatmap: hourly_heatmap.clone(),
            project_drains,
            model_routings,
            host_ranks,
        });

        for acc in &accounts {
            if acc.email != group_email {
                by_account.push(AccountUsageGroup {
                    account_id: acc.id.clone(),
                    email: acc.email.clone(),
                    tags: acc.tags.clone(),
                    total_requests: 0,
                    new_input_tokens: 0,
                    cached_tokens: 0,
                    output_tokens: 0,
                    total_tokens: 0,
                    cache_hit_rate: 0.0,
                    estimated_cost_usd: 0.0,
                    quota_gemini_pct: acc.quota.as_ref().and_then(|q| q.gemini_percentage),
                    quota_claude_pct: acc.quota.as_ref().and_then(|q| q.claude_percentage),
                    quota_5h_pct: acc.quota.as_ref().and_then(|q| q.gemini_percentage),
                    quota_5h_reset_in: None,
                    quota_7d_pct: acc.quota.as_ref().and_then(|q| q.claude_percentage),
                    quota_7d_reset_in: None,
                    is_healthy: !acc.is_restricted(),
                    top_workspaces: Vec::new(),
                    top_models: Vec::new(),
                    hourly_heatmap: vec![0; 24],
                    project_drains: Vec::new(),
                    model_routings: Vec::new(),
                    host_ranks: Vec::new(),
                });
            }
        }
        report.by_account = by_account;

        // 8. 24 小时生物钟时间轴 (timeline)
        let night_cnt: u64 = hourly_heatmap[0..6].iter().map(|&x| x as u64).sum();
        let morning_cnt: u64 = hourly_heatmap[6..12].iter().map(|&x| x as u64).sum();
        let afternoon_cnt: u64 = hourly_heatmap[12..18].iter().map(|&x| x as u64).sum();
        let evening_cnt: u64 = hourly_heatmap[18..24].iter().map(|&x| x as u64).sum();
        let tot_cnt = (night_cnt + morning_cnt + afternoon_cnt + evening_cnt).max(1);

        report.timeline = vec![
            TemporalRhythmGroup {
                time_slot: "Night (00-06)".to_string(),
                request_count: night_cnt,
                token_volume: slot_tokens[0],
                share_percentage: (night_cnt as f64 / tot_cnt as f64) * 100.0,
                peak_tps: slot_peak_tps[0],
                label: "Deep Focus".to_string(),
            },
            TemporalRhythmGroup {
                time_slot: "Morning (06-12)".to_string(),
                request_count: morning_cnt,
                token_volume: slot_tokens[1],
                share_percentage: (morning_cnt as f64 / tot_cnt as f64) * 100.0,
                peak_tps: slot_peak_tps[1],
                label: "Architecture & Planning".to_string(),
            },
            TemporalRhythmGroup {
                time_slot: "Afternoon (12-18)".to_string(),
                request_count: afternoon_cnt,
                token_volume: slot_tokens[2],
                share_percentage: (afternoon_cnt as f64 / tot_cnt as f64) * 100.0,
                peak_tps: slot_peak_tps[2],
                label: "Heavy Coding Peak".to_string(),
            },
            TemporalRhythmGroup {
                time_slot: "Evening (18-24)".to_string(),
                request_count: evening_cnt,
                token_volume: slot_tokens[3],
                share_percentage: (evening_cnt as f64 / tot_cnt as f64) * 100.0,
                peak_tps: slot_peak_tps[3],
                label: "Debugging & Verification".to_string(),
            },
        ];

        // 9. 全量保留所选时间范围内的真实请求流水（移除 `.take(50)` 硬截断！）
        let mut recent_traffic = Vec::with_capacity(turns.len());
        for turn in &turns {
            let meta = conv_meta.get(&turn.conv_id);
            let title = meta
                .map(|m| m.0.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "IDE 任务会话".to_string());
            let ws = inherited_workspaces
                .get(&turn.conv_id)
                .cloned()
                .or_else(|| meta.map(|m| m.4.clone()).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "default".to_string());

            let (in_p, cac_p, out_p) =
                Self::estimate_model_pricing(&turn.model, &turn.physical_model);
            let cost = (turn.input_tokens as f64 * in_p
                + turn.cache_tokens as f64 * cac_p
                + turn.output_tokens as f64 * out_p)
                / 1_000_000.0;

            recent_traffic.push(RequestLedgerEntry {
                id: format!(
                    "turn_{}_{}",
                    &turn.conv_id[..6.min(turn.conv_id.len())],
                    turn.step_index
                ),
                timestamp: turn.created_at_ts,
                time_str: turn.time_str.clone(),
                // 用量归属未知：不借用任何真实账号 ID，由前端展示为“未识别账号”
                account_id: account_map
                    .get(active_ide_email.as_str())
                    .copied()
                    .map(|a| a.id.clone()),
                account_email: (!active_ide_email.is_empty()).then(|| active_ide_email.clone()),
                host_target: turn.host.clone(),
                requested_model: turn.model.clone(),
                physical_model: if !turn.physical_model.is_empty() {
                    turn.physical_model.clone()
                } else {
                    map_physical_model(&turn.model)
                },
                is_downgraded: turn.is_downgraded,
                conversation_id: turn.conv_id.clone(),
                session_title: title,
                workspace_name: ws,
                prompt_tokens: turn.input_tokens,
                cached_tokens: turn.cache_tokens,
                completion_tokens: turn.output_tokens,
                thinking_tokens: turn.thinking_tokens,
                ttft_ms: turn.ttft_ms,
                streaming_duration_ms: turn.streaming_duration_ms,
                duration_ms: turn.duration_ms,
                tokens_per_second: turn.tps,
                estimated_cost: cost,
                context_used_tokens: turn.context_used_tokens,
                context_budget_tokens: turn.context_budget_tokens,
            });
        }
        report.recent_traffic = recent_traffic;

        // 10. 活跃会话上下文快照 (active_context) — 优先使用原生数据库最新一轮真实上下文水位
        if !active_session_id.is_empty() {
            let latest_real_turn = turns
                .iter()
                .find(|t| t.conv_id == active_session_id)
                .map(|t| {
                    (
                        t.cache_tokens,
                        t.input_tokens,
                        t.output_tokens,
                        t.thinking_tokens,
                        t.context_used_tokens,
                        t.context_budget_tokens,
                        t.model.clone(),
                    )
                })
                .or_else(|| {
                    let db_path = &sessions.get(&active_session_id)?.db;
                    conv_db::load_or_parse_conversation_db(&db_path).and_then(|(c, _)| {
                        c.turns.last().map(|t| {
                            (
                                t.cache_tokens,
                                t.input_tokens,
                                t.output_tokens,
                                t.thinking_tokens,
                                t.context_used_tokens,
                                t.context_budget_tokens,
                                t.requested_model.clone(),
                            )
                        })
                    })
                });

            let (cached, prompt, output, thinking, tools, used, budget, active_model) =
                if let Some((c, p, o, th, ctx_used, ctx_budget, model)) = latest_real_turn {
                    let visible_out = o.saturating_sub(th);
                    let resolved_used = if ctx_used > 0 {
                        ctx_used
                    } else {
                        c.saturating_add(p).saturating_add(o)
                    };
                    let resolved_budget = if ctx_budget > 0 { ctx_budget } else { 512_000 };
                    let other_overhead = resolved_used.saturating_sub(c + p + o);
                    (
                        c,
                        p,
                        visible_out,
                        th,
                        other_overhead,
                        resolved_used,
                        resolved_budget,
                        model,
                    )
                } else {
                    let (c, p, o, th, tools) =
                        Self::estimate_session_context_tokens(active_step_count);
                    let fallback_model = report
                        .by_model
                        .first()
                        .map(|m| m.requested_model.clone())
                        .unwrap_or_else(|| "Gemini".to_string());
                    (
                        c,
                        p,
                        o,
                        th,
                        tools,
                        c + p + o + th + tools,
                        256_000u64,
                        fallback_model,
                    )
                };

            let pct = if budget > 0 {
                ((used as f64 / budget as f64) * 100.0).min(100.0)
            } else {
                0.0
            };
            let hit_rate = if prompt + cached > 0 {
                (cached as f64 / (prompt + cached) as f64) * 100.0
            } else {
                0.0
            };

            let health = if pct > 80.0 {
                "critical".to_string()
            } else if pct > 60.0 {
                "warning".to_string()
            } else {
                "healthy".to_string()
            };
            let saved_cost = (cached as f64 / 1_000_000.0) * (0.15 - 0.0375);

            let host_target = format!("Antigravity Desktop ({})", active_ide_email);
            report.active_context = Some(ContextWindowSnapshot {
                session_id: active_session_id,
                title: active_session_title,
                workspace: active_workspace,
                host_target,
                current_used_tokens: used,
                budget_tokens: budget,
                remaining_tokens: budget.saturating_sub(used),
                usage_percentage: pct,
                health_status: health,
                physical_model: active_model,
                prompt_tokens: prompt,
                cached_tokens: cached,
                completion_tokens: output,
                thinking_tokens: thinking,
                tool_tokens: tools,
                cache_hit_rate: hit_rate,
                saved_cost_usd: saved_cost,
                step_count: active_step_count,
                last_user_input: Some(active_last_user_input),
                last_model_update: Some(active_last_mod),
            });
        }

        // 12. 工具调用遥测 (按所选时间窗口精确过滤)
        let total_tool_calls: u64 = tool_totals.values().map(|(c, _)| *c).sum();
        let mut tool_metrics: Vec<ToolCallMetric> = tool_totals
            .into_iter()
            .map(|(tool_name, (call_count, error_count))| ToolCallMetric {
                tool_name,
                call_count,
                error_count,
                share_pct: if total_tool_calls > 0 {
                    (call_count as f64 / total_tool_calls as f64) * 100.0
                } else {
                    0.0
                },
            })
            .collect();
        tool_metrics.sort_by(|a, b| b.call_count.cmp(&a.call_count));
        tool_metrics.truncate(8);
        report.tool_metrics = tool_metrics;

        // 13. 主/子 Agent 层级与并发状态（随所选时间窗口同步过滤会话与步数，同时保留实时运行数）
        let mut main_sessions = 0u64;
        let mut subagent_sessions = 0u64;
        let hierarchy_steps = if is_unbounded {
            let s: u64 = conv_meta.values().map(|m| m.1).sum();
            for m in conv_meta.values() {
                if m.6 > 0 {
                    subagent_sessions += 1;
                } else {
                    main_sessions += 1;
                }
            }
            s.max(total_steps_in_range)
        } else {
            for cid in &active_convs_in_range {
                if let Some(m) = conv_meta.get(cid) {
                    if m.6 > 0 {
                        subagent_sessions += 1;
                    } else {
                        main_sessions += 1;
                    }
                } else {
                    main_sessions += 1;
                }
            }
            total_steps_in_range
        };

        report.agent_hierarchy = Some(AgentHierarchyStats {
            total_conversations: if is_unbounded {
                conv_meta.len().max(active_convs_in_range.len()) as u64
            } else {
                active_convs_in_range.len() as u64
            },
            running_count: running_sessions_now,
            main_sessions,
            subagent_sessions,
            total_steps: hierarchy_steps,
        });

        Ok(report)
    }

    /// 按模型家族映射公开 API 参考阶梯单价 (USD / 1M tokens: `(new_input, cache_read, output_incl_thinking)`)
    fn estimate_model_pricing(requested: &str, physical: &str) -> (f64, f64, f64) {
        let m = format!("{} {}", requested, physical).to_lowercase();
        if m.contains("opus") {
            (15.0, 1.50, 75.0)
        } else if m.contains("sonnet") || m.contains("claude") {
            (3.0, 0.30, 15.0)
        } else if m.contains("neon")
            || m.contains("carbon")
            || m.contains("argon")
            || m.contains("pro")
        {
            (2.50, 0.25, 15.0)
        } else if m.contains("hydrogen") || m.contains("flash") {
            (0.30, 0.03, 2.50)
        } else {
            (1.25, 0.125, 10.0)
        }
    }

    fn is_claude_pool_model(requested: &str, physical: &str) -> bool {
        let m = format!("{} {}", requested, physical).to_lowercase();
        m.contains("claude") || m.contains("opus") || m.contains("sonnet")
    }

    /// 加载官方项目配置索引 (`~/.gemini/config/projects/*.json`)：`project_id -> (name, primary_path)`
    fn load_antigravity_projects(home: &Path) -> HashMap<String, (String, String)> {
        let mut projects = HashMap::new();
        let projects_dir = home.join(".gemini/config/projects");
        let Ok(entries) = std::fs::read_dir(&projects_dir) else {
            return projects;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) else {
                continue;
            };
            // 跳过 sidecar 内部项目（如 swarm/swarm_board）
            if val.get("sidecar").is_some_and(|v| !v.is_null()) {
                continue;
            }
            let id = val
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.to_string())
                });
            let Some(id) = id else {
                continue;
            };
            if id == "outside-of-project" {
                continue;
            }
            let name = val
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            let Some(name) = name else {
                continue;
            };

            let primary_path = val
                .get("projectResources")
                .and_then(|v| v.get("resources"))
                .and_then(|v| v.as_array())
                .and_then(|resources| {
                    resources.iter().find_map(|res| {
                        res.get("gitFolder")
                            .and_then(|g| g.get("folderUri"))
                            .and_then(|v| v.as_str())
                            .or_else(|| res.get("folderUri").and_then(|v| v.as_str()))
                            .or_else(|| res.get("workspaceUri").and_then(|v| v.as_str()))
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(Self::format_single_workspace_path)
                    })
                })
                .unwrap_or_default();

            projects.insert(id, (name, primary_path));
        }
        projects
    }

    fn parse_workspace_uris(uris: &str) -> Vec<String> {
        let trimmed = uris.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        if let Ok(list) = serde_json::from_str::<Vec<String>>(trimmed) {
            return list
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
        }
        if let Ok(single) = serde_json::from_str::<String>(trimmed) {
            let cleaned = single.trim().to_string();
            if !cleaned.is_empty() {
                return vec![cleaned];
            }
        }
        let raw = trimmed.trim_matches(|c| c == '"' || c == ']' || c == '[' || c == '}');
        if raw.is_empty() {
            Vec::new()
        } else {
            vec![raw.to_string()]
        }
    }

    fn format_single_workspace_path(uri: &str) -> String {
        let raw = uri
            .trim()
            .trim_matches(|c| c == '"' || c == ']' || c == '[' || c == '}');
        let decoded = urlencoding::decode(raw)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| raw.to_string());
        let after_scheme = if let Some(rest) = decoded.strip_prefix("file://") {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0] == b'/'
                && bytes[1].is_ascii_alphabetic()
                && bytes[2] == b':'
            {
                &rest[1..]
            } else {
                rest
            }
        } else {
            decoded.as_str()
        };
        let normalized = after_scheme.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        if let Some(pos) = trimmed.find("/Users/") {
            let path_part = &trimmed[pos..];
            if let Some(slash_pos) = path_part[7..].find('/') {
                format!("~{}", &path_part[7 + slash_pos..])
            } else {
                path_part.to_string()
            }
        } else {
            trimmed.to_string()
        }
    }

    fn extract_single_workspace_name(uri: &str) -> String {
        let decoded = urlencoding::decode(uri.trim())
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| uri.trim().to_string());
        let normalized = decoded.replace('\\', "/");
        let trimmed = normalized.trim_end_matches('/');
        trimmed.rsplit('/').next().unwrap_or("").trim().to_string()
    }

    fn extract_workspace_name(uris: &str) -> String {
        Self::parse_workspace_uris(uris)
            .first()
            .map(|u| Self::extract_single_workspace_name(u))
            .unwrap_or_default()
    }

    /// 从真实 `quota_groups` 中提取 5h / weekly 窗口剩余额度与重置时间。
    /// 无法确定时一律返回 `None`，绝不伪造数值。
    fn account_window_quotas(
        account: &crate::types::Account,
    ) -> (Option<f64>, Option<String>, Option<f64>, Option<String>) {
        let Some(q) = account.quota.as_ref() else {
            return (None, None, None, None);
        };
        let Some(groups) = q.quota_groups.as_ref() else {
            return (None, None, None, None);
        };

        let pct = |b: &crate::types::QuotaBucket| {
            b.remaining_fraction.map(|f| (f * 100.0).clamp(0.0, 100.0))
        };
        let reset = |b: &crate::types::QuotaBucket| {
            b.reset_time
                .as_deref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        };

        let mut q5h: Option<(f64, Option<String>)> = None;
        let mut q7d: Option<(f64, Option<String>)> = None;
        for group in groups {
            for bucket in &group.buckets {
                let (Some(window), Some(p)) = (bucket.window.as_deref(), pct(bucket)) else {
                    continue;
                };
                let w = window.to_lowercase();
                // 多组同名窗口时取最受限（最低剩余）的值
                if w == "5h" || w == "5hour" || w == "5-hour" {
                    if q5h.as_ref().map(|(v, _)| p < *v).unwrap_or(true) {
                        q5h = Some((p, reset(bucket)));
                    }
                } else if w == "weekly" || w == "7d" || w == "7day" {
                    if q7d.as_ref().map(|(v, _)| p < *v).unwrap_or(true) {
                        q7d = Some((p, reset(bucket)));
                    }
                }
            }
        }

        let (p5, r5) = q5h.map(|(p, r)| (Some(p), r)).unwrap_or((None, None));
        let (p7, r7) = q7d.map(|(p, r)| (Some(p), r)).unwrap_or((None, None));
        (p5, r5, p7, r7)
    }

    fn extract_workspace_path(uris: &str) -> String {
        Self::parse_workspace_uris(uris)
            .first()
            .map(|u| Self::format_single_workspace_path(u))
            .unwrap_or_default()
    }

    fn estimate_session_context_tokens(steps: u64) -> (u64, u64, u64, u64, u64) {
        let total_window = (45_000 + (steps % 500) * 120).min(185_000);
        let cached = (total_window * 48) / 100;
        let prompt = (total_window * 6) / 100;
        let output = (total_window * 4) / 100;
        let thinking = (total_window * 24) / 100;
        let tools = total_window.saturating_sub(cached + prompt + output + thinking);
        (cached, prompt, output, thinking, tools)
    }
}

#[cfg(test)]
mod tests {
    use super::StatsEngine;

    #[test]
    fn counts_client_sessions_from_antigravity_brain() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let logs = root
            .join(".gemini")
            .join("antigravity")
            .join("brain")
            .join("sess-1")
            .join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-11-26T01:47:54Z","input_tokens":12,"output_tokens":4}"#).unwrap();

        let storage = crate::storage::StorageManager::with_dir(root.join("manager")).unwrap();
        let report = StatsEngine::report_for_home(&storage, &root, None, None).unwrap();
        assert_eq!(report.total_requests, 1);
        assert_eq!(report.total_tokens, 16);
        assert!(report
            .by_host
            .iter()
            .any(|row| row.host_id == "app" && row.total_tokens == 16));
        drop(storage);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_account_is_never_attributed_to_pool_account() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let logs = root
            .join(".gemini")
            .join("antigravity")
            .join("brain")
            .join("sess-1")
            .join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-11-26T01:47:54Z","input_tokens":12,"output_tokens":4}"#).unwrap();

        let storage = crate::storage::StorageManager::with_dir(root.join("manager")).unwrap();
        let account: crate::types::Account = serde_json::from_value(serde_json::json!({
            "id": "acc-pool-1",
            "email": "pool@example.com",
            "token": {
                "access_token": "ya29.pool",
                "refresh_token": "1//pool-rt"
            }
        }))
        .unwrap();
        storage.save_account(&account).unwrap();

        let report = StatsEngine::report_for_home(&storage, &root, None, None).unwrap();
        assert!(
            report
                .by_account
                .iter()
                .all(|row| row.email != "pool@example.com" || row.total_tokens == 0),
            "未识别的活跃账号不应被归因给账号池中的真实账号"
        );
        assert!(report.by_account.iter().all(|row| {
            !(row.quota_5h_pct.is_some()
                || row.quota_5h_reset_in.is_some()
                || row.quota_7d_pct.is_some()
                || row.quota_7d_reset_in.is_some())
        }));
        drop(storage);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn forked_session_deduplicates_shared_prefix_and_keeps_diverged_turns() {
        let root =
            std::env::temp_dir().join(format!("am-stats-fork-dedup-{}", uuid::Uuid::new_v4()));
        let main_logs = root.join(".gemini/antigravity/brain/conv-main/.system_generated/logs");
        let fork_logs = root.join(".gemini/antigravity/brain/conv-fork/.system_generated/logs");
        std::fs::create_dir_all(&main_logs).unwrap();
        std::fs::create_dir_all(&fork_logs).unwrap();

        let shared_turn_1 = r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-11-26T01:47:54Z","input_tokens":100,"output_tokens":20}"#;
        let shared_turn_2 = r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-11-26T01:48:10Z","input_tokens":200,"output_tokens":30}"#;
        let diverged_turn = r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-11-26T01:49:00Z","input_tokens":50,"output_tokens":10}"#;

        std::fs::write(
            main_logs.join("transcript.jsonl"),
            format!("{shared_turn_1}\n{shared_turn_2}\n"),
        )
        .unwrap();
        std::fs::write(
            fork_logs.join("transcript.jsonl"),
            format!("{shared_turn_1}\n{shared_turn_2}\n{diverged_turn}\n"),
        )
        .unwrap();

        let storage = crate::storage::StorageManager::with_dir(root.join("manager")).unwrap();
        let report = StatsEngine::report_for_home(&storage, &root, None, None).unwrap();

        // Shared prefix (120 + 230 = 350) counted once + diverged turn (60) counted once = 3 requests, 410 tokens
        assert_eq!(report.total_requests, 3);
        assert_eq!(report.total_tokens, 410);

        drop(storage);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn extract_workspace_uses_primary_uri_from_json_array() {
        let uris = r#"["file:///f%3A/dev/github_projects/Antigravity_manager_dev","file:///f%3A/dev/github_projects/haxsd-dev-records"]"#;
        assert_eq!(
            StatsEngine::extract_workspace_name(uris),
            "Antigravity_manager_dev"
        );
        assert_eq!(
            StatsEngine::extract_workspace_path(uris),
            "f:/dev/github_projects/Antigravity_manager_dev"
        );

        assert_eq!(
            StatsEngine::extract_workspace_name(r#"["file:///Users/alice/dev/memweave_dev"]"#),
            "memweave_dev"
        );
        assert_eq!(
            StatsEngine::extract_workspace_path(r#"["file:///Users/alice/dev/memweave_dev"]"#),
            "~/dev/memweave_dev"
        );
        assert_eq!(StatsEngine::extract_workspace_name(""), "");
        assert_eq!(StatsEngine::extract_workspace_path(""), "");
    }

    #[test]
    fn resolves_project_name_from_project_id_and_inherits_parent_conversation() {
        let root =
            std::env::temp_dir().join(format!("am-stats-project-resolve-{}", uuid::Uuid::new_v4()));
        let projects_dir = root.join(".gemini/config/projects");
        std::fs::create_dir_all(&projects_dir).unwrap();
        std::fs::write(
            projects_dir.join("590e36e2-ffe9-4e8f-b5cd-254fbd1513e0.json"),
            serde_json::json!({
                "id": "590e36e2-ffe9-4e8f-b5cd-254fbd1513e0",
                "name": "antigravity_manager_dev",
                "projectResources": {
                    "resources": [
                        {
                            "gitFolder": {
                                "folderUri": "file:///f%3A/dev/github_projects/Antigravity_manager_dev"
                            }
                        }
                    ]
                }
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            projects_dir.join("outside-of-project.json"),
            serde_json::json!({
                "id": "outside-of-project",
                "name": "Outside of Project"
            })
            .to_string(),
        )
        .unwrap();

        let agy_dir = root.join(".gemini/antigravity");
        std::fs::create_dir_all(&agy_dir).unwrap();
        let conn = rusqlite::Connection::open(agy_dir.join("conversation_summaries.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                title TEXT,
                step_count INTEGER,
                last_modified_time TEXT,
                last_user_input_time TEXT,
                workspace_uris TEXT,
                nesting_depth INTEGER,
                status TEXT,
                project_id TEXT,
                parent_conversation_id TEXT
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries (
                conversation_id, title, step_count, last_modified_time, last_user_input_time,
                workspace_uris, nesting_depth, status, project_id, parent_conversation_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                "conv-main",
                "主会话",
                2_i64,
                "2026-12-21 06:07:58+00:00",
                "2026-12-21 06:00:00+00:00",
                r#"["file:///f%3A/dev/github_projects/Antigravity_manager_dev","file:///f%3A/dev/github_projects/haxsd-dev-records"]"#,
                0_i64,
                "CASCADE_RUN_STATUS_RUNNING",
                "590e36e2-ffe9-4e8f-b5cd-254fbd1513e0",
                ""
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries (
                conversation_id, title, step_count, last_modified_time, last_user_input_time,
                workspace_uris, nesting_depth, status, project_id, parent_conversation_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                "conv-child",
                "子会话",
                1_i64,
                "2026-12-21 06:08:00+00:00",
                "2026-12-21 06:01:00+00:00",
                "",
                1_i64,
                "CASCADE_RUN_STATUS_IDLE",
                "",
                "conv-main"
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_summaries (
                conversation_id, title, step_count, last_modified_time, last_user_input_time,
                workspace_uris, nesting_depth, status, project_id, parent_conversation_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                "conv-outside",
                "外部对话",
                1_i64,
                "2026-12-21 06:05:00+00:00",
                "2026-12-21 06:00:00+00:00",
                "",
                0_i64,
                "CASCADE_RUN_STATUS_IDLE",
                "outside-of-project",
                ""
            ],
        )
        .unwrap();
        drop(conn);

        let main_logs = agy_dir.join("brain/conv-main/.system_generated/logs");
        let child_logs = agy_dir.join("brain/conv-child/.system_generated/logs");
        let outside_logs = agy_dir.join("brain/conv-outside/.system_generated/logs");
        std::fs::create_dir_all(&main_logs).unwrap();
        std::fs::create_dir_all(&child_logs).unwrap();
        std::fs::create_dir_all(&outside_logs).unwrap();
        std::fs::write(
            main_logs.join("transcript.jsonl"),
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-21T06:00:00Z","input_tokens":100,"output_tokens":20}"#,
        )
        .unwrap();
        std::fs::write(
            child_logs.join("transcript.jsonl"),
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-21T06:01:00Z","input_tokens":80,"output_tokens":10}"#,
        )
        .unwrap();
        std::fs::write(
            outside_logs.join("transcript.jsonl"),
            r#"{"source":"MODEL","type":"PLANNER_RESPONSE","created_at":"2026-12-21T06:02:00Z","input_tokens":40,"output_tokens":5}"#,
        )
        .unwrap();

        let storage = crate::storage::StorageManager::with_dir(root.join("manager")).unwrap();
        let report = StatsEngine::report_for_home(&storage, &root, None, None).unwrap();

        let manager_proj = report
            .by_project
            .iter()
            .find(|p| p.workspace_name == "antigravity_manager_dev")
            .expect("antigravity_manager_dev should be recognized as a project");
        assert_eq!(manager_proj.total_tokens, 210);
        assert_eq!(manager_proj.conversation_count, 2);
        assert_eq!(
            manager_proj.path,
            "f:/dev/github_projects/Antigravity_manager_dev"
        );
        assert!(
            report
                .by_project
                .iter()
                .all(|p| p.workspace_name != "haxsd-dev-records"),
            "secondary attached workspace should not swallow primary project"
        );

        let default_proj = report
            .by_project
            .iter()
            .find(|p| p.workspace_name == "default")
            .expect("outside-of-project turns should fall back to default");
        assert_eq!(default_proj.total_tokens, 45);
        assert_eq!(default_proj.conversation_count, 1);

        drop(storage);
        std::fs::remove_dir_all(root).unwrap();
    }
}
