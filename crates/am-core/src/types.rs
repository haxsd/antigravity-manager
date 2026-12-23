use serde::{Deserialize, Serialize, Serializer};

fn serialize_priority<S: Serializer>(val: &Option<i32>, s: S) -> Result<S::Ok, S::Error> {
    let p = match val {
        Some(v) if *v >= 1 && *v <= 100 => *v as u8,
        Some(v) if *v > 100 => 100u8,
        _ => 50u8,
    };
    s.serialize_u8(p)
}

fn serialize_i64_or_zero<S: Serializer>(val: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_i64(val.unwrap_or(0))
}

fn serialize_expires_in<S: Serializer>(val: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_i64(val.unwrap_or(3600))
}

fn serialize_token_type<S: Serializer>(val: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    let t = val.as_deref().filter(|v| !v.is_empty()).unwrap_or("Bearer");
    s.serialize_str(t)
}

fn serialize_bool_or_false<S: Serializer>(val: &Option<bool>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_bool(val.unwrap_or(false))
}

fn serialize_string_or_empty<S: Serializer>(val: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(val.as_deref().unwrap_or(""))
}

fn serialize_f64_or_zero<S: Serializer>(val: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(val.unwrap_or(0.0))
}

fn serialize_f64_as_i32<S: Serializer>(val: &f64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_i32(val.round().clamp(0.0, 100.0) as i32)
}

/// 按 OAuth 通道存储的凭证快照（用于同一邮箱兼容新旧客户端通道）
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChannelTokenInfo {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default, serialize_with = "serialize_expires_in")]
    pub expires_in: Option<i64>,
    #[serde(default, serialize_with = "serialize_token_type")]
    pub token_type: Option<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub expiry_timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, serialize_with = "serialize_bool_or_false")]
    pub is_gcp_tos: Option<bool>,
}

/// OAuth 令牌信息
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TokenInfo {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default, serialize_with = "serialize_expires_in")]
    pub expires_in: Option<i64>,
    #[serde(default, serialize_with = "serialize_token_type")]
    pub token_type: Option<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub expiry_timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_key: Option<String>,
    #[serde(default, serialize_with = "serialize_bool_or_false")]
    pub is_gcp_tos: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_tokens: Option<std::collections::HashMap<String, ChannelTokenInfo>>,
}

