import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Plug,
  Power,
  ShieldCheck,
  ShieldAlert,
  ShieldOff,
  FolderOpen,
  Copy,
  Check,
  KeyRound,
  Radio,
  Globe2,
  RefreshCw,
  Trash2,
  RotateCcw,
  FileDiff,
  ScrollText,
  History,
  AlertTriangle,
  X,
  Loader2,
  ExternalLink,
  ChevronDown,
  ChevronUp,
  Download,
  Clock,
  Sparkles,
  Info,
} from 'lucide-react';
import {
  api,
  BridgeAuditEntry,
  BridgeCheckpointDiff,
  BridgeCheckpointSummary,
  BridgeConfig,
  BridgeOAuthGrant,
  BridgePairingCode,
  BridgeSecurityProfile,
  BridgeStatus,
  BridgeTunnelStatus,
  BridgeQuickTunnelStatus,
  isTauri,
} from '../api';
import { tUi } from '../i18n/ui';
import { isBridgeDailyReady } from '../utils/uxHelpers';

interface BridgeProps {
  lang: string;
}

const TAILSCALE_DOWNLOAD_URL = 'https://tailscale.com/download';
const GEMINI_APP_URL = 'https://gemini.google.com';
const CLAUDE_CONNECTORS_URL = 'https://claude.ai/settings/connectors';
const BRIDGE_GUIDE_ZH_URL =
  'https://github.com/haxsd/antigravity-manager/blob/main/docs/BRIDGE_GUIDE_ZH.md';
const BRIDGE_GUIDE_EN_URL =
  'https://github.com/haxsd/antigravity-manager/blob/main/docs/BRIDGE_GUIDE.md';

const PROFILES: {
  id: BridgeSecurityProfile;
  titleKey: string;
  descKey: string;
  tools: number;
  icon: React.FC<{ className?: string }>;
  accent: 'emerald' | 'blue' | 'rose';
  recommended?: boolean;
}[] = [
  {
    id: 'readonly',
    titleKey: 'bridge_profile_readonly',
    descKey: 'bridge_profile_readonly_short',
    tools: 8,
    icon: ShieldOff,
    accent: 'emerald',
  },
  {
    id: 'standard',
    titleKey: 'bridge_profile_standard',
    descKey: 'bridge_profile_standard_short',
    tools: 13,
    icon: ShieldCheck,
    accent: 'blue',
    recommended: true,
  },
  {
    id: 'power',
    titleKey: 'bridge_profile_power',
    descKey: 'bridge_profile_power_short',
    tools: 14,
    icon: ShieldAlert,
    accent: 'rose',
  },
];

/** 审计日志里的工具名 → 大白话（中文界面额外显示原名） */
const TOOL_LABELS: Record<string, { zh: string; en: string }> = {
  workspace_info: { zh: '工作区概览', en: 'Overview' },
  files_list: { zh: '列出目录', en: 'List folder' },
  files_glob: { zh: '查找文件', en: 'Find files' },
  files_search: { zh: '全文搜索', en: 'Search' },
  files_outline: { zh: '提取大纲', en: 'Outline file' },
  files_read: { zh: '读取文件', en: 'Read file' },
  files_read_doc: { zh: '解析文档', en: 'Read Word/PDF' },
  files_read_image: { zh: '查看图片', en: 'View image' },
  files_patch: { zh: '修改文件', en: 'Edit file' },
  files_patch_docx: { zh: '修改 Word', en: 'Edit Word' },
  files_write: { zh: '写入文件', en: 'Write file' },
  files_delete: { zh: '删除文件', en: 'Delete file' },
  checkpoints_manage: { zh: '快照管理', en: 'Snapshots' },
  shell_exec: { zh: '执行命令', en: 'Run command' },
};

const ACCENT_CLASSES: Record<string, { idle: string; active: string; dot: string; icon: string }> = {
  emerald: {
    idle: 'border-slate-200/80 dark:border-white/[0.08] hover:border-emerald-300/70 dark:hover:border-emerald-400/30',
    active: 'border-emerald-400/80 dark:border-emerald-400/50 bg-emerald-50/70 dark:bg-emerald-400/[0.07]',
    dot: 'bg-emerald-500',
    icon: 'text-emerald-600 dark:text-emerald-400',
  },
  blue: {
    idle: 'border-slate-200/80 dark:border-white/[0.08] hover:border-blue-300/70 dark:hover:border-blue-400/30',
    active: 'border-blue-400/80 dark:border-blue-400/50 bg-blue-50/70 dark:bg-blue-400/[0.07]',
    dot: 'bg-blue-500',
    icon: 'text-blue-600 dark:text-blue-400',
  },
  rose: {
    idle: 'border-slate-200/80 dark:border-white/[0.08] hover:border-rose-300/70 dark:hover:border-rose-400/30',
    active: 'border-rose-400/80 dark:border-rose-400/50 bg-rose-50/70 dark:bg-rose-400/[0.07]',
    dot: 'bg-rose-500',
    icon: 'text-rose-600 dark:text-rose-400',
  },
};

