pub mod fingerprint;

use crate::types::{ModelQuota, QuotaGroup, QuotaSummary};
use serde_json::Value;

/// Google 官方内部控制面端点 (按官方故障自愈优先级排序: Daily -> Prod)
const LOAD_PROJECT_ENDPOINTS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
    "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
];

const FETCH_MODELS_ENDPOINTS: [&str; 1] =
    ["https://daily-cloudcode-pa.googleapis.com/v1internal:fetchAvailableModels"];

const USER_QUOTA_SUMMARY_ENDPOINTS: [&str; 1] =
    ["https://daily-cloudcode-pa.googleapis.com/v1internal:retrieveUserQuotaSummary"];

const AICODE_FETCH_LICENSES_ENDPOINTS: [&str; 1] =
    ["https://aicode.googleapis.com/v1alpha:fetchLicenses"];

const AICODE_QUOTA_SUMMARY_ENDPOINTS: [&str; 1] =
    ["https://aicode.googleapis.com/v1alpha/remote:getUserQuotaSummary"];

/// 官方配额请求返回的结构化结果，包含可能的自愈诊断
#[derive(Debug)]
pub enum QuotaFetchResult {
    Success(QuotaSummary),
    /// 需要自动标记 Disable 的永久性异常 (如 401 token expired, 403 location, 403 subscription)
    NeedDisable {
        reason: String,
    },
    /// 账号需要完成 Google 验证 (403 VALIDATION_REQUIRED)，不直接等同永久禁用
    ValidationRequired {
        reason: String,
        validation_url: Option<String>,
    },
    /// 临时性网络异常
    TransientError(String),
}

pub struct QuotaClient {
    client: reqwest::Client,
    ua: String,
}

impl QuotaClient {
    pub fn new() -> Self {
        Self {
            client: crate::runtime::shared_http_client().clone(),
            ua: fingerprint::get_official_user_agent(),
        }
    }

    /// 第一步：通过 loadCodeAssist 拉取账号激活的项目 Project ID 与订阅等级 (paidTier / currentTier)，
    /// 若 CCPA 未返回等级（如 Unified Login 返回 GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT），则回退 AICode fetchLicenses
    pub async fn fetch_project_and_tier(
        &self,
        access_token: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        self.fetch_project_and_tier_with_endpoints(
            &LOAD_PROJECT_ENDPOINTS,
            &AICODE_FETCH_LICENSES_ENDPOINTS,
            access_token,
        )
        .await
    }

    fn extract_load_code_assist_fields(val: &Value) -> (Option<String>, Option<String>) {
        let pid = val
            .get("cloudaicompanionProject")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let is_workspace_user = val
            .get("isWorkspaceUser")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let raw_tier = val
            .get("paidTier")
            .and_then(|t| t.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                if is_workspace_user {
                    Some("ENTERPRISE".to_string())
                } else {
                    None
                }
            })
            .or_else(|| {
                val.get("currentTier")
                    .and_then(|t| t.get("id"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            });
        (pid, raw_tier)
    }

    pub async fn fetch_project_and_tier_with_endpoints(
        &self,
        load_endpoints: &[&str],
        aicode_license_endpoints: &[&str],
        access_token: &str,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let meta = serde_json::json!({ "metadata": { "ideType": "ANTIGRAVITY" } });
        let mut resolved_pid: Option<String> = None;

        for endpoint in load_endpoints {
            if let Ok(res) = self
                .client
                .post(*endpoint)
                .timeout(std::time::Duration::from_secs(15))
                .bearer_auth(access_token)
                .header(reqwest::header::USER_AGENT, &self.ua)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(&meta)
                .send()
                .await
            {
                if res.status().is_success() {
                    if let Ok(mut val) = res.json::<Value>().await {
                        let (mut pid, mut raw_tier) = Self::extract_load_code_assist_fields(&val);
                        // 无绑定项目的 884 Unified 账号可能返回 GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT 且无 project/tier，
                        // 携带消费级轨道头重试同一端点一次
                        if pid.is_none() && raw_tier.is_none() {
                            if let Ok(retry_res) = self
                                .client
                                .post(*endpoint)
                                .timeout(std::time::Duration::from_secs(15))
                                .bearer_auth(access_token)
                                .header(reqwest::header::USER_AGENT, &self.ua)
                                .header(reqwest::header::CONTENT_TYPE, "application/json")
                                .header("X-Aicode-Account-Track", "consumer")
                                .json(&meta)
                                .send()
                                .await
                            {
                                if retry_res.status().is_success() {
                                    if let Ok(retry_val) = retry_res.json::<Value>().await {
                                        let (retry_pid, retry_raw_tier) =
                                            Self::extract_load_code_assist_fields(&retry_val);
                                        if retry_pid.is_some() || retry_raw_tier.is_some() {
                                            val = retry_val;
                                            pid = retry_pid;
                                            raw_tier = retry_raw_tier;
                                        }
                                    }
                                }
                            }
                        }
                        let _ = val;
                        if resolved_pid.is_none() {
                            resolved_pid = pid;
                        }
                        if let Some(raw_tier) = raw_tier {
                            let norm_tier = Self::normalize_subscription_tier(&raw_tier);
                            return (resolved_pid, Some(norm_tier), Some(raw_tier));
                        }
                    }
                }
            }
        }

        if !aicode_license_endpoints.is_empty() {
            let (lic_res, _, _, _) = self
                .get_first_ok(aicode_license_endpoints, access_token)
                .await;
            if let Some(raw_tier) = lic_res
                .as_ref()
                .and_then(Self::extract_highest_license_tier)
            {
                let norm_tier = Self::normalize_subscription_tier(&raw_tier);
                return (resolved_pid, Some(norm_tier), Some(raw_tier));
            }
        }

        (resolved_pid, None, None)
    }

    fn extract_highest_license_tier(val: &Value) -> Option<String> {
        let licenses = val.get("licenses").and_then(|v| v.as_array())?;
        let mut best: Option<(u8, String)> = None;
        for item in licenses {
            let Some(raw) = item
                .get("userTier")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let norm = Self::normalize_subscription_tier(raw);
            let rank = match norm.as_str() {
                "ULTRA" => 4,
                "PRO" => 3,
                "PLUS" => 2,
                "ENTERPRISE" => 1,
                _ => 0,
            };
            if best.as_ref().map(|(r, _)| rank > *r).unwrap_or(true) {
                best = Some((rank, raw.to_string()));
            }
        }
        best.map(|(_, raw)| raw)
    }

    /// 判断原始 tier 标识是否属于个人消费者套餐（Google AI Free/Pro/Ultra/Plus）
    pub fn is_consumer_personal_raw_tier(raw: &str) -> bool {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return false;
        }
        if lower.contains("enterprise")
            || lower.contains("gcp")
            || lower.contains("business")
            || lower.contains("teams")
            || lower.contains("paygo")
        {
            return false;
        }
        lower.starts_with("g1-") || lower == "free-tier"
    }

