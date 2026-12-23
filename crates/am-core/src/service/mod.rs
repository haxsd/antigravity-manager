use crate::auth::OAuthClient;
use crate::config::AppConfig;
use crate::quota::QuotaClient;
use crate::storage::StorageManager;
use crate::strategy::{AccountSelectionFilter, ModelPoolPreference, SwitchStrategy};
use crate::switcher::SwitchEngine;
use crate::types::{Account, QuotaSummary};
use anyhow::Result;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::Notify;
use tracing::{info, warn};

/// 判断配额拉取的临时错误是否明确属于 429 / 限流信号（区分普通网络抖动与真实限流）。
fn is_rate_limit_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("429")
        || lower.contains("resource_exhausted")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || lower.contains("too many requests")
}

/// 仅在已获取到有效百分比时判定耗尽；缺失字段（`None`）视为未知，不误判为 0% 耗尽。
fn evaluate_quota_exhausted(quota: &QuotaSummary, pool: &str, threshold_pct: f64) -> bool {
    let pool = pool.to_ascii_lowercase();
    if pool == "claude" {
        quota
            .claude_percentage
            .is_some_and(|pct| pct <= threshold_pct)
    } else if pool == "gemini" {
        quota
            .gemini_percentage
            .is_some_and(|pct| pct <= threshold_pct)
    } else {
        match (quota.gemini_percentage, quota.claude_percentage) {
            (Some(g), Some(c)) => g.min(c) <= threshold_pct,
            (Some(g), None) => g <= threshold_pct,
            (None, Some(c)) => c <= threshold_pct,
            (None, None) => false,
        }
    }
}

/// 后台智能守护服务 (负责 AT 惰性保鲜、配额轮询与耗尽自动切号)
pub struct CoreDaemonService {
    storage: Arc<StorageManager>,
    oauth: Arc<OAuthClient>,
    quota_client: Arc<QuotaClient>,
    running: Arc<AtomicBool>,
    wakeup: Arc<Notify>,
    /// 记录最近一轮配额查询遭遇 429/限流的账号邮箱（小写归一化），查询恢复后自动清除
    rate_limited_accounts: Mutex<HashSet<String>>,
}

impl CoreDaemonService {
    pub fn new() -> Result<Self> {
        let storage = Arc::new(StorageManager::new()?);
        let oauth = Arc::new(OAuthClient::new());
        let quota_client = Arc::new(QuotaClient::new());
        Ok(Self::from_shared(storage, oauth, quota_client))
    }

    /// 复用主管理器已有的存储、OAuth 与配额客户端实例，避免在进程内维护多份重复状态
    pub fn from_shared(
        storage: Arc<StorageManager>,
        oauth: Arc<OAuthClient>,
        quota_client: Arc<QuotaClient>,
    ) -> Self {
        Self {
            storage,
            oauth,
            quota_client,
            running: Arc::new(AtomicBool::new(false)),
            wakeup: Arc::new(Notify::new()),
            rate_limited_accounts: Mutex::new(HashSet::new()),
        }
    }

    fn mark_rate_limited(&self, email: &str) {
        self.rate_limited_accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(email.to_ascii_lowercase());
    }