impl TokenInfo {
    /// 将误标为 `antigravity_gcp` / `is_gcp_tos = true` 的消费级 Unified 账号（project_id == "aicode-consumers"）
    /// 归一化为 `antigravity_unified` / `is_gcp_tos = false`；保留真实企业 GCP 项目与独立通道凭证。
    pub fn normalize_consumer_unified_client(&mut self) -> bool {
        let is_consumer = self
            .project_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|p| p == "aicode-consumers");
        if !is_consumer {
            return false;
        }
        let mut changed = false;
        if self.oauth_client_key.as_deref() == Some("antigravity_gcp") {
            self.oauth_client_key = Some("antigravity_unified".to_string());
            changed = true;
        }
        if self.is_gcp_tos == Some(true)
            && self.oauth_client_key.as_deref() == Some("antigravity_unified")
        {
            self.is_gcp_tos = Some(false);
            changed = true;
        }
        if let Some(ref mut channels) = self.channel_tokens {
            let move_gcp_slot = channels
                .get("antigravity_gcp")
                .is_some_and(|c| c.refresh_token == self.refresh_token);
            if move_gcp_slot {
                if let Some(mut slot) = channels.remove("antigravity_gcp") {
                    slot.is_gcp_tos = Some(false);
                    channels
                        .entry("antigravity_unified".to_string())
                        .or_insert(slot);
                    changed = true;
                }
            }
            if let Some(unified_slot) = channels.get_mut("antigravity_unified") {
                if unified_slot.is_gcp_tos == Some(true)
                    && unified_slot.refresh_token == self.refresh_token
                {
                    unified_slot.is_gcp_tos = Some(false);
                    changed = true;
                }
            }
        }
        changed
    }

    /// 汇总主令牌与双通道中已存在的 OAuth 通道 key（去重并按字母序排序）
    pub fn normalized_channel_keys(&self) -> Vec<String> {
        let mut keys = std::collections::BTreeSet::new();
        if let Some(key) = self
            .oauth_client_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            keys.insert(key.to_ascii_lowercase());
        }
        if let Some(ref channels) = self.channel_tokens {
            for key in channels.keys() {
                let trimmed = key.trim();
                if !trimmed.is_empty() {
                    keys.insert(trimmed.to_ascii_lowercase());
                }
            }
        }
        keys.into_iter().collect()
    }

    /// 账号是否兼容 Antigravity 2.40+ Unified 槽位（避免 1h 续期 unauthorized_client 退登）
    pub fn is_unified_compatible(&self) -> bool {
        let is_unified_key = |key: &str| {
            let k = key.trim().to_ascii_lowercase();
            k == crate::auth::BUILTIN_UNIFIED_CLIENT_KEY
                || k == crate::auth::BUILTIN_GCP_CLIENT_KEY
                || k.contains("unified")
                || k.contains("gcp")
                || k.contains("vertex")
        };
        if self.oauth_client_key.as_deref().is_some_and(is_unified_key) {
            return true;
        }
        if self
            .channel_tokens
            .as_ref()
            .is_some_and(|m| m.keys().any(|k| is_unified_key(k)))
        {
            return true;
        }
        if let Some(id_token) = self.id_token.as_deref() {
            use base64::{engine::general_purpose, Engine as _};
            if let Some(payload) = id_token.trim().split('.').nth(1) {
                let decoded = general_purpose::URL_SAFE_NO_PAD
                    .decode(payload.trim_end_matches('='))
                    .or_else(|_| general_purpose::URL_SAFE.decode(payload))
                    .or_else(|_| general_purpose::STANDARD_NO_PAD.decode(payload))
                    .or_else(|_| general_purpose::STANDARD.decode(payload));
                if let Ok(bytes) = decoded {
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        if val
                            .get("azp")
                            .and_then(|v| v.as_str())
                            .is_some_and(|azp| azp == crate::auth::GCP_CLIENT_ID)
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

/// 账号实体 (存储在 ~/.antigravity_tools/accounts/<id>.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, serialize_with = "serialize_priority")]
    pub priority: Option<i32>,
    pub token: TokenInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_profile: Option<DeviceProfile>,
    #[serde(default)]
    pub quota: Option<QuotaSummary>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_at: Option<i64>,
    #[serde(default)]
    pub banned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_code: Option<String>,
    #[serde(default)]
    pub proxy_disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_disabled_at: Option<i64>,
    #[serde(default)]
    pub manual_proxy_disabled: bool,
    #[serde(default)]
    pub validation_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_blocked_until: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ban_appeal_url: Option<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub created_at: Option<i64>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub last_used: Option<i64>,
}

impl Account {
    /// 账号本身是否受限不可用（不包含旧版反代网关的 `proxy_disabled` 调度标记）
    pub fn is_restricted(&self) -> bool {
        self.disabled
            || self.banned
            || self.validation_blocked
            || self
                .quota
                .as_ref()
                .and_then(|q| q.is_forbidden)
                .unwrap_or(false)
    }

    pub fn restriction_reason(&self) -> Option<String> {
        if self.banned {
            return Some(
                self.banned_reason
                    .clone()
                    .unwrap_or_else(|| "Banned (TOS Violation)".to_string()),
            );
        }
        if let Some(quota) = &self.quota {
            if quota.is_forbidden.unwrap_or(false) {
                return Some(
                    quota
                        .forbidden_reason
                        .clone()
                        .unwrap_or_else(|| "Forbidden (403)".to_string()),
                );
            }
        }
        if self.validation_blocked {
            return Some("Validation Blocked".to_string());
        }
        if self.disabled {
            return Some(
                self.disabled_reason
                    .clone()
                    .unwrap_or_else(|| "Disabled".to_string()),
            );
        }
        None
    }
}

/// 脱敏令牌视图：仅暴露非凭据元数据，**绝不包含** `access_token` / `refresh_token` / `id_token`
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TokenView {
    /// 是否已保存 refresh token（前端只用来判断可否静默刷新/导出，不接触明文）
    #[serde(default)]
    pub has_refresh_token: bool,
    #[serde(default, serialize_with = "serialize_expires_in")]
    pub expires_in: Option<i64>,
    #[serde(default, serialize_with = "serialize_token_type")]
    pub token_type: Option<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub expiry_timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_client_key: Option<String>,
    #[serde(default, serialize_with = "serialize_bool_or_false")]
    pub is_gcp_tos: Option<bool>,
    #[serde(default)]
    pub channel_keys: Vec<String>,
    #[serde(default)]
    pub unified_compatible: bool,
}

impl From<&TokenInfo> for TokenView {
    fn from(token: &TokenInfo) -> Self {
        Self {
            has_refresh_token: !token.refresh_token.trim().is_empty(),
            expires_in: token.expires_in,
            token_type: token.token_type.clone(),
            expiry_timestamp: token.expiry_timestamp,
            project_id: token.project_id.clone(),
            oauth_client_key: token.oauth_client_key.clone(),
            is_gcp_tos: token.is_gcp_tos,
            channel_keys: token.normalized_channel_keys(),
            unified_compatible: token.is_unified_compatible(),
        }
    }
}

/// 前端渲染用的脱敏账号视图（Tauri 命令统一返回该结构，避免长期凭据泄露到 WebView）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountView {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, serialize_with = "serialize_priority")]
    pub priority: Option<i32>,
    pub token: TokenView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_profile: Option<DeviceProfile>,
    #[serde(default)]
    pub quota: Option<QuotaSummary>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_at: Option<i64>,
    #[serde(default)]
    pub banned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banned_code: Option<String>,
    #[serde(default)]
    pub proxy_disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_disabled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_disabled_at: Option<i64>,
    #[serde(default)]
    pub manual_proxy_disabled: bool,
    #[serde(default)]
    pub validation_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_blocked_until: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ban_appeal_url: Option<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub created_at: Option<i64>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub last_used: Option<i64>,
}

impl From<Account> for AccountView {
    fn from(account: Account) -> Self {
        Self::from_account_ref(&account)
    }
}

impl From<&Account> for AccountView {
    fn from(account: &Account) -> Self {
        Self::from_account_ref(account)
    }
}

impl AccountView {
    fn from_account_ref(account: &Account) -> Self {
        Self {
            id: account.id.clone(),
            email: account.email.clone(),
            name: account.name.clone(),
            priority: account.priority,
            token: TokenView::from(&account.token),
            device_profile: account.device_profile.clone(),
            quota: account.quota.clone(),
            tags: account.tags.clone(),
            disabled: account.disabled,
            disabled_reason: account.disabled_reason.clone(),
            disabled_at: account.disabled_at,
            banned: account.banned,
            banned_reason: account.banned_reason.clone(),
            banned_at: account.banned_at,
            banned_code: account.banned_code.clone(),
            proxy_disabled: account.proxy_disabled,
            proxy_disabled_reason: account.proxy_disabled_reason.clone(),
            proxy_disabled_at: account.proxy_disabled_at,
            manual_proxy_disabled: account.manual_proxy_disabled,
            validation_blocked: account.validation_blocked,
            validation_blocked_until: account.validation_blocked_until,
            validation_url: account.validation_url.clone(),
            ban_appeal_url: account.ban_appeal_url.clone(),
            created_at: account.created_at,
            last_used: account.last_used,
        }
    }
}

/// 账号索引摘要 (存储在 accounts.json)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountSummary {
    pub id: String,
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
    #[serde(default)]
    pub disabled: bool,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub created_at: Option<i64>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuotaBucket {
    #[serde(
        default,
        alias = "bucketId",
        serialize_with = "serialize_string_or_empty"
    )]
    pub bucket_id: Option<String>,
    #[serde(default, serialize_with = "serialize_string_or_empty")]
    pub window: Option<String>,
    #[serde(
        default,
        alias = "remainingFraction",
        serialize_with = "serialize_f64_or_zero"
    )]
    pub remaining_fraction: Option<f64>,
    #[serde(
        default,
        alias = "resetTime",
        serialize_with = "serialize_string_or_empty"
    )]
    pub reset_time: Option<String>,
    #[serde(default, alias = "observedAt", skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<i64>,
    #[serde(
        default,
        alias = "displayName",
        skip_serializing_if = "Option::is_none"
    )]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuotaGroup {
    #[serde(
        default,
        alias = "displayName",
        serialize_with = "serialize_string_or_empty"
    )]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub buckets: Vec<QuotaBucket>,
}