const Toggle: React.FC<{
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
}> = ({ checked, onChange, disabled }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    disabled={disabled}
    onClick={() => onChange(!checked)}
    className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 focus:outline-none disabled:cursor-not-allowed disabled:opacity-40 ${
      checked ? 'bg-blue-600' : 'bg-gray-200 dark:bg-white/15'
    }`}
  >
    <span
      className={`pointer-events-none inline-block h-4 w-4 transform rounded-full bg-white shadow-sm transition duration-200 ${
        checked ? 'translate-x-4' : 'translate-x-0'
      }`}
    />
  </button>
);

const Badge: React.FC<{ tone: 'ok' | 'warn' | 'off' | 'info' | 'bad'; children: React.ReactNode }> = ({
  tone,
  children,
}) => {
  const map = {
    ok: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400 border-emerald-500/25',
    warn: 'bg-amber-500/12 text-amber-600 dark:text-amber-400 border-amber-500/25',
    off: 'bg-slate-500/10 text-slate-500 dark:text-zinc-500 border-slate-500/20',
    info: 'bg-blue-500/12 text-blue-600 dark:text-blue-400 border-blue-500/25',
    bad: 'bg-rose-500/12 text-rose-600 dark:text-rose-400 border-rose-500/25',
  } as const;
  return (
    <span
      className={`inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium ${map[tone]}`}
    >
      {children}
    </span>
  );
};

/** 三步向导中的单步卡片：左侧编号圆点，完成后变绿勾，当前步高亮 */
const StepCard: React.FC<{
  step: number;
  done: boolean;
  active: boolean;
  title: string;
  subtitle: string;
  right?: React.ReactNode;
  children: React.ReactNode;
}> = ({ step, done, active, title, subtitle, right, children }) => (
  <section
    className={`rounded-2xl border bg-white/80 dark:bg-[#141419]/80 backdrop-blur-xl p-5 shadow-[0_1px_2px_rgba(15,23,42,0.04)] transition-colors ${
      active
        ? 'border-blue-400/60 dark:border-blue-400/40 ring-1 ring-blue-400/20'
        : done
          ? 'border-emerald-400/40 dark:border-emerald-400/25'
          : 'border-slate-200/80 dark:border-white/[0.08]'
    }`}
  >
    <header className="mb-4 flex items-start justify-between gap-3">
      <div className="flex min-w-0 items-start gap-3">
        <span
          className={`mt-0.5 flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-xs font-bold ${
            done
              ? 'bg-emerald-500 text-white'
              : active
                ? 'bg-blue-600 text-white'
                : 'bg-slate-200/80 text-slate-500 dark:bg-white/[0.08] dark:text-zinc-400'
          }`}
        >
          {done ? <Check className="h-4 w-4" /> : step}
        </span>
        <div className="min-w-0">
          <h2
            className={`text-sm font-semibold ${
              done || active ? 'text-slate-900 dark:text-zinc-100' : 'text-slate-500 dark:text-zinc-500'
            }`}
          >
            {title}
          </h2>
          <p className="mt-0.5 text-xs leading-relaxed text-slate-500 dark:text-zinc-500">{subtitle}</p>
        </div>
      </div>
      {right}
    </header>
    {children}
  </section>
);

const primaryBtn =
  'inline-flex items-center justify-center gap-1.5 rounded-xl bg-blue-600 px-3.5 py-2 text-xs font-semibold text-white shadow-sm transition-colors hover:bg-blue-700 disabled:cursor-not-allowed disabled:opacity-50';
const ghostBtn =
  'inline-flex items-center justify-center gap-1.5 rounded-xl border border-slate-200 dark:border-white/[0.08] px-3 py-2 text-xs font-medium text-slate-700 dark:text-zinc-200 transition-colors hover:bg-slate-50 dark:hover:bg-white/[0.05] disabled:cursor-not-allowed disabled:opacity-50';
const darkBtn =
  'inline-flex items-center justify-center gap-1.5 rounded-xl bg-slate-900 dark:bg-white px-3.5 py-2 text-xs font-semibold text-white dark:text-slate-900 transition-opacity hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50';

function fmtTime(ts?: number | null): string {
  if (!ts) return '—';
  const d = new Date(ts * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function fmtSize(bytes?: number | null): string {
  if (bytes === null || bytes === undefined) return '—';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

type ManageTab = 'grants' | 'audit' | 'checkpoints';

export const Bridge: React.FC<BridgeProps> = ({ lang }) => {
  const t = useCallback((key: string) => tUi(lang, key), [lang]);
  const isZh = lang.startsWith('zh');

  const [config, setConfig] = useState<BridgeConfig | null>(null);
  const [status, setStatus] = useState<BridgeStatus | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const [portInput, setPortInput] = useState('8787');
  const [publicOverride, setPublicOverride] = useState('');
  const [redirectHosts, setRedirectHosts] = useState('');
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [showWizard, setShowWizard] = useState(false);
  const [manageExpanded, setManageExpanded] = useState(false);
  const [powerConfirmOpen, setPowerConfirmOpen] = useState(false);
  const [altTunnelExpanded, setAltTunnelExpanded] = useState(false);
  const [altTunnelChoice, setAltTunnelChoice] = useState<'quick' | 'funnel' | null>(null);
  const [clientGuide, setClientGuide] = useState<'gemini' | 'claude'>('gemini');

  const [tunnel, setTunnel] = useState<BridgeTunnelStatus | null>(null);
  const [quickTunnel, setQuickTunnel] = useState<BridgeQuickTunnelStatus | null>(null);
  const [activationUrl, setActivationUrl] = useState<string | null>(null);
  const [probe, setProbe] = useState<string | null>(null);

  const [pairing, setPairing] = useState<BridgePairingCode | null>(null);
  const [pairingLeft, setPairingLeft] = useState(0);

  const [grants, setGrants] = useState<BridgeOAuthGrant[]>([]);
  const [copied, setCopied] = useState<string | null>(null);

  const [tab, setTab] = useState<ManageTab>('grants');
  const [checkpoints, setCheckpoints] = useState<BridgeCheckpointSummary[]>([]);
  const [audit, setAudit] = useState<BridgeAuditEntry[]>([]);
  const [diff, setDiff] = useState<BridgeCheckpointDiff | null>(null);
  const [restoreConflict, setRestoreConflict] = useState<{
    id: string;
    message: string;
    error?: string;
  } | null>(null);

  const noticeTimer = useRef<number | null>(null);
  const prevFunnelStateRef = useRef<string | undefined>(undefined);
  const grantsLenRef = useRef(0);

  const flash = useCallback((msg: string) => {
    setNotice(msg);
    if (noticeTimer.current) window.clearTimeout(noticeTimer.current);
    noticeTimer.current = window.setTimeout(() => setNotice(null), 2600);
  }, []);

  const applyConfig = useCallback((cfg: BridgeConfig) => {
    setConfig(cfg);
    setPortInput(String(cfg.port));
    setPublicOverride(cfg.public_url_override ?? '');
    setRedirectHosts((cfg.allowed_redirect_hosts ?? []).join(', '));
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [cfg, st] = await Promise.all([api.bridgeGetConfig(), api.bridgeGetStatus()]);
      applyConfig(cfg);
      setStatus(st);
      setError(st.error ?? null);
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ''));
    }
  }, [applyConfig]);

  const refreshGrants = useCallback(async () => {
    try {
      const next = await api.bridgeListGrants();
      grantsLenRef.current = next.length;
      setGrants(next);
    } catch {
      /* 忽略：未启动或无权限 */
    }
  }, []);

  const refreshActivity = useCallback(async () => {
    try {
      const [cps, logs] = await Promise.all([
        api.bridgeListCheckpoints(30),
        api.bridgeListAuditLogs(50),
      ]);
      setCheckpoints(cps);
      setAudit(logs);
    } catch {
      /* 忽略 */
    }
  }, []);

  useEffect(() => {
    void refreshAll();
    void refreshGrants();
    void refreshActivity();
    void api
      .bridgeDetectTunnel()
      .then((res) => {
        setTunnel(res);
        if (res.funnel_active) void api.bridgeGetStatus().then(setStatus);
      })
      .catch((e) => {
        setError(String(e).replace(/^Error:\s*/, ''));
      });
    void api
      .bridgeDetectQuickTunnel()
      .then((qt) => setQuickTunnel(qt))
      .catch(() => setQuickTunnel(null));
  }, [refreshAll, refreshGrants, refreshActivity]);

  // 配对码倒计时
  useEffect(() => {
    if (!pairing) {
      setPairingLeft(0);
      return;
    }
    const tick = () => {
      const left = Math.max(0, pairing.expires_at - Math.floor(Date.now() / 1000));
      setPairingLeft(left);
      if (left === 0) setPairing(null);
    };
    tick();
    const id = window.setInterval(tick, 1000);
    return () => window.clearInterval(id);
  }, [pairing]);

  const run = useCallback(async (key: string, fn: () => Promise<void>) => {
    setBusy(key);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(String(e).replace(/^Error:\s*/, ''));
    } finally {
      setBusy(null);
    }
  }, []);

  const patchConfig = async (patch: Partial<BridgeConfig>) => {
    if (!config) return;
    const next: BridgeConfig = { ...config, ...patch };
    // 先让后端应用成功，再刷新本地状态，避免失败时界面与真实配置不一致
    const st = await api.bridgeUpdateConfig(next);
    applyConfig(await api.bridgeGetConfig());
    setStatus(st);
  };

  const handleToggleService = (next: boolean) =>
    run('service', async () => {
      const st = next ? await api.bridgeStart() : await api.bridgeStop();
      setStatus(st);
      if (st.quick_tunnel) setQuickTunnel(st.quick_tunnel);
      applyConfig(await api.bridgeGetConfig());
      flash(next ? t('bridge_started') : t('bridge_stopped'));
      void refreshGrants();
      if (next) {
        void api
          .bridgeDetectTunnel()
          .then((res) => setTunnel(res))
          .catch(() => undefined);
        void api
          .bridgeDetectQuickTunnel()
          .then((qt) => setQuickTunnel(qt))
          .catch(() => undefined);
      } else {
        setQuickTunnel(null);
      }
    });

  const handleProfile = (profile: BridgeSecurityProfile) =>
    run('profile', async () => {
      await patchConfig({ security_profile: profile });
      flash(t('bridge_saved'));
    });

  const handlePauseWrites = (paused: boolean) =>
    run('pause', async () => {
      await patchConfig({ writes_paused: paused });
      flash(paused ? t('bridge_writes_paused_on') : t('bridge_writes_paused_off'));
    });

  const handlePickFolder = () =>
    run('folder', async () => {
      const folder = await api.pickWorkspaceFolder();
      if (!folder) return;
      await patchConfig({ workspace_root: folder });
      flash(t('bridge_workspace_updated'));
    });

  const handleSaveNetwork = () =>
    run('network', async () => {
      const port = Number(portInput);
      if (!Number.isInteger(port) || port < 1024 || port > 65535) {
        throw new Error(t('bridge_port_invalid'));
      }
      const allowed_redirect_hosts = redirectHosts
        .split(/[\s,，]+/)
        .map((h) => h.trim())
        .filter(Boolean);
      await patchConfig({ port, public_url_override: publicOverride.trim() || null, allowed_redirect_hosts });
      flash(t('bridge_saved'));
    });

  const handleAutoStart = (v: boolean) =>
    run('autostart', async () => patchConfig({ auto_start_with_app: v }));
  const handleAutoTunnel = (v: boolean) =>
    run('autotunnel', async () => patchConfig({ auto_tunnel_funnel: v }));
  const handleHealthWatch = (v: boolean) =>
    run('health-watch', async () => patchConfig({ health_watch_enabled: v }));

  const copy = async (text: string, tag: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(tag);
      window.setTimeout(() => setCopied(null), 1600);
      return true;
    } catch {
      flash(t('bridge_copy_failed'));
      return false;
    }
  };

  // 生成配对码并自动复制到剪贴板（新手不必再点一次复制）
  const handlePairing = () =>
    run('pairing', async () => {
      const rec = await api.bridgeGeneratePairingCode();
      setPairing(rec);
      const ok = await copy(rec.code, 'pairing');
      flash(ok ? t('bridge_pairing_generated_copied') : t('bridge_pairing_generated'));
    });

  const handleQuickTunnelStart = () =>
    run('quick-tunnel', async () => {
      const res = await api.bridgeStartQuickTunnel();
      setQuickTunnel(res.status);
      if (res.ok) {
        flash(res.message || t('bridge_quick_tunnel_started'));
        setStatus(await api.bridgeGetStatus());
      } else {
        flash(res.message || t('bridge_quick_tunnel_failed'));
      }
    });

  const handleQuickTunnelStop = () =>
    run('quick-tunnel', async () => {
      const st = await api.bridgeStopQuickTunnel();
      setQuickTunnel(st);
      setStatus(await api.bridgeGetStatus());
      flash(t('bridge_quick_tunnel_stopped'));
    });

  const handleTunnelEnable = () =>
    run('tunnel', async () => {
      const res = await api.bridgeEnableFunnel();
      setTunnel(res.status);
      if (res.ok) {
        setActivationUrl(null);
        prevFunnelStateRef.current = 'completed';
        flash(t('bridge_funnel_on'));
        setStatus(await api.bridgeGetStatus());
        void api
          .bridgeDetectQuickTunnel()
          .then((qt) => setQuickTunnel(qt))
          .catch(() => undefined);
      } else if (res.pending_approval && res.activation_url) {
        setActivationUrl(res.activation_url);
        prevFunnelStateRef.current = 'awaiting_approval';
        setStatus(await api.bridgeGetStatus());
        void api.openExternalUrl(res.activation_url).catch(() => undefined);
        flash(res.message || t('bridge_funnel_awaiting_title'));
      } else {
        setActivationUrl(res.activation_url ?? null);
        if (res.activation_url) prevFunnelStateRef.current = 'failed';
        setStatus(await api.bridgeGetStatus());
        flash(res.message);
      }
    });

  const handleCancelFunnelWait = () =>
    run('cancel-funnel', async () => {
      const snap = await api.bridgeCancelFunnelActivation();
      setActivationUrl(null);
      prevFunnelStateRef.current = undefined;
      setStatus(await api.bridgeGetStatus());
      flash(snap.message || t('bridge_funnel_canceled'));
    });

  const handleTunnelDisable = () =>
    run('tunnel', async () => {
      await api.bridgeDisableFunnel();
      setActivationUrl(null);
      prevFunnelStateRef.current = undefined;
      setTunnel(await api.bridgeDetectTunnel());
      setStatus(await api.bridgeGetStatus());
      flash(t('bridge_funnel_off'));
    });

  const handleRefresh = () =>
    run('refresh', async () => {
      await refreshAll();
      await refreshGrants();
      await refreshActivity();
      const ts = await api.bridgeDetectTunnel();
      setTunnel(ts);
      const st = await api.bridgeGetStatus();
      setStatus(st);
      if (ts.funnel_active) setActivationUrl(null);
      const qt = await api.bridgeDetectQuickTunnel().catch(() => null);
      if (qt) setQuickTunnel(qt);
      flash(t('bridge_refreshed'));
    });

  const handleProbe = () =>
    run('probe', async () => {
      const res = await api.bridgeProbePublic();
      setProbe(
        res.reachable
          ? t('bridge_probe_ok').replace('{{ms}}', String(res.latency_ms ?? 0))
          : `${t('bridge_probe_fail')}${res.error ?? res.status_code ?? ''}`
      );
      setStatus(await api.bridgeGetStatus());
    });

  const handleRestore = (id: string, force = false) =>
    run(`restore-${id}`, async () => {
      if (force) {
        setRestoreConflict((prev) => (prev ? { ...prev, error: undefined } : null));
      }
      try {
        await api.bridgeRestoreCheckpoint(id, force);
      } catch (e) {
        const msg = String(e).replace(/^Error:\s*/, '');
        if (!force && msg.startsWith('restore conflict:')) {
          const raw = msg.slice('restore conflict:'.length).trim();
          let message = raw;
          try {
            const parsed = JSON.parse(raw) as { path?: string; reason?: string };
            const path = parsed.path ?? '';
            const key =
              parsed.reason === 'deleted'
                ? 'bridge_restore_conflict_deleted'
                : parsed.reason === 'recreated'
                  ? 'bridge_restore_conflict_recreated'
                  : 'bridge_restore_conflict_modified';
            if (path) {
              message = tUi(lang, key, { path });
            }
          } catch {
            // 回退原始文本
          }
          setRestoreConflict({ id, message });
          return;
        }
        if (force) {
          setRestoreConflict((prev) =>
            prev ? { ...prev, error: msg } : { id, message: '', error: msg }
          );
          return;
        }
        throw e;
      }
      setRestoreConflict(null);
      flash(t('bridge_restored'));
      void refreshActivity();
    });

  const handleDiff = (id: string) =>
    run(`diff-${id}`, async () => {
      setDiff(await api.bridgeGetCheckpointDiff(id));
    });

  const running = status?.running ?? false;
  const mcpEndpoint = status?.mcp_endpoint ?? '';
  const publicBase = status?.public_base_url ?? tunnel?.public_url ?? '';
  const profileId = (config?.security_profile ?? 'standard') as BridgeSecurityProfile;
  const workspace = config?.workspace_root ?? '';
  const quick = quickTunnel ?? status?.quick_tunnel ?? null;
  const provider = status?.tunnel_provider ?? 'none';
  const health = status?.tunnel_health;
  const healthState = health?.state ?? 'idle';
  const healthTone: 'ok' | 'warn' | 'bad' | 'off' | 'info' =
    healthState === 'healthy'
      ? 'ok'
      : healthState === 'degraded'
        ? 'warn'
        : healthState === 'reconnecting' || healthState === 'warming'
          ? 'info'
          : healthState === 'offline'
            ? 'bad'
            : 'off';
  const healthLabel =
    healthState === 'healthy'
      ? t('bridge_health_healthy').replace('{{ms}}', String(health?.latency_ms ?? '—'))
      : healthState === 'degraded'
        ? t('bridge_health_degraded').replace('{{n}}', String(health?.consecutive_failures ?? 0))
        : healthState === 'warming'
          ? t('bridge_health_warming')
          : healthState === 'reconnecting'
            ? t('bridge_health_reconnecting')
            : healthState === 'offline'
              ? t('bridge_health_offline')
              : t('bridge_health_idle');
  const providerLabel =
    provider === 'cloudflared_quick'
      ? t('bridge_provider_quick')
      : provider === 'tailscale_funnel'
        ? t('bridge_provider_tailscale')
        : provider === 'manual_override'
          ? t('bridge_provider_manual')
          : t('bridge_provider_none');
  const funnelActivation = status?.funnel_activation;
  const funnelPending =
    funnelActivation?.state === 'awaiting_approval' || funnelActivation?.state === 'starting';
  const effectiveActivationUrl =
    funnelActivation?.activation_url ?? activationUrl ?? health?.activation_url ?? null;
  const tailscaleReady = Boolean(tunnel?.installed && tunnel.backend_state === 'Running');
  const primaryTunnel: 'quick' | 'funnel' = funnelPending
    ? 'funnel'
    : (altTunnelChoice ?? (tailscaleReady ? 'funnel' : 'quick'));
  const docsUrl = isZh ? BRIDGE_GUIDE_ZH_URL : BRIDGE_GUIDE_EN_URL;
  const readonlyTestPrompt = isZh
    ? '请只读检查我的工作区：先调用 workspace_info 列出目录与当前权限档位，再读取根目录下前几个文件并总结内容。不要修改或删除任何文件。'
    : 'Please inspect my workspace read-only: call workspace_info for the directory overview and current permission profile, then read the top-level files and summarize them. Do not modify or delete anything.';

  useEffect(() => {
    if (funnelActivation?.state === 'completed' || funnelActivation?.state === 'idle') {
      setActivationUrl(null);
    }
  }, [funnelActivation?.state]);

  const pollIntervalMs =
    funnelPending || (pairing !== null && grants.length === 0) ? 2000 : 5000;

  useEffect(() => {
    if (!running) return;
    let disposed = false;
    const tick = async () => {
      try {
        const st = await api.bridgeGetStatus();
        if (disposed) return;
        setStatus(st);
        if (st.quick_tunnel) setQuickTunnel(st.quick_tunnel);

        const fState = st.funnel_activation?.state;
        const prevFState = prevFunnelStateRef.current;
        prevFunnelStateRef.current = fState;
        if (
          (prevFState === 'awaiting_approval' || prevFState === 'starting') &&
          fState === 'completed'
        ) {
          setActivationUrl(null);
          flash(t('bridge_funnel_on'));
          void api.bridgeDetectTunnel().then(setTunnel).catch(() => undefined);
        } else if (prevFState === 'awaiting_approval' && fState === 'failed') {
          setActivationUrl(null);
          flash(st.funnel_activation?.message || t('bridge_funnel_failed'));
        }

        if (st.active_grants !== grantsLenRef.current) {
          const wasZero = grantsLenRef.current === 0;
          grantsLenRef.current = st.active_grants;
          void refreshGrants();
          void refreshActivity();
          if (wasZero && st.active_grants > 0) {
            setPairing(null);
            flash(t('bridge_connected_auto'));
          }
        }
      } catch {
        /* 忽略瞬时轮询错误 */
      }
    };
    const id = window.setInterval(() => void tick(), pollIntervalMs);
    return () => {
      disposed = true;
      window.clearInterval(id);
    };
  }, [running, pollIntervalMs, refreshGrants, refreshActivity, flash, t]);

  const funnelActive = !!tunnel?.funnel_active;
  const tunnelReady = Boolean(
    mcpEndpoint && (funnelActive || mcpEndpoint.startsWith('https://'))
  );
  const s1Done = !!workspace;
  const s2Done = running && tunnelReady;
  const s3Done = grants.length > 0;
  const dailyReady = isBridgeDailyReady({
    hasWorkspace: s1Done,
    running,
    tunnelReady,
    grantCount: grants.length,
  });
  const compactDaily = dailyReady && !showWizard;
  const hasManageActivity = running || grants.length > 0 || audit.length > 0 || checkpoints.length > 0;
  const showManageSection = compactDaily || hasManageActivity || manageExpanded;

  const advancedSummary = t('bridge_advanced_summary')
    .replace('{{port}}', String(config?.port ?? 8787))
    .replace('{{auto}}', config?.auto_start_with_app ? t('bridge_on') : t('bridge_off'))
    .replace(
      '{{tunnel}}',
      tunnelReady
        ? t('bridge_tunnel_online')
        : quick?.installed || tunnel?.installed
          ? t('bridge_tunnel_idle')
          : t('bridge_tunnel_missing')
    );

  const localEndpoint = `http://127.0.0.1:${status?.port ?? config?.port ?? 8787}/mcp`;

  const manageTabs: { key: ManageTab; label: string }[] = [
    { key: 'grants', label: `${t('bridge_tab_grants')} (${grants.length})` },
    { key: 'audit', label: `${t('bridge_tab_audit_friendly')} (${audit.length})` },
    { key: 'checkpoints', label: `${t('bridge_tab_checkpoints_friendly')} (${checkpoints.length})` },
  ];

  const renderDiffLine = (line: string, idx: number) => {
    let cls = 'text-slate-600 dark:text-zinc-400';
    if (line.startsWith('+')) cls = 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400';
    else if (line.startsWith('-')) cls = 'bg-rose-500/10 text-rose-700 dark:text-rose-400';
    else if (line.startsWith('@@')) cls = 'bg-slate-500/[0.06] font-semibold text-slate-500 dark:text-zinc-500';
    return (
      <div key={idx} className={`px-2 ${cls}`}>
        {line || ' '}
      </div>
    );
  };

  return (
    <div className="mx-auto max-w-[1120px] px-1 sm:px-4 space-y-4 py-3">
      {/* ---------- 顶部状态栏 ---------- */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-3">
          <span className="flex h-10 w-10 items-center justify-center rounded-xl border border-blue-500/20 bg-gradient-to-br from-blue-500/15 to-violet-500/15 text-blue-600 dark:text-blue-400">
            <Plug className="h-5 w-5" />
          </span>
          <div>
            <h1 className="text-lg font-semibold text-slate-900 dark:text-zinc-100">
              {t('bridge_title')}
            </h1>
            <p className="flex flex-wrap items-center gap-2 text-xs text-slate-500 dark:text-zinc-500">
              <span>{t('bridge_hero_subtitle')}</span>
              <button
                type="button"
                onClick={() => void api.openExternalUrl(docsUrl)}
                className="inline-flex items-center gap-0.5 text-[11px] font-medium text-blue-600 hover:underline dark:text-blue-400"
              >
                <ExternalLink className="h-3 w-3" />
                {t('bridge_open_guide')}
              </button>
            </p>
          </div>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {status && (
            <Badge tone={running ? 'ok' : 'off'}>
              <span
                className={`h-1.5 w-1.5 rounded-full ${running ? 'animate-pulse bg-emerald-500' : 'bg-slate-400'}`}
              />
              {running ? t('bridge_running') : t('bridge_stopped_label')}
            </Badge>
          )}
          {status && running && (
            <Badge tone={tunnelReady && grants.length > 0 ? 'ok' : tunnelReady ? 'info' : 'warn'}>
              {tunnelReady ? (
                grants.length > 0 ? (
                  <>
                    <ShieldCheck className="h-3 w-3" />
                    {t('bridge_step3_connected').replace('{{n}}', String(grants.length))}
                  </>
                ) : (
                  <>
                    <Globe2 className="h-3 w-3" />
                    {t('bridge_stage_public_waiting')}
                  </>
                )
              ) : (
                <>
                  <Globe2 className="h-3 w-3" />
                  {t('bridge_stage_local_only')}
                </>
              )}
            </Badge>
          )}
          {running && (
            <button
              onClick={() => void handlePauseWrites(!(config?.writes_paused ?? false))}
              disabled={busy === 'pause'}
              className={`inline-flex items-center gap-1.5 rounded-xl border px-2.5 py-1.5 text-xs font-medium transition-colors disabled:opacity-50 ${
                config?.writes_paused
                  ? 'border-amber-500/40 bg-amber-500/10 text-amber-700 dark:text-amber-400'
                  : 'border-slate-200 text-slate-600 hover:bg-slate-50 dark:border-white/[0.08] dark:text-zinc-300 dark:hover:bg-white/[0.05]'
              }`}
              title={t('bridge_pause_writes_desc')}
            >
              {config?.writes_paused ? <ShieldAlert className="h-3.5 w-3.5" /> : <ShieldCheck className="h-3.5 w-3.5" />}
              {config?.writes_paused ? t('bridge_btn_paused') : t('bridge_btn_pause')}
            </button>
          )}
          {running && (
            <button
              onClick={() => void handleToggleService(false)}
              disabled={busy === 'service'}
              className={ghostBtn}
            >
              {busy === 'service' ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Power className="h-3.5 w-3.5" />
              )}
              {t('bridge_btn_stop')}
            </button>
          )}
          <button
            onClick={() => void handleRefresh()}
            disabled={busy === 'refresh'}
            className="inline-flex items-center gap-1.5 rounded-xl border border-slate-200 px-2.5 py-1.5 text-xs text-slate-600 hover:bg-slate-50 disabled:opacity-50 dark:border-white/[0.08] dark:text-zinc-300 dark:hover:bg-white/[0.05]"
            title={t('bridge_refresh')}
          >
            <RefreshCw className={`h-3.5 w-3.5 ${busy === 'refresh' ? 'animate-spin' : ''}`} />
          </button>
        </div>
      </div>

      {/* ---------- 浏览器预览态引导 ---------- */}
      {!isTauri() && (
        <div
          role="status"
          className="flex items-start gap-2.5 rounded-xl border border-blue-500/25 bg-blue-500/[0.06] px-3.5 py-2.5 text-xs text-blue-800 dark:text-blue-200"
        >
          <Info className="mt-0.5 h-4 w-4 shrink-0 text-blue-600 dark:text-blue-400" />
          <div className="min-w-0 leading-relaxed">
            <span className="font-semibold">
              {lang.startsWith('zh') ? '当前为浏览器预览模式：' : 'Browser preview mode: '}
            </span>
            <span>
              {lang.startsWith('zh')
                ? '选择本地工作区目录、启停桥接服务与生成配对码需在 Antigravity Manager 桌面客户端中操作。'
                : 'Picking a local workspace folder, starting the bridge service, and pairing require the desktop app.'}
            </span>
          </div>
        </div>
      )}

      {/* ---------- 横幅 ---------- */}
      {error && (
        <div className="flex items-start gap-2 rounded-xl border border-rose-500/25 bg-rose-500/[0.07] px-3 py-2.5 text-xs text-rose-600 dark:text-rose-400">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          <span className="flex-1 break-words">{error}</span>
          <button onClick={() => setError(null)} className="shrink-0 opacity-60 hover:opacity-100">
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}
      {notice && (
        <div className="flex items-center gap-2 rounded-xl border border-emerald-500/25 bg-emerald-500/[0.07] px-3 py-2.5 text-xs text-emerald-600 dark:text-emerald-400">
          <Check className="h-4 w-4 shrink-0" />
          <span>{notice}</span>
        </div>
      )}

      {/* ---------- 日常运行态紧凑总览（完成 3 步且有授权客户端后自动折叠向导） ---------- */}
      {compactDaily && (
        <section className="rounded-2xl border border-emerald-500/25 bg-white/85 dark:border-emerald-400/25 dark:bg-[#141419]/85 backdrop-blur-xl p-4 shadow-[0_1px_2px_rgba(15,23,42,0.04)] flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2 min-w-0">
              <span className="inline-flex items-center gap-1.5 rounded-lg bg-slate-100/90 dark:bg-white/[0.06] px-2.5 py-1 text-xs font-mono text-slate-700 dark:text-zinc-200 max-w-[320px] truncate" title={workspace}>
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-slate-400" />
                {workspace}
              </span>
              <Badge tone={profileId === 'readonly' ? 'ok' : profileId === 'power' ? 'bad' : 'info'}>
                {t(`bridge_profile_${profileId}`)}
              </Badge>
              <Badge tone="info">{providerLabel}</Badge>
              {health && <Badge tone={healthTone}>{healthLabel}</Badge>}
            </div>
            <button
              type="button"
              onClick={() => setShowWizard(true)}
              className={ghostBtn}
            >
              {t('bridge_daily_expand_wizard')}
            </button>
          </div>

          <div className="flex flex-wrap items-center gap-2 rounded-xl border border-emerald-500/30 bg-emerald-500/[0.06] px-3 py-2.5">
            <Globe2 className="h-4 w-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
            <span className="min-w-0 flex-1 select-all truncate font-mono text-xs text-emerald-800 dark:text-emerald-300">
              {mcpEndpoint}
            </span>
            <button
              onClick={() => void copy(mcpEndpoint, 'endpoint')}
              className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-emerald-600 px-2.5 py-1.5 text-[11px] font-semibold text-white hover:bg-emerald-700"
            >
              {copied === 'endpoint' ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
              {copied === 'endpoint' ? t('bridge_copied') : t('bridge_copy_url')}
            </button>
            <button
              onClick={() => void handleProbe()}
              disabled={busy === 'probe'}
              className="shrink-0 rounded-lg border border-emerald-600/30 px-2 py-1.5 text-[11px] font-medium text-emerald-700 hover:bg-emerald-500/10 disabled:opacity-50 dark:text-emerald-400"
            >
              {busy === 'probe' ? <Loader2 className="h-3 w-3 animate-spin" /> : t('bridge_step2_test')}
            </button>
          </div>

          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <button
              onClick={() => void handlePairing()}
              disabled={busy === 'pairing'}
              className={`shrink-0 ${primaryBtn}`}
            >
              {busy === 'pairing' ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <KeyRound className="h-3.5 w-3.5" />
              )}
              {t('bridge_daily_new_code')}
            </button>
            {pairing ? (
              <div className="flex flex-1 flex-wrap items-center justify-between gap-2 rounded-xl border border-dashed border-blue-400/50 bg-blue-500/[0.05] px-3 py-2">
                <button
                  onClick={() => void copy(pairing.code, 'pairing')}
                  className="select-all font-mono text-lg tracking-[0.2em] text-slate-900 dark:text-zinc-100 cursor-pointer"
                  title={t('bridge_pairing_hint')}
                >
                  {pairing.code}
                </button>
                <span className="inline-flex items-center gap-1 text-[11px] text-slate-500 dark:text-zinc-400">
                  <Clock className="h-3 w-3" />
                  {t('bridge_pairing_left').replace('{{s}}', String(pairingLeft))}
                </span>
              </div>
            ) : (
              <span className="text-[11px] text-slate-500 dark:text-zinc-500">
                {t('bridge_step3_authorized_hint')}
              </span>
            )}
          </div>
          {probe && <p className="text-[11px] text-slate-500 dark:text-zinc-500">{probe}</p>}
        </section>
      )}

      {dailyReady && showWizard && (
        <div className="flex justify-end">
          <button type="button" onClick={() => setShowWizard(false)} className={ghostBtn}>
            <ChevronUp className="h-3.5 w-3.5" />
            {t('bridge_daily_collapse_wizard')}
          </button>
        </div>
      )}

      {/* ---------- Step 1：选文件夹 + 权限 ---------- */}
      {!compactDaily && (
      <>
      <StepCard
        step={1}
        done={s1Done}
        active={!s1Done}
        title={t('bridge_step1_title')}
        subtitle={t('bridge_step1_desc')}
      >
        <div className="space-y-4">
          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <div
              className={`flex min-w-0 flex-1 items-center gap-2 rounded-xl border px-3 py-2.5 ${
                workspace
                  ? 'border-slate-200/80 bg-slate-50/80 dark:border-white/[0.08] dark:bg-white/[0.04]'
                  : 'border-dashed border-slate-300/80 bg-transparent dark:border-white/[0.12]'
              }`}
            >
              <FolderOpen className="h-4 w-4 shrink-0 text-slate-400 dark:text-zinc-500" />
              <span
                className={`truncate text-xs ${
                  workspace
                    ? 'font-mono text-slate-700 dark:text-zinc-300'
                    : 'text-slate-400 dark:text-zinc-600'
                }`}
                title={workspace || undefined}
              >
                {workspace || t('bridge_step1_placeholder')}
              </span>
            </div>
            <button
              onClick={() => void handlePickFolder()}
              disabled={busy === 'folder' || !isTauri()}
              className={`shrink-0 ${s1Done ? ghostBtn : darkBtn}`}
            >
              {busy === 'folder' ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <FolderOpen className="h-3.5 w-3.5" />
              )}
              {s1Done ? t('bridge_workspace_change') : t('bridge_workspace_pick')}
            </button>
          </div>

          <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
            {PROFILES.map((p) => {
              const active = profileId === p.id;
              const accent = ACCENT_CLASSES[p.accent];
              const Icon = p.icon;
              return (
                <button
                  key={p.id}
                  onClick={() => {
                    if (p.id === 'power' && profileId !== 'power') {
                      setPowerConfirmOpen(true);
                    } else {
                      void handleProfile(p.id);
                    }
                  }}
                  disabled={busy === 'profile'}
                  className={`relative text-left rounded-xl border px-3.5 py-3 transition-colors disabled:opacity-60 ${
                    active
                      ? accent.active
                      : `bg-white/60 dark:bg-white/[0.02] ${accent.idle}`
                  }`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="flex items-center gap-1.5 text-xs font-semibold text-slate-900 dark:text-zinc-100">
                      <Icon className={`h-3.5 w-3.5 ${active ? accent.icon : 'text-slate-400 dark:text-zinc-500'}`} />
                      {t(p.titleKey)}
                    </span>
                    {active ? (
                      <Check className={`h-3.5 w-3.5 ${accent.icon}`} />
                    ) : p.recommended ? (
                      <span className="rounded-full bg-blue-500/12 px-1.5 py-0.5 text-[10px] font-semibold text-blue-600 dark:text-blue-400">
                        {t('bridge_recommended')}
                      </span>
                    ) : null}
                  </div>
                  <p className="mt-1.5 text-[11px] leading-relaxed text-slate-500 dark:text-zinc-500">
                    {t(p.descKey)}
                  </p>
                  <p className="mt-1.5 font-mono text-[10px] text-slate-400 dark:text-zinc-600">
                    {p.tools} {t('bridge_tools_unit')}
                  </p>
                </button>
              );
            })}
          </div>
        </div>
      </StepCard>

      {/* ---------- Step 2：启动 + 地址 ---------- */}
      <StepCard
        step={2}
        done={s2Done}
        active={s1Done && !s2Done}
        title={t('bridge_step2_title')}
        subtitle={t('bridge_step2_desc')}
        right={
          status && running ? (
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge tone={tunnelReady ? 'ok' : 'warn'}>
                <Globe2 className="h-3 w-3" />
                {tunnelReady ? providerLabel : t('bridge_tunnel_idle')}
              </Badge>
              {tunnelReady && health && (
                <Badge tone={healthTone}>
                  {(healthState === 'reconnecting' || healthState === 'warming') && (
                    <Loader2 className="h-3 w-3 animate-spin" />
                  )}
                  {healthLabel}
                </Badge>
              )}
            </div>
          ) : undefined
        }
      >
        {!s1Done ? (
          <p className="rounded-xl border border-dashed border-slate-300/70 px-3 py-4 text-center text-xs text-slate-400 dark:border-white/[0.1] dark:text-zinc-600">
            {t('bridge_step2_need_folder')}
          </p>
        ) : !running ? (
          <div className="space-y-2">
            <button onClick={() => void handleToggleService(true)} disabled={busy === 'service'} className={primaryBtn}>
              {busy === 'service' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Power className="h-3.5 w-3.5" />}
              {t('bridge_step2_start_cta')}
            </button>
            <p className="text-[11px] text-slate-400 dark:text-zinc-600">{t('bridge_service_desc')}</p>
          </div>
        ) : (
          <div className="space-y-3">
            {!tunnelReady && (
              <div className="space-y-3 rounded-xl border border-amber-500/30 bg-amber-500/[0.06] px-3 py-3">
                <p className="flex items-start gap-1.5 text-[11px] leading-relaxed text-amber-700 dark:text-amber-400">
                  <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                  {t('bridge_step2_need_funnel')}
                </p>

                {funnelPending && !effectiveActivationUrl ? (
                  <div className="flex items-center gap-2 rounded-xl border border-blue-500/25 bg-white/70 p-3 text-xs font-medium text-blue-700 dark:border-blue-400/25 dark:bg-white/[0.03] dark:text-blue-300">
                    <Loader2 className="h-4 w-4 animate-spin" />
                    {funnelActivation?.message || t('bridge_funnel_awaiting_title')}
                  </div>
                ) : funnelPending && effectiveActivationUrl ? (
                  <div className="space-y-2.5 rounded-xl border border-blue-500/30 bg-white/80 p-3 dark:border-blue-400/30 dark:bg-white/[0.04]">
                    <div className="flex items-center gap-2 text-xs font-semibold text-blue-700 dark:text-blue-300">
                      <span className="relative flex h-2.5 w-2.5">
                        <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-blue-400 opacity-60" />
                        <span className="relative inline-flex h-2.5 w-2.5 rounded-full bg-blue-600" />
                      </span>
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      {t('bridge_funnel_awaiting_title')}
                    </div>
                    <p className="text-[11px] leading-relaxed text-slate-600 dark:text-zinc-300">
                      {funnelActivation?.message || t('bridge_funnel_awaiting_desc')}
                    </p>
                    <p className="text-[11px] leading-relaxed text-slate-500 dark:text-zinc-400">
                      {t('bridge_funnel_awaiting_desc')}
                    </p>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        onClick={() => void api.openExternalUrl(effectiveActivationUrl)}
                        className={primaryBtn}
                      >
                        <ExternalLink className="h-3.5 w-3.5" />
                        {t('bridge_funnel_reopen')}
                      </button>
                      <button
                        type="button"
                        onClick={() => void copy(effectiveActivationUrl, 'activation')}
                        className={ghostBtn}
                      >
                        {copied === 'activation' ? (
                          <Check className="h-3.5 w-3.5" />
                        ) : (
                          <Copy className="h-3.5 w-3.5" />
                        )}
                        {copied === 'activation'
                          ? t('bridge_copied')
                          : t('bridge_copy_activation_link')}
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleCancelFunnelWait()}
                        disabled={busy === 'cancel-funnel'}
                        className={ghostBtn}
                      >
                        {busy === 'cancel-funnel' ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <X className="h-3.5 w-3.5" />
                        )}
                        {t('bridge_funnel_cancel_wait')}
                      </button>
                    </div>
                  </div>
                ) : primaryTunnel === 'quick' ? (
                  <div className="space-y-2.5 rounded-xl border border-blue-500/25 bg-white/70 p-3 dark:border-blue-400/20 dark:bg-white/[0.03]">
                    <div className="flex flex-wrap items-center gap-1.5 text-xs font-semibold text-slate-800 dark:text-zinc-100">
                      <Sparkles className="h-3.5 w-3.5 text-blue-600 dark:text-blue-400" />
                      {t('bridge_quick_tunnel_title')}
                      <span className="rounded-full bg-blue-500/12 px-1.5 py-0.5 text-[10px] font-semibold text-blue-600 dark:text-blue-400">
                        {t('bridge_recommended')}
                      </span>
                    </div>
                    <p className="text-[11px] leading-relaxed text-slate-500 dark:text-zinc-400">
                      {t('bridge_quick_tunnel_desc')}
                    </p>
                    <button
                      type="button"
                      onClick={() => void handleQuickTunnelStart()}
                      disabled={busy === 'quick-tunnel' || quick?.downloading}
                      className={`w-full sm:w-auto ${primaryBtn}`}
                    >
                      {busy === 'quick-tunnel' || quick?.downloading ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <Radio className="h-3.5 w-3.5" />
                      )}
                      {quick?.downloading
                        ? t('bridge_quick_tunnel_downloading')
                        : t('bridge_quick_tunnel_cta')}
                    </button>
                    <p className="text-[10px] leading-relaxed text-slate-400 dark:text-zinc-500">
                      {t('bridge_quick_tunnel_ephemeral_note')}
                    </p>
                  </div>
                ) : (
                  <div className="space-y-2.5 rounded-xl border border-blue-500/25 bg-white/70 p-3 dark:border-blue-400/20 dark:bg-white/[0.03]">
                    <div className="flex flex-wrap items-center gap-1.5 text-xs font-semibold text-slate-800 dark:text-zinc-100">
                      <Globe2 className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
                      {t('bridge_funnel_option_title')}
                      <span className="rounded-full bg-blue-500/12 px-1.5 py-0.5 text-[10px] font-semibold text-blue-600 dark:text-blue-400">
                        {t('bridge_recommended')}
                      </span>
                    </div>
                    <p className="text-[11px] leading-relaxed text-slate-500 dark:text-zinc-400">
                      {t('bridge_funnel_option_desc')}
                    </p>
                    {tunnel?.installed ? (
                      <>
                        {tunnel.backend_state === 'NeedsLogin' && (
                          <p className="text-[11px] leading-relaxed text-amber-700 dark:text-amber-400">
                            {t('bridge_tailscale_needs_login')}
                          </p>
                        )}
                        {tunnel.backend_state === 'Stopped' && (
                          <p className="text-[11px] leading-relaxed text-amber-700 dark:text-amber-400">
                            {t('bridge_tailscale_stopped')}
                          </p>
                        )}
                        {tunnel.error && tunnel.backend_state !== 'Running' && (
                          <p className="break-words text-[10px] leading-relaxed text-slate-400 dark:text-zinc-500">
                            {tunnel.error}
                          </p>
                        )}
                        <button
                          type="button"
                          onClick={() => void handleTunnelEnable()}
                          disabled={busy === 'tunnel'}
                          className={`w-full sm:w-auto ${primaryBtn}`}
                        >
                          {busy === 'tunnel' ? (
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <Radio className="h-3.5 w-3.5" />
                          )}
                          {t('bridge_step2_funnel_cta')}
                        </button>
                        <p className="text-[10px] leading-relaxed text-slate-400 dark:text-zinc-500">
                          {t('bridge_funnel_browser_note')}
                        </p>
                      </>
                    ) : (
                      <div className="space-y-2">
                        <p className="text-[11px] leading-relaxed text-amber-700/90 dark:text-amber-400/80">
                          {t('bridge_step2_no_tailscale')}
                        </p>
                        <button
                          type="button"
                          onClick={() => void api.openExternalUrl(TAILSCALE_DOWNLOAD_URL)}
                          className="inline-flex w-full items-center justify-center gap-1.5 rounded-xl bg-amber-600 px-3 py-2 text-xs font-semibold text-white hover:bg-amber-700 sm:w-auto"
                        >
                          <Download className="h-3.5 w-3.5" />
                          {t('bridge_step2_install_tailscale')}
                          <ExternalLink className="h-3 w-3 opacity-70" />
                        </button>
                        <p className="text-[10px] leading-relaxed text-slate-400 dark:text-zinc-500">
                          {t('bridge_funnel_browser_note')}
                        </p>
                      </div>
                    )}
                  </div>
                )}

                {!funnelPending && (
                  <div className="pt-0.5">
                    <button
                      type="button"
                      onClick={() => setAltTunnelExpanded((v) => !v)}
                      className="inline-flex items-center gap-1 text-[11px] font-medium text-blue-600 hover:underline dark:text-blue-400"
                    >
                      {primaryTunnel === 'quick'
                        ? t('bridge_alt_to_funnel')
                        : t('bridge_alt_to_quick')}
                      {altTunnelExpanded ? (
                        <ChevronUp className="h-3 w-3" />
                      ) : (
                        <ChevronDown className="h-3 w-3" />
                      )}
                    </button>
                    {altTunnelExpanded && (
                      <div className="mt-2 space-y-2 rounded-xl border border-slate-200/80 bg-white/70 p-3 text-[11px] dark:border-white/[0.08] dark:bg-white/[0.02]">
                        <div className="space-y-1 leading-relaxed text-slate-600 dark:text-zinc-300">
                          <p>• {t('bridge_tunnel_compare_quick')}</p>
                          <p>• {t('bridge_tunnel_compare_funnel')}</p>
                        </div>
                        <button
                          type="button"
                          onClick={() => {
                            setAltTunnelChoice(primaryTunnel === 'quick' ? 'funnel' : 'quick');
                            setAltTunnelExpanded(false);
                          }}
                          className={ghostBtn}
                        >
                          {primaryTunnel === 'quick'
                            ? t('bridge_switch_to_funnel')
                            : t('bridge_switch_to_quick')}
                        </button>
                      </div>
                    )}
                  </div>
                )}
              </div>
            )}

            {!funnelPending && effectiveActivationUrl && (
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() => void api.openExternalUrl(effectiveActivationUrl)}
                  className="flex flex-1 items-center justify-center gap-1.5 rounded-xl border border-amber-500/30 bg-amber-500/[0.08] px-2.5 py-2 text-xs text-amber-700 hover:bg-amber-500/[0.12] dark:text-amber-400"
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  {t('bridge_activation_open')}
                </button>
                <button
                  type="button"
                  onClick={() => void copy(effectiveActivationUrl, 'activation')}
                  className={ghostBtn}
                >
                  {copied === 'activation' ? (
                    <Check className="h-3.5 w-3.5" />
                  ) : (
                    <Copy className="h-3.5 w-3.5" />
                  )}
                  {copied === 'activation'
                    ? t('bridge_copied')
                    : t('bridge_copy_activation_link')}
                </button>
              </div>
            )}

            {tunnelReady ? (
              <div className="space-y-2">
                {provider === 'cloudflared_quick' && (
                  <div className="space-y-2 rounded-xl border border-blue-500/25 bg-blue-500/[0.06] px-3 py-2.5">
                    <p className="flex items-start gap-1.5 text-[11px] leading-relaxed text-blue-700 dark:text-blue-300">
                      <Sparkles className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                      {t('bridge_quick_tunnel_active_note')}
                    </p>
                    <button
                      onClick={() => void handleQuickTunnelStop()}
                      disabled={busy === 'quick-tunnel'}
                      className={ghostBtn}
                    >
                      {busy === 'quick-tunnel' ? (
                        <Loader2 className="h-3.5 w-3.5 animate-spin" />
                      ) : (
                        <Power className="h-3.5 w-3.5" />
                      )}
                      {t('bridge_quick_tunnel_stop')}
                    </button>
                  </div>
                )}
                <div className="flex items-center gap-2 rounded-xl border border-emerald-500/30 bg-emerald-500/[0.06] px-3 py-2.5">
                  <Globe2 className="h-4 w-4 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  <span className="min-w-0 flex-1 select-all truncate font-mono text-xs text-emerald-800 dark:text-emerald-300">
                    {mcpEndpoint}
                  </span>
                  <button
                    onClick={() => void copy(mcpEndpoint, 'endpoint')}
                    className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-emerald-600 px-2.5 py-1.5 text-[11px] font-semibold text-white hover:bg-emerald-700"
                  >
                    {copied === 'endpoint' ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                    {copied === 'endpoint' ? t('bridge_copied') : t('bridge_copy_url')}
                  </button>
                  <button
                    onClick={() => void handleProbe()}
                    disabled={busy === 'probe'}
                    className="shrink-0 rounded-lg border border-emerald-600/30 px-2 py-1.5 text-[11px] font-medium text-emerald-700 hover:bg-emerald-500/10 disabled:opacity-50 dark:text-emerald-400"
                  >
                    {busy === 'probe' ? <Loader2 className="h-3 w-3 animate-spin" /> : t('bridge_step2_test')}
                  </button>
                </div>
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge tone="info">{providerLabel}</Badge>
                  {grants.length > 0 ? (
                    <Badge tone="ok">
                      <ShieldCheck className="h-3 w-3" />
                      {t('bridge_step3_connected').replace('{{n}}', String(grants.length))}
                    </Badge>
                  ) : (
                    <Badge tone="warn">
                      <Globe2 className="h-3 w-3" />
                      {t('bridge_stage_public_waiting')}
                    </Badge>
                  )}
                  {health && (
                    <Badge tone={healthTone}>
                      {(healthState === 'reconnecting' || healthState === 'warming') && (
                        <Loader2 className="h-3 w-3 animate-spin" />
                      )}
                      {healthLabel}
                    </Badge>
                  )}
                  {health?.last_error && healthState !== 'healthy' && healthState !== 'warming' && (
                    <span className="truncate text-[11px] text-rose-600 dark:text-rose-400">
                      {health.last_error}
                    </span>
                  )}
                </div>
                {grants.length === 0 ? (
                  <p className="flex items-start gap-1.5 text-[11px] leading-relaxed text-amber-700 dark:text-amber-400">
                    <Sparkles className="mt-0.5 h-3 w-3 shrink-0" />
                    {t('bridge_stage_public_waiting_hint')}
                  </p>
                ) : (
                  <p className="flex items-center gap-1.5 text-[11px] text-slate-500 dark:text-zinc-500">
                    <Sparkles className="h-3 w-3 shrink-0" />
                    {t('bridge_step2_copy_label')}
                  </p>
                )}
                {probe && <p className="text-[11px] text-slate-500 dark:text-zinc-500">{probe}</p>}
              </div>
            ) : (
              <div className="space-y-1 rounded-xl border border-slate-200/80 bg-slate-50/70 px-3 py-2.5 dark:border-white/[0.08] dark:bg-white/[0.03]">
                <div className="text-[10px] text-slate-500 dark:text-zinc-500">
                  {t('bridge_step2_local_fallback')}
                </div>
                <div className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 select-all truncate font-mono text-[11px] text-slate-700 dark:text-zinc-300">
                    {localEndpoint}
                  </span>
                  <button
                    onClick={() => void copy(localEndpoint, 'local')}
                    className="shrink-0 rounded-lg border border-slate-200 p-1.5 text-slate-600 hover:bg-slate-100 disabled:opacity-40 dark:border-white/[0.08] dark:text-zinc-300 dark:hover:bg-white/[0.06]"
                  >
                    {copied === 'local' ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </StepCard>

      {/* ---------- Step 3：配对码 ---------- */}
      <StepCard
        step={3}
        done={s3Done}
        active={running && !s3Done}
        title={t('bridge_step3_title')}
        subtitle={t('bridge_step3_desc')}
        right={
          s3Done ? (
            <Badge tone="ok">
              <ShieldCheck className="h-3 w-3" />
              {t('bridge_step3_connected').replace('{{n}}', String(grants.length))}
            </Badge>
          ) : undefined
        }
      >
        {!running ? (
          <p className="rounded-xl border border-dashed border-slate-300/70 px-3 py-4 text-center text-xs text-slate-400 dark:border-white/[0.1] dark:text-zinc-600">
            {t('bridge_step3_need_start')}
          </p>
        ) : (
          <div className="space-y-3">
            <div className="space-y-2 rounded-xl border border-slate-200/80 bg-slate-50/70 p-3 dark:border-white/[0.08] dark:bg-white/[0.02]">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="text-xs font-semibold text-slate-800 dark:text-zinc-100">
                  {t('bridge_guide_title')}
                </span>
                <div className="flex items-center gap-1 rounded-lg bg-slate-200/70 p-0.5 dark:bg-white/[0.08]">
                  <button
                    type="button"
                    onClick={() => setClientGuide('gemini')}
                    className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
                      clientGuide === 'gemini'
                        ? 'bg-white text-slate-900 shadow-sm dark:bg-white/[0.14] dark:text-zinc-100'
                        : 'text-slate-500 hover:text-slate-800 dark:text-zinc-400 dark:hover:text-zinc-200'
                    }`}
                  >
                    {t('bridge_guide_gemini')}
                  </button>
                  <button
                    type="button"
                    onClick={() => setClientGuide('claude')}
                    className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
                      clientGuide === 'claude'
                        ? 'bg-white text-slate-900 shadow-sm dark:bg-white/[0.14] dark:text-zinc-100'
                        : 'text-slate-500 hover:text-slate-800 dark:text-zinc-400 dark:hover:text-zinc-200'
                    }`}
                  >
                    {t('bridge_guide_claude')}
                  </button>
                </div>
              </div>
              <p className="text-[11px] leading-relaxed text-slate-600 dark:text-zinc-300">
                {clientGuide === 'gemini'
                  ? t('bridge_guide_gemini_path')
                  : t('bridge_guide_claude_path')}
              </p>
              <ol className="list-decimal space-y-1 pl-4 text-[11px] leading-relaxed text-slate-500 dark:text-zinc-400">
                <li>
                  {clientGuide === 'gemini'
                    ? t('bridge_guide_gemini_step1')
                    : t('bridge_guide_claude_step1')}
                </li>
                <li>{t('bridge_guide_step2')}</li>
                <li>{t('bridge_guide_step3')}</li>
              </ol>
              <div className="flex flex-wrap items-center gap-2">
                <button
                  type="button"
                  onClick={() =>
                    void api.openExternalUrl(
                      clientGuide === 'gemini' ? GEMINI_APP_URL : CLAUDE_CONNECTORS_URL
                    )
                  }
                  className={ghostBtn}
                >
                  <ExternalLink className="h-3.5 w-3.5" />
                  {clientGuide === 'gemini'
                    ? t('bridge_guide_open_gemini')
                    : t('bridge_guide_open_claude')}
                </button>
              </div>
              {tunnelReady && mcpEndpoint && (
                <p className="text-[11px] text-slate-500 dark:text-zinc-400">
                  {t('bridge_step3_copy_above_hint')}
                </p>
              )}
            </div>

            {!tunnelReady && (
              <p className="rounded-xl border border-amber-500/25 bg-amber-500/[0.06] px-3 py-2 text-[11px] leading-relaxed text-amber-700 dark:text-amber-400">
                {t('bridge_step3_need_public')}
              </p>
            )}

            {s3Done && (
              <p className="text-[11px] text-slate-500 dark:text-zinc-500">{t('bridge_step3_authorized_hint')}</p>
            )}
            <div className="flex flex-col gap-3 sm:flex-row sm:items-center">
              <div className="min-h-[72px] flex-1 rounded-xl border border-dashed border-slate-300/80 px-3 py-3 text-center dark:border-white/[0.12]">
                {pairing ? (
                  <>
                    <button
                      onClick={() => void copy(pairing.code, 'pairing')}
                      className="select-all font-mono text-2xl tracking-[0.2em] text-slate-900 dark:text-zinc-100"
                      title={t('bridge_pairing_hint')}
                    >
                      {pairing.code}
                    </button>
                    <div className="mt-2 flex items-center justify-center gap-1.5 text-[11px] text-slate-500 dark:text-zinc-500">
                      <Clock className="h-3 w-3" />
                      {t('bridge_pairing_left').replace('{{s}}', String(pairingLeft))}
                    </div>
                    <div className="mx-auto mt-2 h-1 w-full max-w-[220px] overflow-hidden rounded-full bg-slate-200 dark:bg-white/10">
                      <div
                        className="h-full rounded-full bg-blue-500 transition-[width] duration-1000 ease-linear"
                        style={{ width: `${Math.min(100, (pairingLeft / 120) * 100)}%` }}
                      />
                    </div>
                  </>
                ) : (
                  <div className="flex h-full items-center justify-center py-1 text-xs text-slate-400 dark:text-zinc-600">
                    {t('bridge_pairing_empty')}
                  </div>
                )}
              </div>
              <button
                onClick={() => void handlePairing()}
                disabled={busy === 'pairing'}
                className={`shrink-0 ${primaryBtn}`}
              >
                {busy === 'pairing' ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <KeyRound className="h-3.5 w-3.5" />
                )}
                {t('bridge_pairing_gen_copy')}
              </button>
            </div>
            <p className="text-[11px] leading-relaxed text-slate-400 dark:text-zinc-600">
              {t('bridge_pairing_hint')}
            </p>
            {s3Done && (
              <div className="space-y-2 rounded-xl border border-emerald-500/25 bg-emerald-500/[0.05] p-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs font-semibold text-emerald-700 dark:text-emerald-300">
                    {t('bridge_verify_title')}
                  </span>
                  <button
                    type="button"
                    onClick={() => void copy(readonlyTestPrompt, 'verify')}
                    className="inline-flex items-center gap-1 rounded-lg border border-emerald-600/30 px-2.5 py-1.5 text-[11px] font-medium text-emerald-700 hover:bg-emerald-500/10 dark:text-emerald-400"
                  >
                    {copied === 'verify' ? <Check className="h-3 w-3" /> : <Copy className="h-3 w-3" />}
                    {copied === 'verify' ? t('bridge_copied') : t('bridge_copy_verify_prompt')}
                  </button>
                </div>
                <pre className="whitespace-pre-wrap rounded-lg bg-white/80 p-2.5 font-mono text-[11px] leading-relaxed text-slate-700 dark:bg-black/30 dark:text-zinc-200">
                  {readonlyTestPrompt}
                </pre>
                <p className="text-[11px] leading-relaxed text-slate-500 dark:text-zinc-400">
                  {t('bridge_verify_hint')}
                </p>
              </div>
            )}
          </div>
        )}
      </StepCard>
      </>
      )}

      {/* ---------- 管理区：3 Tab（日常态直出首屏；首次未启动且无记录时默认折叠） ---------- */}
      {showManageSection ? (
      <section className="rounded-2xl border border-slate-200/80 bg-white/80 p-5 shadow-[0_1px_2px_rgba(15,23,42,0.04)] backdrop-blur-xl dark:border-white/[0.08] dark:bg-[#141419]/80">
        <header className="mb-3 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-slate-100 text-slate-600 dark:bg-white/[0.06] dark:text-zinc-300">
              <History className="h-4 w-4" />
            </span>
            <h2 className="text-sm font-semibold text-slate-900 dark:text-zinc-100">
              {t('bridge_manage_title')}
            </h2>
          </div>
          <div className="flex items-center gap-2">
            {tab === 'grants' && grants.length > 0 && (
              <button
                onClick={() =>
                  void run('revoke-all', async () => {
                    await api.bridgeRevokeAllGrants();
                    await refreshGrants();
                    flash(t('bridge_revoked_all'));
                  })
                }
                disabled={busy === 'revoke-all'}
                className="inline-flex items-center gap-1.5 rounded-lg border border-rose-500/25 px-2.5 py-1.5 text-[11px] text-rose-600 hover:bg-rose-500/[0.08] disabled:opacity-40 dark:text-rose-400"
              >
                <Trash2 className="h-3.5 w-3.5" />
                {t('bridge_revoke_all')}
              </button>
            )}
            <div className="flex items-center gap-1 rounded-lg bg-slate-100 p-0.5 dark:bg-white/[0.06]">
              {manageTabs.map((item) => (
                <button
                  key={item.key}
                  onClick={() => setTab(item.key)}
                  className={`rounded-md px-2.5 py-1 text-[11px] font-medium transition-colors ${
                    tab === item.key
                      ? 'bg-white text-slate-900 shadow-sm dark:bg-white/[0.12] dark:text-zinc-100'
                      : 'text-slate-500 hover:text-slate-800 dark:text-zinc-500 dark:hover:text-zinc-300'
                  }`}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>
        </header>

        {tab === 'grants' &&
          (grants.length === 0 ? (
            <p className="py-6 text-center text-xs text-slate-400 dark:text-zinc-600">
              {t('bridge_grants_empty')}
            </p>
          ) : (
            <ul className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
              {grants.map((g) => (
                <li key={g.family_id} className="flex items-center justify-between gap-3 py-2.5">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2 truncate text-xs font-medium text-slate-800 dark:text-zinc-200">
                      <ShieldCheck className="h-3.5 w-3.5 shrink-0 text-emerald-500" />
                      {g.client_name}
                      {g.alias && (
                        <span className="rounded bg-slate-100 px-1.5 py-0.5 text-[10px] text-slate-500 dark:bg-white/[0.06] dark:text-zinc-400">
                          {g.alias}
                        </span>
                      )}
                    </div>
                    <div className="mt-0.5 truncate font-mono text-[10px] text-slate-400 dark:text-zinc-600">
                      {g.redirect_host} · {t('bridge_grant_created')} {fmtTime(g.created_at)} ·{' '}
                      {t('bridge_grant_seen')} {fmtTime(g.last_seen_at)}
                    </div>
                  </div>
                  <button
                    onClick={() =>
                      void run(`revoke-${g.family_id}`, async () => {
                        await api.bridgeRevokeGrant(g.family_id);
                        await refreshGrants();
                        flash(t('bridge_revoked'));
                      })
                    }
                    disabled={busy === `revoke-${g.family_id}`}
                    title={t('bridge_revoke')}
                    className="shrink-0 rounded-lg border border-slate-200 p-1.5 text-slate-500 hover:border-rose-400/50 hover:text-rose-600 disabled:opacity-40 dark:border-white/[0.08] dark:text-zinc-400 dark:hover:text-rose-400"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </li>
              ))}
            </ul>
          ))}

        {tab === 'audit' &&
          (audit.length === 0 ? (
            <p className="py-6 text-center text-xs text-slate-400 dark:text-zinc-600">
              {t('bridge_audit_empty')}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-[11px]">
                <thead className="text-slate-400 dark:text-zinc-600">
                  <tr>
                    <th className="py-1.5 pr-3 font-medium">{t('bridge_th_time')}</th>
                    <th className="py-1.5 pr-3 font-medium">{t('bridge_th_tool')}</th>
                    <th className="py-1.5 pr-3 font-medium">{t('bridge_th_summary')}</th>
                    <th className="py-1.5 pr-3 font-medium">{t('bridge_th_status')}</th>
                    <th className="py-1.5 font-medium">{t('bridge_th_duration')}</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
                  {audit.map((a) => {
                    const label = TOOL_LABELS[a.tool_name];
                    return (
                      <tr key={a.id}>
                        <td className="whitespace-nowrap py-1.5 pr-3 font-mono text-slate-500 dark:text-zinc-500">
                          {fmtTime(a.ts)}
                        </td>
                        <td className="whitespace-nowrap py-1.5 pr-3 text-slate-800 dark:text-zinc-200">
                          {label ? (isZh ? label.zh : label.en) : a.tool_name}
                          {label && isZh && (
                            <span className="ml-1.5 font-mono text-[10px] text-slate-400 dark:text-zinc-600">
                              {a.tool_name}
                            </span>
                          )}
                        </td>
                        <td className="max-w-[380px] truncate py-1.5 pr-3 text-slate-600 dark:text-zinc-400">
                          {a.summary}
                        </td>
                        <td className="py-1.5 pr-3">
                          <Badge tone={a.ok ? 'ok' : 'warn'}>
                            {a.ok ? t('bridge_ok') : t('bridge_failed')}
                          </Badge>
                        </td>
                        <td className="whitespace-nowrap py-1.5 font-mono text-slate-500 dark:text-zinc-500">
                          {a.duration_ms} ms
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ))}

        {tab === 'checkpoints' &&
          (checkpoints.length === 0 ? (
            <p className="py-6 text-center text-xs text-slate-400 dark:text-zinc-600">
              {t('bridge_checkpoints_empty')}
            </p>
          ) : (
            <ul className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
              {checkpoints.map((c) => (
                <li key={c.id} className="flex items-center justify-between gap-3 py-2.5">
                  <div className="min-w-0">
                    <div className="flex items-center gap-2">
                      <span className="rounded bg-slate-100 px-1.5 py-0.5 font-mono text-[10px] uppercase text-slate-500 dark:bg-white/[0.06] dark:text-zinc-400">
                        {c.action}
                      </span>
                      <span className="truncate font-mono text-[11px] text-slate-800 dark:text-zinc-200">
                        {c.rel_path}
                      </span>
                    </div>
                    <div className="mt-0.5 font-mono text-[10px] text-slate-400 dark:text-zinc-600">
                      {fmtTime(c.created_at)} · {fmtSize(c.original_size)}
                    </div>
                  </div>
                  <div className="flex shrink-0 items-center gap-1.5">
                    <button
                      onClick={() => void handleDiff(c.id)}
                      disabled={busy === `diff-${c.id}`}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2 py-1.5 text-[11px] text-slate-600 hover:bg-slate-50 disabled:opacity-40 dark:border-white/[0.08] dark:text-zinc-300 dark:hover:bg-white/[0.05]"
                    >
                      {busy === `diff-${c.id}` ? (
                        <Loader2 className="h-3 w-3 animate-spin" />
                      ) : (
                        <FileDiff className="h-3 w-3" />
                      )}
                      {t('bridge_view_diff')}
                    </button>
                    <button
                      onClick={() => void handleRestore(c.id)}
                      disabled={busy === `restore-${c.id}`}
                      className="inline-flex items-center gap-1 rounded-lg border border-slate-200 px-2 py-1.5 text-[11px] text-slate-600 hover:border-blue-400/50 hover:text-blue-600 disabled:opacity-40 dark:border-white/[0.08] dark:text-zinc-300 dark:hover:text-blue-400"
                    >
                      {busy === `restore-${c.id}` ? (
                        <Loader2 className="h-3 w-3 animate-spin" />
                      ) : (
                        <RotateCcw className="h-3 w-3" />
                      )}
                      {t('bridge_restore_btn')}
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          ))}
      </section>
      ) : (
        <button
          type="button"
          onClick={() => setManageExpanded(true)}
          className="w-full rounded-2xl border border-slate-200/80 bg-white/70 dark:border-white/[0.08] dark:bg-[#141419]/70 px-4 py-3 flex items-center justify-between gap-3 text-left hover:border-slate-300 dark:hover:border-white/[0.14] transition-colors"
        >
          <span className="flex items-center gap-2 text-xs font-semibold text-slate-700 dark:text-zinc-200">
            <History className="h-4 w-4 text-slate-400" />
            {t('bridge_manage_title')}
            <span className="text-[11px] font-normal text-slate-400 dark:text-zinc-500">
              (0)
            </span>
          </span>
          <span className="inline-flex items-center gap-1 text-[11px] text-slate-500 dark:text-zinc-400">
            {t('bridge_manage_show')}
            <ChevronDown className="h-3.5 w-3.5" />
          </span>
        </button>
      )}

      {/* ---------- 高级设置（默认折叠） ---------- */}
      <section className="rounded-2xl border border-slate-200/80 bg-white/60 dark:border-white/[0.08] dark:bg-[#141419]/60 backdrop-blur-xl">
        <button
          onClick={() => setShowAdvanced((v) => !v)}
          className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left"
        >
          <span className="flex min-w-0 items-center gap-2">
            <span className="text-xs font-semibold text-slate-700 dark:text-zinc-200">
              {t('bridge_advanced_title')}
            </span>
            <span className="truncate text-[11px] text-slate-400 dark:text-zinc-600">
              {advancedSummary}
            </span>
          </span>
          {showAdvanced ? (
            <ChevronUp className="h-4 w-4 shrink-0 text-slate-400 dark:text-zinc-500" />
          ) : (
            <ChevronDown className="h-4 w-4 shrink-0 text-slate-400 dark:text-zinc-500" />
          )}
        </button>

        {showAdvanced && (
          <div className="space-y-3 border-t border-slate-200/70 px-4 py-3 dark:border-white/[0.06]">
            <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
              <div className="flex items-center justify-between rounded-xl border border-slate-200/80 px-3 py-2.5 dark:border-white/[0.08]">
                <div>
                  <div className="text-xs font-medium text-slate-800 dark:text-zinc-200">
                    {t('bridge_autostart')}
                  </div>
                  <div className="text-[11px] text-slate-500 dark:text-zinc-500">
                    {t('bridge_autostart_desc')}
                  </div>
                </div>
                <Toggle
                  checked={config?.auto_start_with_app ?? true}
                  disabled={busy === 'autostart'}
                  onChange={(v) => void handleAutoStart(v)}
                />
              </div>
              <div className="flex items-center justify-between rounded-xl border border-slate-200/80 px-3 py-2.5 dark:border-white/[0.08]">
                <div>
                  <div className="text-xs font-medium text-slate-800 dark:text-zinc-200">
                    {t('bridge_auto_funnel')}
                  </div>
                  <div className="text-[11px] text-slate-500 dark:text-zinc-500">
                    {t('bridge_auto_funnel_desc')}
                  </div>
                </div>
                <Toggle
                  checked={config?.auto_tunnel_funnel ?? false}
                  disabled={busy === 'autotunnel'}
                  onChange={(v) => void handleAutoTunnel(v)}
                />
              </div>
              <div className="flex items-center justify-between rounded-xl border border-slate-200/80 px-3 py-2.5 dark:border-white/[0.08]">
                <div>
                  <div className="text-xs font-medium text-slate-800 dark:text-zinc-200">
                    {t('bridge_health_watch')}
                  </div>
                  <div className="text-[11px] text-slate-500 dark:text-zinc-500">
                    {t('bridge_health_watch_desc')}
                  </div>
                </div>
                <Toggle
                  checked={config?.health_watch_enabled ?? true}
                  disabled={busy === 'health-watch'}
                  onChange={(v) => void handleHealthWatch(v)}
                />
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2 rounded-xl border border-slate-200/80 px-3 py-2.5 dark:border-white/[0.08]">
              <Radio className="h-3.5 w-3.5 shrink-0 text-slate-400 dark:text-zinc-500" />
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="text-xs text-slate-700 dark:text-zinc-200">{t('bridge_public_base')}</span>
                  <Badge tone={tunnelReady ? 'ok' : 'off'}>{providerLabel}</Badge>
                  {tunnelReady && health && <Badge tone={healthTone}>{healthLabel}</Badge>}
                </div>
                <span className="truncate font-mono text-[11px] text-slate-400 dark:text-zinc-600">
                  {publicBase || '—'}
                </span>
                {tunnel?.funnel_target && (
                  <div className="truncate font-mono text-[10px] text-slate-400 dark:text-zinc-600">
                    {tunnel.funnel_target}
                  </div>
                )}
              </div>
              {provider === 'cloudflared_quick' && (
                <button onClick={() => void handleQuickTunnelStop()} disabled={busy === 'quick-tunnel'} className={ghostBtn}>
                  {busy === 'quick-tunnel' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Power className="h-3.5 w-3.5" />}
                  {t('bridge_quick_tunnel_stop')}
                </button>
              )}
              {tunnel?.funnel_active ? (
                <button onClick={() => void handleTunnelDisable()} disabled={busy === 'tunnel'} className={ghostBtn}>
                  {busy === 'tunnel' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Radio className="h-3.5 w-3.5" />}
                  {t('bridge_funnel_disable')}
                </button>
              ) : (
                <button onClick={() => void handleTunnelEnable()} disabled={busy === 'tunnel'} className={darkBtn}>
                  {busy === 'tunnel' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Radio className="h-3.5 w-3.5" />}
                  {t('bridge_funnel_enable')}
                </button>
              )}
            </div>

            <div>
              <label className="mb-1 block text-[11px] text-slate-500 dark:text-zinc-500">
                {t('bridge_redirect_hosts_label')}
              </label>
              <input
                value={redirectHosts}
                onChange={(e) => setRedirectHosts(e.target.value)}
                placeholder="mcp.example.com"
                className="w-full rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-800 outline-none focus:border-blue-400 dark:border-white/[0.08] dark:bg-white/[0.04] dark:text-zinc-200"
              />
            </div>

            <div className="grid grid-cols-1 items-end gap-2 md:grid-cols-[160px_1fr_auto]">
              <div>
                <label className="mb-1 block text-[11px] text-slate-500 dark:text-zinc-500">
                  {t('bridge_port_label')}
                </label>
                <input
                  value={portInput}
                  onChange={(e) => setPortInput(e.target.value.replace(/[^0-9]/g, ''))}
                  className="w-full rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-800 outline-none focus:border-blue-400 dark:border-white/[0.08] dark:bg-white/[0.04] dark:text-zinc-200"
                />
              </div>
              <div>
                <label className="mb-1 block text-[11px] text-slate-500 dark:text-zinc-500">
                  {t('bridge_public_override')}
                </label>
                <input
                  value={publicOverride}
                  onChange={(e) => setPublicOverride(e.target.value)}
                  placeholder="https://example.ts.net"
                  className="w-full rounded-lg border border-slate-200 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-800 outline-none focus:border-blue-400 dark:border-white/[0.08] dark:bg-white/[0.04] dark:text-zinc-200"
                />
              </div>
              <button onClick={() => void handleSaveNetwork()} disabled={busy === 'network'} className={darkBtn}>
                {busy === 'network' ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Check className="h-3.5 w-3.5" />}
                {t('bridge_save')}
              </button>
            </div>

            <p className="text-[11px] leading-relaxed text-slate-400 dark:text-zinc-600">
              {t('bridge_tunnel_hint')}
            </p>
          </div>
        )}
      </section>

      {/* ---------- 全能开发风险确认弹窗 ---------- */}
      {powerConfirmOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
          onClick={() => setPowerConfirmOpen(false)}
        >
          <div
            className="w-full max-w-md rounded-2xl border border-rose-500/30 bg-white p-4 shadow-2xl dark:border-rose-400/30 dark:bg-[#141419]"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center gap-2 text-sm font-semibold text-rose-600 dark:text-rose-400">
              <ShieldAlert className="h-4 w-4" />
              {t('bridge_power_confirm_title')}
            </div>
            <p className="mt-2 text-xs leading-relaxed text-slate-600 dark:text-zinc-300">
              {t('bridge_power_confirm_intro')}
            </p>
            <ul className="mt-2 space-y-1.5 rounded-xl border border-rose-500/20 bg-rose-500/[0.05] px-3 py-2 text-[11px] leading-relaxed text-slate-700 dark:text-zinc-200">
              <li>• {t('bridge_power_confirm_bullet_1')}</li>
              <li>• {t('bridge_power_confirm_bullet_2')}</li>
              <li>• {t('bridge_power_confirm_bullet_3')}</li>
            </ul>
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                onClick={() => setPowerConfirmOpen(false)}
                className={ghostBtn}
              >
                {t('bridge_power_confirm_cancel')}
              </button>
              <button
                type="button"
                onClick={() => {
                  setPowerConfirmOpen(false);
                  void handleProfile('power');
                }}
                disabled={busy === 'profile'}
                className="inline-flex items-center justify-center gap-1.5 rounded-xl bg-rose-600 px-3.5 py-2 text-xs font-semibold text-white hover:bg-rose-700 disabled:cursor-not-allowed disabled:opacity-50"
              >
                {busy === 'profile' ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <ShieldAlert className="h-3.5 w-3.5" />
                )}
                {t('bridge_power_confirm_ok')}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* ---------- 还原冲突确认 ---------- */}
      {restoreConflict && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
          onClick={() => setRestoreConflict(null)}
        >
          <div
            className="w-full max-w-md rounded-2xl border border-slate-200 bg-white p-4 shadow-2xl dark:border-white/[0.08] dark:bg-[#141419]"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="flex items-center gap-2 text-xs font-semibold text-amber-600 dark:text-amber-400">
              <AlertTriangle className="h-4 w-4" />
              {t('bridge_restore_conflict_title')}
            </div>
            <p className="mt-2 break-all text-[11px] leading-relaxed text-slate-600 dark:text-zinc-300">
              {restoreConflict.message}
            </p>
            {restoreConflict.error && (
              <div className="mt-3 flex items-start gap-2 rounded-xl border border-rose-500/25 bg-rose-500/[0.07] px-3 py-2 text-[11px] text-rose-600 dark:text-rose-400">
                <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span className="break-words">{restoreConflict.error}</span>
              </div>
            )}
            <div className="mt-4 flex justify-end gap-2">
              <button onClick={() => setRestoreConflict(null)} className={ghostBtn}>
                {t('bridge_restore_conflict_cancel')}
              </button>
              <button
                onClick={() => void handleRestore(restoreConflict.id, true)}
                disabled={busy === `restore-${restoreConflict.id}`}
                className={darkBtn}
              >
                {busy === `restore-${restoreConflict.id}` ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <RotateCcw className="h-3.5 w-3.5" />
                )}
                {t('bridge_restore_conflict_force')}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* ---------- Diff 弹窗 ---------- */}
      {diff && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
          onClick={() => setDiff(null)}
        >
          <div
            className="flex max-h-[80vh] w-full max-w-3xl flex-col rounded-2xl border border-slate-200 bg-white shadow-2xl dark:border-white/[0.08] dark:bg-[#141419]"
            onClick={(e) => e.stopPropagation()}
          >
            <header className="flex items-center justify-between gap-3 border-b border-slate-200/80 px-4 py-3 dark:border-white/[0.08]">
              <div className="min-w-0">
                <div className="truncate font-mono text-xs text-slate-800 dark:text-zinc-200">
                  {diff.rel_path}
                </div>
                <div className="text-[10px] text-slate-500 dark:text-zinc-500">
                  <ScrollText className="mr-1 inline h-3 w-3" />
                  {diff.action} · {diff.id}
                  {diff.truncated && (
                    <span className="ml-2 rounded bg-amber-500/12 px-1.5 py-0.5 text-amber-600 dark:text-amber-400">
                      truncated
                    </span>
                  )}
                </div>
              </div>
              <button
                onClick={() => setDiff(null)}
                className="shrink-0 rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 dark:hover:bg-white/[0.06]"
              >
                <X className="h-4 w-4" />
              </button>
            </header>
            <div className="flex-1 overflow-auto px-2 py-3 font-mono text-[11px] leading-relaxed">
              {diff.diff ? (
                diff.diff.split('\n').map((line, idx) => renderDiffLine(line, idx))
              ) : (
                <p className="px-2 text-slate-400 dark:text-zinc-600">{t('bridge_diff_empty')}</p>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
