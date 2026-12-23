pub use am_proxy;
pub mod auth;
pub mod config;
pub mod context_monitor;
pub mod ops_log;
pub mod quota;
pub mod runtime;
pub mod service;
pub mod stats;
pub mod storage;
pub mod strategy;
pub mod switcher;
pub mod task_log_guard;
pub mod types;
pub mod update;
pub mod version;

use anyhow::{anyhow, Result};
pub use config::*;
pub use ops_log::{AccountOpsSummary, OpsAnalyticsReport, QuotaSnapshotPoint, SwitchEventRecord};
pub use quota::QuotaFetchResult;
pub use runtime::{shared_http_client, trim_process_memory};
pub use service::*;
pub use stats::*;
use std::sync::Arc;
pub use strategy::*;
pub use switcher::coordinator::{
    CrossProcessSwitchLock, SwitchGuard, SwitchProgressEvent, SwitchStage,
};
pub use types::*;
pub use update::*;
pub use version::*;

/// 默认配额缓存保鲜时长 (2 小时)
pub const DEFAULT_QUOTA_TTL_SECS: i64 = 2 * 3600;

/// 账号标签上限（与前端 UI 能力保持一致）
pub const MAX_ACCOUNT_TAGS: usize = 8;
/// 单个标签最大字符数
pub const MAX_ACCOUNT_TAG_LEN: usize = 15;

/// 统一标签规范化：trim、去空、忽略大小写去重、单标签长度与总量上限。
/// `replace = true` 表示用 `incoming` 完整替换 `existing`；否则在 `existing` 基础上追加。
pub fn normalize_tags(
    existing: &[String],
    incoming: &[String],
    replace: bool,
) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    if !replace {
        for tag in existing {
            let clean = tag.trim();
            if !clean.is_empty() && !out.iter().any(|t: &String| t.eq_ignore_ascii_case(clean)) {
                out.push(clean.to_string());
            }
        }
    }
    for tag in incoming {
        let clean = tag.trim();
        if clean.is_empty() {
            continue;
        }
        if clean.chars().count() > MAX_ACCOUNT_TAG_LEN {
            return Err(anyhow!(
                "Tag '{}' exceeds maximum length of {} characters",
                clean,
                MAX_ACCOUNT_TAG_LEN
            ));
        }
        if out.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
            continue;
        }
        if out.len() >= MAX_ACCOUNT_TAGS {
            return Err(anyhow!(
                "Maximum limit of {} tags exceeded",
                MAX_ACCOUNT_TAGS
            ));
        }
        out.push(clean.to_string());
    }
    Ok(out)
}

/// 按账号维度的 Token 刷新异步锁表：避免 GUI / 后台轮询并发刷新同一账号互相覆写凭据
pub(crate) fn account_refresh_lock(account_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    let table = LOCKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = table.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        guard
            .entry(account_id.to_string())
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
    )
}

/// Antigravity Manager 统一门面 API
#[derive(Clone)]
pub struct AntigravityManager {
    storage: Arc<storage::StorageManager>,
    oauth: Arc<auth::OAuthClient>,
    quota: Arc<quota::QuotaClient>,
}

impl AntigravityManager {
    pub fn new() -> Result<Self> {
        let storage = Arc::new(storage::StorageManager::new()?);
        let oauth = Arc::new(auth::OAuthClient::new());
        let quota = Arc::new(quota::QuotaClient::new());
        Ok(Self {
            storage,
            oauth,
            quota,
        })
    }

    /// 创建复用当前管理器存储与 HTTP 客户端的后台守护服务（避免双份连接池与状态）
    pub fn create_daemon_service(&self) -> service::CoreDaemonService {
        service::CoreDaemonService::from_shared(
            Arc::clone(&self.storage),
            Arc::clone(&self.oauth),
            Arc::clone(&self.quota),
        )
    }

    pub(crate) fn from_arcs(
        storage: Arc<storage::StorageManager>,
        oauth: Arc<auth::OAuthClient>,
        quota: Arc<quota::QuotaClient>,
    ) -> Self {
        Self {
            storage,
            oauth,
            quota,
        }
    }

    /// 列出所有账号摘要
    pub fn list_accounts(&self) -> Result<Vec<AccountSummary>> {
        self.storage.list_account_summaries()
    }

    /// 列出所有账号完整实体
    pub fn list_full_accounts(&self) -> Result<Vec<Account>> {
        self.storage.list_full_accounts()
    }

    /// 获取单个账号完整实体 (含 Token 与配额)
    pub fn get_account(&self, id: &str) -> Result<Option<Account>> {
        self.storage.get_account(id)
    }

    /// 通过 ID/Email/前缀定位账号
    pub fn find_account(&self, query: &str) -> Result<Option<Account>> {
        self.storage.find_account(query)
    }

    /// 删除账号
    pub fn delete_account(&self, query: &str) -> Result<bool> {
        let acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        self.storage.delete_account(&acc.id)
    }

    /// 手动禁用账号
    pub fn disable_account(&self, query: &str, reason: Option<&str>) -> Result<Account> {
        let mut acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        acc.disabled = true;
        acc.disabled_reason = reason
            .map(String::from)
            .or_else(|| Some("Manually disabled".to_string()));
        self.storage.save_account(&acc)?;
        Ok(acc)
    }

    /// 手动启用账号
    pub fn enable_account(&self, query: &str) -> Result<Account> {
        let mut acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        acc.disabled = false;
        acc.disabled_reason = None;
        self.storage.save_account(&acc)?;
        Ok(acc)
    }

    /// 重新调整账号持久化顺序
    pub fn reorder_accounts(&self, ordered_ids: &[String]) -> Result<()> {
        self.storage.reorder_accounts(ordered_ids)
    }

    /// 标签管理：添加标签到账号
    pub fn add_account_tags(&self, query: &str, tags_to_add: &[String]) -> Result<Account> {
        let mut acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        acc.tags = normalize_tags(&acc.tags, tags_to_add, false)?;
        self.storage.save_account(&acc)?;
        Ok(acc)
    }

    /// 标签管理：移除账号中的标签
    pub fn remove_account_tags(&self, query: &str, tags_to_remove: &[String]) -> Result<Account> {
        let mut acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        acc.tags.retain(|t| {
            !tags_to_remove
                .iter()
                .any(|r| r.trim().eq_ignore_ascii_case(t))
        });
        self.storage.save_account(&acc)?;
        Ok(acc)
    }

    /// 标签管理：直接设置完整标签列表
    pub fn set_account_tags(&self, query: &str, new_tags: &[String]) -> Result<Account> {
        let mut acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        acc.tags = normalize_tags(&[], new_tags, true)?;
        self.storage.save_account(&acc)?;
        Ok(acc)
    }

    /// 账号过滤与排序
    pub fn query_accounts(
        &self,
        filter_tag: Option<&str>,
        healthy_only: bool,
        sort_order: Option<AccountSortOrder>,
    ) -> Result<Vec<Account>> {
        let mut accounts = self.storage.list_full_accounts()?;

        // 1. 过滤
        accounts.retain(|acc| {
            if healthy_only && acc.is_restricted() {
                return false;
            }
            if let Some(tag) = filter_tag {
                let tag_lower = tag.to_lowercase();
                if !acc.tags.iter().any(|t| t.to_lowercase() == tag_lower) {
                    return false;
                }
            }
            true
        });

        // 2. 排序
        if let Some(order) = sort_order {
            match order {
                AccountSortOrder::QuotaDesc => {
                    accounts.sort_by(|a, b| {
                        let qa = Self::calculate_account_effective_quota(
                            a,
                            ModelPoolPreference::Balanced,
                        );
                        let qb = Self::calculate_account_effective_quota(
                            b,
                            ModelPoolPreference::Balanced,
                        );
                        qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal)
                    });
                }
                AccountSortOrder::QuotaAsc => {
                    accounts.sort_by(|a, b| {
                        let qa = Self::calculate_account_effective_quota(
                            a,
                            ModelPoolPreference::Balanced,
                        );
                        let qb = Self::calculate_account_effective_quota(
                            b,
                            ModelPoolPreference::Balanced,
                        );
                        qa.partial_cmp(&qb).unwrap_or(std::cmp::Ordering::Equal)
                    });
                }
                AccountSortOrder::PriorityDesc => {
                    accounts.sort_by(|a, b| b.priority.unwrap_or(0).cmp(&a.priority.unwrap_or(0)));
                }
                AccountSortOrder::LastUsedAsc => {
                    accounts.sort_by_key(|a| a.last_used.unwrap_or(0));
                }
                AccountSortOrder::LastUsedDesc => {
                    accounts.sort_by_key(|a| std::cmp::Reverse(a.last_used.unwrap_or(0)));
                }
                AccountSortOrder::CreatedAtDesc => {
                    accounts.sort_by_key(|a| std::cmp::Reverse(a.created_at.unwrap_or(0)));
                }
                AccountSortOrder::EmailAsc => {
                    accounts.sort_by(|a, b| a.email.cmp(&b.email));
                }
            }
        }