/// 配额明细 (完全兼容主分支 accounts.json 与历史格式)
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct QuotaSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gemini_percentage: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_percentage: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_tier: Option<String>,
    #[serde(default, serialize_with = "serialize_bool_or_false")]
    pub is_forbidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forbidden_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_groups: Option<Vec<QuotaGroup>>,
    #[serde(default)]
    pub models: Vec<ModelQuota>,
    #[serde(default, serialize_with = "serialize_i64_or_zero")]
    pub last_updated: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_forwarding_rules: Option<serde_json::Value>,
}

impl QuotaSummary {
    /// 计算或推导 Gemini 额度百分比 (0.0 .. 100.0)
    pub fn calculate_gemini_percentage(&self) -> Option<f64> {
        if let Some(p) = self.gemini_percentage {
            return Some(p);
        }

        // 优先从 quota_groups 中提取（若同时存在 5h 与 weekly 桶，取真实可用瓶颈最小值）
        if let Some(groups) = &self.quota_groups {
            for group in groups {
                let name = group.display_name.as_deref().unwrap_or("").to_lowercase();
                let desc = group.description.as_deref().unwrap_or("").to_lowercase();
                if (name.contains("gemini") || desc.contains("gemini")) && !name.contains("argon") {
                    let b5 = group
                        .buckets
                        .iter()
                        .find(|b| b.window.as_deref() == Some("5h"))
                        .and_then(|b| b.remaining_fraction);
                    let bw = group
                        .buckets
                        .iter()
                        .find(|b| b.window.as_deref() == Some("weekly"))
                        .and_then(|b| b.remaining_fraction);
                    let eff = match (b5, bw) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    };
                    if let Some(rf) = eff {
                        return Some((rf * 100.0).clamp(0.0, 100.0));
                    }
                }
            }
        }

