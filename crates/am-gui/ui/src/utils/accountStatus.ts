import type { BackendAccount, QuotaSummary } from '../api';

export type AccountTier = 'ULTRA' | 'ENTERPRISE' | 'PRO' | 'PLUS' | 'FREE';

/**
 * 订阅等级判定：
 * 1. 服务端显式返回 enterprise / gcp_ 时判为 ENTERPRISE
 * 2. 服务端明确的个人订阅等级（ultra/helium、plus、pro/premium/advanced）优先于客户端启发式
 * 3. 仅在缺少 rawTier 时按 GCP/Vertex 客户端标识兜底判为 ENTERPRISE
 * 4. 无有效标识时兜底返回 FREE（绝不按模型列表或用户标签猜测）
 */
export function getAccountTier(account: {
  quota?: QuotaSummary | null;
  token?: { is_gcp_tos?: boolean; oauth_client_key?: string } | null;
}): AccountTier {
  const rawTier = account.quota?.subscription_tier?.trim().toLowerCase();
  const clientKey = account.token?.oauth_client_key?.trim().toLowerCase();
  const isEnterpriseClient = Boolean(
    account.token?.is_gcp_tos !== false &&
      clientKey &&
      (clientKey === 'antigravity_gcp' ||
        clientKey.includes('gcp') ||
        clientKey.includes('vertex'))
  );
  const quotaRawTier = account.quota?.raw_tier?.trim().toLowerCase() ?? '';
  const hasPlus = Boolean(
    rawTier?.includes('plus') ||
      ((!rawTier || rawTier === 'free') && quotaRawTier.includes('plus'))
  );

  if (rawTier?.includes('enterprise') || rawTier?.startsWith('gcp_')) {
    return 'ENTERPRISE';
  }
  if (rawTier?.includes('teams') || quotaRawTier.startsWith('ws-')) {
    return 'ENTERPRISE';
  }
  if (rawTier?.includes('ultra') || rawTier?.includes('helium')) return 'ULTRA';
  if (hasPlus) return 'PLUS';
  if (
    rawTier?.includes('pro') ||
    rawTier?.includes('premium') ||
    rawTier?.includes('advanced')
  ) {
    return 'PRO';
  }
  if (!rawTier && isEnterpriseClient) {
    return 'ENTERPRISE';
  }
  if (!rawTier) return 'FREE';
  if (rawTier.includes('free') || rawTier.includes('starter')) return 'FREE';

  return 'FREE';
}

export function tierSortWeight(tier: string): number {
  const t = tier.toUpperCase();
  if (t === 'ENTERPRISE') return 4;
  if (t === 'ULTRA') return 3;
  if (t === 'PRO') return 2;
  if (t === 'PLUS') return 1.5;
  return 1;
}

export type AccountChannelStatus = 'dual' | 'unified' | 'legacy' | 'enterprise';

/**
 * 基于脱敏 token 元数据判定账号的 OAuth 通道形态（绝不接触明文凭据）：
 * - enterprise: 企业 / GCP 客户端
 * - dual: 同邮箱同时具备新旧双通道（含 Unified 兼容通道）
 * - unified: Unified(884) 通道（适配 2.40+）
 * - legacy: 仅旧版 10710 个人通道（2.40+ 约 1h 可能退登，可引导补授权）
 */
export function getAccountChannelStatus(account: {
  token?: {
    is_gcp_tos?: boolean;
    oauth_client_key?: string;
    channel_keys?: string[];
    unified_compatible?: boolean;
  } | null;
}): AccountChannelStatus {
  const clientKey = (account.token?.oauth_client_key || '').trim().toLowerCase();
  const keys = (account.token?.channel_keys || [])
    .map((k) => k.trim().toLowerCase())
    .filter(Boolean);
  const allKeys = Array.from(new Set([clientKey, ...keys].filter(Boolean)));
  const isUnifiedKey = (k: string) =>
    k === 'antigravity_unified' ||
    k === 'antigravity_gcp' ||
    k.includes('unified') ||
    k.includes('gcp') ||
    k.includes('vertex');
  const hasUnified = allKeys.some(isUnifiedKey) || Boolean(account.token?.unified_compatible);
  const hasLegacy = allKeys.some((k) => k === 'antigravity' || k === 'antigravity_enterprise');
  const isEnterprise =
    account.token?.is_gcp_tos !== false &&
    (clientKey === 'antigravity_gcp' ||
      clientKey.includes('gcp') ||
      clientKey.includes('vertex'));

  if (isEnterprise) return 'enterprise';
  if (hasUnified && hasLegacy) return 'dual';
  if (hasUnified) return 'unified';
  return 'legacy';
}