        Ok(accounts)
    }

    /// 计算账号在特定偏好下的短板可用水位 (0.0 ~ 100.0)，用于触发切号与准入门槛过滤
    pub fn calculate_account_bottleneck_quota(acc: &Account, prefer: ModelPoolPreference) -> f64 {
        let quota = match &acc.quota {
            Some(q) => q,
            None => return 0.0,
        };

        match prefer {
            ModelPoolPreference::Claude => quota.claude_percentage.unwrap_or(0.0),
            ModelPoolPreference::Gemini => quota.gemini_percentage.unwrap_or(0.0),
            ModelPoolPreference::Balanced => {
                let c = quota.claude_percentage.unwrap_or(0.0);
                let g = quota.gemini_percentage.unwrap_or(0.0);
                if quota.claude_percentage.is_some() && quota.gemini_percentage.is_some() {
                    c.min(g)
                } else {
                    c.max(g)
                }
            }
        }
    }

    /// 计算账号在特定偏好下的有效额度评分 (0.0 ~ 100.0)
    pub fn calculate_account_effective_quota(acc: &Account, prefer: ModelPoolPreference) -> f64 {
        let quota = match &acc.quota {
            Some(q) => q,
            None => return 0.0,
        };

        match prefer {
            ModelPoolPreference::Claude => quota.claude_percentage.unwrap_or(0.0),
            ModelPoolPreference::Gemini => quota.gemini_percentage.unwrap_or(0.0),
            ModelPoolPreference::Balanced => {
                let c = quota.claude_percentage.unwrap_or(0.0);
                let g = quota.gemini_percentage.unwrap_or(0.0);
                if quota.claude_percentage.is_some() && quota.gemini_percentage.is_some() {
                    (c * 0.5) + (g * 0.5)
                } else {
                    c.max(g)
                }
            }
        }
    }

    fn account_tier_rank(acc: &Account) -> u8 {
        let sub = acc
            .quota
            .as_ref()
            .and_then(|q| q.subscription_tier.as_deref())
            .unwrap_or("")
            .to_ascii_uppercase();
        let cached_plus = sub == "FREE"
            && acc
                .quota
                .as_ref()
                .and_then(|q| q.raw_tier.as_deref())
                .is_some_and(|tier| tier.to_ascii_uppercase().contains("PLUS"));
        if sub.contains("ULTRA") || sub.contains("HELIUM") {
            5
        } else if sub.contains("PRO") || sub.contains("PREMIUM") {
            4
        } else if sub.contains("ENTERPRISE") {
            3
        } else if sub.contains("PLUS") || cached_plus {
            2
        } else {
            1
        }
    }

    fn account_earliest_future_reset(acc: &Account, now: i64) -> Option<i64> {
        let q = acc.quota.as_ref()?;
        let mut earliest: Option<i64> = None;
        if let Some(groups) = &q.quota_groups {
            for g in groups {
                for b in &g.buckets {
                    if let Some(rt) = b.reset_time.as_deref() {
                        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rt) {
                            let ts = dt.timestamp();
                            if ts > now {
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
                    if ts > now {
                        earliest = Some(earliest.map_or(ts, |e| e.min(ts)));
                    }
                }
            }
        }
        earliest
    }

    /// 智能选号候选排序列表（供单选与排除当前账号切换复用）
    pub fn pick_ranked_accounts(&self, filter: AccountSelectionFilter) -> Result<Vec<Account>> {
        let mut candidates = self.storage.list_full_accounts()?;
        let prefer = filter.prefer_pool.unwrap_or(ModelPoolPreference::Balanced);
        let strategy = filter.strategy.unwrap_or(SwitchStrategy::MaxQuota);

        candidates.retain(|acc| {
            if filter.healthy_only && acc.is_restricted() {
                return false;
            }
            if let Some(tag) = &filter.required_tag {
                let tag_lower = tag.to_lowercase();
                if !acc.tags.iter().any(|t| t.to_lowercase() == tag_lower) {
                    return false;
                }
            }
            if let Some(min_pct) = filter.min_quota_percentage {
                let bottleneck = Self::calculate_account_bottleneck_quota(acc, prefer);
                if bottleneck < min_pct {
                    return false;
                }
            }
            true
        });

        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        match strategy {
            SwitchStrategy::MaxQuota => {
                candidates.sort_by(|a, b| {
                    let qa = Self::calculate_account_effective_quota(a, prefer);
                    let qb = Self::calculate_account_effective_quota(b, prefer);
                    qb.partial_cmp(&qa)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| Self::account_tier_rank(b).cmp(&Self::account_tier_rank(a)))
                        .then_with(|| a.last_used.unwrap_or(0).cmp(&b.last_used.unwrap_or(0)))
                });
            }
            SwitchStrategy::ExpiringSoon => {
                let now = chrono::Utc::now().timestamp();
                candidates.sort_by(|a, b| {
                    let qa = Self::calculate_account_effective_quota(a, prefer);
                    let qb = Self::calculate_account_effective_quota(b, prefer);
                    let a_elig = qa >= 20.0;
                    let b_elig = qb >= 20.0;
                    b_elig
                        .cmp(&a_elig)
                        .then_with(|| {
                            let ra =
                                Self::account_earliest_future_reset(a, now).unwrap_or(i64::MAX);
                            let rb =
                                Self::account_earliest_future_reset(b, now).unwrap_or(i64::MAX);
                            ra.cmp(&rb)
                        })
                        .then_with(|| qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal))
                });
            }
            SwitchStrategy::TierFirst => {
                candidates.sort_by(|a, b| {
                    let qa = Self::calculate_account_effective_quota(a, prefer);
                    let qb = Self::calculate_account_effective_quota(b, prefer);
                    let a_avail = Self::calculate_account_bottleneck_quota(a, prefer) > 0.0;
                    let b_avail = Self::calculate_account_bottleneck_quota(b, prefer) > 0.0;
                    b_avail
                        .cmp(&a_avail)
                        .then_with(|| Self::account_tier_rank(b).cmp(&Self::account_tier_rank(a)))
                        .then_with(|| qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| a.last_used.unwrap_or(0).cmp(&b.last_used.unwrap_or(0)))
                });
            }
            SwitchStrategy::LeastUsed => {
                candidates.sort_by(|a, b| {
                    let qa = Self::calculate_account_effective_quota(a, prefer);
                    let qb = Self::calculate_account_effective_quota(b, prefer);
                    let a_avail = Self::calculate_account_bottleneck_quota(a, prefer) > 0.0;
                    let b_avail = Self::calculate_account_bottleneck_quota(b, prefer) > 0.0;
                    b_avail
                        .cmp(&a_avail)
                        .then_with(|| a.last_used.unwrap_or(0).cmp(&b.last_used.unwrap_or(0)))
                        .then_with(|| qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal))
                });
            }
            SwitchStrategy::Priority => {
                candidates.sort_by(|a, b| {
                    let a_avail = Self::calculate_account_bottleneck_quota(a, prefer) > 0.0;
                    let b_avail = Self::calculate_account_bottleneck_quota(b, prefer) > 0.0;
                    b_avail
                        .cmp(&a_avail)
                        .then_with(|| b.priority.unwrap_or(0).cmp(&a.priority.unwrap_or(0)))
                        .then_with(|| {
                            let qa = Self::calculate_account_effective_quota(a, prefer);
                            let qb = Self::calculate_account_effective_quota(b, prefer);
                            qb.partial_cmp(&qa).unwrap_or(std::cmp::Ordering::Equal)
                        })
                });
            }
            SwitchStrategy::CustomOrder => {
                // candidates 保持 storage.list_full_accounts() 的自定义拖拽顺序；
                // 使用稳定排序将有可用短板额度的账号排在前面，自动跳过无额度账号。
                candidates.sort_by_key(|a| {
                    if Self::calculate_account_bottleneck_quota(a, prefer) > 0.0 {
                        0u8
                    } else {
                        1u8
                    }
                });
            }
            SwitchStrategy::Random => {
                use rand::seq::SliceRandom;
                let mut rng = rand::thread_rng();
                candidates.shuffle(&mut rng);
            }
        }

        Ok(candidates)
    }

    /// 智能选号 (Smart Account Picker)
    pub fn pick_best_account(&self, filter: AccountSelectionFilter) -> Result<Option<Account>> {
        Ok(self.pick_ranked_accounts(filter)?.into_iter().next())
    }

    /// 刷新单个账号配额 (支持失败模式智能诊断与自愈标记)
    /// 智能优化：仅当 access_token 缺失、已过期或剩余有效期低于 5 分钟 (300s) 时才触发 OAuth 刷新，
    /// 既极大提升刷新速率（秒级响应），又大幅降低被 Google OAuth 端点触发限流风控的风险。
    pub async fn refresh_account_quota(&self, account_id: &str) -> Result<QuotaSummary> {
        // 同一账号的刷新必须串行，避免并发刷新互相覆写 token / 配额
        let lock = account_refresh_lock(account_id);
        let _guard = lock.lock().await;
        let mut account = self
            .storage
            .get_account(account_id)?
            .ok_or_else(|| anyhow!("Account not found: {}", account_id))?;

        let now = chrono::Utc::now().timestamp();
        let need_refresh_token = match account.token.expiry_timestamp {
            Some(exp) => account.token.access_token.trim().is_empty() || (exp - now) < 300,
            None => true,
        };

        if need_refresh_token {
            let refreshed_token = match self
                .oauth
                .refresh_access_token_with_client(
                    &account.token.refresh_token,
                    account.token.oauth_client_key.as_deref(),
                )
                .await
            {
                Ok(tok) => tok,
                Err(e) => {
                    // 如果 refresh_token 换取直接报错 invalid_grant，自动打标凭据失效
                    let err_str = e.to_string();
                    if err_str.contains("invalid_grant") || err_str.contains("revoked") {
                        account.disabled = true;
                        account.disabled_reason =
                            Some("Refresh token revoked or expired".to_string());
                        let _ = self.storage.save_account(&account);
                    }
                    return Err(e);
                }
            };
            // 仅合并更新新令牌字段，保留已有的 project_id、id_token 与 is_gcp_tos
            account.token.access_token = refreshed_token.access_token;
            account.token.expires_in = refreshed_token.expires_in;
            account.token.expiry_timestamp = refreshed_token.expiry_timestamp;
            if refreshed_token.token_type.is_some() {
                account.token.token_type = refreshed_token.token_type;
            }
            if refreshed_token.id_token.is_some() {
                account.token.id_token = refreshed_token.id_token;
            }
            if !refreshed_token.refresh_token.trim().is_empty() {
                account.token.refresh_token = refreshed_token.refresh_token;
            }
        }

        // 1.5 双通道同步保活：若存在 channel_tokens 且子通道令牌即将过期，按各自对应的 Client ID 顺带刷新（失败不阻塞主流程）
        if let Some(channels) = account.token.channel_tokens.as_mut() {
            for (ch_key, ch_tok) in channels.iter_mut() {
                if ch_tok.refresh_token.trim().is_empty() {
                    continue;
                }
                let ch_need_refresh = match ch_tok.expiry_timestamp {
                    Some(exp) => ch_tok.access_token.trim().is_empty() || (exp - now) < 300,
                    None => true,
                };
                if ch_need_refresh {
                    if let Ok(new_tok) = self
                        .oauth
                        .refresh_access_token_with_client(
                            &ch_tok.refresh_token,
                            Some(ch_key.as_str()),
                        )
                        .await
                    {
                        ch_tok.access_token = new_tok.access_token;
                        ch_tok.expires_in = new_tok.expires_in;
                        ch_tok.expiry_timestamp = new_tok.expiry_timestamp;
                        if new_tok.id_token.is_some() {
                            ch_tok.id_token = new_tok.id_token;
                        }
                        if !new_tok.refresh_token.trim().is_empty() {
                            ch_tok.refresh_token = new_tok.refresh_token;
                        }
                    }
                }
            }
        }

        // 2. 仅在缺少 project_id 或 subscription_tier 时调用 loadCodeAssist，已有缓存直接复用
        let need_load_code_assist = account
            .token
            .project_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
            || account
                .quota
                .as_ref()
                .and_then(|q| q.subscription_tier.as_deref())
                .map(str::trim)
                .unwrap_or("")
                .is_empty();

        let (_fetched_pid, fetched_tier, fetched_raw_tier) = if need_load_code_assist {
            let (pid, tier, raw_tier) = self
                .quota
                .fetch_project_and_tier(&account.token.access_token)
                .await;
            if account.token.project_id.is_none() {
                if let Some(pid_val) = pid.clone() {
                    account.token.project_id = Some(pid_val);
                }
            }
            (pid, tier, raw_tier)
        } else {
            (
                account.token.project_id.clone(),
                account
                    .quota
                    .as_ref()
                    .and_then(|q| q.subscription_tier.clone()),
                account.quota.as_ref().and_then(|q| q.raw_tier.clone()),
            )
        };

        // 3. 查询最新配额并自愈
        let fetch_res = self
            .quota
            .fetch_quota_safe(
                &account.token.access_token,
                account.token.project_id.as_deref(),
            )
            .await;

        match fetch_res {
            QuotaFetchResult::Success(mut quota) => {
                // 回填订阅等级：优先使用本次 loadCodeAssist 返回值，其次保留已有值，避免刷配额时抹除 PRO/ULTRA 标签
                if let Some(t) = fetched_tier {
                    quota.subscription_tier = Some(t);
                } else if quota.subscription_tier.is_none() {
                    quota.subscription_tier = account
                        .quota
                        .as_ref()
                        .and_then(|q| q.subscription_tier.clone());
                }
                if let Some(rt) = fetched_raw_tier {
                    quota.raw_tier = Some(rt);
                } else if quota.raw_tier.is_none() {
                    quota.raw_tier = account.quota.as_ref().and_then(|q| q.raw_tier.clone());
                }
                if quota.is_forbidden == Some(true) {
                    quota.is_forbidden = Some(false);
                }
                if quota.forbidden_reason.is_some() {
                    quota.forbidden_reason = None;
                }
                // 若历史误标为 antigravity_gcp 但服务端返回个人消费者套餐，自动纠正为 Unified 个人客户端
                if account.token.oauth_client_key.as_deref() == Some(auth::BUILTIN_GCP_CLIENT_KEY)
                    && quota
                        .raw_tier
                        .as_deref()
                        .is_some_and(quota::QuotaClient::is_consumer_personal_raw_tier)
                {
                    account.token.oauth_client_key =
                        Some(auth::BUILTIN_UNIFIED_CLIENT_KEY.to_string());
                    account.token.is_gcp_tos = Some(false);
                }
                account.token.normalize_consumer_unified_client();
                account.quota = Some(quota.clone());
                // 成功时解除以往的临时错误标记
                let disabled_lower = account
                    .disabled_reason
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if (account.disabled || account.disabled_reason.is_some())
                    && (disabled_lower.contains("403") || disabled_lower.contains("forbidden"))
                {
                    account.disabled = false;
                    account.disabled_reason = None;
                    account.disabled_at = None;
                }
                account.validation_blocked = false;
                account.validation_blocked_until = None;
                account.validation_url = None;
                self.storage.save_account(&account)?;
                self.record_quota_snapshot_best_effort(&account, false);
                Ok(quota)
            }
            QuotaFetchResult::NeedDisable { reason } => {
                account.disabled = true;
                account.disabled_reason = Some(reason.clone());
                self.storage.save_account(&account)?;
                self.record_quota_snapshot_best_effort(&account, false);
                Err(anyhow!("Account Disabled: {}", reason))
            }
            QuotaFetchResult::ValidationRequired {
                reason,
                validation_url,
            } => {
                account.validation_blocked = true;
                account.validation_url = validation_url;
                let disabled_lower = account
                    .disabled_reason
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if account.disabled
                    && (disabled_lower.contains("403") || disabled_lower.contains("forbidden"))
                {
                    account.disabled = false;
                    account.disabled_reason = None;
                    account.disabled_at = None;
                }
                self.storage.save_account(&account)?;
                self.record_quota_snapshot_best_effort(&account, false);
                Err(anyhow!("Account Validation Required: {}", reason))
            }
            QuotaFetchResult::TransientError(msg) => Err(anyhow!("Transient error: {}", msg)),
        }
    }

    /// 批量刷新所有账号配额（跳过禁用/封禁号、60s 冷却去重、随机抖动节流，防 429 与高频暴露）
    pub async fn refresh_all_quotas(&self) -> Result<Vec<(String, Result<QuotaSummary>)>> {
        const BATCH_REFRESH_COOLDOWN_SECS: i64 = 60;
        let summaries = self.storage.list_account_summaries()?;
        let mut results = Vec::new();
        let mut outbound_count = 0usize;

        for s in summaries {
            let full = self.storage.get_account(&s.id)?;
            if let Some(acc) = full {
                if acc.disabled || acc.banned {
                    continue;
                }
                let now = chrono::Utc::now().timestamp();
                if let Some(quota) = acc.quota.as_ref() {
                    if let Some(last_updated) = quota.last_updated {
                        if now.saturating_sub(last_updated) < BATCH_REFRESH_COOLDOWN_SECS {
                            results.push((s.email, Ok(quota.clone())));
                            continue;
                        }
                    }
                }
            }

            if outbound_count > 0 {
                let delay_ms: u64 = {
                    use rand::Rng;
                    rand::thread_rng().gen_range(1500..=3000)
                };
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            outbound_count += 1;

            let res = self.refresh_account_quota(&s.id).await;
            results.push((s.email, res));
        }

        Ok(results)
    }

    /// 执行热切换（进程级 + 跨进程串行；持久化失败会明确上报）
    pub fn switch_account(&self, query: &str, restart: bool) -> Result<Account> {
        self.switch_account_with_progress(query, restart, |_| {})
    }

    /// 执行热切换并回调阶段进度；切号成功后若本地持久化失败，返回结构化错误。
    pub fn switch_account_with_progress<F>(
        &self,
        query: &str,
        restart: bool,
        on_progress: F,
    ) -> Result<Account>
    where
        F: FnMut(&SwitchProgressEvent),
    {
        self.switch_account_with_meta(query, restart, "manual", None, on_progress)
    }

    /// 带触发来源元数据的切号入口（静默记录切号账本，账本写入失败不阻断切号）。
    pub fn switch_account_with_meta<F>(
        &self,
        query: &str,
        restart: bool,
        trigger: &str,
        reason: Option<String>,
        mut on_progress: F,
    ) -> Result<Account>
    where
        F: FnMut(&SwitchProgressEvent),
    {
        let started = std::time::Instant::now();
        let hosts = Self::resolve_active_hosts_with_storage(&self.storage);
        let from_email = hosts.app_account.clone();
        let from_account_id = from_email.as_ref().and_then(|fe| {
            self.storage
                .get_active_index_context()
                .ok()
                .and_then(|(_, _, app_id, _, _, _)| app_id)
                .or_else(|| self.find_account(fe).ok().flatten().map(|a| a.id))
        });

        let account = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found matching query: {}", query))?;
        let to_account_id = account.id.clone();
        let to_email = account.email.clone();

        let result: Result<Account> = (|| {
            let mut account = account;
            let _guard = SwitchGuard::acquire()?;

            on_progress(&SwitchProgressEvent::new(
                &account.id,
                &account.email,
                SwitchStage::WritingCredentials,
                "Writing credentials to client storage",
            ));
            switcher::SwitchEngine::switch(&account, restart)?;
            switcher::SwitchEngine::invalidate_active_hosts_cache();
            on_progress(&SwitchProgressEvent::new(
                &account.id,
                &account.email,
                SwitchStage::RestartingHost,
                "Client restarted with new credentials",
            ));

            account.last_used = Some(chrono::Utc::now().timestamp());
            on_progress(&SwitchProgressEvent::new(
                &account.id,
                &account.email,
                SwitchStage::PersistingState,
                "Persisting account state",
            ));
            self.persist_switch_state(&account)?;

            on_progress(&SwitchProgressEvent::new(
                &account.id,
                &account.email,
                SwitchStage::Completed,
                "Switch completed",
            ));
            Ok(account)
        })();

        let duration_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
        let record = ops_log::NewSwitchEvent {
            ts_ms: chrono::Utc::now().timestamp_millis(),
            from_account_id,
            from_email,
            to_account_id,
            to_email,
            trigger: trigger.to_string(),
            reason,
            success: result.is_ok(),
            duration_ms,
            error_message: result.as_ref().err().map(|e| e.to_string()),
        };
        if let Ok(ledger) = ops_log::OpsLedger::open(self.storage.base_dir()) {
            if let Err(e) = ledger.record_switch(&record) {
                tracing::warn!("Failed to record switch event: {}", e);
            }
        }

        result
    }

    fn record_quota_snapshot_best_effort(&self, account: &Account, is_rate_limited: bool) {
        let snap = ops_log::NewQuotaSnapshot {
            ts_ms: chrono::Utc::now().timestamp_millis(),
            account_id: account.id.clone(),
            email: account.email.clone(),
            gemini_pct: account.quota.as_ref().and_then(|q| q.gemini_percentage),
            claude_pct: account.quota.as_ref().and_then(|q| q.claude_percentage),
            subscription_tier: account
                .quota
                .as_ref()
                .and_then(|q| q.subscription_tier.clone()),
            is_rate_limited,
            is_restricted: account.is_restricted(),
        };
        if let Ok(ledger) = ops_log::OpsLedger::open(self.storage.base_dir()) {
            if let Err(e) = ledger.record_quota_snapshot(&snap) {
                tracing::warn!("Failed to record quota snapshot: {}", e);
            }
        }
    }

    pub(crate) fn record_quota_snapshot_for_account(
        &self,
        account: &Account,
        is_rate_limited: bool,
    ) {
        self.record_quota_snapshot_best_effort(account, is_rate_limited);
    }

    pub fn get_ops_analytics(
        &self,
        start_ts_ms: Option<i64>,
        end_ts_ms: Option<i64>,
    ) -> Result<OpsAnalyticsReport> {
        let ledger = ops_log::OpsLedger::open(self.storage.base_dir())?;
        let accounts = self.storage.list_full_accounts()?;
        ledger.build_report(&accounts, start_ts_ms, end_ts_ms)
    }

    pub fn prune_ops_logs(&self, days: u32) -> Result<usize> {
        let ledger = ops_log::OpsLedger::open(self.storage.base_dir())?;
        ledger.prune_older_than_days(days)
    }

    /// 切号后的本地持久化：任何失败都必须上报，避免「界面显示已切，重启后状态丢失」
    fn persist_switch_state(&self, account: &Account) -> Result<()> {
        let persist_err = |err: anyhow::Error| {
            anyhow!(
                "Client switched to {}, but failed to persist local state: {}",
                account.email,
                err
            )
        };
        self.storage.save_account(account).map_err(persist_err)?;
        self.storage
            .set_active_account_id("app", &account.id)
            .map_err(persist_err)?;
        Ok(())
    }

    /// 获取各宿主激活状态（严格对齐主分支真实凭据指纹与 `refresh_token` 逆向比对逻辑）
    pub fn get_active_hosts(&self) -> ActiveHostStatus {
        Self::resolve_active_hosts_with_storage(&self.storage)
    }

    pub(crate) fn resolve_active_hosts_with_storage(
        storage: &storage::StorageManager,
    ) -> ActiveHostStatus {
        let mut status = switcher::SwitchEngine::detect_active_hosts();

        let (idx_curr, idx_app) = storage
            .get_active_index_context()
            .map(|(curr, _target, app, _ide, _acp, _agy)| (curr, app))
            .unwrap_or((None, None));

        let summaries = storage.list_account_summaries().unwrap_or_default();

        let find_email_by_id = |id: &str| -> Option<String> {
            summaries
                .iter()
                .find(|s| s.id == id)
                .map(|s| s.email.clone())
                .or_else(|| storage.get_account(id).ok().flatten().map(|a| a.email))
        };

        // 针对外部提取的真实 refresh_token 极速匹配本地账号池 (O(1) 优先命中当前候选，未命中再遍历)
        let credentials = std::cell::RefCell::new(std::collections::HashMap::new());
        let find_by_rt = |rt: &str| -> Option<(String, String)> {
            let trimmed = rt.trim();
            if trimmed.is_empty() {
                return None;
            }
            let fast_candidates = [idx_app.as_deref(), idx_curr.as_deref()];
            let mut cache = credentials.borrow_mut();
            for id in fast_candidates
                .into_iter()
                .flatten()
                .chain(summaries.iter().map(|s| s.id.as_str()))
            {
                let credential = cache.entry(id.to_owned()).or_insert_with(|| {
                    storage.get_account(id).ok().flatten().map(|a| {
                        let mut rts = vec![a.token.refresh_token];
                        if let Some(channels) = a.token.channel_tokens.as_ref() {
                            for ch in channels.values() {
                                if !ch.refresh_token.trim().is_empty() {
                                    rts.push(ch.refresh_token.clone());
                                }
                            }
                        }
                        (rts, a.id, a.email)
                    })
                });
                if let Some((tokens, account_id, email)) = credential {
                    if tokens.iter().any(|t| t.trim() == trimmed) {
                        return Some((account_id.clone(), email.clone()));
                    }
                }
            }
            None
        };

        let resolve_cred =
            |cred: (Option<String>, Option<String>)| -> Option<(Option<String>, String)> {
                let (rt_opt, email_opt) = cred;
                if let Some(ref rt) = rt_opt {
                    if let Some((id, email)) = find_by_rt(rt) {
                        return Some((Some(id), email));
                    }
                }
                if let Some(email) = email_opt {
                    let matched_id = summaries
                        .iter()
                        .find(|s| s.email.eq_ignore_ascii_case(&email))
                        .map(|s| s.id.clone());
                    return Some((matched_id, email));
                }
                None
            };

        let keyring_resolved =
            switcher::SwitchEngine::read_system_keyring_credential().and_then(&resolve_cred);
        let standalone_resolved = if keyring_resolved.is_none() {
            switcher::SwitchEngine::read_jetski_standalone_credential().and_then(&resolve_cred)
        } else {
            None
        };

        let app_storage_email =
            switcher::SwitchEngine::read_app_storage_account("Antigravity", status.app_running);

        let is_classic_v2 = status
            .app_version
            .as_deref()
            .map(|v| version::compare_version(v, "2.0.0") != std::cmp::Ordering::Less)
            .unwrap_or(true);

        let classic_sqlite_email = if !is_classic_v2 || status.app_version.is_none() {
            switcher::SwitchEngine::extract_refresh_token_from_sqlite("Antigravity")
                .and_then(|rt| find_by_rt(&rt).map(|(_, email)| email))
                .or_else(|| switcher::SwitchEngine::read_account_from_sqlite("Antigravity"))
        } else {
            None
        };

        let idx_curr_email = idx_curr.as_deref().and_then(&find_email_by_id);
        let idx_app_email = idx_app.as_deref().and_then(&find_email_by_id);

        Self::apply_app_credential_signals(
            &mut status,
            AppCredentialSignals {
                idx_curr_email,
                idx_app_email,
                keyring_resolved,
                standalone_resolved,
                app_storage_email,
                classic_sqlite_email,
            },
        );

        status
    }

    /// 根据客户端凭据信号判定当前生效账号（纯函数，便于覆盖全场景单测）
    fn apply_app_credential_signals(status: &mut ActiveHostStatus, signals: AppCredentialSignals) {
        let is_classic_v2 = status
            .app_version
            .as_deref()
            .map(|v| version::compare_version(v, "2.0.0") != std::cmp::Ordering::Less)
            .unwrap_or(true);

        if is_classic_v2 {
            // 2.0+ 客户端凭据存于系统 Keyring（jetski-standalone 文件为回退）
            if let Some((_, k_email)) = signals.keyring_resolved {
                status.app_account = Some(k_email);
            }
            if status.app_account.is_none() {
                if let Some((_, email)) = signals.standalone_resolved {
                    status.app_account = Some(email);
                }
            }
            if status.app_account.is_none() {
                status.app_account = signals.app_storage_email;
            }
            if status.app_account.is_none() {
                status.app_account = signals.idx_app_email;
            }
            if status.app_account.is_none() && status.app_version.is_none() {
                status.app_account = signals.classic_sqlite_email;
            }
        } else {
            // 1.x 客户端凭据只存在 state.vscdb
            status.app_account = signals
                .classic_sqlite_email
                .or(signals.app_storage_email)
                .or(signals.idx_app_email);
        }

        // 兼容旧版单一 current_account_id 兜底
        if status.app_account.is_none() {
            status.app_account = signals.idx_curr_email;
        }
    }

    /// 解除账号的 403 / 验证锁定
    pub fn clear_account_forbidden(&self, query: &str) -> Result<Account> {
        let acc = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found: {}", query))?;
        self.storage.clear_account_forbidden(&acc.id)?;
        self.storage
            .get_account(&acc.id)?
            .ok_or_else(|| anyhow!("Account reload failed: {}", acc.id))
    }

    /// 获取本地纯数据库统计大盘 (零代理、零拦截，只读模式)
    pub fn get_local_usage_stats(&self) -> Result<MasterAnalyticsReport> {
        stats::StatsEngine::generate_master_report(&self.storage)
    }

    /// 按指定起止毫秒时间戳范围获取本地统计报告（全量保留窗口内真实请求流水）
    pub fn get_local_usage_stats_in_range(
        &self,
        start_ts_ms: Option<i64>,
        end_ts_ms: Option<i64>,
    ) -> Result<MasterAnalyticsReport> {
        stats::StatsEngine::generate_report_in_range(&self.storage, start_ts_ms, end_ts_ms)
    }

    /// 统一保存 OAuth/Token 换取的账号凭证（按邮箱去重原地更新，保留历史设备指纹与标签）
    pub async fn save_account_from_token_info(
        &self,
        token_info: crate::types::TokenInfo,
        tags: Vec<String>,
    ) -> Result<Account> {
        let user_info = self.oauth.fetch_user_info(&token_info.access_token).await?;

        let existing = self
            .storage
            .list_full_accounts()?
            .into_iter()
            .find(|a| a.email.eq_ignore_ascii_case(&user_info.email));

        let (id, account) = if let Some(mut acc) = existing {
            let id = acc.id.clone();
            if user_info
                .name
                .as_deref()
                .is_some_and(|n| !n.trim().is_empty())
            {
                acc.name = user_info.name;
            }
            let mut merged_channels = acc.token.channel_tokens.take().unwrap_or_default();
            let old_key = acc
                .token
                .oauth_client_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(|k| k.to_ascii_lowercase())
                .unwrap_or_else(|| crate::auth::BUILTIN_STANDARD_CLIENT_KEY.to_string());
            merged_channels
                .entry(old_key)
                .or_insert(crate::types::ChannelTokenInfo {
                    access_token: acc.token.access_token.clone(),
                    refresh_token: acc.token.refresh_token.clone(),
                    expires_in: acc.token.expires_in,
                    token_type: acc.token.token_type.clone(),
                    expiry_timestamp: acc.token.expiry_timestamp,
                    id_token: acc.token.id_token.clone(),
                    is_gcp_tos: acc.token.is_gcp_tos,
                });
            let mut token_info = token_info;
            token_info.normalize_consumer_unified_client();
            let new_key = token_info
                .oauth_client_key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .map(|k| k.to_ascii_lowercase())
                .unwrap_or_else(|| crate::auth::BUILTIN_STANDARD_CLIENT_KEY.to_string());
            merged_channels.insert(
                new_key,
                crate::types::ChannelTokenInfo {
                    access_token: token_info.access_token.clone(),
                    refresh_token: token_info.refresh_token.clone(),
                    expires_in: token_info.expires_in,
                    token_type: token_info.token_type.clone(),
                    expiry_timestamp: token_info.expiry_timestamp,
                    id_token: token_info.id_token.clone(),
                    is_gcp_tos: token_info.is_gcp_tos,
                },
            );
            acc.token = token_info;
            if !merged_channels.is_empty() {
                acc.token.channel_tokens = Some(merged_channels);
            }
            acc.tags = normalize_tags(&acc.tags, &tags, false)?;
            acc.disabled = false;
            acc.disabled_reason = None;
            acc.disabled_at = None;
            acc.validation_blocked = false;
            acc.validation_blocked_until = None;
            acc.validation_url = None;
            (id, acc)
        } else {
            let mut token_info = token_info;
            token_info.normalize_consumer_unified_client();
            let id = uuid::Uuid::new_v4().to_string();
            let acc = Account {
                id: id.clone(),
                email: user_info.email,
                name: user_info.name,
                priority: Some(0),
                token: token_info,
                device_profile: None,
                quota: None,
                tags: normalize_tags(&[], &tags, true)?,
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
                created_at: Some(chrono::Utc::now().timestamp()),
                last_used: None,
            };
            (id, acc)
        };

        self.storage.save_account(&account)?;
        let _ = self.refresh_account_quota(&id).await;

        self.storage
            .get_account(&id)?
            .ok_or_else(|| anyhow!("Failed to load saved account"))
    }

    /// 通过已有 refresh_token 手工添加账号（可选指定 OAuth 客户端类型）
    pub async fn add_account_by_token_with_client(
        &self,
        refresh_token: &str,
        tags: Vec<String>,
        client_key: Option<&str>,
    ) -> Result<Account> {
        let token_info = self
            .oauth
            .refresh_access_token_with_client(refresh_token, client_key)
            .await?;
        self.save_account_from_token_info(token_info, tags).await
    }

    /// 通过已有 refresh_token 手工添加账号
    pub async fn add_account_by_token(
        &self,
        refresh_token: &str,
        tags: Vec<String>,
    ) -> Result<Account> {
        self.add_account_by_token_with_client(refresh_token, tags, None)
            .await
    }

    /// 使用 OAuth 授权码换取令牌并保存/更新账号
    pub async fn complete_oauth_code_exchange(
        &self,
        code: &str,
        redirect_uri: &str,
        client_key: Option<&str>,
    ) -> Result<Account> {
        let token_info = self
            .oauth
            .exchange_code_with_client(code, redirect_uri, client_key)
            .await?;
        self.save_account_from_token_info(token_info, vec![]).await
    }

    fn local_oauth_hint_from_keyring(cred: &switcher::KeyringCredential) -> auth::LocalOAuthHint {
        if let Some(method) = cred.auth_method.as_deref() {
            let lower = method.to_ascii_lowercase();
            if lower.contains("enterprise")
                || lower.contains("business")
                || lower.contains("gcp")
                || lower.contains("vertex")
                || lower.contains("workforce")
            {
                return auth::LocalOAuthHint::Enterprise;
            }
        }
        if cred.unified {
            auth::LocalOAuthHint::ConsumerUnified
        } else {
            auth::LocalOAuthHint::Unknown
        }
    }

    /// 从本地客户端 (Antigravity / Antigravity IDE / Keyring / CLI) 只读扫描并导入账号
    pub async fn import_accounts_from_local_db(&self) -> Result<Vec<Account>> {
        let candidates: Vec<Option<(String, auth::LocalOAuthHint)>> =
            tokio::task::spawn_blocking(|| {
                let mut items: Vec<Option<(String, auth::LocalOAuthHint)>> = Vec::new();
                let mut push_cred = |cred: Option<switcher::KeyringCredential>| {
                    if let Some(c) = cred {
                        let hint = Self::local_oauth_hint_from_keyring(&c);
                        if let Some(rt) = c.refresh_token {
                            items.push(Some((rt, hint)));
                        }
                    }
                };
                push_cred(switcher::SwitchEngine::read_system_keyring_metadata());
                push_cred(switcher::SwitchEngine::read_unified_system_keyring_metadata());
                push_cred(switcher::SwitchEngine::read_legacy_system_keyring_metadata());
                push_cred(switcher::SwitchEngine::read_jetski_standalone_metadata());
                items.push(
                    switcher::SwitchEngine::extract_refresh_token_from_sqlite("Antigravity")
                        .map(|rt| (rt, auth::LocalOAuthHint::Unknown)),
                );
                items
            })
            .await
            .map_err(|e| anyhow!("Local DB scan task join error: {}", e))?;

        let mut unique_tokens: Vec<(String, auth::LocalOAuthHint)> = Vec::new();
        for (rt, hint) in candidates.into_iter().flatten() {
            let trimmed = rt.trim().to_string();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((_, existing_hint)) = unique_tokens.iter_mut().find(|(t, _)| *t == trimmed)
            {
                if *existing_hint == auth::LocalOAuthHint::Unknown
                    && hint != auth::LocalOAuthHint::Unknown
                {
                    *existing_hint = hint;
                }
            } else {
                unique_tokens.push((trimmed, hint));
            }
        }

        if unique_tokens.is_empty() {
            anyhow::bail!("No logged-in Antigravity account found in local IDE/App/CLI storage");
        }

        let mut imported = Vec::new();
        let mut last_err: Option<anyhow::Error> = None;
        for (rt, hint) in unique_tokens {
            match self
                .oauth
                .refresh_access_token_for_local_import(&rt, hint)
                .await
            {
                Ok(token_info) => match self.save_account_from_token_info(token_info, vec![]).await
                {
                    Ok(acc) => imported.push(acc),
                    Err(e) => {
                        tracing::warn!("Failed to import discovered local token: {}", e);
                        last_err = Some(e);
                    }
                },
                Err(e) => {
                    tracing::warn!("Failed to import discovered local token: {}", e);
                    last_err = Some(e);
                }
            }
        }

        if imported.is_empty() {
            if let Some(err) = last_err {
                return Err(err);
            }
            anyhow::bail!("No valid accounts could be imported from local storage");
        }

        Ok(imported)
    }

    /// 从指定自定义 state.vscdb 文件只读提取凭据并导入账号
    pub async fn import_account_from_custom_db(
        &self,
        db_path: &std::path::Path,
    ) -> Result<Account> {
        if !db_path.exists() {
            anyhow::bail!("Database file not found: {}", db_path.display());
        }
        let path_buf = db_path.to_path_buf();
        let rt = tokio::task::spawn_blocking(move || {
            switcher::SwitchEngine::extract_refresh_token_from_db_path(&path_buf)
        })
        .await
        .map_err(|e| anyhow!("Custom DB read task join error: {}", e))?
        .ok_or_else(|| {
            anyhow!(
                "No valid Antigravity refresh_token found in {}",
                db_path.display()
            )
        })?;

        self.add_account_by_token_with_client(&rt, vec![], None)
            .await
    }

    /// 导出账号备份 JSON（对齐主分支格式：{"accounts": [{"email": "...", "refresh_token": "..."}]}）
    pub fn export_accounts_json(&self) -> Result<String> {
        self.export_selected_accounts_json(None)
    }

    pub fn export_selected_accounts_json(&self, ids: Option<&[String]>) -> Result<String> {
        let mut accounts = self.list_full_accounts()?;
        if let Some(ids) = ids {
            let selected: std::collections::HashSet<_> = ids.iter().collect();
            accounts.retain(|account| selected.contains(&account.id));
            anyhow::ensure!(
                accounts.len() == selected.len(),
                "Selection includes a missing account"
            );
        }
        let items: Vec<storage::backup::AccountExportItem> = accounts
            .into_iter()
            .map(|a| storage::backup::AccountExportItem {
                email: a.email,
                refresh_token: a.token.refresh_token,
            })
            .collect();
        let resp = storage::backup::AccountExportResponse { accounts: items };
        Ok(serde_json::to_string_pretty(&resp)?)
    }

    /// 从 JSON 字符串导入账号备份
    pub fn import_accounts_json(
        &self,
        backup_json: &str,
        overwrite: bool,
    ) -> Result<storage::backup::ImportReport> {
        storage::backup::BackupManager::import_from_str(&self.storage, backup_json, overwrite)
    }

    /// 按策略智能选号并自动切换到指定宿主
    pub fn smart_switch(
        &self,
        strategy: Option<&str>,
        prefer: Option<&str>,
        tag: Option<String>,
        restart: bool,
    ) -> Result<Option<Account>> {
        let cfg = AppConfig::load();
        let strategy_str = strategy.unwrap_or(&cfg.auto_switch.strategy);
        let prefer_str = prefer.unwrap_or(&cfg.auto_switch.pool);

        let strat = strategy_str
            .parse::<SwitchStrategy>()
            .unwrap_or(SwitchStrategy::MaxQuota);
        let pref = prefer_str
            .parse::<ModelPoolPreference>()
            .unwrap_or(ModelPoolPreference::Balanced);

        let filter = AccountSelectionFilter {
            strategy: Some(strat),
            prefer_pool: Some(pref),
            required_tag: tag,
            min_quota_percentage: None,
            healthy_only: true,
        };

        let best = self.pick_best_account(filter)?;
        if let Some(ref acc) = best {
            self.switch_account_with_meta(
                &acc.id,
                restart,
                "smart",
                Some(format!("strategy={} pool={}", strategy_str, prefer_str)),
                |_| {},
            )?;
        }
        Ok(best)
    }

    /// 异步安全切号：切号前自动检查并刷新空/即将过期的 access_token，确保导入账号与静置账号一键切号即用
    pub async fn switch_account_with_refresh(&self, query: &str, restart: bool) -> Result<Account> {
        self.switch_account_with_refresh_meta(query, restart, "manual", None, |_| {})
            .await
    }

    /// 同 `switch_account_with_refresh`，但额外回调切号阶段进度（供 GUI 展示阶段化反馈）
    pub async fn switch_account_with_refresh_progress<F>(
        &self,
        query: &str,
        restart: bool,
        on_progress: F,
    ) -> Result<Account>
    where
        F: FnMut(&SwitchProgressEvent) + Send + 'static,
    {
        self.switch_account_with_refresh_meta(query, restart, "manual", None, on_progress)
            .await
    }

    /// 带触发来源元数据的异步切号入口
    pub async fn switch_account_with_refresh_meta<F>(
        &self,
        query: &str,
        restart: bool,
        trigger: &str,
        reason: Option<String>,
        mut on_progress: F,
    ) -> Result<Account>
    where
        F: FnMut(&SwitchProgressEvent) + Send + 'static,
    {
        let mut account = self
            .find_account(query)?
            .ok_or_else(|| anyhow!("Account not found matching query: {}", query))?;

        let event = SwitchProgressEvent::new(
            &account.id,
            &account.email,
            SwitchStage::RefreshingToken,
            "Validating access token",
        );
        on_progress(&event);

        service::CoreDaemonService::ensure_valid_token(&mut account, &self.storage, &self.oauth)
            .await?;

        let mgr = self.clone();
        let acc_id = account.id.clone();
        let trigger_owned = trigger.to_string();
        tokio::task::spawn_blocking(move || {
            mgr.switch_account_with_meta(&acc_id, restart, &trigger_owned, reason, on_progress)
        })
        .await
        .map_err(|e| anyhow!("Switch task join error: {}", e))?
    }

    /// 异步智能选号并切号（统一遵循主窗口仪表盘选号策略 -> 设置自动切号策略，并优先避开当前正在使用的账号）
    pub async fn smart_switch_with_refresh(
        &self,
        strategy: Option<&str>,
        prefer: Option<&str>,
        tag: Option<String>,
        restart: bool,
    ) -> Result<Option<Account>> {
        let cfg = AppConfig::load();
        let strategy_str = strategy
            .or(cfg.ui_state.dashboard_pick_strategy.as_deref())
            .unwrap_or(&cfg.auto_switch.strategy);
        let prefer_str = prefer
            .or(cfg.ui_state.dashboard_pool_preference.as_deref())
            .unwrap_or(&cfg.auto_switch.pool);

        let strat = strategy_str
            .parse::<SwitchStrategy>()
            .unwrap_or(SwitchStrategy::MaxQuota);
        let pref = prefer_str
            .parse::<ModelPoolPreference>()
            .unwrap_or(ModelPoolPreference::Balanced);

        let filter = AccountSelectionFilter {
            strategy: Some(strat),
            prefer_pool: Some(pref),
            required_tag: tag,
            min_quota_percentage: None,
            healthy_only: true,
        };

        let ranked = self.pick_ranked_accounts(filter)?;
        if ranked.is_empty() {
            return Ok(None);
        }

        // 解析当前宿主已绑定账号，优先切换到“非当前账号”的顺位第一候选（与主窗口仪表盘一键换号逻辑完全一致）
        let hosts = Self::resolve_active_hosts_with_storage(&self.storage);
        let current_key = hosts.app_account;

        let best = if let Some(ref cur) = current_key {
            ranked
                .iter()
                .find(|a| a.id != *cur && !a.email.eq_ignore_ascii_case(cur))
                .or_else(|| ranked.first())
                .cloned()
        } else {
            ranked.into_iter().next()
        };

        if let Some(acc) = best {
            let switched = self
                .switch_account_with_refresh_meta(
                    &acc.id,
                    restart,
                    "smart",
                    Some(format!("strategy={} pool={}", strategy_str, prefer_str)),
                    |_| {},
                )
                .await?;
            return Ok(Some(switched));
        }
        Ok(None)
    }

    /// 统一的本地回环 OAuth 登录流（含 120s 超时与 state 防 CSRF 校验），供 GUI/CLI 复用
    pub async fn login_via_oauth_loopback<F>(&self, open_url: F) -> Result<Account>
    where
        F: FnOnce(&str),
    {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| anyhow!("Failed to bind loopback port: {}", e))?;
        let port = listener.local_addr()?.port();

        let redirect_uri = format!("http://127.0.0.1:{}/callback", port);
        let expected_state = uuid::Uuid::new_v4().to_string();
        let auth_url = auth::OAuthClient::build_auth_url(&redirect_uri, &expected_state);

        open_url(&auth_url);

        let (mut socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(120), listener.accept())
                .await
                .map_err(|_| anyhow!("OAuth login timed out (120s). Please try again."))?
                .map_err(|e| anyhow!("Failed to accept callback connection: {}", e))?;

        let mut buf = [0u8; 2048];
        let n = socket
            .read(&mut buf)
            .await
            .map_err(|e| anyhow!("Failed to read OAuth callback: {}", e))?;
        let request = String::from_utf8_lossy(&buf[..n]);

        let req_path = request
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or_default();

        let query_str = req_path.split('?').nth(1).unwrap_or_default();
        let mut code_opt: Option<&str> = None;
        let mut state_opt: Option<&str> = None;
        for pair in query_str.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "code" => code_opt = Some(v),
                    "state" => state_opt = Some(v),
                    _ => {}
                }
            }
        }

        if state_opt != Some(expected_state.as_str()) {
            let err_resp = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><h2>❌ Authorization Failed: Invalid OAuth state</h2></body></html>";
            let _ = socket.write_all(err_resp.as_bytes()).await;
            return Err(anyhow!("OAuth state mismatch (possible CSRF)"));
        }

        let code = match code_opt {
            Some(c) => c,
            None => {
                let err_resp = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><h2>❌ Authorization Failed: Missing code</h2></body></html>";
                let _ = socket.write_all(err_resp.as_bytes()).await;
                return Err(anyhow!("Authorization code not found in callback"));
            }
        };

        let token_info = self
            .oauth
            .exchange_code(code, &redirect_uri)
            .await
            .map_err(|e| anyhow!("Token exchange failed: {}", e))?;

        let success_html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
            <!DOCTYPE html><html><head><meta charset='utf-8'><title>Antigravity Manager</title></head>\
            <body style='font-family:-apple-system,BlinkMacSystemFont,sans-serif;background:#09090b;color:#f4f4f5;text-align:center;padding:60px 20px;'>\
            <div style='display:inline-block;padding:32px 48px;border-radius:20px;background:#18181b;border:1px solid #27272a;box-shadow:0 12px 30px rgba(0,0,0,0.5);'>\
            <div style='font-size:40px;margin-bottom:16px;'>✅</div>\
            <h2 style='margin:0 0 8px 0;font-size:20px;'>授权成功 / Authorization Successful</h2>\
            <p style='color:#a1a1aa;font-size:13px;margin:0;'>Antigravity Manager 已安全同步凭证，您可以关闭此浏览器标签页。</p>\
            </div></body></html>";
        let _ = socket.write_all(success_html.as_bytes()).await;

        self.add_account_by_token(&token_info.refresh_token, vec![])
            .await
            .map_err(|e| anyhow!("Failed to save account: {}", e))
    }

    /// 跨平台采集系统环境、宿主安装与存活状态诊断信息（供 GUI 与 CLI `doctor` 共用）
    pub fn get_system_info(&self, app_version: &str) -> SystemInfo {
        use std::path::PathBuf;
        use sysinfo::System;

        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let gemini_db = home.join(".gemini/antigravity/conversation_summaries.db");

        let db_size_bytes = if gemini_db.exists() {
            std::fs::metadata(&gemini_db).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };

        let db_size_formatted = if db_size_bytes >= 1024 * 1024 {
            format!("{:.1} MB", db_size_bytes as f64 / (1024.0 * 1024.0))
        } else if db_size_bytes >= 1024 {
            format!("{:.1} KB", db_size_bytes as f64 / 1024.0)
        } else {
            format!("{} B", db_size_bytes)
        };

        // 单遍精简进程扫描：同时采集本管理器内存与四宿主运行状态（避免重复扫描 OS 进程表）
        let mut sys = System::new();
        switcher::SwitchEngine::refresh_processes_minimal(&mut sys, true);

        let self_pid = std::process::id();
        let mut mem_bytes: u64 = 0;
        for (pid, proc) in sys.processes() {
            let name_lower = proc.name().to_string_lossy().to_lowercase();
            if pid.as_u32() == self_pid
                || name_lower.starts_with("am-gui")
                || name_lower.contains("antigravity-manager")
                || name_lower.contains("antigravity manager")
            {
                mem_bytes += proc.memory();
            }
        }
        let memory_usage_mb = if mem_bytes > 0 {
            mem_bytes as f64 / (1024.0 * 1024.0)
        } else {
            28.4
        };

        let config_path = AppConfig::config_path()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();

        let hosts = switcher::SwitchEngine::detect_active_hosts_from_sys(&sys);
        let cfg = AppConfig::load();

        let default_app = switcher::SwitchEngine::resolve_app_user_storage_dir("Antigravity")
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let app_path = cfg.custom_paths.app.unwrap_or(default_app);
        let app_installed = !app_path.is_empty() && PathBuf::from(&app_path).exists();

        let total_logged_requests = stats::StatsEngine::count_total_requests();
        let platform = std::env::consts::OS.to_string();
        let (am_cli_path, am_in_path) = Self::detect_am_cli_status();

        SystemInfo {
            app_version: app_version.to_string(),
            platform,
            am_cli_path,
            am_in_path,
            db_size_bytes,
            db_size_formatted,
            total_logged_requests,
            memory_usage_mb: (memory_usage_mb * 10.0).round() / 10.0,
            config_path,
            app_installed,
            app_path,
            app_live: hosts.app_running,
        }
    }

    /// 探测当前安装包随附的 `am` 二进制路径与是否已进入系统 PATH（零子进程开销）
    fn detect_am_cli_status() -> (Option<String>, bool) {
        let bin_name = if cfg!(windows) { "am.exe" } else { "am" };

        let is_valid_bin = |p: &std::path::Path| -> bool {
            p.is_file() && p.metadata().map(|m| m.len() > 0).unwrap_or(false)
        };

        // AppImage 运行时位于 /tmp/.mount_* 临时挂载目录，不可作为持久化软链源路径
        let is_ephemeral_appimage =
            cfg!(target_os = "linux") && std::env::var_os("APPIMAGE").is_some();

        let sibling_am = if is_ephemeral_appimage {
            None
        } else {
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.join(bin_name)))
                .filter(|p| is_valid_bin(p))
                .map(|p| p.to_string_lossy().to_string())
        };

        let in_path = std::env::var_os("PATH")
            .map(|paths| {
                std::env::split_paths(&paths).any(|dir| {
                    if dir.as_os_str().is_empty() {
                        return false;
                    }
                    is_valid_bin(&dir.join(bin_name))
                })
            })
            .unwrap_or(false);

        (sibling_am, in_path)
    }
}

