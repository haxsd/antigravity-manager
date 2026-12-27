import React, { useState, useEffect, useCallback, useRef } from 'react';
import {
  Sparkles,
  RefreshCw,
  CheckCircle2,
  ChevronDown,
  Zap,
  ShieldCheck,
  AlertTriangle,
  Users,
  History,
  ArrowRight,
  Plus,
} from 'lucide-react';
import * as DropdownMenu from '@radix-ui/react-dropdown-menu';
import { api, HostTarget, BackendAccount, OpsAnalyticsReport } from '../api';
import { tUi } from '../i18n/ui';
import { extractAccountPoolQuota, useHideClaudeQuota } from '../utils/quota';
import {
  readStoredDashboardHost,
  readStoredDashboardPickStrategy,
  readStoredDashboardPoolPreference,
  saveDashboardPickStrategy,
  saveDashboardPoolPreference,
  hydrateUiStateFromConfig,
} from '../utils/uiState';
import {
  getAccountTier,
  isAccountAbnormal,
  isAccountRestricted,
  tierSortWeight,
} from '../utils/accountStatus';
import {
  filterReserveCandidates,
  resolveEffectivePoolPreference,
  resolvePoolCardStatus,
  type PageNavIntent,
} from '../utils/uxHelpers';

interface DashboardProps {
  lang: string;
  onNavigate?: (intent: Omit<PageNavIntent, 'nonce'>) => void;
}

interface HostAccountItem {
  id: string;
  email: string;
  name: string;
  tag: string;
  claude: number | null;
  gemini: number | null;
  active: boolean;
}

type PickStrategy = 'max-quota' | 'expiring-soon' | 'tier-first' | 'least-used' | 'custom-order';
type PoolPreference = 'balanced' | 'claude' | 'gemini';

interface CandidateAccount {
  id: string;
  email: string;
  name: string;
  tier: string;
  claude: number | null;
  gemini: number | null;
  reset: string | null;
  resetTs: number | null;
  lastUsed: number;
  orderIndex: number;
  restricted: boolean;
  status: 'healthy' | 'warning';
}

function tierRank(tier: string): number {
  return tierSortWeight(tier);
}

function resolveSubscriptionTier(acc: BackendAccount): string {
  return getAccountTier(acc);
}