        // 降级从 models 中推导
        let gemini_models: Vec<&ModelQuota> = self
            .models
            .iter()
            .filter(|m| m.name.to_lowercase().contains("gemini"))
            .collect();
        if !gemini_models.is_empty() {
            let avg = gemini_models.iter().map(|m| m.percentage).sum::<f64>()
                / gemini_models.len() as f64;
            return Some(avg.clamp(0.0, 100.0));
        }

        None
    }

    /// 计算或推导 Claude 额度百分比 (0.0 .. 100.0)
    pub fn calculate_claude_percentage(&self) -> Option<f64> {
        if let Some(p) = self.claude_percentage {
            return Some(p);
        }

        // 优先从 quota_groups 中提取（若同时存在 5h 与 weekly 桶，取真实可用瓶颈最小值）
        if let Some(groups) = &self.quota_groups {
            for group in groups {
                let name = group.display_name.as_deref().unwrap_or("").to_lowercase();
                let desc = group.description.as_deref().unwrap_or("").to_lowercase();
                if name.contains("claude")
                    || desc.contains("claude")
                    || name.contains("3p")
                    || desc.contains("3p")
                {
                    let b5 = group
                        .buckets
                        .iter()
                        .find(|b| b.window.as_deref() == Some("5h"))
                        .and_then(|b| b.remaining_fraction);
                    let bw = group
                        .buckets
                        .iter()
                        .find(|b| b.window.as_deref() == Some("weekly"))
                        .and_then(|b| b.remaining_fraction);
                    let eff = match (b5, bw) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (Some(a), None) => Some(a),
                        (None, Some(b)) => Some(b),
                        (None, None) => None,
                    };
                    if let Some(rf) = eff {
                        return Some((rf * 100.0).clamp(0.0, 100.0));
                    }
                }
            }
        }

        // 降级从 models 中推导
        let claude_models: Vec<&ModelQuota> = self
            .models
            .iter()
            .filter(|m| m.name.to_lowercase().contains("claude"))
            .collect();
        if !claude_models.is_empty() {
            let avg = claude_models.iter().map(|m| m.percentage).sum::<f64>()
                / claude_models.len() as f64;
            return Some(avg.clamp(0.0, 100.0));
        }

        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelQuota {
    #[serde(default)]
    pub name: String,
    #[serde(default, serialize_with = "serialize_f64_as_i32")]
    pub percentage: f64,
    #[serde(default, serialize_with = "serialize_string_or_empty")]
    pub reset_time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

/// 设备指纹特征隔离
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub machine_id: String,
    pub mac_machine_id: String,
    pub dev_device_id: String,
    pub sqm_id: String,
}

