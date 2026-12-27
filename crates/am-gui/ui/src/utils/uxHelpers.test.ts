import {
  detectOsPlatform,
  filterReserveCandidates,
  getVisibleAccountTierTabs,
  isBridgeDailyReady,
  resolveEffectivePoolPreference,
  resolvePoolCardStatus,
} from './uxHelpers.ts';

function eq<T>(actual: T, expected: T, label: string): void {
  if (actual !== expected) {
    throw new Error(`${label}: expected ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`);
  }
}

function deepEq<T>(actual: T, expected: T, label: string): void {
  const a = JSON.stringify(actual);
  const b = JSON.stringify(expected);
  if (a !== b) {
    throw new Error(`${label}: expected ${b}, got ${a}`);
  }
}

// filterReserveCandidates: 按 id 或忽略大小写的邮箱排除当前正在使用的账号
{
  const list = [
    { id: 'a1', email: 'One@Example.com' },
    { id: 'a2', email: 'two@example.com' },
    { id: 'a3', email: 'THREE@EXAMPLE.COM' },
  ];
  deepEq(
    filterReserveCandidates(list, 'a1', 'one@example.com').map((x) => x.id),
    ['a2', 'a3'],
    'exclude by id/email'
  );
  deepEq(
    filterReserveCandidates(list, null, 'three@example.com').map((x) => x.id),
    ['a1', 'a2'],
    'exclude by email case-insensitively'
  );
  deepEq(
    filterReserveCandidates(list, null, null).map((x) => x.id),
    ['a1', 'a2', 'a3'],
    'no active account keeps all'
  );
  deepEq(filterReserveCandidates([], 'a1', 'one@example.com'), [], 'empty list');
}

// getVisibleAccountTierTabs: 隐藏 0 值档位，但始终保留 all 与当前激活 Tab
{
  const zero = { all: 0, plus: 0, pro: 0, ultra: 0, enterprise: 0, free: 0, warning: 0 };
  deepEq(getVisibleAccountTierTabs(zero, 'all'), ['all'], 'zero counts all filter');
  deepEq(getVisibleAccountTierTabs(zero, 'warning'), ['all', 'warning'], 'keep active zero tab');

  const mixed = { all: 4, plus: 0, pro: 3, ultra: 1, enterprise: 0, free: 0, warning: 1 };
  deepEq(getVisibleAccountTierTabs(mixed, 'all'), ['all', 'pro', 'ultra', 'warning'], 'mixed counts');
  deepEq(
    getVisibleAccountTierTabs(mixed, 'free'),
    ['all', 'pro', 'ultra', 'free', 'warning'],
    'keep active free tab'
  );
}

// resolveEffectivePoolPreference: 隐藏 Claude 配额时收敛为 Gemini
{
  eq(resolveEffectivePoolPreference('balanced', false), 'balanced', 'balanced kept');
  eq(resolveEffectivePoolPreference('claude', false), 'claude', 'claude kept');
  eq(resolveEffectivePoolPreference('gemini', false), 'gemini', 'gemini kept');
  eq(resolveEffectivePoolPreference('balanced', true), 'gemini', 'balanced -> gemini');
  eq(resolveEffectivePoolPreference('claude', true), 'gemini', 'claude -> gemini');
  eq(resolveEffectivePoolPreference('gemini', true), 'gemini', 'gemini stays gemini');
}

// resolvePoolCardStatus: 无配额数据绝不误报为配额充足
{
  eq(resolvePoolCardStatus(null, 0), 'empty', 'null pct -> empty');
  eq(resolvePoolCardStatus(Number.NaN, 0), 'empty', 'NaN pct -> empty');
  eq(resolvePoolCardStatus(80, 0), 'healthy', '80% -> healthy');
  eq(resolvePoolCardStatus(80, 1), 'warning', 'low count -> warning');
  eq(resolvePoolCardStatus(0, 2), 'warning', '0% low -> warning');
}

// isBridgeDailyReady: 全部 4 条件均需满足
{
  const ready = { hasWorkspace: true, running: true, tunnelReady: true, grantCount: 1 };
  eq(isBridgeDailyReady(ready), true, 'all ready');
  eq(isBridgeDailyReady({ ...ready, hasWorkspace: false }), false, 'missing workspace');
  eq(isBridgeDailyReady({ ...ready, running: false }), false, 'not running');
  eq(isBridgeDailyReady({ ...ready, tunnelReady: false }), false, 'no tunnel');
  eq(isBridgeDailyReady({ ...ready, grantCount: 0 }), false, 'no grants');
}

// detectOsPlatform: 区分 Windows / macOS / Linux，避免 Windows 显示 macOS 文案
{
  eq(
    detectOsPlatform('Mozilla/5.0 (Windows NT 10.0; Win64; x64)', 'Win32'),
    'windows',
    'windows ua'
  );
  eq(
    detectOsPlatform('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)', 'MacIntel'),
    'mac',
    'mac ua'
  );
  eq(detectOsPlatform('Mozilla/5.0 (X11; Linux x86_64)', 'Linux x86_64'), 'linux', 'linux ua');
  eq(detectOsPlatform('', ''), 'windows', 'default fallback');
}