/// 系统环境与宿主诊断信息（跨平台）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SystemInfo {
    pub app_version: String,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub am_cli_path: Option<String>,
    #[serde(default)]
    pub am_in_path: bool,
    pub db_size_bytes: u64,
    pub db_size_formatted: String,
    pub total_logged_requests: u64,
    pub memory_usage_mb: f64,
    pub config_path: String,
    pub app_installed: bool,
    pub app_path: String,
    pub app_live: bool,
}

#[derive(Debug, Default)]
struct AppCredentialSignals {
    idx_curr_email: Option<String>,
    idx_app_email: Option<String>,
    keyring_resolved: Option<(Option<String>, String)>,
    standalone_resolved: Option<(Option<String>, String)>,
    app_storage_email: Option<String>,
    classic_sqlite_email: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tags_trims_dedupes_and_accumulates() {
        let existing = vec![" Work ".to_string(), "work".to_string(), "".to_string()];
        let incoming = vec![
            "  work ".to_string(),
            "Personal".to_string(),
            " ".to_string(),
        ];

        let merged = normalize_tags(&existing, &incoming, false).unwrap();
        assert_eq!(merged, vec!["Work".to_string(), "Personal".to_string()]);

        let replaced = normalize_tags(&existing, &incoming, true).unwrap();
        assert_eq!(replaced, vec!["work".to_string(), "Personal".to_string()]);
    }