export const Dashboard: React.FC<DashboardProps> = ({ lang, onNavigate }) => {
  const [hideClaudeQuota] = useHideClaudeQuota();
  // 1. 快捷切号状态（自动记忆选号策略与模型池偏好）
  const initialStoredHostRef = useRef<HostTarget | null>(readStoredDashboardHost());
  const initialStoredStrategyRef = useRef<PickStrategy | null>(readStoredDashboardPickStrategy());
  const initialStoredPoolRef = useRef<PoolPreference | null>(readStoredDashboardPoolPreference());
  const touchedRef = useRef({ host: false, strategy: false, pool: false });

  const [selectedHost, setSelectedHost] = useState<HostTarget>(
    () => initialStoredHostRef.current ?? 'app'
  );
  const [pickStrategy, setPickStrategy] = useState<PickStrategy>(
    () => initialStoredStrategyRef.current ?? 'max-quota'
  );
  const [recommendStrategy, setRecommendStrategy] = useState<PoolPreference>(
    () => initialStoredPoolRef.current ?? 'balanced'
  );

  const handleSelectPickStrategy = useCallback((strategy: PickStrategy) => {
    touchedRef.current.strategy = true;
    setPickStrategy(strategy);
    saveDashboardPickStrategy(strategy);
  }, []);

  const handleSelectPoolPreference = useCallback((pool: PoolPreference) => {
    touchedRef.current.pool = true;
    setRecommendStrategy(pool);
    saveDashboardPoolPreference(pool);
  }, []);

  useEffect(() => {
    void hydrateUiStateFromConfig().then((hydrated) => {
      if (!hydrated) return;
      if (!initialStoredHostRef.current && !touchedRef.current.host && hydrated.dashboardHost) {
        setSelectedHost(hydrated.dashboardHost);
      }
      if (
        !initialStoredStrategyRef.current &&
        !touchedRef.current.strategy &&
        hydrated.dashboardPickStrategy
      ) {
        setPickStrategy(hydrated.dashboardPickStrategy);
      }
      if (
        !initialStoredPoolRef.current &&
        !touchedRef.current.pool &&
        hydrated.dashboardPoolPreference
      ) {
        setRecommendStrategy(hydrated.dashboardPoolPreference);
      }
    });
  }, []);

  const [isRefreshing, setIsRefreshing] = useState(false);
  const [justSwitched, setJustSwitched] = useState(false);
  const [accountsLoaded, setAccountsLoaded] = useState(false);

  const [activeRawAccount, setActiveRawAccount] = useState<BackendAccount | null>(null);
  const [hostsStatus, setHostsStatus] = useState<{ app_running: boolean }>({ app_running: false });
  const [autoSwitchCfg, setAutoSwitchCfg] = useState<{ enabled: boolean; threshold: number }>({
    enabled: false,
    threshold: 5,
  });

  const [, setRawAccounts] = useState<BackendAccount[]>([]);

  const [hostAccounts, setHostAccounts] = useState<Record<HostTarget, HostAccountItem>>(() => ({
    app: {
      id: '',
      email: tUi(lang, 'dash_syncing'),
      name: tUi(lang, 'dash_not_linked'),
      tag: tUi(lang, 'dash_not_linked'),
      claude: null,
      gemini: null,
      active: false,
    },
  }));

  const [availableAccounts, setAvailableAccounts] = useState<CandidateAccount[]>([]);

  // 全局配额池与账号阵列计数
  const [poolStats, setPoolStats] = useState({
    claudePct: null as number | null,
    geminiPct: null as number | null,
    claudeReadyCount: 0,
    claudeLowCount: 0,
    geminiReadyCount: 0,
    geminiLowCount: 0,
    availableCount: 0,
    healthyCount: 0,
    totalCount: 0,
    warningCount: 0,
    bannedCount: 0,
    disabledCount: 0,
  });

  // 运维切号与配额账本摘要
  const [opsReport, setOpsReport] = useState<OpsAnalyticsReport | null>(null);
  const [switchNotice, setSwitchNotice] = useState<{
    type: 'info' | 'success' | 'error';
    message: string;
  } | null>(null);

  const formatResetCountdown = (raw: string): string => {
    if (!raw || !raw.includes('T')) return raw;
    const ts = Date.parse(raw);
    if (Number.isNaN(ts)) return raw;
    const diffMs = ts - Date.now();
    if (diffMs <= 0) return tUi(lang, 'dash_ready');
    const totalMins = Math.floor(diffMs / 60000);
    const days = Math.floor(totalMins / 1440);
    const hrs = Math.floor((totalMins % 1440) / 60);
    const mins = totalMins % 60;
    if (days > 0) return tUi(lang, 'dash_reset_days_hrs', { days, hrs });
    if (hrs > 0) return tUi(lang, 'dash_reset_hrs_mins', { hrs, mins });
    return tUi(lang, 'dash_reset_mins', { mins });
  };

  // 加载全量数据
  const loadDashboardData = useCallback(async () => {
    try {
      const [ops, hosts, accounts] = await Promise.all([
        api.getOpsAnalytics().catch(() => null),
        api.getActiveHosts().catch(() => null),
        api.getAccounts().catch(() => null),
      ]);
      if (ops) {
        setOpsReport(ops);
      }
      if (hosts) {
        setHostsStatus({ app_running: Boolean(hosts.app_running) });
      }

      if (accounts && accounts.length > 0) {
        setRawAccounts(accounts);

        const candidates: CandidateAccount[] = accounts.map((acc, idx) => {
          const claude =
            typeof acc.quota?.claude_percentage === 'number' ? acc.quota.claude_percentage : null;
          const gemini =
            typeof acc.quota?.gemini_percentage === 'number' ? acc.quota.gemini_percentage : null;
          let reset: string | null = null;
          let resetTs: number | null = null;
          const nowMs = Date.now();
          if (acc.quota?.quota_groups) {
            for (const g of acc.quota.quota_groups) {
              for (const b of g.buckets || []) {
                if (b.reset_time) {
                  const ts = Date.parse(b.reset_time);
                  if (!Number.isNaN(ts) && ts > nowMs && (resetTs === null || ts < resetTs)) {
                    resetTs = ts;
                    reset = b.reset_time;
                  }
                }
              }
            }
          }
          if (resetTs === null && acc.quota?.models) {
            const m = acc.quota.models.find((item) => item.reset_time);
            if (m?.reset_time) {
              reset = m.reset_time;
              const ts = Date.parse(m.reset_time);
              if (!Number.isNaN(ts) && ts > nowMs) resetTs = ts;
            }
          }
          const restricted = Boolean(acc.disabled || isAccountAbnormal(acc));
          const isWarn =
            restricted || (claude !== null && claude < 30) || (gemini !== null && gemini < 30);
          return {
            id: acc.id,
            email: acc.email,
            name: acc.name || acc.email.split('@')[0],
            tier: resolveSubscriptionTier(acc),
            claude: claude === null ? null : Math.round(claude),
            gemini: gemini === null ? null : Math.round(gemini),
            reset,
            resetTs,
            lastUsed: acc.last_used || 0,
            orderIndex: idx,
            restricted,
            status: isWarn ? 'warning' : 'healthy',
          };
        });

        candidates.sort((a, b) => {
          if (a.restricted !== b.restricted) return a.restricted ? 1 : -1;
          return (b.claude ?? -1) + (b.gemini ?? -1) - ((a.claude ?? -1) + (a.gemini ?? -1));
        });
        setAvailableAccounts(candidates);

        const resolveHostAcc = (targetAccIdOrEmail?: string | null): BackendAccount | undefined => {
          if (!targetAccIdOrEmail) return undefined;
          const found = accounts.find(
            (a) => a.id === targetAccIdOrEmail || a.email.toLowerCase() === targetAccIdOrEmail.toLowerCase()
          );
          if (found) return found;
          return {
            id: targetAccIdOrEmail,
            email: targetAccIdOrEmail,
            token: { has_refresh_token: false },
            tags: [],
            disabled: false,
            banned: false,
          };
        };

        const appAcc = resolveHostAcc(hosts?.app_account ?? null);
        setActiveRawAccount(appAcc || null);

        const mapHostAcc = (acc?: BackendAccount): HostAccountItem => {
          if (!acc) {
            return {
              id: '',
              email: tUi(lang, 'mini_no_account'),
              name: tUi(lang, 'dash_not_linked'),
              tag: tUi(lang, 'dash_pending'),
              claude: null,
              gemini: null,
              active: false,
            };
          }
          const parsedG = extractAccountPoolQuota(acc, 'gemini');
          const parsedC = extractAccountPoolQuota(acc, 'claude');
          const claude = parsedC.hasData
            ? parsedC.effectivePct
            : typeof acc.quota?.claude_percentage === 'number'
              ? Math.round(acc.quota.claude_percentage)
              : null;
          const gemini = parsedG.hasData
            ? parsedG.effectivePct
            : typeof acc.quota?.gemini_percentage === 'number'
              ? Math.round(acc.quota.gemini_percentage)
              : null;
          const tierBadge = resolveSubscriptionTier(acc);

          const tag = acc.tags.length > 0 ? acc.tags.slice(0, 2).join(' · ') : tierBadge;
          return {
            id: acc.id,
            email: acc.email,
            name: acc.name || acc.email.split('@')[0],
            tag,
            claude,
            gemini,
            active: true,
          };
        };

        setHostAccounts({
          app: mapHostAcc(appAcc),
        });

        let sumClaude = 0;
        let sumGemini = 0;
        let claudeReady = 0;
        let claudeLow = 0;
        let geminiReady = 0;
        let geminiLow = 0;
        let healthy = 0;
        let warning = 0;
        let banned = 0;
        let disabled = 0;
        let claudeKnown = 0;
        let geminiKnown = 0;

        accounts.forEach((acc) => {
          if (isAccountRestricted(acc)) {
            banned++;
          } else if (acc.disabled) {
            disabled++;
          } else {
            const c =
              typeof acc.quota?.claude_percentage === 'number' ? acc.quota.claude_percentage : null;
            const g =
              typeof acc.quota?.gemini_percentage === 'number' ? acc.quota.gemini_percentage : null;
            if (c !== null) {
              claudeKnown++;
              sumClaude += c;
              if (c < 30) claudeLow++;
              else claudeReady++;
            }
            if (g !== null) {
              geminiKnown++;
              sumGemini += g;
              if (g < 30) geminiLow++;
              else geminiReady++;
            }
            if ((c !== null && c < 30) || (g !== null && g < 30)) warning++;
            else healthy++;
          }
        });

        const availableCount = healthy + warning;
        setPoolStats({
          claudePct: claudeKnown > 0 ? Number((sumClaude / claudeKnown).toFixed(1)) : null,
          geminiPct: geminiKnown > 0 ? Number((sumGemini / geminiKnown).toFixed(1)) : null,
          claudeReadyCount: claudeReady,
          claudeLowCount: claudeLow,
          geminiReadyCount: geminiReady,
          geminiLowCount: geminiLow,
          availableCount,
          healthyCount: healthy,
          totalCount: accounts.length,
          warningCount: warning,
          bannedCount: banned,
          disabledCount: disabled,
        });
      } else {
        setRawAccounts([]);
        setActiveRawAccount(null);
        setAvailableAccounts([]);
        setHostAccounts({
          app: {
            id: '',
            email: tUi(lang, 'mini_no_account'),
            name: tUi(lang, 'dash_not_linked'),
            tag: tUi(lang, 'dash_pending'),
            claude: null,
            gemini: null,
            active: false,
          },
        });
        setPoolStats({
          claudePct: null,
          geminiPct: null,
          claudeReadyCount: 0,
          claudeLowCount: 0,
          geminiReadyCount: 0,
          geminiLowCount: 0,
          availableCount: 0,
          healthyCount: 0,
          totalCount: 0,
          warningCount: 0,
          bannedCount: 0,
          disabledCount: 0,
        });
      }
    } catch (e) {
      console.warn('Dashboard load fallback:', e);
    } finally {
      setAccountsLoaded(true);
    }
  }, [lang]);

  useEffect(() => {
    loadDashboardData();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    if (typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window) {
      import('@tauri-apps/api/event').then(async ({ listen }) => {
        const off = await listen('tray://accounts-changed', () => {
          loadDashboardData();
        });
        if (disposed) {
          off();
          return;
        }
        const offSwitch = await listen<{ stage?: string }>('switch://progress', (event) => {
          const stage = String(event.payload?.stage || '');
          const key =
            stage === 'refreshing_token'
              ? 'switch_stage_refreshing'
              : stage === 'writing_credentials'
                ? 'switch_stage_writing'
                : stage === 'restarting_app'
                  ? 'switch_stage_restarting'
                  : stage === 'persisting_state'
                    ? 'switch_stage_persisting'
                    : null;
          if (key) {
            setSwitchNotice({ type: 'info', message: tUi(lang, key) });
          }
        });
        if (disposed) {
          offSwitch();
          return;
        }
        unlisten = () => {
          off();
          offSwitch();
        };
      });
    }
    api
      .getAppConfig()
      .then((cfg) => {
        if (disposed || !cfg) return;
        const rawS = (
          cfg.ui_state?.dashboard_pick_strategy ||
          cfg.auto_switch?.strategy ||
          'max-quota'
        ).toLowerCase();
        if (!touchedRef.current.strategy) {
          if (rawS === 'expiring-soon' || rawS === 'expiring_soon') setPickStrategy('expiring-soon');
          else if (rawS === 'tier-first' || rawS === 'tier_first') setPickStrategy('tier-first');
          else if (rawS === 'least-used' || rawS === 'least_used' || rawS === 'balanced')
            setPickStrategy('least-used');
          else if (
            rawS === 'custom-order' ||
            rawS === 'custom_order' ||
            rawS === 'custom' ||
            rawS === 'order'
          )
            setPickStrategy('custom-order');
          else setPickStrategy('max-quota');
        }

        const rawP = (
          cfg.ui_state?.dashboard_pool_preference ||
          cfg.auto_switch?.pool ||
          'balanced'
        ).toLowerCase();
        if (!touchedRef.current.pool) {
          if (rawP === 'claude' || rawP === 'gemini') setRecommendStrategy(rawP);
          else setRecommendStrategy('balanced');
        }

        if (cfg.auto_switch) {
          const rawThreshold = cfg.auto_switch.trigger_exhaustion_threshold;
          const pct =
            typeof rawThreshold === 'number' && Number.isFinite(rawThreshold) && rawThreshold > 0
              ? rawThreshold <= 1
                ? Math.round(rawThreshold * 100)
                : Math.round(rawThreshold)
              : 5;
          setAutoSwitchCfg({
            enabled: Boolean(cfg.auto_switch.enabled),
            threshold: Math.min(50, Math.max(1, pct)),
          });
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadDashboardData]);

  const currentHostAcc = hostAccounts[selectedHost];
  const effectivePoolPref = resolveEffectivePoolPreference(recommendStrategy, hideClaudeQuota);

  // 统一的 5 策略 + 模型池推荐排序（与后端 am-core pick_best_account 完全对齐）
  const getRecommendedAccounts = useCallback((): CandidateAccount[] => {
    const healthy = availableAccounts.filter((a) => !a.restricted);
    const pool = healthy.length > 0 ? healthy : availableAccounts;
    const bottleneckQuota = (a: CandidateAccount): number => {
      if (effectivePoolPref === 'claude') return a.claude ?? -1;
      if (effectivePoolPref === 'gemini') return a.gemini ?? -1;
      if (a.claude === null && a.gemini === null) return -1;
      if (a.claude === null) return a.gemini as number;
      if (a.gemini === null) return a.claude;
      return Math.min(a.claude, a.gemini);
    };
    const effQuota = (a: CandidateAccount): number => {
      if (effectivePoolPref === 'claude') return a.claude ?? -1;
      if (effectivePoolPref === 'gemini') return a.gemini ?? -1;
      if (a.claude === null && a.gemini === null) return -1;
      if (a.claude === null) return a.gemini as number;
      if (a.gemini === null) return a.claude;
      return (a.claude + a.gemini) / 2;
    };

    return [...pool].sort((a, b) => {
      const qa = effQuota(a);
      const qb = effQuota(b);
      const ba = bottleneckQuota(a);
      const bb = bottleneckQuota(b);
      if (pickStrategy === 'expiring-soon') {
        const aElig = qa >= 20 ? 1 : 0;
        const bElig = qb >= 20 ? 1 : 0;
        if (bElig !== aElig) return bElig - aElig;
        const ra = a.resetTs ?? Number.MAX_SAFE_INTEGER;
        const rb = b.resetTs ?? Number.MAX_SAFE_INTEGER;
        if (ra !== rb) return ra - rb;
        return qb - qa;
      }
      if (pickStrategy === 'tier-first') {
        const aAvail = ba > 0 ? 1 : 0;
        const bAvail = bb > 0 ? 1 : 0;
        if (bAvail !== aAvail) return bAvail - aAvail;
        const tr = tierRank(b.tier) - tierRank(a.tier);
        if (tr !== 0) return tr;
        if (qb !== qa) return qb - qa;
        return a.lastUsed - b.lastUsed;
      }
      if (pickStrategy === 'least-used') {
        const aAvail = ba > 0 ? 1 : 0;
        const bAvail = bb > 0 ? 1 : 0;
        if (bAvail !== aAvail) return bAvail - aAvail;
        if (a.lastUsed !== b.lastUsed) return a.lastUsed - b.lastUsed;
        return qb - qa;
      }
      if (pickStrategy === 'custom-order') {
        const aAvail = ba > 0 ? 1 : 0;
        const bAvail = bb > 0 ? 1 : 0;
        if (bAvail !== aAvail) return bAvail - aAvail;
        return a.orderIndex - b.orderIndex;
      }
      // max-quota
      if (qb !== qa) return qb - qa;
      const tr = tierRank(b.tier) - tierRank(a.tier);
      if (tr !== 0) return tr;
      return a.lastUsed - b.lastUsed;
    });
  }, [availableAccounts, pickStrategy, effectivePoolPref]);

  // 快捷切号（当前已绑定账号防误点重启）
  const handleSwitchAccount = async (email: string) => {
    if (email === currentHostAcc.email) {
      setSwitchNotice({ type: 'info', message: tUi(lang, 'dash_current_in_use') });
      setTimeout(() => setSwitchNotice(null), 1800);
      return;
    }
    const acc = availableAccounts.find((a) => a.email === email);
    if (!acc) return;

    setSwitchNotice({
      type: 'info',
      message: tUi(lang, 'switch_stage_refreshing'),
    });
    try {
      await api.switchAccount(acc.id || acc.email, selectedHost, false);
      setSwitchNotice(null);
      setJustSwitched(true);
      setTimeout(() => setJustSwitched(false), 2000);
      loadDashboardData();
    } catch (e: any) {
      setSwitchNotice({
        type: 'error',
        message: tUi(lang, 'switch_failed_prefix') + (e?.message || String(e)),
      });
      setTimeout(() => setSwitchNotice(null), 5000);
    }
  };

  // 智能选号（与当前策略和推荐 Top 1 完全一致）
  const handleSmartSelect = async () => {
    const ranked = filterReserveCandidates(
      getRecommendedAccounts(),
      activeRawAccount?.id,
      currentHostAcc.email
    );
    const topPick = ranked[0] || getRecommendedAccounts()[0];
    if (topPick && topPick.email !== currentHostAcc.email) {
      await handleSwitchAccount(topPick.email);
      return;
    }
    setSwitchNotice({
      type: 'info',
      message: tUi(lang, 'switch_stage_refreshing'),
    });
    try {
      const best = await api.smartPickAccount(selectedHost, pickStrategy, effectivePoolPref);
      if (best) {
        setSwitchNotice(null);
        setJustSwitched(true);
        setTimeout(() => setJustSwitched(false), 2000);
        await loadDashboardData();
      } else {
        setSwitchNotice({
          type: 'info',
          message: tUi(lang, 'dash_no_reserve_hint'),
        });
        setTimeout(() => setSwitchNotice(null), 2400);
      }
    } catch (e: any) {
      setSwitchNotice({
        type: 'error',
        message: tUi(lang, 'switch_failed_prefix') + (e?.message || String(e)),
      });
      setTimeout(() => setSwitchNotice(null), 5000);
    }
  };

  // 刷新当前宿主绑定账号的配额
  const handleRefresh = async () => {
    setIsRefreshing(true);
    try {
      if (currentHostAcc.id) {
        await api.refreshAccountQuota(currentHostAcc.id);
      } else {
        await api.refreshAllQuotas();
      }
      await loadDashboardData();
    } catch {
      // 降级
    } finally {
      setTimeout(() => setIsRefreshing(false), 800);
    }
  };

  const claudePoolPct = poolStats.claudePct;
  const geminiPoolPct = poolStats.geminiPct;
  const claudeCardStatus = resolvePoolCardStatus(claudePoolPct, poolStats.claudeLowCount);
  const geminiCardStatus = resolvePoolCardStatus(geminiPoolPct, poolStats.geminiLowCount);

  const activeGeminiQuota = extractAccountPoolQuota(activeRawAccount, 'gemini');
  const activeClaudeQuota = extractAccountPoolQuota(activeRawAccount, 'claude');

  const activePoolCards: {
    key: 'claude' | 'gemini';
    name: string;
    pct: number | null;
    effectivePct: number | null;
    fiveHour?: { percentage: number; resetText: string };
    sevenDay?: { percentage: number; resetText: string };
    barCls: string;
    textCls: string;
  }[] = [];

  if (!hideClaudeQuota && (activeClaudeQuota.hasData || currentHostAcc.claude !== null)) {
    activePoolCards.push({
      key: 'claude',
      name: 'Claude',
      pct: currentHostAcc.claude,
      effectivePct: activeClaudeQuota.hasData ? activeClaudeQuota.effectivePct : null,
      fiveHour: activeClaudeQuota.fiveHour,
      sevenDay: activeClaudeQuota.sevenDay,
      barCls: 'bg-purple-400',
      textCls: 'text-purple-300',
    });
  }
  activePoolCards.push({
    key: 'gemini',
    name: 'Gemini',
    pct: currentHostAcc.gemini,
    effectivePct: activeGeminiQuota.hasData ? activeGeminiQuota.effectivePct : null,
    fiveHour: activeGeminiQuota.fiveHour,
    sevenDay: activeGeminiQuota.sevenDay,
    barCls: 'bg-emerald-400',
    textCls: 'text-emerald-300',
  });

  const strategyLabel = (id: PickStrategy): string =>
    tUi(
      lang,
      id === 'expiring-soon'
        ? 'strategy_expiring_soon'
        : id === 'tier-first'
          ? 'strategy_tier_first'
          : id === 'least-used'
            ? 'strategy_least_used'
            : id === 'custom-order'
              ? 'strategy_custom_order'
              : 'strategy_max_quota'
    );

  const reserveCandidates = filterReserveCandidates(
    getRecommendedAccounts(),
    activeRawAccount?.id,
    currentHostAcc.email
  );
  const visibleReserve = reserveCandidates.slice(0, 6);

  const kpiCardClass =
    'p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:hover:border-blue-400/50 dark:hover:border-white/[0.14] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between cursor-pointer transition-colors hover:bg-slate-50/70 dark:hover:bg-white/[0.025] outline-none focus-visible:ring-2 focus-visible:ring-blue-500/40';

  return (
    <div className="w-full max-w-[1400px] mx-auto px-4 py-3 flex flex-col gap-3 select-none animate-in fade-in-30 duration-200">
      {switchNotice && (
        <div
          className={`fixed bottom-6 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full text-xs font-medium shadow-2xl backdrop-blur-xl flex items-center gap-2.5 animate-in fade-in slide-in-from-bottom-3 duration-250 pointer-events-none ${
            switchNotice.type === 'error'
              ? 'bg-rose-600/95 text-white border border-rose-400/30'
              : 'bg-zinc-900/90 text-white dark:bg-white/95 dark:text-zinc-900 border border-white/10'
          }`}
        >
          <span className="tracking-wide">{switchNotice.message}</span>
        </div>
      )}

      {/* 第一层：3 列可点击核心状态卡（隐藏 Claude 时自适应为 2 列） */}
      <div
        className={`grid grid-cols-1 gap-2.5 ${
          hideClaudeQuota ? 'sm:grid-cols-2' : 'sm:grid-cols-3'
        }`}
      >
        {/* 1. 账号概览 */}
        <div
          role="button"
          tabIndex={0}
          onClick={() => onNavigate?.({ tab: 'accounts' })}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              onNavigate?.({ tab: 'accounts' });
            }
          }}
          className={kpiCardClass}
        >
          <div className="flex items-center justify-between text-[10.5px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'dash_account_assets')}</span>
            <Users className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
          </div>
          <div className="my-1 flex items-baseline gap-2">
            <span className="text-xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {poolStats.totalCount}
              <span className="text-xs text-slate-400 dark:text-zinc-400 font-normal">
                {' '}
                {tUi(lang, 'dash_total_unit')}
              </span>
            </span>
            <span className="text-[10px] font-mono text-emerald-600/90 dark:text-emerald-400/90 font-medium">
              {poolStats.availableCount} {tUi(lang, 'dash_avail_short')}
            </span>
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between gap-1.5">
            <span className="truncate">
              {`${tUi(lang, 'dash_status_ok')} ${poolStats.healthyCount} · ${tUi(lang, 'dash_status_warn')} ${poolStats.warningCount} · ${tUi(lang, 'dash_status_ban')} ${poolStats.bannedCount} · ${tUi(lang, 'dash_status_off')} ${poolStats.disabledCount}`}
            </span>
            {poolStats.bannedCount + poolStats.warningCount > 0 && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onNavigate?.({ tab: 'accounts', accountsFilter: 'warning' });
                }}
                className="shrink-0 px-1.5 py-0.5 rounded-md bg-amber-500/15 text-amber-700 dark:text-amber-300 hover:bg-amber-500/25 font-sans font-semibold text-[9.5px] cursor-pointer transition-colors"
              >
                {tUi(lang, 'errors')}
              </button>
            )}
          </div>
        </div>

        {/* 2. Claude 平均余量（隐藏时自动折叠） */}
        {!hideClaudeQuota && (
          <div
            role="button"
            tabIndex={0}
            onClick={() => onNavigate?.({ tab: 'accounts' })}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                onNavigate?.({ tab: 'accounts' });
              }
            }}
            className={kpiCardClass}
          >
            <div className="flex items-center justify-between text-[10.5px] text-slate-500 dark:text-zinc-400 font-medium">
              <span className="flex items-center gap-1.5">
                <span className="w-1.5 h-1.5 rounded-full bg-violet-400/90" />
                {tUi(lang, 'dash_claude_pool')}
              </span>
              <Sparkles className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
            </div>
            <div className="my-1 flex items-baseline gap-1.5">
              {claudeCardStatus === 'empty' ? (
                <span className="text-xs font-medium text-slate-400 dark:text-zinc-500 truncate">
                  {tUi(lang, 'dash_pool_no_data')}
                </span>
              ) : (
                <>
                  <span className="text-xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                    {claudePoolPct}%
                  </span>
                  <span className="text-[10px] font-mono text-slate-500 dark:text-zinc-400 font-medium">
                    {poolStats.claudeReadyCount} {tUi(lang, 'dash_ready_pool')}
                  </span>
                </>
              )}
            </div>
            <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums">
              {claudeCardStatus === 'empty'
                ? '—'
                : claudeCardStatus === 'warning'
                  ? `${poolStats.claudeLowCount} ${tUi(lang, 'dash_warning_pool')}`
                  : tUi(lang, 'dash_full_quota')}
            </div>
          </div>
        )}

        {/* 3. Gemini 平均余量 */}
        <div
          role="button"
          tabIndex={0}
          onClick={() => onNavigate?.({ tab: 'accounts' })}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              onNavigate?.({ tab: 'accounts' });
            }
          }}
          className={kpiCardClass}
        >
          <div className="flex items-center justify-between text-[10.5px] text-slate-500 dark:text-zinc-400 font-medium">
            <span className="flex items-center gap-1.5">
              <span className="w-1.5 h-1.5 rounded-full bg-sky-400/90" />
              {tUi(lang, 'dash_gemini_pool')}
            </span>
            <ShieldCheck className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
          </div>
          <div className="my-1 flex items-baseline gap-1.5">
            {geminiCardStatus === 'empty' ? (
              <span className="text-xs font-medium text-slate-400 dark:text-zinc-500 truncate">
                {tUi(lang, 'dash_pool_no_data')}
              </span>
            ) : (
              <>
                <span className="text-xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                  {geminiPoolPct}%
                </span>
                <span className="text-[10px] font-mono text-slate-500 dark:text-zinc-400 font-medium">
                  {poolStats.geminiReadyCount} {tUi(lang, 'dash_ready_pool')}
                </span>
              </>
            )}
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums">
            {geminiCardStatus === 'empty'
              ? '—'
              : geminiCardStatus === 'warning'
                ? `${poolStats.geminiLowCount} ${tUi(lang, 'dash_warning_pool')}`
                : tUi(lang, 'dash_full_quota')}
          </div>
        </div>
      </div>

      {/* 0 账号新手引导态 */}
      {accountsLoaded && poolStats.totalCount === 0 ? (
        <section className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-8 shadow-xs flex flex-col items-center justify-center text-center gap-3">
          <div className="w-11 h-11 rounded-2xl bg-blue-500/10 text-blue-600 dark:text-blue-400 flex items-center justify-center">
            <Sparkles className="w-5 h-5" />
          </div>
          <div className="space-y-1 max-w-md">
            <h2 className="text-sm font-bold text-slate-900 dark:text-zinc-100">
              {tUi(lang, 'dash_empty_title')}
            </h2>
            <p className="text-xs leading-relaxed text-slate-500 dark:text-zinc-400">
              {tUi(lang, 'dash_empty_desc')}
            </p>
          </div>
          <button
            type="button"
            onClick={() => onNavigate?.({ tab: 'accounts', openAddAccount: true })}
            className="mt-1 px-4 py-2 rounded-xl bg-blue-600 hover:bg-blue-700 text-white text-xs font-semibold inline-flex items-center gap-1.5 shadow-xs cursor-pointer transition-colors"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>{tUi(lang, 'dash_empty_cta')}</span>
          </button>
        </section>
      ) : (
        <>
          {/* 第二层：7 + 5 核心指挥区 */}
          <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
            {/* 左卡 (7 cols)：当前客户端账号快捷切号中心 */}
            <section className="md:col-span-7 bg-gradient-to-br from-[#232734] via-[#1a1d27] to-[#141720] dark:from-[#07090e] dark:via-[#05070b] dark:to-[#030407] border border-slate-900/15 dark:border-white/[0.14] rounded-2xl p-4 flex flex-col justify-between gap-3 shadow-[inset_0_1px_0_rgba(255,255,255,0.10),0_14px_34px_-14px_rgba(15,23,42,0.28)] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.12),0_18px_40px_-14px_rgba(0,0,0,0.85)] relative overflow-hidden text-white">
              <div
                style={{
                  background:
                    'radial-gradient(circle at 100% 0%, rgba(16,185,129,0.13) 0%, rgba(16,185,129,0) 58%)',
                }}
                className="pointer-events-none absolute inset-0"
              />

              <div>
                {/* 头部 */}
                <div className="flex items-start justify-between gap-2 mb-3">
                  <div className="flex items-center gap-2 min-w-0">
                    <div className="w-7 h-7 rounded-lg bg-emerald-500/15 border border-emerald-400/25 text-emerald-300 flex items-center justify-center shrink-0">
                      <Zap className="w-3.5 h-3.5" />
                    </div>
                    <div className="min-w-0">
                      <h3 className="text-xs font-extrabold tracking-tight text-white">
                        {tUi(lang, 'dash_switch_center')}
                      </h3>
                      <p className="text-[10px] text-zinc-400 leading-snug">
                        {tUi(lang, 'dash_zero_proxy_desc')}
                      </p>
                    </div>
                  </div>

                  <div className="flex items-center gap-1.5 shrink-0 pt-0.5">
                    <button
                      onClick={handleSmartSelect}
                      className="px-2.5 py-1 text-[10px] font-semibold rounded-lg bg-emerald-500/15 hover:bg-emerald-500/25 border border-emerald-400/30 text-emerald-300 transition-colors flex items-center gap-1 cursor-pointer"
                    >
                      <Sparkles className="w-3 h-3" />
                      <span>{tUi(lang, 'dash_smart_pick')}</span>
                    </button>
                    <button
                      onClick={handleRefresh}
                      disabled={isRefreshing}
                      className="p-1.5 rounded-lg text-zinc-400 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
                      title={tUi(lang, 'refresh_quotas')}
                    >
                      <RefreshCw
                        className={`w-3.5 h-3.5 ${isRefreshing ? 'animate-spin text-emerald-400' : ''}`}
                      />
                    </button>
                  </div>
                </div>

                {/* 当前绑定账号 + 5h/7d 双池配额进度条 */}
                <div className="p-3 rounded-xl border border-white/10 bg-white/[0.04] flex flex-col sm:flex-row sm:items-center justify-between gap-3">
                  <div className="min-w-0 flex-1 flex flex-col gap-2.5">
                    <div className="flex items-center gap-1.5">
                      <span className="text-xs font-bold text-white truncate font-mono select-text">
                        {currentHostAcc.email}
                      </span>
                      <span
                        className={`px-1.5 py-0.5 text-[10px] font-semibold rounded border shrink-0 ${
                          currentHostAcc.tag === 'PRO' || currentHostAcc.tag.includes('PRO')
                            ? 'bg-blue-500/20 text-blue-300 border-blue-400/25'
                            : currentHostAcc.tag === 'ULTRA' || currentHostAcc.tag.includes('ULTRA')
                              ? 'bg-purple-500/20 text-purple-300 border-purple-400/25'
                              : currentHostAcc.tag === 'ENTERPRISE'
                                ? 'bg-amber-500/20 text-amber-300 border-amber-400/25'
                                : 'bg-zinc-700/30 text-zinc-300 border-zinc-600/30'
                        }`}
                      >
                        {currentHostAcc.tag}
                      </span>
                    </div>

                    <div
                      className={`grid ${
                        activePoolCards.length === 1 ? 'grid-cols-1' : 'grid-cols-1 sm:grid-cols-2'
                      } gap-2.5 text-[10px] font-mono`}
                    >
                      {activePoolCards.map((b) => {
                        const hasWindows = Boolean(b.fiveHour || b.sevenDay);
                        if (hasWindows) {
                          return (
                            <div key={b.key} className="flex flex-col gap-1.5 rounded-lg bg-black/20 px-2 py-1.5">
                              <div className="flex items-center justify-between">
                                <span className={`font-semibold ${b.textCls}`}>{b.name}</span>
                                <span className="font-bold text-white tabular-nums">
                                  {b.effectivePct !== null ? `${b.effectivePct}%` : '--'}
                                </span>
                              </div>
                              {b.fiveHour && (
                                <div className="flex items-center gap-1.5">
                                  <span className="w-5 text-[9px] text-zinc-400">5h</span>
                                  <div className="flex-1 h-1.5 rounded-full bg-white/10 overflow-hidden">
                                    <div
                                      style={{ width: `${Math.max(0, Math.min(100, b.fiveHour.percentage))}%` }}
                                      className={`h-full rounded-full ${
                                        b.fiveHour.percentage < 30 ? 'bg-amber-400' : b.barCls
                                      }`}
                                    />
                                  </div>
                                  <span className="text-[9.5px] font-bold text-white tabular-nums w-8 text-right">
                                    {b.fiveHour.percentage}%
                                  </span>
                                  <span className="text-[9px] text-zinc-400 w-12 text-right truncate">
                                    {b.fiveHour.resetText}
                                  </span>
                                </div>
                              )}
                              {b.sevenDay && (
                                <div className="flex items-center gap-1.5">
                                  <span className="w-5 text-[9px] text-zinc-400">7d</span>
                                  <div className="flex-1 h-1.5 rounded-full bg-white/10 overflow-hidden">
                                    <div
                                      style={{ width: `${Math.max(0, Math.min(100, b.sevenDay.percentage))}%` }}
                                      className={`h-full rounded-full ${
                                        b.sevenDay.percentage < 30 ? 'bg-amber-400' : b.barCls
                                      }`}
                                    />
                                  </div>
                                  <span className="text-[9.5px] font-bold text-white tabular-nums w-8 text-right">
                                    {b.sevenDay.percentage}%
                                  </span>
                                  <span className="text-[9px] text-zinc-400 w-12 text-right truncate">
                                    {b.sevenDay.resetText}
                                  </span>
                                </div>
                              )}
                            </div>
                          );
                        }
                        const clamped =
                          b.pct === null ? 0 : Math.max(0, Math.min(100, b.pct));
                        const barColor = b.pct !== null && b.pct < 30 ? 'bg-amber-400' : b.barCls;
                        return (
                          <div key={b.key} className="flex flex-col gap-1">
                            <div className="flex items-center justify-between">
                              <span className={`font-semibold ${b.textCls}`}>{b.name}</span>
                              <span className="font-bold text-white tabular-nums">
                                {b.pct === null
                                  ? tUi(lang, 'quota_pending_refresh')
                                  : `${b.pct}%`}
                              </span>
                            </div>
                            <div className="h-2 rounded-full bg-white/10 overflow-hidden">
                              <div
                                style={{ width: `${clamped}%` }}
                                className={`h-full rounded-full transition-all duration-300 ${barColor}`}
                              />
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>

                  {/* 快捷切换下拉 */}
                  <DropdownMenu.Root>
                    <DropdownMenu.Trigger asChild>
                      <button
                        type="button"
                        className="px-3 py-2 rounded-xl bg-white text-gray-950 hover:bg-zinc-200 active:scale-[0.98] text-[11px] font-bold inline-flex items-center justify-center gap-1.5 shadow-sm transition-all shrink-0 cursor-pointer self-start sm:self-center"
                      >
                        <span>
                          {justSwitched
                            ? tUi(lang, 'dash_switched_btn')
                            : tUi(lang, 'dash_switch_btn')}
                        </span>
                        <ChevronDown className="w-3.5 h-3.5 opacity-70" />
                      </button>
                    </DropdownMenu.Trigger>
                    <DropdownMenu.Portal>
                      <DropdownMenu.Content
                        align="end"
                        sideOffset={6}
                        collisionPadding={12}
                        className="mini-scroll w-64 p-1.5 bg-white dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-700/90 rounded-xl shadow-2xl z-[70] animate-in fade-in-0 zoom-in-95 duration-100 max-h-72 overflow-y-auto"
                      >
                        <div className="px-2.5 py-1 text-[10px] font-semibold text-gray-400">
                          {tUi(lang, 'dash_avail_accounts')}
                        </div>
                        {(availableAccounts.some((a) => !a.restricted)
                          ? availableAccounts.filter((a) => !a.restricted)
                          : availableAccounts
                        ).map((acc) => {
                          const isCurrent = acc.email === currentHostAcc.email;
                          return (
                            <DropdownMenu.Item
                              key={acc.email}
                              disabled={isCurrent}
                              onClick={() => {
                                if (!isCurrent) void handleSwitchAccount(acc.email);
                              }}
                              className={`p-2 rounded-lg text-[11px] flex items-center justify-between outline-none transition-colors ${
                                isCurrent
                                  ? 'bg-blue-50/80 text-blue-600 dark:bg-blue-500/10 dark:text-blue-400 font-semibold cursor-default'
                                  : 'cursor-pointer text-gray-700 dark:text-zinc-300 hover:bg-gray-100 dark:hover:bg-zinc-800/80'
                              }`}
                            >
                              <div className="min-w-0 flex-1">
                                <div className="flex items-center gap-1.5 min-w-0">
                                  <p className="truncate font-medium">{acc.email}</p>
                                  <span
                                    className={`px-1 py-[1px] text-[10px] font-bold rounded border shrink-0 leading-tight ${
                                      acc.tier === 'ULTRA'
                                        ? 'bg-purple-500/15 text-purple-600 dark:text-purple-300 border-purple-400/30'
                                        : acc.tier === 'PRO'
                                          ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300 border-blue-400/30'
                                          : acc.tier === 'ENTERPRISE'
                                            ? 'bg-amber-500/15 text-amber-600 dark:text-amber-300 border-amber-400/30'
                                            : 'bg-gray-500/10 text-gray-500 dark:text-zinc-400 border-gray-400/25'
                                    }`}
                                  >
                                    {acc.tier}
                                  </span>
                                </div>
                                <div className="flex items-center gap-2 text-[9.5px] opacity-75 mt-0.5 font-mono">
                                  {!hideClaudeQuota && (
                                    <span className="text-purple-500 font-semibold">
                                      C:{acc.claude === null ? '--' : `${acc.claude}%`}
                                    </span>
                                  )}
                                  <span className="text-blue-500 font-semibold">
                                    G:{acc.gemini === null ? '--' : `${acc.gemini}%`}
                                  </span>
                                  <span>
                                    {acc.reset
                                      ? formatResetCountdown(acc.reset)
                                      : tUi(lang, 'quota_pending_refresh')}
                                  </span>
                                </div>
                              </div>
                              {isCurrent && (
                                <span className="inline-flex items-center gap-1 text-[10px] text-blue-600 dark:text-blue-400 shrink-0 ml-2">
                                  <CheckCircle2 className="w-3.5 h-3.5" />
                                </span>
                              )}
                            </DropdownMenu.Item>
                          );
                        })}
                      </DropdownMenu.Content>
                    </DropdownMenu.Portal>
                  </DropdownMenu.Root>
                </div>
              </div>

              {/* 底部：真实运行与自动切号状态条 */}
              <div className="pt-2 border-t border-white/[0.08] flex flex-wrap items-center justify-between gap-2 text-[10px] text-zinc-400">
                <span className="inline-flex items-center gap-1.5">
                  <span
                    className={`w-1.5 h-1.5 rounded-full ${
                      hostsStatus.app_running
                        ? 'bg-emerald-400 shadow-[0_0_6px_rgba(52,211,153,0.7)]'
                        : 'bg-zinc-500'
                    }`}
                  />
                  <span>
                    {hostsStatus.app_running
                      ? tUi(lang, 'dash_client_running')
                      : tUi(lang, 'dash_client_idle')}
                  </span>
                </span>
                <button
                  type="button"
                  onClick={() => onNavigate?.({ tab: 'settings', settingsSection: 'quota' })}
                  className="inline-flex items-center gap-1 text-zinc-300 hover:text-white transition-colors cursor-pointer"
                >
                  <span>
                    {autoSwitchCfg.enabled
                      ? tUi(lang, 'dash_autoswitch_on', { pct: autoSwitchCfg.threshold })
                      : tUi(lang, 'dash_autoswitch_off')}
                  </span>
                  <ArrowRight className="w-3 h-3 opacity-70" />
                </button>
              </div>
            </section>

            {/* 右卡 (5 cols)：最近切号与限流 */}
            <section className="md:col-span-5 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 flex flex-col justify-between shadow-xs relative overflow-hidden">
              <div className="flex items-center justify-between gap-2 pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-bold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
                  <History className="w-3.5 h-3.5 text-blue-500" />
                  <span>{tUi(lang, 'dash_recent_switches')}</span>
                </span>
                <button
                  type="button"
                  onClick={() => onNavigate?.({ tab: 'stats', statsView: 'ops' })}
                  className="inline-flex items-center gap-1 text-[10px] font-medium text-blue-600 dark:text-blue-400 hover:underline cursor-pointer shrink-0"
                >
                  <span>{tUi(lang, 'dash_view_ops_ledger')}</span>
                  <ArrowRight className="w-3 h-3" />
                </button>
              </div>

              <div className="flex-1 flex flex-col justify-center py-2 min-h-[148px]">
                {opsReport && opsReport.recentSwitches.length > 0 ? (
                  <div className="flex flex-col gap-1.5">
                    {opsReport.recentSwitches.slice(0, 5).map((ev) => {
                      const ts = new Date(ev.tsMs);
                      const hh = String(ts.getHours()).padStart(2, '0');
                      const mm = String(ts.getMinutes()).padStart(2, '0');
                      const triggerLabel =
                        ev.trigger === 'auto_rate_limit'
                          ? tUi(lang, 'ops_trigger_rate_limit')
                          : ev.trigger === 'auto_quota'
                            ? tUi(lang, 'ops_trigger_quota')
                            : ev.trigger === 'smart'
                              ? tUi(lang, 'ops_trigger_smart')
                              : tUi(lang, 'ops_trigger_manual');
                      const badgeCls =
                        ev.trigger === 'auto_rate_limit'
                          ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                          : ev.trigger === 'auto_quota'
                            ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                            : ev.trigger === 'smart'
                              ? 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400'
                              : 'bg-blue-500/12 text-blue-600 dark:text-blue-400';
                      return (
                        <button
                          type="button"
                          key={ev.id}
                          onClick={() => onNavigate?.({ tab: 'stats', statsView: 'ops' })}
                          className="w-full text-left flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-xl bg-gray-50/90 dark:bg-white/[0.03] border border-gray-100/80 dark:border-white/[0.05] hover:border-blue-400/40 text-[10px] transition-colors cursor-pointer"
                        >
                          <div className="flex items-center gap-2 min-w-0 flex-1">
                            <span
                              className={`w-1.5 h-1.5 rounded-full shrink-0 ${
                                ev.success ? 'bg-emerald-500' : 'bg-rose-500'
                              }`}
                              title={
                                ev.success
                                  ? tUi(lang, 'ops_success')
                                  : ev.errorMessage || tUi(lang, 'ops_failed')
                              }
                            />
                            <span className="font-mono text-gray-400 dark:text-zinc-500 shrink-0 tabular-nums">
                              {hh}:{mm}
                            </span>
                            <span className="truncate text-gray-800 dark:text-zinc-200 font-medium">
                              {ev.fromEmail || '—'}
                              <ArrowRight className="w-2.5 h-2.5 inline mx-0.5 opacity-60" />
                              {ev.toEmail || '—'}
                            </span>
                          </div>
                          <div className="flex items-center gap-1.5 shrink-0">
                            <span className={`px-1.5 py-[1px] rounded text-[9px] font-semibold ${badgeCls}`}>
                              {triggerLabel}
                            </span>
                          </div>
                        </button>
                      );
                    })}
                  </div>
                ) : (
                  <div className="flex flex-col items-center justify-center py-8 text-center text-gray-400 dark:text-zinc-500">
                    <History className="w-6 h-6 opacity-40 mb-1.5" />
                    <span className="text-[11px]">{tUi(lang, 'dash_no_switches_yet')}</span>
                  </div>
                )}
              </div>

              <button
                type="button"
                onClick={() => onNavigate?.({ tab: 'stats', statsView: 'ops' })}
                className="grid grid-cols-2 gap-2 pt-2 border-t border-gray-100 dark:border-white/5 text-center cursor-pointer group"
              >
                <div className="py-1.5 rounded-lg bg-amber-500/[0.08] group-hover:bg-amber-500/[0.14] transition-colors">
                  <span className="text-[10px] text-gray-500 dark:text-zinc-400 block">
                    {tUi(lang, 'ops_auto_switches')}
                  </span>
                  <span className="text-xs font-bold font-mono text-amber-600 dark:text-amber-400 tabular-nums">
                    {opsReport?.autoSwitches ?? 0}
                  </span>
                </div>
                <div
                  className={`py-1.5 rounded-lg transition-colors ${
                    (opsReport?.rateLimitEvents ?? 0) > 0
                      ? 'bg-rose-500/[0.08] group-hover:bg-rose-500/[0.14]'
                      : 'bg-gray-100/80 dark:bg-white/[0.04] group-hover:bg-gray-100 dark:group-hover:bg-white/[0.07]'
                  }`}
                >
                  <span className="text-[10px] text-gray-500 dark:text-zinc-400 block">
                    {tUi(lang, 'ops_rate_limits')}
                  </span>
                  <span
                    className={`text-xs font-bold font-mono tabular-nums ${
                      (opsReport?.rateLimitEvents ?? 0) > 0
                        ? 'text-rose-500'
                        : 'text-gray-400 dark:text-zinc-500'
                    }`}
                  >
                    {opsReport?.rateLimitEvents ?? 0}
                  </span>
                </div>
              </button>
            </section>
          </div>

          {/* 第三层：备用账号配额池 */}
          <section className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-3.5 shadow-xs flex flex-col justify-between gap-2.5">
            <div className="flex flex-wrap items-center justify-between gap-2 pb-2 border-b border-gray-100 dark:border-white/5">
              <span className="text-[11px] font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5 shrink-0">
                <ShieldCheck className="w-3.5 h-3.5 text-emerald-500" />
                <span>{tUi(lang, 'dash_reserve_accounts')}</span>
                {reserveCandidates.length > 0 && (
                  <span className="px-1.5 py-0.5 rounded-full bg-gray-100 dark:bg-white/[0.06] text-[9.5px] font-mono text-gray-500 dark:text-zinc-400">
                    {reserveCandidates.length}
                  </span>
                )}
              </span>

              <div className="flex flex-wrap items-center gap-1.5">
                {/* 精简为原生下拉，彻底规避浏览器 CSS 缩放下的浮层定位偏差 */}
                <div className="relative inline-flex items-center">
                  <select
                    aria-label={tUi(lang, 'settings_default_strategy_title')}
                    value={pickStrategy}
                    onChange={(e) => handleSelectPickStrategy(e.target.value as PickStrategy)}
                    style={{ WebkitAppearance: 'none', MozAppearance: 'none', appearance: 'none', backgroundImage: 'none' }}
                    className="am-select-clean appearance-none bg-none h-7 pl-2.5 pr-7 rounded-lg bg-gray-100/90 dark:bg-white/[0.06] border border-gray-200/60 dark:border-white/[0.06] text-[10.5px] font-semibold text-gray-700 dark:text-zinc-200 hover:border-blue-400/50 outline-none focus-visible:ring-2 focus-visible:ring-blue-500/40 cursor-pointer"
                  >
                    {(
                      [
                        'max-quota',
                        'expiring-soon',
                        'tier-first',
                        'least-used',
                        'custom-order',
                      ] as const
                    ).map((s) => (
                      <option key={s} value={s} className="bg-white dark:bg-[#1a1b20] text-gray-900 dark:text-zinc-100">
                        {strategyLabel(s)}
                      </option>
                    ))}
                  </select>
                  <ChevronDown className="w-3 h-3 opacity-65 pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2" />
                </div>

                {!hideClaudeQuota && (
                  <div className="inline-flex p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.06] border border-gray-200/50 dark:border-white/[0.04]">
                    {(
                      [
                        { id: 'balanced', label: tUi(lang, 'pool_balanced') },
                        { id: 'claude', label: 'Claude' },
                        { id: 'gemini', label: 'Gemini' },
                      ] as const
                    ).map((s) => (
                      <button
                        key={s.id}
                        type="button"
                        onClick={() => handleSelectPoolPreference(s.id)}
                        className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                          recommendStrategy === s.id
                            ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-zinc-100 shadow-2xs dark:ring-1 dark:ring-white/[0.08]'
                            : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                        }`}
                      >
                        {s.label}
                      </button>
                    ))}
                  </div>
                )}

                <button
                  type="button"
                  onClick={() => onNavigate?.({ tab: 'accounts' })}
                  className="inline-flex items-center gap-1 px-2.5 h-7 rounded-lg text-[10.5px] font-medium text-blue-600 dark:text-blue-400 hover:bg-blue-500/10 transition-colors cursor-pointer shrink-0"
                >
                  <span>
                    {tUi(lang, 'dash_view_all_accounts')} ({poolStats.totalCount})
                  </span>
                  <ArrowRight className="w-3 h-3" />
                </button>
              </div>
            </div>

            {visibleReserve.length === 0 ? (
              <div className="flex flex-wrap items-center justify-between gap-3 py-3 px-3 rounded-xl bg-gray-50/80 dark:bg-white/[0.025] border border-dashed border-gray-200/90 dark:border-white/[0.08]">
                <span className="text-[11px] text-gray-500 dark:text-zinc-400">
                  {tUi(lang, 'dash_no_reserve_hint')}
                </span>
                <button
                  type="button"
                  onClick={() => onNavigate?.({ tab: 'accounts', openAddAccount: true })}
                  className="px-2.5 py-1 rounded-lg bg-blue-600 hover:bg-blue-700 text-white text-[10.5px] font-semibold inline-flex items-center gap-1 cursor-pointer transition-colors"
                >
                  <Plus className="w-3 h-3" />
                  <span>{tUi(lang, 'add_account')}</span>
                </button>
              </div>
            ) : (
              <div
                className={
                  visibleReserve.length === 3
                    ? 'grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 gap-2'
                    : 'grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-2'
                }
              >
                {visibleReserve.map((acc) => {
                  const healthByEmail = new Map(
                    (opsReport?.accountHealth ?? []).map((h) => [h.email.toLowerCase(), h])
                  );
                  const health = healthByEmail.get(acc.email.toLowerCase());
                  const etaH =
                    effectivePoolPref === 'claude'
                      ? health?.estClaudeHoursLeft ?? null
                      : effectivePoolPref === 'gemini'
                        ? health?.estGeminiHoursLeft ?? null
                        : health?.estGeminiHoursLeft ?? health?.estClaudeHoursLeft ?? null;
                  return (
                    <div
                      key={acc.email}
                      className="px-3 py-2.5 rounded-xl border flex items-center justify-between gap-2.5 transition-all bg-gray-50/90 hover:bg-white hover:border-slate-300/80 dark:bg-white/[0.03] dark:hover:bg-white/[0.05] border-gray-100/80 dark:border-white/[0.06] dark:hover:border-white/[0.12]"
                    >
                      <div className="flex items-center gap-2 min-w-0 flex-1">
                        {acc.status === 'warning' ? (
                          <AlertTriangle className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                        ) : (
                          <CheckCircle2 className="w-3.5 h-3.5 shrink-0 text-emerald-500" />
                        )}
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5 min-w-0">
                            <span
                              className="text-[11px] font-bold text-gray-900 dark:text-zinc-100 truncate"
                              title={acc.email}
                            >
                              {acc.email}
                            </span>
                            <span
                              className={`px-1 py-[1px] text-[9.5px] font-bold rounded border shrink-0 leading-tight ${
                                acc.tier === 'ULTRA'
                                  ? 'bg-purple-500/15 text-purple-600 dark:text-purple-300 border-purple-400/30'
                                  : acc.tier === 'PRO'
                                    ? 'bg-blue-500/15 text-blue-600 dark:text-blue-300 border-blue-400/30'
                                    : acc.tier === 'ENTERPRISE'
                                      ? 'bg-amber-500/15 text-amber-600 dark:text-amber-300 border-amber-400/30'
                                      : 'bg-gray-500/10 text-gray-500 dark:text-zinc-400 border-gray-400/25'
                              }`}
                            >
                              {acc.tier}
                            </span>
                          </div>
                          <div className="text-[9.5px] font-mono text-gray-500 dark:text-zinc-400 flex flex-wrap items-center gap-1.5 mt-1">
                            {!hideClaudeQuota && (
                              <span className="text-purple-600 dark:text-purple-400 font-semibold">
                                C:{acc.claude === null ? '--' : `${acc.claude}%`}
                              </span>
                            )}
                            <span className="text-sky-600 dark:text-sky-400 font-semibold">
                              G:{acc.gemini === null ? '--' : `${acc.gemini}%`}
                            </span>
                            <span className="px-1.5 py-[1px] rounded bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 font-semibold">
                              {acc.reset
                                ? formatResetCountdown(acc.reset)
                                : tUi(lang, 'quota_pending_refresh')}
                            </span>
                            {etaH !== null && etaH !== undefined && (
                              <span className="text-amber-600 dark:text-amber-400">
                                {tUi(lang, 'ops_eta_short', {
                                  hrs: etaH >= 10 ? etaH.toFixed(0) : etaH.toFixed(1),
                                })}
                              </span>
                            )}
                          </div>
                        </div>
                      </div>

                      <button
                        type="button"
                        onClick={() => handleSwitchAccount(acc.email)}
                        className="px-2.5 py-1 rounded-lg text-[10px] font-semibold transition-colors shrink-0 cursor-pointer bg-slate-900/5 hover:bg-blue-600 hover:text-white dark:bg-white/[0.08] dark:hover:bg-blue-500 dark:hover:text-white text-slate-700 dark:text-zinc-200"
                      >
                        {tUi(lang, 'dash_use_account')}
                      </button>
                    </div>
                  );
                })}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
};