    /// 兼容旧签名：仅获取 Project ID
    pub async fn fetch_project_id(&self, access_token: &str) -> Option<String> {
        self.fetch_project_and_tier(access_token).await.0
    }

    /// 将上游 paidTier/currentTier 原始 ID 归一化为 FREE / PRO / ULTRA / ENTERPRISE 或智能提取 ws-* 订阅等级
    pub fn normalize_subscription_tier(raw: &str) -> String {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("ws-") {
            let cleaned = rest
                .strip_suffix("-tier")
                .unwrap_or(rest)
                .strip_prefix("gemini-")
                .unwrap_or_else(|| rest.strip_suffix("-tier").unwrap_or(rest))
                .replace(['-', '_'], " ")
                .trim()
                .to_ascii_uppercase();
            if cleaned.is_empty() {
                return "ENTERPRISE".to_string();
            }
            return cleaned;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper.contains("ULTRA") || upper.contains("HELIUM") {
            "ULTRA".to_string()
        } else if upper.contains("ENTERPRISE") || upper.contains("PAYGO") {
            "ENTERPRISE".to_string()
        } else if upper.contains("PLUS") {
            "PLUS".to_string()
        } else if upper.contains("PRO") || upper.contains("PREMIUM") || upper.contains("STANDARD") {
            "PRO".to_string()
        } else {
            "FREE".to_string()
        }
    }

    async fn post_first_ok(
        &self,
        endpoints: &[&str],
        access_token: &str,
        body: &Value,
    ) -> (Option<Value>, reqwest::StatusCode, String, Option<String>) {
        let mut last_status = reqwest::StatusCode::OK;
        let mut last_err_body = String::new();
        let mut last_net_err: Option<String> = None;

        for endpoint in endpoints {
            match self
                .client
                .post(*endpoint)
                .timeout(std::time::Duration::from_secs(15))
                .bearer_auth(access_token)
                .header(reqwest::header::USER_AGENT, &self.ua)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .json(body)
                .send()
                .await
            {
                Ok(res) => {
                    let status = res.status();
                    last_status = status;
                    if status.is_success() {
                        if let Ok(val) = res.json::<Value>().await {
                            return (Some(val), status, String::new(), None);
                        }
                    } else {
                        last_err_body = res.text().await.unwrap_or_default();
                    }
                }
                Err(e) => {
                    last_net_err = Some(format!("Network request failed: {}", e));
                }
            }
        }

        (None, last_status, last_err_body, last_net_err)
    }

    async fn get_first_ok(
        &self,
        endpoints: &[&str],
        access_token: &str,
    ) -> (Option<Value>, reqwest::StatusCode, String, Option<String>) {
        let mut last_status = reqwest::StatusCode::OK;
        let mut last_err_body = String::new();
        let mut last_net_err: Option<String> = None;

        for endpoint in endpoints {
            match self
                .client
                .get(*endpoint)
                .timeout(std::time::Duration::from_secs(15))
                .bearer_auth(access_token)
                .header(reqwest::header::USER_AGENT, &self.ua)
                .send()
                .await
            {
                Ok(res) => {
                    let status = res.status();
                    last_status = status;
                    if status.is_success() {
                        if let Ok(val) = res.json::<Value>().await {
                            return (Some(val), status, String::new(), None);
                        }
                    } else {
                        last_err_body = res.text().await.unwrap_or_default();
                    }
                }
                Err(e) => {
                    last_net_err = Some(format!("Network request failed: {}", e));
                }
            }
        }

        (None, last_status, last_err_body, last_net_err)
    }

    /// 第二步：克制顺序查询 retrieveUserQuotaSummary（双轨 5h/weekly 分组配额）与 fetchAvailableModels（全模型配额明细），
    /// 合并产出完整 QuotaSummary 并包含错误模式自愈分析
    pub async fn fetch_quota_safe(
        &self,
        access_token: &str,
        project_id: Option<&str>,
    ) -> QuotaFetchResult {
        self.fetch_quota_with_all_endpoints(
            &USER_QUOTA_SUMMARY_ENDPOINTS,
            &AICODE_QUOTA_SUMMARY_ENDPOINTS,
            &FETCH_MODELS_ENDPOINTS,
            access_token,
            project_id,
        )
        .await
    }

    pub async fn fetch_quota_with_endpoints(
        &self,
        summary_endpoints: &[&str],
        models_endpoints: &[&str],
        access_token: &str,
        project_id: Option<&str>,
    ) -> QuotaFetchResult {
        self.fetch_quota_with_all_endpoints(
            summary_endpoints,
            &[],
            models_endpoints,
            access_token,
            project_id,
        )
        .await
    }

    pub async fn fetch_quota_with_all_endpoints(
        &self,
        summary_endpoints: &[&str],
        aicode_summary_endpoints: &[&str],
        models_endpoints: &[&str],
        access_token: &str,
        project_id: Option<&str>,
    ) -> QuotaFetchResult {
        let body = if let Some(pid) = project_id {
            serde_json::json!({ "project": pid })
        } else {
            serde_json::json!({})
        };

        let mut summary_res = self
            .post_first_ok(summary_endpoints, access_token, &body)
            .await;

        // 仅在 401 (Token 失效/吊销) 时立即短路；403 等错误继续尝试 AICode / fetchAvailableModels
        if summary_res.0.is_none() && summary_res.1 == reqwest::StatusCode::UNAUTHORIZED {
            return Self::diagnose_error_status(summary_res.1, &summary_res.2, &summary_res.3);
        }

        // CCPA 摘要不可用时回退 AICode Unified Login 配额端点（GET）
        if summary_res.0.is_none() && !aicode_summary_endpoints.is_empty() {
            let (ai_val, ai_status, ai_body, ai_net) = self
                .get_first_ok(aicode_summary_endpoints, access_token)
                .await;
            if ai_val.is_some() {
                summary_res = (ai_val, ai_status, ai_body, ai_net);
            }
        }

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;

        let models_res = self
            .post_first_ok(models_endpoints, access_token, &body)
            .await;

        if summary_res.0.is_some() || models_res.0.is_some() {
            let summary =
                Self::merge_quota_responses(summary_res.0.as_ref(), models_res.0.as_ref());
            return QuotaFetchResult::Success(summary);
        }

        // 两个端点均失败：优先 401；双 403 时优先包含 VALIDATION_REQUIRED / UNSUPPORTED_LOCATION / SUBSCRIPTION_REQUIRED 的响应
        let (last_status, last_err_body, last_net_err) =
            if models_res.1 == reqwest::StatusCode::UNAUTHORIZED {
                (models_res.1, models_res.2, models_res.3)
            } else if summary_res.1 == reqwest::StatusCode::UNAUTHORIZED {
                (summary_res.1, summary_res.2, summary_res.3)
            } else if models_res.1 == reqwest::StatusCode::FORBIDDEN
                && summary_res.1 == reqwest::StatusCode::FORBIDDEN
            {
                const DIAGNOSTIC_HINTS: [&str; 3] = [
                    "VALIDATION_REQUIRED",
                    "UNSUPPORTED_LOCATION",
                    "SUBSCRIPTION_REQUIRED",
                ];
                let models_has_hint = DIAGNOSTIC_HINTS
                    .iter()
                    .any(|hint| models_res.2.contains(hint));
                let summary_has_hint = DIAGNOSTIC_HINTS
                    .iter()
                    .any(|hint| summary_res.2.contains(hint));
                if summary_has_hint && !models_has_hint {
                    (summary_res.1, summary_res.2, summary_res.3)
                } else if models_has_hint {
                    (models_res.1, models_res.2, models_res.3)
                } else if summary_res.1 != reqwest::StatusCode::OK {
                    (summary_res.1, summary_res.2, summary_res.3)
                } else {
                    (models_res.1, models_res.2, models_res.3)
                }
            } else if summary_res.1 != reqwest::StatusCode::OK {
                (summary_res.1, summary_res.2, summary_res.3)
            } else {
                (models_res.1, models_res.2, models_res.3)
            };

        Self::diagnose_error_status(last_status, &last_err_body, &last_net_err)
    }

    fn diagnose_error_status(
        last_status: reqwest::StatusCode,
        last_err_body: &str,
        last_net_err: &Option<String>,
    ) -> QuotaFetchResult {
        if last_status == reqwest::StatusCode::UNAUTHORIZED {
            return QuotaFetchResult::NeedDisable {
                reason: "Token expired or revoked by Google (401)".to_string(),
            };
        } else if last_status == reqwest::StatusCode::FORBIDDEN {
            if last_err_body.contains("VALIDATION_REQUIRED") {
                let (reason, validation_url) = Self::parse_validation_required(last_err_body);
                return QuotaFetchResult::ValidationRequired {
                    reason,
                    validation_url,
                };
            } else if last_err_body.contains("UNSUPPORTED_LOCATION") {
                return QuotaFetchResult::NeedDisable {
                    reason: "Gemini Code Assist not available in your location (403)".to_string(),
                };
            } else if last_err_body.contains("SUBSCRIPTION_REQUIRED") {
                return QuotaFetchResult::NeedDisable {
                    reason: "Subscription or active billing required (403)".to_string(),
                };
            } else {
                return QuotaFetchResult::NeedDisable {
                    reason: "Google Account Forbidden (403)".to_string(),
                };
            }
        }

        if last_status == reqwest::StatusCode::OK {
            if let Some(net_err) = last_net_err {
                return QuotaFetchResult::TransientError(net_err.clone());
            }
        }

        QuotaFetchResult::TransientError(format!("Status {}: {}", last_status, last_err_body))
    }

    fn parse_validation_required(body: &str) -> (String, Option<String>) {
        let fallback_reason = "Verify your account to continue (403)".to_string();
        let Ok(val) = serde_json::from_str::<Value>(body) else {
            return (fallback_reason, None);
        };
        let error = val.get("error");
        let reason = error
            .and_then(|e| e.get("message"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or(fallback_reason);

        let mut validation_url = None;
        if let Some(details) = error
            .and_then(|e| e.get("details"))
            .and_then(|v| v.as_array())
        {
            for detail in details {
                if let Some(url) = detail
                    .get("metadata")
                    .and_then(|m| m.get("validation_url"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    validation_url = Some(url.to_string());
                    break;
                }
            }
            if validation_url.is_none() {
                'outer: for detail in details {
                    if let Some(links) = detail.get("links").and_then(|v| v.as_array()) {
                        for link in links {
                            if let Some(url) = link
                                .get("url")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                validation_url = Some(url.to_string());
                                break 'outer;
                            }
                        }
                    }
                }
            }
        }
        (reason, validation_url)
    }

    /// 合并 retrieveUserQuotaSummary（groups）与 fetchAvailableModels（models）的真实接口数据
    fn merge_quota_responses(
        summary_val: Option<&Value>,
        models_val: Option<&Value>,
    ) -> QuotaSummary {
        let mut combined = match summary_val {
            Some(v) => Self::parse_quota_summary(v),
            None => QuotaSummary::default(),
        };

        if let Some(mv) = models_val {
            let from_models = Self::parse_quota_summary(mv);
            if combined.models.is_empty() && !from_models.models.is_empty() {
                combined.models = from_models.models;
            }
            if combined.quota_groups.is_none() && from_models.quota_groups.is_some() {
                combined.quota_groups = from_models.quota_groups;
            }
            if combined.subscription_tier.is_none() {
                combined.subscription_tier = from_models.subscription_tier;
            }
            if combined.gemini_percentage.is_none() {
                combined.gemini_percentage = from_models.gemini_percentage;
            }
            if combined.claude_percentage.is_none() {
                combined.claude_percentage = from_models.claude_percentage;
            }
        }

        // 若满额 5h 桶在 retrieveUserQuotaSummary 中未携带 resetTime，则从 fetchAvailableModels 同池模型的真实 resetTime 回填
        if let Some(groups) = combined.quota_groups.as_mut() {
            let now_ms = chrono::Utc::now().timestamp_millis();
            for group in groups.iter_mut() {
                let gname = group.display_name.as_deref().unwrap_or("").to_lowercase();
                let gdesc = group.description.as_deref().unwrap_or("").to_lowercase();
                let is_claude = gname.contains("claude")
                    || gdesc.contains("claude")
                    || gname.contains("3p")
                    || gdesc.contains("3p");
                let is_gemini = (gname.contains("gemini") || gdesc.contains("gemini"))
                    && !gname.contains("argon");

                for bucket in group.buckets.iter_mut() {
                    if bucket.observed_at.is_none() {
                        bucket.observed_at = Some(now_ms);
                    }
                    let is_5h = bucket.window.as_deref() == Some("5h")
                        || bucket
                            .bucket_id
                            .as_deref()
                            .map(|id| id.ends_with("-5h"))
                            .unwrap_or(false);
                    let missing_reset = bucket
                        .reset_time
                        .as_deref()
                        .map(|s| s.trim().is_empty())
                        .unwrap_or(true);
                    if is_5h && missing_reset {
                        if let Some(rst) = combined.models.iter().find_map(|m| {
                            let lower = m.name.to_lowercase();
                            let matched = (is_claude
                                && (lower.contains("claude") || lower.contains("gpt")))
                                || (is_gemini && lower.contains("gemini"));
                            if !matched {
                                return None;
                            }
                            let rst = m.reset_time.as_deref()?.trim();
                            if rst.is_empty() {
                                return None;
                            }
                            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(rst) {
                                let diff_secs = dt.timestamp() - chrono::Utc::now().timestamp();
                                if diff_secs > 0 && diff_secs <= 24 * 3600 {
                                    return Some(rst.to_string());
                                }
                            }
                            None
                        }) {
                            bucket.reset_time = Some(rst);
                        }
                    }
                }
            }
        }

        // 以权威 quota_groups 重算聚合百分比（优先 5h / weekly）
        if combined.quota_groups.is_some() {
            let mut probe = combined.clone();
            probe.gemini_percentage = None;
            probe.claude_percentage = None;
            combined.gemini_percentage = probe.calculate_gemini_percentage();
            combined.claude_percentage = probe.calculate_claude_percentage();
        }

        combined.last_updated = Some(chrono::Utc::now().timestamp());
        combined
    }

    /// 解析 Google 配额响应 JSON (兼容 retrieveUserQuotaSummary 的 groups 字段与 fetchAvailableModels 字典)
    fn parse_quota_summary(val: &Value) -> QuotaSummary {
        let mut models = Vec::new();
        let mut gemini_pct: Option<f64> = None;
        let mut claude_pct: Option<f64> = None;

        // 1. 如果 models 是数组
        if let Some(arr) = val.get("models").and_then(|v| v.as_array()) {
            for item in arr {
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string();
                let percentage = item
                    .get("percentage")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                let reset_time = item
                    .get("resetTime")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let display_name = item
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());

                let lower = name.to_lowercase();
                if lower.contains("claude") {
                    claude_pct = Some(claude_pct.map_or(percentage, |prev| prev.max(percentage)));
                } else if lower.contains("gemini") {
                    gemini_pct = Some(gemini_pct.map_or(percentage, |prev| prev.max(percentage)));
                }

                models.push(ModelQuota {
                    name,
                    percentage,
                    reset_time,
                    display_name,
                });
            }
        // 2. 如果 models 是键值字典 (fetchAvailableModels)
        } else if let Some(map) = val.get("models").and_then(|v| v.as_object()) {
            for (model_id, item) in map {
                let display_name = item
                    .get("displayName")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let mut percentage = 100.0;
                let mut reset_time = None;

                if let Some(qinfo) = item.get("quotaInfo") {
                    if let Some(frac) = qinfo.get("remainingFraction").and_then(|v| v.as_f64()) {
                        percentage = (frac * 100.0).round();
                    }
                    if let Some(rst) = qinfo.get("resetTime").and_then(|v| v.as_str()) {
                        reset_time = Some(rst.to_string());
                    }
                }

                let lower = model_id.to_lowercase();
                if lower.contains("claude") {
                    claude_pct = Some(claude_pct.map_or(percentage, |prev| prev.max(percentage)));
                } else if lower.contains("gemini") {
                    gemini_pct = Some(gemini_pct.map_or(percentage, |prev| prev.max(percentage)));
                }

                models.push(ModelQuota {
                    name: model_id.clone(),
                    percentage,
                    reset_time,
                    display_name,
                });
            }
        }

        let sub_tier = val
            .get("subscriptionTier")
            .or_else(|| val.get("subscription_tier"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        // retrieveUserQuotaSummary 返回顶层 "groups"（camelCase 字段），同时兼容 quotaGroups / quota_groups
        // 以及 AICode remote:getUserQuotaSummary 的 {"summary":{"response":{"groups":[...]}}}
        let now_ms = chrono::Utc::now().timestamp_millis();
        let groups_val = val
            .get("groups")
            .or_else(|| val.get("quotaGroups"))
            .or_else(|| val.get("quota_groups"))
            .or_else(|| {
                val.get("summary")
                    .and_then(|s| s.get("response"))
                    .and_then(|r| r.get("groups"))
            })
            .or_else(|| val.get("summary").and_then(|s| s.get("groups")));
        let quota_groups = groups_val
            .and_then(|v| serde_json::from_value::<Vec<QuotaGroup>>(v.clone()).ok())
            .map(|mut groups| {
                for g in &mut groups {
                    for b in &mut g.buckets {
                        if b.observed_at.is_none() {
                            b.observed_at = Some(now_ms);
                        }
                    }
                }
                groups
            });

        let mut summary = QuotaSummary {
            gemini_percentage: gemini_pct,
            claude_percentage: claude_pct,
            subscription_tier: sub_tier,
            quota_groups,
            models,
            last_updated: Some(chrono::Utc::now().timestamp()),
            ..Default::default()
        };

        if summary.gemini_percentage.is_none() {
            summary.gemini_percentage = summary.calculate_gemini_percentage();
        }
        if summary.claude_percentage.is_none() {
            summary.claude_percentage = summary.calculate_claude_percentage();
        }

        summary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_retrieve_user_quota_summary_and_merges_models() {
        let future_5h = (chrono::Utc::now() + chrono::Duration::hours(4)).to_rfc3339();
        let summary_json = serde_json::json!({
            "groups": [
                {
                    "displayName": "Gemini Models",
                    "description": "Models within this group: Gemini 4 Neon, Gemini 4 Argon",
                    "buckets": [
                        {
                            "bucketId": "gemini-weekly",
                            "displayName": "Weekly Limit Remaining",
                            "window": "weekly",
                            "resetTime": "2026-12-02T03:07:16Z",
                            "remainingFraction": 0.8754359
                        },
                        {
                            "bucketId": "gemini-5h",
                            "displayName": "Five Hour Limit Remaining",
                            "window": "5h",
                            "resetTime": future_5h,
                            "remainingFraction": 0.93624127
                        }
                    ]
                },
                {
                    "displayName": "Claude and GPT models",
                    "description": "Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
                    "buckets": [
                        {
                            "bucketId": "3p-weekly",
                            "displayName": "Weekly Limit Remaining",
                            "window": "weekly",
                            "remainingFraction": 1.0
                        },
                        {
                            "bucketId": "3p-5h",
                            "displayName": "Five Hour Limit Remaining",
                            "window": "5h",
                            "remainingFraction": 1.0
                        }
                    ]
                }
            ]
        });

        let models_json = serde_json::json!({
            "models": {
                "claude-sonnet-5-5-high": {
                    "displayName": "Claude Sonnet 5.5 (High)",
                    "quotaInfo": {
                        "remainingFraction": 1.0,
                        "resetTime": future_5h
                    }
                },
                "gemini-3.8-flash-high": {
                    "displayName": "Gemini 3.8 Flash (High)",
                    "quotaInfo": {
                        "remainingFraction": 0.936,
                        "resetTime": future_5h
                    }
                }
            }
        });

        let merged = QuotaClient::merge_quota_responses(Some(&summary_json), Some(&models_json));
        let groups = merged
            .quota_groups
            .expect("quota_groups must be parsed from 'groups'");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].display_name.as_deref(), Some("Gemini Models"));
        assert_eq!(groups[0].buckets[1].bucket_id.as_deref(), Some("gemini-5h"));
        assert!((groups[0].buckets[1].remaining_fraction.unwrap() - 0.93624127).abs() < 1e-6);

        // 满额 3p-5h 无 resetTime 时应从 fetchAvailableModels 自动回填真实 resetTime
        let claude_5h = groups[1]
            .buckets
            .iter()
            .find(|b| b.window.as_deref() == Some("5h"))
            .unwrap();
        assert_eq!(claude_5h.reset_time.as_deref(), Some(future_5h.as_str()));
        assert_eq!(merged.models.len(), 2);
        // 5h=93.62%, weekly=87.54%，真实可用瓶颈水位取较小值 87.54%
        assert!((merged.gemini_percentage.unwrap() - 87.54359).abs() < 0.01);
        assert!((merged.claude_percentage.unwrap() - 100.0).abs() < 0.01);
    }

    #[test]
    fn excludes_sandbox_endpoints() {
        for endpoints in [
            &LOAD_PROJECT_ENDPOINTS[..],
            &FETCH_MODELS_ENDPOINTS[..],
            &USER_QUOTA_SUMMARY_ENDPOINTS[..],
            &AICODE_FETCH_LICENSES_ENDPOINTS[..],
            &AICODE_QUOTA_SUMMARY_ENDPOINTS[..],
        ] {
            assert!(!endpoints.is_empty());
            for ep in endpoints {
                assert!(
                    !ep.contains("sandbox.googleapis.com"),
                    "sandbox endpoint should be removed: {}",
                    ep
                );
            }
        }
    }

    #[test]
    fn diagnose_validation_required_403_extracts_message_and_url() {
        let body = serde_json::json!({
            "error": {
                "code": 403,
                "message": "Verify your account to continue.",
                "status": "PERMISSION_DENIED",
                "details": [
                    {
                        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                        "reason": "VALIDATION_REQUIRED",
                        "metadata": {
                            "validation_url": "https://accounts.google.com/v3/signin/continue?test=1"
                        }
                    }
                ]
            }
        })
        .to_string();

        match QuotaClient::diagnose_error_status(reqwest::StatusCode::FORBIDDEN, &body, &None) {
            QuotaFetchResult::ValidationRequired {
                reason,
                validation_url,
            } => {
                assert_eq!(reason, "Verify your account to continue.");
                assert_eq!(
                    validation_url.as_deref(),
                    Some("https://accounts.google.com/v3/signin/continue?test=1")
                );
            }
            other => panic!("expected ValidationRequired, got {:?}", other),
        }
    }

    async fn spawn_mock_server(
        routes: std::collections::HashMap<String, (u16, String)>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let addr = listener.local_addr().expect("mock local addr");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_clone = std::sync::Arc::clone(&seen);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let routes = routes.clone();
                let seen_clone = std::sync::Arc::clone(&seen_clone);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/")
                        .to_string();
                    seen_clone.lock().unwrap().push(path.clone());
                    let (status, body) = routes
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, r#"{"error":"not found"}"#.to_string()));
                    let reason = match status {
                        200 => "OK",
                        401 => "Unauthorized",
                        403 => "Forbidden",
                        _ => "Not Found",
                    };
                    let resp = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        status,
                        reason,
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (format!("http://{}", addr), seen, handle)
    }

    #[tokio::test]
    async fn fetch_quota_succeeds_when_summary_403_validation_required_but_models_200() {
        let validation_body = serde_json::json!({
            "error": {
                "code": 403,
                "message": "Verify your account to continue.",
                "status": "PERMISSION_DENIED",
                "details": [
                    {
                        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                        "reason": "VALIDATION_REQUIRED",
                        "metadata": {
                            "validation_url": "https://accounts.google.com/v3/signin/continue"
                        }
                    }
                ]
            }
        })
        .to_string();
        let models_body = serde_json::json!({
            "models": {
                "claude-sonnet-5-5-medium": {
                    "quotaInfo": { "remainingFraction": 1.0 }
                },
                "gemini-4-neon-high": {
                    "quotaInfo": { "remainingFraction": 0.8 }
                }
            }
        })
        .to_string();

        let mut routes = std::collections::HashMap::new();
        routes.insert("/summary".to_string(), (403, validation_body));
        routes.insert("/models".to_string(), (200, models_body));
        let (base, seen, handle) = spawn_mock_server(routes).await;

        let client = QuotaClient::new();
        let summary_url = format!("{}/summary", base);
        let models_url = format!("{}/models", base);
        let result = client
            .fetch_quota_with_endpoints(&[&summary_url], &[&models_url], "tok", None)
            .await;

        match result {
            QuotaFetchResult::Success(summary) => {
                assert_eq!(summary.models.len(), 2);
                assert_eq!(summary.gemini_percentage, Some(80.0));
                assert_eq!(summary.claude_percentage, Some(100.0));
            }
            other => panic!("expected Success, got {:?}", other),
        }
        let seen_paths = seen.lock().unwrap().clone();
        assert!(seen_paths.contains(&"/summary".to_string()));
        assert!(seen_paths.contains(&"/models".to_string()));
        handle.abort();
    }

    #[tokio::test]
    async fn fetch_quota_short_circuits_on_401_without_calling_models() {
        let mut routes = std::collections::HashMap::new();
        routes.insert(
            "/summary".to_string(),
            (401, r#"{"error":"invalid_token"}"#.to_string()),
        );
        routes.insert("/models".to_string(), (200, r#"{"models":{}}"#.to_string()));
        let (base, seen, handle) = spawn_mock_server(routes).await;

        let client = QuotaClient::new();
        let summary_url = format!("{}/summary", base);
        let models_url = format!("{}/models", base);
        let result = client
            .fetch_quota_with_endpoints(&[&summary_url], &[&models_url], "tok", None)
            .await;

        match result {
            QuotaFetchResult::NeedDisable { reason } => assert!(reason.contains("401")),
            other => panic!("expected NeedDisable(401), got {:?}", other),
        }
        let seen_paths = seen.lock().unwrap().clone();
        assert_eq!(seen_paths, vec!["/summary".to_string()]);
        handle.abort();
    }

    #[tokio::test]
    async fn fetch_quota_returns_validation_required_when_both_403() {
        let validation_body = serde_json::json!({
            "error": {
                "code": 403,
                "message": "Verify your account to continue.",
                "status": "PERMISSION_DENIED",
                "details": [
                    {
                        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                        "reason": "VALIDATION_REQUIRED",
                        "metadata": {
                            "validation_url": "https://accounts.google.com/v3/signin/continue?x=2"
                        }
                    }
                ]
            }
        })
        .to_string();

        let mut routes = std::collections::HashMap::new();
        routes.insert("/summary".to_string(), (403, validation_body.clone()));
        routes.insert("/models".to_string(), (403, validation_body));
        let (base, _seen, handle) = spawn_mock_server(routes).await;

        let client = QuotaClient::new();
        let summary_url = format!("{}/summary", base);
        let models_url = format!("{}/models", base);
        let result = client
            .fetch_quota_with_endpoints(&[&summary_url], &[&models_url], "tok", None)
            .await;

        match result {
            QuotaFetchResult::ValidationRequired {
                reason,
                validation_url,
            } => {
                assert_eq!(reason, "Verify your account to continue.");
                assert_eq!(
                    validation_url.as_deref(),
                    Some("https://accounts.google.com/v3/signin/continue?x=2")
                );
            }
            other => panic!("expected ValidationRequired, got {:?}", other),
        }
        handle.abort();
    }

    #[test]
    fn parses_aicode_remote_quota_summary_nested_groups() {
        let aicode_val = serde_json::json!({
            "summary": {
                "response": {
                    "groups": [
                        {
                            "displayName": "Gemini Models",
                            "description": "Models within this group: Gemini Neon",
                            "buckets": [
                                {
                                    "bucketId": "gemini-weekly",
                                    "displayName": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "resetTime": "2026-12-27T00:47:12Z",
                                    "remainingFraction": 0.92
                                },
                                {
                                    "bucketId": "gemini-5h",
                                    "displayName": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "resetTime": "2026-12-21T10:48:33Z",
                                    "remainingFraction": 0.68
                                }
                            ]
                        },
                        {
                            "displayName": "Claude and GPT models",
                            "description": "Models within this group: Claude Opus 5.5",
                            "buckets": [
                                {
                                    "bucketId": "3p-weekly",
                                    "displayName": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "resetTime": "2026-12-22T10:50:35Z",
                                    "remainingFraction": 0.81
                                },
                                {
                                    "bucketId": "3p-5h",
                                    "displayName": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remainingFraction": 1.0
                                }
                            ]
                        }
                    ]
                }
            }
        });

        let parsed = QuotaClient::parse_quota_summary(&aicode_val);
        let groups = parsed
            .quota_groups
            .expect("quota_groups should parse from summary.response.groups");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].display_name.as_deref(), Some("Gemini Models"));
        assert_eq!(groups[0].buckets.len(), 2);
        assert!((parsed.gemini_percentage.unwrap() - 68.0).abs() < 0.5);
        assert!((parsed.claude_percentage.unwrap() - 81.0).abs() < 0.5);
    }

    #[test]
    fn classifies_consumer_personal_raw_tiers() {
        assert!(QuotaClient::is_consumer_personal_raw_tier("g1-pro-tier"));
        assert!(QuotaClient::is_consumer_personal_raw_tier("g1-ultra-tier"));
        assert!(QuotaClient::is_consumer_personal_raw_tier("free-tier"));
        assert!(!QuotaClient::is_consumer_personal_raw_tier(
            "gcp_enterprise_tier"
        ));
        assert!(!QuotaClient::is_consumer_personal_raw_tier(
            "enterprise-tier"
        ));
        assert!(!QuotaClient::is_consumer_personal_raw_tier("paygo-tier"));
        assert!(!QuotaClient::is_consumer_personal_raw_tier(""));
    }

    #[tokio::test]
    async fn fetch_quota_falls_back_to_aicode_summary_on_ccpa_403() {
        let validation_body = serde_json::json!({
            "error": {
                "code": 403,
                "message": "Verify your account to continue.",
                "status": "PERMISSION_DENIED",
                "details": [
                    {
                        "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                        "reason": "VALIDATION_REQUIRED",
                        "metadata": {
                            "validation_url": "https://accounts.google.com/v3/signin/continue"
                        }
                    }
                ]
            }
        })
        .to_string();
        let aicode_body = serde_json::json!({
            "summary": {
                "response": {
                    "groups": [
                        {
                            "displayName": "Gemini Models",
                            "buckets": [
                                { "bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.7 },
                                { "bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 0.9 }
                            ]
                        },
                        {
                            "displayName": "Claude and GPT models",
                            "buckets": [
                                { "bucketId": "3p-5h", "window": "5h", "remainingFraction": 1.0 },
                                { "bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.8 }
                            ]
                        }
                    ]
                }
            }
        })
        .to_string();
        let models_body = serde_json::json!({
            "models": {
                "claude-sonnet-5-5-medium": { "quotaInfo": { "remainingFraction": 1.0 } },
                "gemini-4-neon-high": { "quotaInfo": { "remainingFraction": 0.7 } }
            }
        })
        .to_string();

        let mut routes = std::collections::HashMap::new();
        routes.insert("/ccpa_summary".to_string(), (403, validation_body));
        routes.insert("/aicode_summary".to_string(), (200, aicode_body));
        routes.insert("/models".to_string(), (200, models_body));
        let (base, seen, handle) = spawn_mock_server(routes).await;

        let client = QuotaClient::new();
        let ccpa_url = format!("{}/ccpa_summary", base);
        let aicode_url = format!("{}/aicode_summary", base);
        let models_url = format!("{}/models", base);
        let result = client
            .fetch_quota_with_all_endpoints(
                &[&ccpa_url],
                &[&aicode_url],
                &[&models_url],
                "tok",
                None,
            )
            .await;

        match result {
            QuotaFetchResult::Success(summary) => {
                let groups = summary
                    .quota_groups
                    .expect("should parse aicode nested groups");
                assert_eq!(groups.len(), 2);
                assert_eq!(summary.models.len(), 2);
                assert!((summary.gemini_percentage.unwrap() - 70.0).abs() < 0.5);
                assert!((summary.claude_percentage.unwrap() - 80.0).abs() < 0.5);
            }
            other => panic!("expected Success, got {:?}", other),
        }
        let seen_paths = seen.lock().unwrap().clone();
        assert!(seen_paths.contains(&"/ccpa_summary".to_string()));
        assert!(seen_paths.contains(&"/aicode_summary".to_string()));
        assert!(seen_paths.contains(&"/models".to_string()));
        handle.abort();
    }

    #[tokio::test]
    async fn fetch_project_and_tier_falls_back_to_aicode_fetch_licenses() {
        let load_body = serde_json::json!({
            "allowedTiers": [{ "id": "standard-tier" }],
            "ineligibleTiers": [{ "reasonCode": "GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT" }]
        })
        .to_string();
        let licenses_body = serde_json::json!({
            "licenses": [
                { "userTier": "g1-pro-tier", "tierDisplayName": "Google AI Pro" }
            ]
        })
        .to_string();

        let mut routes = std::collections::HashMap::new();
        routes.insert("/load".to_string(), (200, load_body));
        routes.insert("/licenses".to_string(), (200, licenses_body));
        let (base, seen, handle) = spawn_mock_server(routes).await;

        let client = QuotaClient::new();
        let load_url = format!("{}/load", base);
        let lic_url = format!("{}/licenses", base);
        let (pid, norm_tier, raw_tier) = client
            .fetch_project_and_tier_with_endpoints(&[&load_url], &[&lic_url], "tok")
            .await;

        assert_eq!(pid, None);
        assert_eq!(norm_tier.as_deref(), Some("PRO"));
        assert_eq!(raw_tier.as_deref(), Some("g1-pro-tier"));
        let seen_paths = seen.lock().unwrap().clone();
        assert!(seen_paths.contains(&"/load".to_string()));
        assert!(seen_paths.contains(&"/licenses".to_string()));
        handle.abort();
    }

    #[test]
    fn normalize_subscription_tier_handles_workspace_team_tiers() {
        assert_eq!(
            QuotaClient::normalize_subscription_tier("ws-gemini-teams-standard-tier"),
            "TEAMS STANDARD"
        );
        assert_eq!(
            QuotaClient::normalize_subscription_tier("ws-gemini-teams-premium-tier"),
            "TEAMS PREMIUM"
        );
        assert_eq!(
            QuotaClient::normalize_subscription_tier("ws-"),
            "ENTERPRISE"
        );
        assert_eq!(
            QuotaClient::normalize_subscription_tier("ENTERPRISE"),
            "ENTERPRISE"
        );
        assert_eq!(
            QuotaClient::normalize_subscription_tier("g1-pro-tier"),
            "PRO"
        );
        assert_eq!(
            QuotaClient::normalize_subscription_tier("g1-ultra-tier"),
            "ULTRA"
        );
    }

    #[test]
    fn extract_load_code_assist_fields_honors_is_workspace_user() {
        let val = serde_json::json!({
            "cloudaicompanionProject": "corp-ws-proj",
            "isWorkspaceUser": true,
            "currentTier": { "id": "gsuite-tier" }
        });
        let (pid, raw_tier) = QuotaClient::extract_load_code_assist_fields(&val);
        assert_eq!(pid.as_deref(), Some("corp-ws-proj"));
        assert_eq!(raw_tier.as_deref(), Some("ENTERPRISE"));
        assert_eq!(
            QuotaClient::normalize_subscription_tier(raw_tier.as_deref().unwrap()),
            "ENTERPRISE"
        );
    }

    #[tokio::test]
    async fn fetch_project_and_tier_retries_with_consumer_track_for_unbound_884() {
        use std::sync::{Arc, Mutex};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind listener");
        let addr = listener.local_addr().unwrap();
        let seen_headers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_headers);
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let seen = Arc::clone(&seen_clone);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let Ok(n) = socket.read(&mut buf).await else {
                        return;
                    };
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let has_consumer_header = req
                        .to_ascii_lowercase()
                        .contains("x-aicode-account-track: consumer");
                    seen.lock().unwrap().push(if has_consumer_header {
                        "consumer".to_string()
                    } else {
                        "plain".to_string()
                    });
                    let body = if has_consumer_header {
                        serde_json::json!({
                            "cloudaicompanionProject": "aicode-consumers",
                            "paidTier": { "id": "g1-pro-tier" }
                        })
                    } else {
                        serde_json::json!({
                            "allowedTiers": [{ "id": "standard-tier" }],
                            "ineligibleTiers": [{ "reasonCode": "GOOGLE_TOS_NOT_SUPPORTED_BY_CLIENT" }]
                        })
                    }
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        let client = QuotaClient::new();
        let load_url = format!("http://{}/load", addr);
        let (pid, norm_tier, raw_tier) = client
            .fetch_project_and_tier_with_endpoints(&[&load_url], &[], "tok")
            .await;

        assert_eq!(pid.as_deref(), Some("aicode-consumers"));
        assert_eq!(norm_tier.as_deref(), Some("PRO"));
        assert_eq!(raw_tier.as_deref(), Some("g1-pro-tier"));
        assert_eq!(
            seen_headers.lock().unwrap().clone(),
            vec!["plain", "consumer"]
        );
        handle.abort();
    }
}