    fn clear_rate_limited(&self, email: &str) {
        self.rate_limited_accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&email.to_ascii_lowercase());
    }

    fn is_account_rate_limited(&self, email: &str) -> bool {
        self.rate_limited_accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&email.to_ascii_lowercase())
    }

    /// 返回配置变更唤醒句柄（保存设置后调用 `notify_one()` 立即重算调度周期，无需 60s 忙等轮询）
    pub fn wakeup_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.wakeup)
    }

    /// 惰性令牌刷新: 只有当 Access Token 距离过期不足 5 分钟 (300秒) 时才发起 Google OAuth 刷新
    pub async fn ensure_valid_token(
        account: &mut Account,
        storage: &StorageManager,
        oauth: &OAuthClient,
    ) -> Result<bool> {
        // 同一账号的 token 刷新必须串行，避免 GUI 切号 / 后台轮询并发覆写凭据
        let refresh_lock = crate::account_refresh_lock(&account.id);
        let _refresh_guard = refresh_lock.lock().await;
        let now = chrono::Utc::now().timestamp();
        let mut any_refreshed = false;

        let primary_expiry = account.token.expiry_timestamp.unwrap_or(0);
        if account.token.access_token.trim().is_empty() || (primary_expiry - now) <= 300 {
            if account.token.refresh_token.trim().is_empty() {
                anyhow::bail!("Account {} has no refresh_token", account.email);
            }
            info!(
                "Access token expired or expiring soon for {}, refreshing...",
                account.email
            );
            match oauth
                .refresh_access_token_with_client(
                    &account.token.refresh_token,
                    account.token.oauth_client_key.as_deref(),
                )
                .await
            {
                Ok(new_token) => {
                    account.token.access_token = new_token.access_token;
                    account.token.expires_in = new_token.expires_in;
                    account.token.expiry_timestamp = new_token.expiry_timestamp;
                    if new_token.token_type.is_some() {
                        account.token.token_type = new_token.token_type;
                    }
                    if new_token.id_token.is_some() {
                        account.token.id_token = new_token.id_token;
                    }
                    if !new_token.refresh_token.trim().is_empty() {
                        account.token.refresh_token = new_token.refresh_token;
                    }
                    any_refreshed = true;
                    info!("Successfully refreshed access token for {}", account.email);
                }
                Err(e) => {
                    warn!(
                        "Failed to refresh access token for {}: {}",
                        account.email, e
                    );
                    return Err(e);
                }
            }
        }

        // 顺带保活双通道中即将过期或为空的子通道令牌（失败不阻塞主流程）
        if let Some(channels) = account.token.channel_tokens.as_mut() {
            for (ch_key, ch_tok) in channels.iter_mut() {
                if ch_tok.refresh_token.trim().is_empty() {
                    continue;
                }
                let ch_expiry = ch_tok.expiry_timestamp.unwrap_or(0);
                let needs_refresh =
                    ch_tok.access_token.trim().is_empty() || (ch_expiry - now) <= 300;
                if needs_refresh {
                    match oauth
                        .refresh_access_token_with_client(
                            &ch_tok.refresh_token,
                            Some(ch_key.as_str()),
                        )
                        .await
                    {
                        Ok(new_tok) => {
                            ch_tok.access_token = new_tok.access_token;
                            ch_tok.expires_in = new_tok.expires_in;
                            ch_tok.expiry_timestamp = new_tok.expiry_timestamp;
                            if new_tok.id_token.is_some() {
                                ch_tok.id_token = new_tok.id_token;
                            }
                            if !new_tok.refresh_token.trim().is_empty() {
                                ch_tok.refresh_token = new_tok.refresh_token;
                            }
                            any_refreshed = true;
                        }
                        Err(e) => {
                            warn!(
                                "Failed to refresh channel token '{}' for {}: {}",
                                ch_key, account.email, e
                            );
                        }
                    }
                }
            }
        }

        if any_refreshed {
            storage.save_account(account)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// 执行单次健康检查与智能轮转检查 (供定时器或事件触发)
    pub async fn check_and_auto_rotate(&self) -> Result<()> {
        let app_cfg = AppConfig::load();
        let cfg = &app_cfg.auto_switch;
        if !cfg.enabled {
            return Ok(());
        }

        let threshold_pct = cfg.effective_exhaustion_threshold_pct();
        let storage_for_hosts = Arc::clone(&self.storage);
        let active_hosts = tokio::task::spawn_blocking(move || {
            crate::AntigravityManager::resolve_active_hosts_with_storage(&storage_for_hosts)
        })
        .await
        .unwrap_or_else(|_| SwitchEngine::detect_active_hosts());
        let full_accounts = self.storage.list_full_accounts()?;

        'client: {
            if !active_hosts.app_running {
                break 'client;
            }

            let Some(current_email) = active_hosts.app_account.as_ref() else {
                break 'client;
            };

            // 查找当前使用的账号对象
            let current = full_accounts
                .iter()
                .find(|a| a.email.eq_ignore_ascii_case(current_email));
            let Some(current_account) = current else {
                break 'client;
            };

            // 检查额度是否低于阈值（仅对明确有效的百分比判定，缺失字段不误判为耗尽）
            let is_exhausted = current_account
                .quota
                .as_ref()
                .is_some_and(|q| evaluate_quota_exhausted(q, &cfg.pool, threshold_pct));
            // 检查是否触发 429 / 限流切号
            let is_rate_limited =
                cfg.trigger_on_rate_limit && self.is_account_rate_limited(&current_account.email);

            if is_exhausted || is_rate_limited {
                let trigger_kind = if is_rate_limited && !is_exhausted {
                    "auto_rate_limit"
                } else if is_rate_limited {
                    "auto_rate_limit"
                } else {
                    "auto_quota"
                };
                let trigger_reason = if is_rate_limited && !is_exhausted {
                    format!(
                        "Client active account {} hit rate limit (429)",
                        current_email
                    )
                } else {
                    format!(
                        "Client active account {} quota exhausted (<= {:.1}%)",
                        current_email, threshold_pct
                    )
                };
                info!("{trigger_reason}, selecting replacement...");

                let strategy_type: SwitchStrategy =
                    cfg.strategy.parse().unwrap_or(SwitchStrategy::MaxQuota);
                let pool_type: ModelPoolPreference =
                    cfg.pool.parse().unwrap_or(ModelPoolPreference::Balanced);

                let filter = AccountSelectionFilter {
                    strategy: Some(strategy_type),
                    prefer_pool: Some(pool_type),
                    required_tag: None,
                    healthy_only: true,
                    min_quota_percentage: Some((threshold_pct + 5.0).min(95.0)),
                };

                let manager = crate::AntigravityManager::from_arcs(
                    Arc::clone(&self.storage),
                    Arc::clone(&self.oauth),
                    Arc::clone(&self.quota_client),
                );
                // 候选失败后淘汰并继续尝试下一候选，避免切到无法刷新令牌的账号
                let mut switched_account: Option<Account> = None;
                let mut candidate_errors: Vec<String> = Vec::new();
                for mut candidate in manager.pick_ranked_accounts(filter)? {
                    if candidate.id == current_account.id {
                        continue;
                    }
                    let candidate_email = candidate.email.clone();
                    match Self::ensure_valid_token(&mut candidate, &self.storage, &self.oauth).await
                    {
                        Ok(_) => {
                            info!("Auto-switching client to {}", candidate_email);
                            match manager.switch_account_with_meta(
                                &candidate.id,
                                false,
                                trigger_kind,
                                Some(trigger_reason.clone()),
                                |_| {},
                            ) {
                                Ok(switched) => {
                                    switched_account = Some(switched);
                                    break;
                                }
                                Err(e) => {
                                    warn!(
                                        "Auto-switch to {} failed, trying next candidate: {}",
                                        candidate_email, e
                                    );
                                    candidate_errors.push(format!("{candidate_email}: {e}"));
                                }
                            }
                        }
                        Err(e) => {
                            warn!(
                                "Skipping candidate {} (token refresh failed): {}",
                                candidate_email, e
                            );
                            candidate_errors
                                .push(format!("{candidate_email}: refresh failed ({e})"));
                        }
                    }
                }

                if let Some(next_account) = switched_account {
                    self.clear_rate_limited(&current_account.email);

                    if cfg.desktop_notification {
                        let body = if is_rate_limited && !is_exhausted {
                            format!("客户端触发 429 限流，已自动切至 {}", next_account.email)
                        } else {
                            format!("客户端额度耗尽，已自动切至 {}", next_account.email)
                        };
                        Self::send_desktop_notification("Antigravity 自动切号", &body);
                    }
                } else if !candidate_errors.is_empty() {
                    warn!(
                        "Auto-switch aborted: no usable replacement account ({})",
                        candidate_errors.join("; ")
                    );
                }
            }
        }

        Ok(())
    }

    /// 发送跨平台系统原生通知 (macOS osascript / Windows toast / Linux notify-send)
    pub fn send_desktop_notification(title: &str, body: &str) {
        #[cfg(target_os = "macos")]
        {
            let escape_applescript = |s: &str| {
                s.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\r', " ")
                    .replace('\n', " ")
            };
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                escape_applescript(body),
                escape_applescript(title)
            );
            let mut cmd = std::process::Command::new("osascript");
            cmd.arg("-e").arg(script);
            crate::runtime::spawn_and_reap(cmd);
        }

        #[cfg(target_os = "windows")]
        {
            let escape_xml = |s: &str| {
                s.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\'', "&apos;")
            };
            let xml = format!(
                "<toast><visual><binding template=\"ToastText02\"><text id=\"1\">{}</text><text id=\"2\">{}</text></binding></visual></toast>",
                escape_xml(title),
                escape_xml(body)
            );
            let ps_script = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
                 $doc = New-Object Windows.Data.Xml.Dom.XmlDocument; \
                 $doc.LoadXml('{}'); \
                 $toast = New-Object Windows.UI.Notifications.ToastNotification $doc; \
                 [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('Antigravity Manager').Show($toast)",
                xml.replace('\'', "''")
            );
            let mut cmd = std::process::Command::new("powershell");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps_script,
            ]);
            crate::runtime::spawn_and_reap(cmd);
        }

        #[cfg(target_os = "linux")]
        {
            let mut cmd = std::process::Command::new("notify-send");
            cmd.arg("--").arg(title).arg(body);
            crate::runtime::spawn_and_reap(cmd);
        }
    }

    /// 启动后台事件驱动循环：
    /// - 当配额轮询与自动换号均关闭时彻底挂起等待 `wakeup` 通知（0 定时唤醒，允许 macOS App Nap / 笔记本深度节能）
    /// - 开启任一功能时按周期精准睡眠，并在刷新后执行耗尽自动换号检查
    pub async fn run_loop(&self) {
        self.running.store(true, Ordering::SeqCst);

        while self.running.load(Ordering::SeqCst) {
            let cfg = AppConfig::load();
            if !cfg.quota_polling.enabled && !cfg.auto_switch.enabled {
                self.wakeup.notified().await;
                continue;
            }

            let wait_minutes = if cfg.quota_polling.enabled {
                cfg.quota_polling.interval_minutes.max(5)
            } else {
                5
            };
            let wait_secs = wait_minutes.saturating_mul(60);

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {
                    if !self.running.load(Ordering::SeqCst) {
                        break;
                    }
                    let latest = AppConfig::load();
                    if latest.quota_polling.enabled || latest.auto_switch.enabled {
                        let force_active_only = !latest.quota_polling.enabled && latest.auto_switch.enabled;
                        let _ = self.poll_quotas_internal(force_active_only).await;
                    }
                    if latest.auto_switch.enabled {
                        let _ = self.check_and_auto_rotate().await;
                    }
                }
                _ = self.wakeup.notified() => {
                    // 配置更新或收到停止信号，立刻重新评估状态
                }
            }
        }
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.wakeup.notify_one();
    }

    /// 执行后台配额静默轮询
    pub async fn poll_quotas(&self) -> Result<()> {
        self.poll_quotas_internal(false).await
    }

    async fn poll_quotas_internal(&self, force_active_only: bool) -> Result<()> {
        let cfg = AppConfig::load();
        let active_only = force_active_only || cfg.quota_polling.active_only;
        let storage = Arc::clone(&self.storage);
        let full_accounts = tokio::task::spawn_blocking(move || -> Result<Vec<Account>> {
            if !active_only {
                return storage.list_full_accounts();
            }
            let hosts = crate::AntigravityManager::resolve_active_hosts_with_storage(&storage);
            let emails = [hosts.app_account];
            let mut active = Vec::new();
            // Unindexed legacy stores are discovered by list_full_accounts.
            if !storage.index_path().is_file() {
                return Ok(storage
                    .list_full_accounts()?
                    .into_iter()
                    .filter(|a| {
                        emails
                            .iter()
                            .flatten()
                            .any(|e| e.eq_ignore_ascii_case(&a.email))
                    })
                    .collect());
            }
            for summary in storage.list_account_summaries()? {
                if emails
                    .iter()
                    .flatten()
                    .any(|e| e.eq_ignore_ascii_case(&summary.email))
                {
                    if let Some(account) = storage.get_account(&summary.id)? {
                        active.push(account);
                    }
                }
            }
            Ok(active)
        })
        .await??;

        let mut polled_idx = 0usize;
        for mut acc in full_accounts {
            if acc.disabled || acc.banned {
                continue;
            }

            if polled_idx > 0 {
                let delay_ms: u64 = {
                    use rand::Rng;
                    rand::thread_rng().gen_range(1500..=3500)
                };
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            }
            polled_idx += 1;

            // 惰性确保 AT 有效；若刷新失败则跳过后续空/过期 AT 请求
            if Self::ensure_valid_token(&mut acc, &self.storage, &self.oauth)
                .await
                .is_err()
            {
                continue;
            }

            let token = &acc.token.access_token;
            let need_load_code_assist = acc
                .token
                .project_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
                || acc
                    .quota
                    .as_ref()
                    .and_then(|q| q.subscription_tier.as_deref())
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty();

            let (pid, fetched_tier, fetched_raw_tier) = if need_load_code_assist {
                let (project, tier, raw) = self.quota_client.fetch_project_and_tier(token).await;
                tokio::time::sleep(Duration::from_millis(150)).await;
                (project, tier, raw)
            } else {
                (
                    acc.token.project_id.clone(),
                    acc.quota.as_ref().and_then(|q| q.subscription_tier.clone()),
                    acc.quota.as_ref().and_then(|q| q.raw_tier.clone()),
                )
            };

            let effective_project = pid
                .as_deref()
                .filter(|p| !p.is_empty())
                .or_else(|| acc.token.project_id.as_deref().filter(|p| !p.is_empty()));
            let result = self
                .quota_client
                .fetch_quota_safe(token, effective_project)
                .await;
            match result {
                crate::quota::QuotaFetchResult::Success(mut summary) => {
                    self.clear_rate_limited(&acc.email);
                    if let Some(t) = fetched_tier {
                        summary.subscription_tier = Some(t);
                    } else if summary.subscription_tier.is_none() {
                        summary.subscription_tier =
                            acc.quota.as_ref().and_then(|q| q.subscription_tier.clone());
                    }
                    if let Some(rt) = fetched_raw_tier {
                        summary.raw_tier = Some(rt);
                    } else if summary.raw_tier.is_none() {
                        summary.raw_tier = acc.quota.as_ref().and_then(|q| q.raw_tier.clone());
                    }
                    if acc.token.oauth_client_key.as_deref()
                        == Some(crate::auth::BUILTIN_GCP_CLIENT_KEY)
                        && summary
                            .raw_tier
                            .as_deref()
                            .is_some_and(crate::quota::QuotaClient::is_consumer_personal_raw_tier)
                    {
                        acc.token.oauth_client_key =
                            Some(crate::auth::BUILTIN_UNIFIED_CLIENT_KEY.to_string());
                        acc.token.is_gcp_tos = Some(false);
                    }
                    if let Some(p) = pid {
                        acc.token.project_id = Some(p);
                    }
                    acc.token.normalize_consumer_unified_client();
                    acc.quota = Some(summary);
                    let disabled_lower = acc
                        .disabled_reason
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if (acc.disabled || acc.disabled_reason.is_some())
                        && (disabled_lower.contains("403") || disabled_lower.contains("forbidden"))
                    {
                        acc.disabled = false;
                        acc.disabled_reason = None;
                        acc.disabled_at = None;
                    }
                    acc.validation_blocked = false;
                    acc.validation_blocked_until = None;
                    acc.validation_url = None;
                    let _ = self.storage.save_account(&acc);
                    crate::AntigravityManager::from_arcs(
                        Arc::clone(&self.storage),
                        Arc::clone(&self.oauth),
                        Arc::clone(&self.quota_client),
                    )
                    .record_quota_snapshot_for_account(&acc, false);
                }
                crate::quota::QuotaFetchResult::TransientError(msg) => {
                    if is_rate_limit_error(&msg) {
                        warn!("Quota poll hit rate limit for {}: {}", acc.email, msg);
                        self.mark_rate_limited(&acc.email);
                        crate::AntigravityManager::from_arcs(
                            Arc::clone(&self.storage),
                            Arc::clone(&self.oauth),
                            Arc::clone(&self.quota_client),
                        )
                        .record_quota_snapshot_for_account(&acc, true);
                    }
                }
                crate::quota::QuotaFetchResult::ValidationRequired { .. } => {}
                crate::quota::QuotaFetchResult::NeedDisable { .. } => {}
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota_with(gemini: Option<f64>, claude: Option<f64>) -> QuotaSummary {
        QuotaSummary {
            gemini_percentage: gemini,
            claude_percentage: claude,
            ..Default::default()
        }
    }

    #[test]
    fn missing_quota_fields_never_trigger_exhaustion() {
        let all_none = quota_with(None, None);
        assert!(!evaluate_quota_exhausted(&all_none, "balanced", 5.0));
        assert!(!evaluate_quota_exhausted(&all_none, "gemini", 5.0));
        assert!(!evaluate_quota_exhausted(&all_none, "claude", 5.0));

        let only_gemini_healthy = quota_with(Some(42.0), None);
        assert!(!evaluate_quota_exhausted(
            &only_gemini_healthy,
            "balanced",
            5.0
        ));
        assert!(!evaluate_quota_exhausted(
            &only_gemini_healthy,
            "claude",
            5.0
        ));
        assert!(!evaluate_quota_exhausted(
            &only_gemini_healthy,
            "gemini",
            5.0
        ));

        let only_claude_low = quota_with(None, Some(3.0));
        assert!(evaluate_quota_exhausted(&only_claude_low, "balanced", 5.0));
        assert!(evaluate_quota_exhausted(&only_claude_low, "claude", 5.0));
        assert!(!evaluate_quota_exhausted(&only_claude_low, "gemini", 5.0));

        let both_present = quota_with(Some(80.0), Some(10.0));
        assert!(!evaluate_quota_exhausted(&both_present, "balanced", 5.0));
        assert!(evaluate_quota_exhausted(&both_present, "balanced", 10.0));
    }

    #[test]
    fn rate_limit_error_detection_separates_429_from_network_errors() {
        assert!(is_rate_limit_error(
            "Status 429 Too Many Requests: slow down"
        ));
        assert!(is_rate_limit_error("RESOURCE_EXHAUSTED: quota exceeded"));
        assert!(is_rate_limit_error("upstream rate limit reached"));

        assert!(!is_rate_limit_error(
            "Status 502 Bad Gateway: upstream error"
        ));
        assert!(!is_rate_limit_error("connection reset by peer"));
        assert!(!is_rate_limit_error("operation timed out"));
    }
}
