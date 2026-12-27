export type AccountsFilterNav = 'all' | 'warning';
export type StatsViewNav = 'overview' | 'ops' | 'model' | 'project' | 'ledger';
export type SettingsSectionNav = 'general' | 'quota' | 'client' | 'data';
export type PoolPreference = 'balanced' | 'claude' | 'gemini';

export interface PageNavIntent {
  tab: 'dashboard' | 'accounts' | 'stats' | 'bridge' | 'settings';
  accountsFilter?: AccountsFilterNav;
  openAddAccount?: boolean;
  statsView?: StatsViewNav;
  settingsSection?: SettingsSectionNav;
  nonce: number;
}

export type AccountTierCountKey =
  | 'all'
  | 'plus'
  | 'pro'
  | 'ultra'
  | 'enterprise'
  | 'free'
  | 'warning';

/**
 * 过滤掉当前客户端正在使用的账号，避免“备用账号”里出现当前号自己让自己切换。
 */
export function filterReserveCandidates<T extends { id: string; email: string }>(
  candidates: T[],
  activeId?: string | null,
  activeEmail?: string | null
): T[] {
  const normId = (activeId ?? '').trim();
  const normEmail = (activeEmail ?? '').trim().toLowerCase();
  if (!normId && !normEmail) return candidates;
  return candidates.filter((item) => {
    if (normId && item.id === normId) return false;
    if (normEmail && item.email.trim().toLowerCase() === normEmail) return false;
    return true;
  });
}

/**
 * 自动隐藏数量为 0 的订阅筛选 Tab，但始终保留“全部”以及当前已激活的 Tab。
 */
export function getVisibleAccountTierTabs(
  counts: Record<AccountTierCountKey, number>,
  activeFilter: string
): AccountTierCountKey[] {
  const order: AccountTierCountKey[] = [
    'all',
    'plus',
    'pro',
    'ultra',
    'enterprise',
    'free',
    'warning',
  ];
  return order.filter((key) => {
    if (key === 'all') return true;
    if (activeFilter === key) return true;
    return (counts[key] ?? 0) > 0;
  });
}

/**
 * 隐藏 Claude 配额时，模型池偏好自动收敛为 Gemini。
 */
export function resolveEffectivePoolPreference(
  pref: PoolPreference,
  hideClaudeQuota: boolean
): PoolPreference {
  if (hideClaudeQuota) return 'gemini';
  return pref;
}

/**
 * 解析配额池 KPI 卡片状态：无数据（null）绝不误报为配额充足。
 */
export function resolvePoolCardStatus(
  pct: number | null,
  lowCount: number
): 'empty' | 'warning' | 'healthy' {
  if (pct === null || !Number.isFinite(pct)) return 'empty';
  if (lowCount > 0) return 'warning';
  return 'healthy';
}

/**
 * 桥接 3 步均完成且存在已授权客户端后，进入日常运行态（折叠教程，优先展示记录/快照）。
 */
export function isBridgeDailyReady(state: {
  hasWorkspace: boolean;
  running: boolean;
  tunnelReady: boolean;
  grantCount: number;
}): boolean {
  return (
    Boolean(state.hasWorkspace) &&
    Boolean(state.running) &&
    Boolean(state.tunnelReady) &&
    state.grantCount > 0
  );
}

/**
 * 识别当前操作系统平台，用于展示平台匹配的托盘与快捷键文案（避免 Windows 出现 macOS 字样）。
 */
export function detectOsPlatform(
  userAgent?: string,
  platform?: string
): 'mac' | 'windows' | 'linux' {
  const ua = (userAgent ?? '').toLowerCase();
  const plat = (platform ?? '').toLowerCase();
  if (plat.includes('win') || ua.includes('windows')) return 'windows';
  if (plat.includes('mac') || ua.includes('macintosh') || ua.includes('mac os')) return 'mac';
  if (plat.includes('linux') || ua.includes('linux')) return 'linux';
  return 'windows';
}