    #[test]
    fn normalize_tags_enforces_length_and_count_limits() {
        let too_long = vec!["x".repeat(MAX_ACCOUNT_TAG_LEN + 1)];
        assert!(normalize_tags(&[], &too_long, true).is_err());

        let exact = vec!["x".repeat(MAX_ACCOUNT_TAG_LEN)];
        assert_eq!(
            normalize_tags(&[], &exact, true).unwrap().len(),
            1,
            "恰好 {} 字符应允许",
            MAX_ACCOUNT_TAG_LEN
        );

        let many: Vec<String> = (0..MAX_ACCOUNT_TAGS).map(|i| format!("t{i}")).collect();
        assert_eq!(
            normalize_tags(&[], &many, true).unwrap().len(),
            MAX_ACCOUNT_TAGS
        );

        let mut one_more = many.clone();
        one_more.push("extra".to_string());
        assert!(
            normalize_tags(&[], &one_more, true).is_err(),
            "超过 {} 个标签必须报错",
            MAX_ACCOUNT_TAGS
        );
        // 追加模式下同样受限
        assert!(normalize_tags(&many, &["extra".to_string()], false).is_err());
    }

    #[test]
    fn portable_export_respects_selection_and_cached_plus() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let manager = AntigravityManager {
            storage: Arc::new(storage::StorageManager::with_dir(root.clone()).unwrap()),
            oauth: Arc::new(auth::OAuthClient::new()),
            quota: Arc::new(quota::QuotaClient::new()),
        };
        manager.import_accounts_json(r#"[{"email":" A@Example.test ","refresh_token":"fixture-a"},{"email":"b@example.test","refresh_token":"fixture-b"}]"#, false).unwrap();
        let mut accounts = manager.list_full_accounts().unwrap();
        let a = accounts
            .iter_mut()
            .find(|a| a.email == "a@example.test")
            .unwrap();
        let json = manager
            .export_selected_accounts_json(Some(std::slice::from_ref(&a.id)))
            .unwrap();
        let selected: storage::backup::AccountExportResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(selected.accounts.len(), 1);
        assert_eq!(selected.accounts[0].refresh_token, "fixture-a");
        assert!(manager
            .export_selected_accounts_json(Some(&["missing".into()]))
            .is_err());
        assert!(
            serde_json::from_str::<storage::backup::AccountExportResponse>(
                &manager.export_selected_accounts_json(Some(&[])).unwrap()
            )
            .unwrap()
            .accounts
            .is_empty()
        );
        assert_eq!(
            quota::QuotaClient::normalize_subscription_tier("g1-plus-tier"),
            "PLUS"
        );
        let q = a.quota.get_or_insert_with(Default::default);
        q.subscription_tier = Some("FREE".into());
        q.raw_tier = Some("g1-plus-tier".into());
        assert_eq!(AntigravityManager::account_tier_rank(a), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn empty_status() -> ActiveHostStatus {
        ActiveHostStatus {
            app_account: None,
            app_running: false,
            app_version: None,
        }
    }

    #[test]
    fn app_falls_back_to_standalone_file_when_keyring_unavailable() {
        let mut status = empty_status();
        status.app_running = true;
        status.app_version = Some("2.35.2".to_string());
        AntigravityManager::apply_app_credential_signals(
            &mut status,
            AppCredentialSignals {
                idx_curr_email: None,
                idx_app_email: None,
                keyring_resolved: None,
                standalone_resolved: Some((None, "fallback@gmail.com".to_string())),
                app_storage_email: None,
                classic_sqlite_email: None,
            },
        );
        assert_eq!(status.app_account.as_deref(), Some("fallback@gmail.com"));
    }

    #[test]
    fn app_detects_external_native_login_via_keyring() {
        let mut status = empty_status();
        status.app_running = true;
        status.app_version = Some("2.35.2".to_string());
        AntigravityManager::apply_app_credential_signals(
            &mut status,
            AppCredentialSignals {
                idx_curr_email: None,
                idx_app_email: None,
                keyring_resolved: Some((
                    Some("id-k".to_string()),
                    "external@gmail.com".to_string(),
                )),
                standalone_resolved: None,
                app_storage_email: None,
                classic_sqlite_email: None,
            },
        );
        assert_eq!(status.app_account.as_deref(), Some("external@gmail.com"));
    }

    #[test]
    fn legacy_client_prefers_sqlite_over_keyring() {
        let mut status = empty_status();
        status.app_running = true;
        status.app_version = Some("1.9.0".to_string());
        AntigravityManager::apply_app_credential_signals(
            &mut status,
            AppCredentialSignals {
                idx_curr_email: None,
                idx_app_email: None,
                keyring_resolved: Some((None, "keyring@gmail.com".to_string())),
                standalone_resolved: None,
                app_storage_email: None,
                classic_sqlite_email: Some("sqlite@gmail.com".to_string()),
            },
        );
        assert_eq!(status.app_account.as_deref(), Some("sqlite@gmail.com"));
    }

    #[test]
    fn bottleneck_quota_and_custom_order_preserve_order_and_skip_empty_pools() {
        use crate::strategy::{AccountSelectionFilter, ModelPoolPreference, SwitchStrategy};
        let root = std::env::temp_dir().join(format!("am-bottleneck-{}", uuid::Uuid::new_v4()));
        let manager = AntigravityManager {
            storage: Arc::new(storage::StorageManager::with_dir(root.clone()).unwrap()),
            oauth: Arc::new(auth::OAuthClient::new()),
            quota: Arc::new(quota::QuotaClient::new()),
        };
        let make = |id: &str, email: &str, g: Option<f64>, c: Option<f64>, prio: i32| -> Account {
            let mut a: Account = serde_json::from_value(serde_json::json!({
                "id": id,
                "email": email,
                "priority": prio,
                "token": {
                    "access_token": "ya29.x",
                    "refresh_token": "1//x"
                }
            }))
            .unwrap();
            a.quota = Some(crate::types::QuotaSummary {
                gemini_percentage: g,
                claude_percentage: c,
                ..Default::default()
            });
            a
        };
        let a = make("acc-a", "a@test.com", Some(100.0), Some(5.0), 10);
        let b = make("acc-b", "b@test.com", Some(0.0), Some(80.0), 100);
        let c = make("acc-c", "c@test.com", Some(50.0), Some(60.0), 1);
        manager.storage.save_account(&a).unwrap();
        manager.storage.save_account(&b).unwrap();
        manager.storage.save_account(&c).unwrap();

        assert_eq!(
            AntigravityManager::calculate_account_bottleneck_quota(
                &a,
                ModelPoolPreference::Balanced
            ),
            5.0
        );
        assert_eq!(
            AntigravityManager::calculate_account_bottleneck_quota(
                &b,
                ModelPoolPreference::Balanced
            ),
            0.0
        );

        let filtered = manager
            .pick_ranked_accounts(AccountSelectionFilter {
                strategy: Some(SwitchStrategy::Priority),
                prefer_pool: Some(ModelPoolPreference::Balanced),
                min_quota_percentage: Some(10.0),
                healthy_only: true,
                ..Default::default()
            })
            .unwrap();
        assert!(filtered.iter().all(|acc| acc.id != "acc-b"));

        let prio_ranked = manager
            .pick_ranked_accounts(AccountSelectionFilter {
                strategy: Some(SwitchStrategy::Priority),
                prefer_pool: Some(ModelPoolPreference::Balanced),
                healthy_only: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(prio_ranked[0].id, "acc-a");

        let custom_ranked = manager
            .pick_ranked_accounts(AccountSelectionFilter {
                strategy: Some(SwitchStrategy::CustomOrder),
                prefer_pool: Some(ModelPoolPreference::Balanced),
                healthy_only: true,
                ..Default::default()
            })
            .unwrap();
        let ids: Vec<&str> = custom_ranked.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["acc-a", "acc-c", "acc-b"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