/// 多宿主当前激活状态汇总
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ActiveHostStatus {
    pub app_account: Option<String>,
    pub app_running: bool,
    #[serde(default)]
    pub app_version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_account() -> Account {
        Account {
            id: "acc-1".to_string(),
            email: "user@example.com".to_string(),
            name: None,
            priority: None,
            token: TokenInfo::default(),
            device_profile: None,
            quota: None,
            tags: Vec::new(),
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
    fn account_view_never_serializes_long_lived_credentials() {
        let mut acc = sample_account();
        acc.token = TokenInfo {
            access_token: "ya29.ACCESS-SECRET".to_string(),
            refresh_token: "1//REFRESH-SECRET".to_string(),
            id_token: Some("ID-SECRET".to_string()),
            ..Default::default()
        };

        let json = serde_json::to_string(&AccountView::from(&acc)).unwrap();
        assert!(
            !json.contains("ACCESS-SECRET"),
            "access token leaked: {json}"
        );
        assert!(
            !json.contains("REFRESH-SECRET"),
            "refresh token leaked: {json}"
        );
        assert!(!json.contains("ID-SECRET"), "id token leaked: {json}");
        // 只允许布尔信号字段，不允许任何长期凭据字段名
        assert!(
            !json.contains("\"refresh_token\""),
            "refresh_token field leaked: {json}"
        );
        assert!(
            !json.contains("\"access_token\""),
            "access_token field leaked: {json}"
        );
        assert!(
            !json.contains("\"id_token\""),
            "id_token field leaked: {json}"
        );

        let view: AccountView = serde_json::from_str(&json).unwrap();
        assert!(view.token.has_refresh_token);
        assert_eq!(view.email, acc.email);
    }

    #[test]
    fn account_view_marks_missing_refresh_token() {
        let acc = sample_account();
        let view = AccountView::from(acc);
        assert!(!view.token.has_refresh_token);
    }

    #[test]
    fn proxy_disabled_alone_does_not_restrict_account() {
        let mut acc = sample_account();
        acc.proxy_disabled = true;
        acc.proxy_disabled_reason = Some("批量禁用".to_string());
        assert!(!acc.is_restricted());
        assert!(acc.restriction_reason().is_none());
    }

    #[test]
    fn real_account_restrictions_are_detected() {
        let mut banned = sample_account();
        banned.banned = true;
        assert!(banned.is_restricted());
        assert!(banned.restriction_reason().is_some());

        let mut forbidden = sample_account();
        forbidden.quota = Some(QuotaSummary {
            is_forbidden: Some(true),
            forbidden_reason: Some("403".to_string()),
            ..Default::default()
        });
        assert!(forbidden.is_restricted());
        assert_eq!(forbidden.restriction_reason().as_deref(), Some("403"));

        let mut validation = sample_account();
        validation.validation_blocked = true;
        assert!(validation.is_restricted());
        assert_eq!(
            validation.restriction_reason().as_deref(),
            Some("Validation Blocked")
        );

        let mut disabled = sample_account();
        disabled.disabled = true;
        disabled.disabled_reason = Some("invalid_grant".to_string());
        assert!(disabled.is_restricted());
        assert_eq!(
            disabled.restriction_reason().as_deref(),
            Some("invalid_grant")
        );
    }

    #[test]
    fn normalize_consumer_unified_client_heals_misclassified_884_and_preserves_other_grants() {
        let mut channels = std::collections::HashMap::new();
        channels.insert(
            "antigravity_gcp".to_string(),
            ChannelTokenInfo {
                access_token: "at-unified".to_string(),
                refresh_token: "rt-unified".to_string(),
                is_gcp_tos: Some(true),
                ..Default::default()
            },
        );
        channels.insert(
            "antigravity".to_string(),
            ChannelTokenInfo {
                access_token: "at-legacy".to_string(),
                refresh_token: "rt-legacy".to_string(),
                is_gcp_tos: Some(false),
                ..Default::default()
            },
        );
        let mut consumer = TokenInfo {
            access_token: "at-unified".to_string(),
            refresh_token: "rt-unified".to_string(),
            project_id: Some("aicode-consumers".to_string()),
            oauth_client_key: Some("antigravity_gcp".to_string()),
            is_gcp_tos: Some(true),
            channel_tokens: Some(channels),
            ..Default::default()
        };
        assert!(consumer.normalize_consumer_unified_client());
        assert_eq!(
            consumer.oauth_client_key.as_deref(),
            Some("antigravity_unified")
        );
        assert_eq!(consumer.is_gcp_tos, Some(false));
        let ch = consumer.channel_tokens.as_ref().unwrap();
        assert!(!ch.contains_key("antigravity_gcp"));
        assert_eq!(
            ch.get("antigravity_unified").and_then(|c| c.is_gcp_tos),
            Some(false)
        );
        assert!(ch.contains_key("antigravity"));

        // 真实企业 GCP 项目不应被误伤
        let mut enterprise = TokenInfo {
            project_id: Some("my-corp-prod-123".to_string()),
            oauth_client_key: Some("antigravity_gcp".to_string()),
            is_gcp_tos: Some(true),
            ..Default::default()
        };
        assert!(!enterprise.normalize_consumer_unified_client());
        assert_eq!(
            enterprise.oauth_client_key.as_deref(),
            Some("antigravity_gcp")
        );
        assert_eq!(enterprise.is_gcp_tos, Some(true));
    }

    #[test]
    fn token_view_exposes_channel_metadata_without_leaking_secrets() {
        let mut channels = std::collections::HashMap::new();
        channels.insert(
            "antigravity_unified".to_string(),
            ChannelTokenInfo {
                access_token: "ya29.CHANNEL-SECRET".to_string(),
                refresh_token: "1//CHANNEL-RT-SECRET".to_string(),
                id_token: Some("CHANNEL-ID-SECRET".to_string()),
                ..Default::default()
            },
        );
        let token = TokenInfo {
            access_token: "ya29.MAIN-SECRET".to_string(),
            refresh_token: "1//MAIN-RT-SECRET".to_string(),
            oauth_client_key: Some("antigravity".to_string()),
            channel_tokens: Some(channels),
            ..Default::default()
        };
        let view = TokenView::from(&token);
        assert_eq!(
            view.channel_keys,
            vec!["antigravity", "antigravity_unified"]
        );
        assert!(view.unified_compatible);
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("CHANNEL-SECRET"));
        assert!(!json.contains("MAIN-SECRET"));
        assert!(!json.contains("MAIN-RT-SECRET"));
        assert!(!json.contains("CHANNEL-RT-SECRET"));
        assert!(!json.contains("CHANNEL-ID-SECRET"));

        // 向后兼容旧 JSON（缺少新字段时默认空/false）
        let legacy: TokenView = serde_json::from_str(r#"{"has_refresh_token":true}"#).unwrap();
        assert!(legacy.channel_keys.is_empty());
        assert!(!legacy.unified_compatible);
    }
}