/** 验证锁是否仍在有效窗口内；0 / 缺失表示无明确截止时间。 */
export function isValidationBlockActive(
  account: Pick<BackendAccount, 'validation_blocked' | 'validation_blocked_until'>,
  nowSeconds: number = Math.floor(Date.now() / 1000)
): boolean {
  if (!account.validation_blocked) return false;
  const until = account.validation_blocked_until;
  return until === undefined || until === null || until === 0 || until > nowSeconds;
}

/**
 * 账号是否触发上游风控/封禁/403 受限（用于仪表盘区分「封禁」与「禁用」）。
 */
export function isAccountRestricted(
  account: Pick<
    BackendAccount,
    | 'banned'
    | 'validation_blocked'
    | 'validation_blocked_until'
    | 'quota'
    | 'proxy_disabled'
    | 'proxy_disabled_reason'
  >
): boolean {
  const reason = (account.proxy_disabled_reason ?? '').toLowerCase();
  return Boolean(
    account.banned ||
      isValidationBlockActive(account) ||
      account.quota?.is_forbidden ||
      (account.proxy_disabled &&
        (reason.startsWith('forbidden (403)') ||
          reason.includes('403 forbidden') ||
          reason.startsWith('banned:')))
  );
}

/**
 * 账号在账号管理页是否属于「异常」筛选范畴：
 * 涵盖 disabled（如 invalid_grant 刷新失效/账号已禁用）、banned、有效窗口内的 validation_blocked、
 * quota.is_forbidden，以及 403/banned 导致的 proxy_disabled；普通手动禁用反代开关不计入异常。
 */
export function isAccountAbnormal(
  account: Pick<
    BackendAccount,
    | 'disabled'
    | 'banned'
    | 'validation_blocked'
    | 'validation_blocked_until'
    | 'quota'
    | 'proxy_disabled'
    | 'proxy_disabled_reason'
  >
): boolean {
  return Boolean(account.disabled || isAccountRestricted(account));
}

/** 账号是否处于健康可用状态（非异常、未停用）。 */
export function isAccountHealthy(account: BackendAccount): boolean {
  return !isAccountAbnormal(account);
}

const RATE_LIMIT_HINTS = [
  'resource_exhausted',
  'too many requests',
  '429',
  'rate limit',
  'rate-limited',
  'risk control',
  'risk-controlled',
  '风控',
  '冻结',
  'frozen',
];

const OAUTH_HINTS = [
  'unauthorized_client',
  'invalid_client',
  'invalid_grant',
  'oauth client',
  'not authorized',
];

export function getValidationBlockedLabelKey(
  reason?: string | null
): 'status_risk_controlled' | 'status_oauth_reauth_required' | 'status_validation_required' {
  const normalized = (reason || '').toLowerCase();
  if (RATE_LIMIT_HINTS.some((hint) => normalized.includes(hint))) {
    return 'status_risk_controlled';
  }
  if (OAUTH_HINTS.some((hint) => normalized.includes(hint))) {
    return 'status_oauth_reauth_required';
  }
  return 'status_validation_required';
}

export function isLocationUnsupportedReason(reason?: string | null): boolean {
  const lower = (reason ?? '').toLowerCase();
  return (
    lower.includes('user location is not supported') ||
    lower.includes('location not supported') ||
    lower.includes('location is not supported') ||
    lower.includes('location not allowed') ||
    lower.includes('unsupported_location')
  );
}
