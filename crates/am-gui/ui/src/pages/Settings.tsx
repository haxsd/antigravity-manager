import React, { useState, useEffect, useRef, useCallback } from 'react';
import {
  Settings2,
  Terminal,
  Database,
  Download,
  Upload,
  Trash2,
  Check,
  AppWindow,
  Github,
  BookOpen,
  ExternalLink,
  Copy,
  User,
  MessageCircle,
  RefreshCw,
  RotateCcw,
  Cpu,
  FolderOpen,
} from 'lucide-react';
import { api, APP_VERSION_FALLBACK, AppConfig, isTauri, SystemInfo, UpdateSnapshot } from '../api';
import { tUi } from '../i18n/ui';
import { ReleaseNotesView } from '../components/ReleaseNotesView';
import { TaskLogGuardCard } from '../components/TaskLogGuardCard';
import { ExecutorModelCard } from '../components/ExecutorModelCard';
import { ZOOM_LEVELS, DEFAULT_ZOOM, getStoredZoom, applyZoom, snapToClosestZoom } from '../utils/zoom';
import { saveUiZoom } from '../utils/uiState';
import { useHideClaudeQuota } from '../utils/quota';
import { detectOsPlatform, type PageNavIntent } from '../utils/uxHelpers';

interface SettingsProps {
  lang: string;
  navIntent?: PageNavIntent | null;
}

type SettingsSection = 'general' | 'quota' | 'client' | 'data';

const Toggle: React.FC<{ checked: boolean; onChange: (v: boolean) => void }> = ({ checked, onChange }) => (
  <button
    type="button"
    role="switch"
    aria-checked={checked}
    onClick={() => onChange(!checked)}
    className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 focus:outline-none ${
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

export const Settings: React.FC<SettingsProps> = ({ lang, navIntent }) => {
  const [hideClaudeQuota, setHideClaudeQuota] = useHideClaudeQuota();
  const [activeSection, setActiveSection] = useState<SettingsSection>('general');
  const [clientPathBusy, setClientPathBusy] = useState(false);
  const platform = detectOsPlatform(
    typeof navigator !== 'undefined' ? navigator.userAgent : '',
    typeof navigator !== 'undefined' ? navigator.platform : ''
  );

  useEffect(() => {
    if (!navIntent || navIntent.tab !== 'settings') return;
    if (navIntent.settingsSection) {
      setActiveSection(navIntent.settingsSection);
    }
  }, [navIntent]);
  const [savedNotice, setSavedNotice] = useState(false);
  const [saveError, setSaveError] = useState('');
  const [pageToast, setPageToast] = useState<{
    type: 'success' | 'error';
    message: string;
  } | null>(null);
  const [showPruneConfirm, setShowPruneConfirm] = useState(false);
  const pageToastTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [copiedCmd, setCopiedCmd] = useState<string | null>(null);
  const [updateSnapshot, setUpdateSnapshot] = useState<UpdateSnapshot | null>(null);
  const [autoCheckUpdates, setAutoCheckUpdates] = useState(true);
  const [appVersion, setAppVersion] = useState(APP_VERSION_FALLBACK);

  // 通用偏好状态
  const [pollInterval, setPollInterval] = useState<'5m' | '15m' | '30m' | 'manual'>('15m');
  const [autoSwitchEnabled, setAutoSwitchEnabled] = useState(false);
  const [autoSwitchThreshold, setAutoSwitchThreshold] = useState<number>(5);
  const [autoSwitchThresholdInput, setAutoSwitchThresholdInput] = useState<string>('5');
  const [autoSwitchNotify, setAutoSwitchNotify] = useState(true);
  const [defaultStrategy, setDefaultStrategy] = useState<
    'max-quota' | 'expiring-soon' | 'tier-first' | 'least-used' | 'custom-order'
  >('max-quota');
  const [defaultPool, setDefaultPool] = useState<'balanced' | 'claude' | 'gemini'>('balanced');
  const [launchAtLogin, setLaunchAtLogin] = useState(false);
  const [quietAutostart, setQuietAutostart] = useState(true);
  const [lightweightMode, setLightweightMode] = useState(false);
  const [trayMode, setTrayMode] = useState(true);
  const [trayClickAction, setTrayClickAction] = useState<'popover' | 'main' | 'menu'>('popover');
  const [closeToTray, setCloseToTray] = useState(true);
  const [uiZoom, setUiZoom] = useState<number>(() => getStoredZoom());

  // 自定义客户端路径状态
  const [customPaths, setCustomPaths] = useState<{
    app: string;
  }>({
    app: '',
  });
  const [launchArgsText, setLaunchArgsText] = useState('');

  // 系统遥测与默认路径信息（未获取到真实数据时保持中性占位，避免误导）
  const [systemInfoLoaded, setSystemInfoLoaded] = useState(false);
  const [systemInfo, setSystemInfo] = useState<SystemInfo>({
    db_size_bytes: 0,
    db_size_formatted: '--',
    total_logged_requests: 0,
    memory_usage_mb: 0,
    config_path: '~/.antigravity_tools/config.json',
    app_installed: false,
    app_path: '',
    app_live: false,
  });

  const configLoadedRef = useRef(false);
  const autoLaunchDirtyRef = useRef(false);
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());

  type PersistedSettingsState = {
    pollInterval: '5m' | '15m' | '30m' | 'manual';
    autoSwitchEnabled: boolean;
    autoSwitchThreshold: number;
    autoSwitchNotify: boolean;
    strategy: 'max-quota' | 'expiring-soon' | 'tier-first' | 'least-used' | 'custom-order';
    pool: 'balanced' | 'claude' | 'gemini';
    trayEnabled: boolean;
    trayClick: 'popover' | 'main' | 'menu';
    closeToTray: boolean;
    autoLaunch: boolean;
    quietAutostart: boolean;
    lightweightMode: boolean;
    autoCheckUpdates: boolean;
    customPaths: {
      app: string;
    };
    launchArgsText: string;
  };

  type ConfigOverrides = Partial<PersistedSettingsState>;

  const pendingOverridesRef = useRef<ConfigOverrides | null>(null);
  const latestStateRef = useRef<PersistedSettingsState>({
    pollInterval: '15m',
    autoSwitchEnabled: false,
    autoSwitchThreshold: 5,
    autoSwitchNotify: true,
    strategy: 'max-quota',
    pool: 'balanced',
    trayEnabled: true,
    trayClick: 'popover',
    closeToTray: true,
    autoLaunch: false,
    quietAutostart: true,
    lightweightMode: false,
    autoCheckUpdates: true,
    customPaths: { app: '' },
    launchArgsText: '',
  });

  const triggerSaved = useCallback(() => {
    setSavedNotice(true);
    setTimeout(() => setSavedNotice(false), 2000);
  }, []);

  const enqueueSave = useCallback((snapshot: PersistedSettingsState) => {
    const run = async () => {
      const effAutoSwitchThreshold = Math.min(
        50,
        Math.max(1, Math.round(snapshot.autoSwitchThreshold))
      );
      const intervalMinutes =
        snapshot.pollInterval === '5m'
          ? 5
          : snapshot.pollInterval === '15m'
            ? 15
            : 30;

      const existing = await api.getAppConfig().catch(() => null);

      const updated: AppConfig = {
        quota_polling: {
          enabled: snapshot.pollInterval !== 'manual',
          interval_minutes: intervalMinutes,
          active_only: existing?.quota_polling?.active_only ?? true,
        },
        auto_switch: {
          enabled: snapshot.autoSwitchEnabled,
          trigger_exhaustion_threshold: effAutoSwitchThreshold,
          trigger_on_rate_limit: existing?.auto_switch?.trigger_on_rate_limit ?? true,
          strategy: snapshot.strategy,
          pool: snapshot.pool,
          desktop_notification: snapshot.autoSwitchNotify,
        },
        custom_paths: {
          app: snapshot.customPaths.app.trim() || undefined,
        },
        tray: {
          enabled: snapshot.trayEnabled,
          left_click_action: snapshot.trayClick,
          close_to_tray: snapshot.closeToTray,
          auto_launch: snapshot.autoLaunch,
          quiet_autostart: snapshot.quietAutostart,
          lightweight_mode: snapshot.lightweightMode,
        },
        ui_state: existing?.ui_state,
        update: {
          auto_check: snapshot.autoCheckUpdates,
          check_interval_hours: existing?.update?.check_interval_hours ?? 24,
          last_check_time: existing?.update?.last_check_time ?? 0,
          skipped_version: existing?.update?.skipped_version ?? null,
        },
        bridge: existing?.bridge,
        executor: existing?.executor,
        launch_args: snapshot.launchArgsText
          .split(/\s+/)
          .map((s) => s.trim())
          .filter(Boolean),
      };

      try {
        await api.saveAppConfig(updated);
        setSaveError('');
        triggerSaved();
      } catch (e) {
        console.warn('Failed to save config:', e);
        setSaveError(String(e));
      }
    };

    saveQueueRef.current = saveQueueRef.current.then(run, run);
    return saveQueueRef.current;
  }, [triggerSaved]);

  // 加载真实配置与系统状态（配置独立优先加载，不阻塞保存）
  const loadConfigAndSystem = useCallback(async () => {
    const loadConfig = (async () => {
      try {
        const cfg = await api.getAppConfig();
        const loaded: PersistedSettingsState = { ...latestStateRef.current };

        if (cfg) {
          if (!cfg.quota_polling.enabled) {
            loaded.pollInterval = 'manual';
          } else {
            const mins = cfg.quota_polling.interval_minutes;
            if (mins <= 5) loaded.pollInterval = '5m';
            else if (mins <= 15) loaded.pollInterval = '15m';
            else loaded.pollInterval = '30m';
          }

          if (cfg.auto_switch) {
            loaded.autoSwitchEnabled = Boolean(cfg.auto_switch.enabled);
            const rawThreshold = cfg.auto_switch.trigger_exhaustion_threshold;
            if (typeof rawThreshold === 'number' && Number.isFinite(rawThreshold) && rawThreshold > 0) {
              const pct = rawThreshold <= 1 ? rawThreshold * 100 : rawThreshold;
              loaded.autoSwitchThreshold = Math.round(Math.min(50, Math.max(1, pct)));
            } else {
              loaded.autoSwitchThreshold = 5;
            }
            const s = (cfg.auto_switch.strategy || 'max-quota').toLowerCase();
            if (s === 'expiring-soon' || s === 'expiring_soon') loaded.strategy = 'expiring-soon';
            else if (s === 'tier-first' || s === 'tier_first') loaded.strategy = 'tier-first';
            else if (s === 'least-used' || s === 'least_used' || s === 'balanced') loaded.strategy = 'least-used';
            else if (s === 'custom-order' || s === 'custom_order' || s === 'custom' || s === 'order') loaded.strategy = 'custom-order';
            else loaded.strategy = 'max-quota';

            const p = (cfg.auto_switch.pool || 'balanced').toLowerCase();
            if (p === 'claude' || p === 'gemini') loaded.pool = p;
            else loaded.pool = 'balanced';

            loaded.autoSwitchNotify = cfg.auto_switch.desktop_notification ?? true;
          }

          if (cfg.custom_paths) {
            loaded.customPaths = {
              app: cfg.custom_paths.app || '',
            };
          }

          loaded.launchArgsText = Array.isArray(cfg.launch_args)
            ? cfg.launch_args.join(' ')
            : '';

          if (cfg.tray) {
            loaded.trayEnabled = cfg.tray.enabled ?? true;
            const act = (cfg.tray.left_click_action || 'popover').toLowerCase();
            if (act === 'main' || act === 'menu') {
              loaded.trayClick = act;
            } else {
              loaded.trayClick = 'popover';
            }
            loaded.closeToTray = cfg.tray.close_to_tray ?? true;
            loaded.quietAutostart = cfg.tray.quiet_autostart ?? true;
            loaded.lightweightMode = cfg.tray.lightweight_mode ?? false;
            if (typeof cfg.tray.auto_launch === 'boolean') {
              loaded.autoLaunch = cfg.tray.auto_launch;
            }
          }

          if (cfg.update && typeof cfg.update.auto_check === 'boolean') {
            loaded.autoCheckUpdates = cfg.update.auto_check;
          }

          if (typeof cfg.ui_state?.ui_zoom === 'number' && Number.isFinite(cfg.ui_state.ui_zoom)) {
            setUiZoom(snapToClosestZoom(cfg.ui_state.ui_zoom));
          }
        }

        const pending = pendingOverridesRef.current;
        pendingOverridesRef.current = null;
        const merged: PersistedSettingsState = pending ? { ...loaded, ...pending } : loaded;
        latestStateRef.current = merged;

        setPollInterval(merged.pollInterval);
        setAutoSwitchEnabled(merged.autoSwitchEnabled);
        setAutoSwitchThreshold(merged.autoSwitchThreshold);
        setAutoSwitchThresholdInput(String(merged.autoSwitchThreshold));
        setAutoSwitchNotify(merged.autoSwitchNotify);
        setDefaultStrategy(merged.strategy);
        setDefaultPool(merged.pool);
        setCustomPaths(merged.customPaths);
        setLaunchArgsText(merged.launchArgsText);
        setTrayMode(merged.trayEnabled);
        setTrayClickAction(merged.trayClick);
        setCloseToTray(merged.closeToTray);
        setQuietAutostart(merged.quietAutostart);
        setLightweightMode(merged.lightweightMode);
        if (!autoLaunchDirtyRef.current) {
          setLaunchAtLogin(merged.autoLaunch);
        }
        setAutoCheckUpdates(merged.autoCheckUpdates);

        configLoadedRef.current = true;
        if (pending) {
          void enqueueSave(merged);
        }
      } catch (e) {
        console.warn('Settings config load fallback:', e);
        configLoadedRef.current = true;
        const pending = pendingOverridesRef.current;
        pendingOverridesRef.current = null;
        if (pending) {
          const merged: PersistedSettingsState = { ...latestStateRef.current, ...pending };
          latestStateRef.current = merged;
          void enqueueSave(merged);
        }
      }
    })();

    const loadAutoLaunch = (async () => {
      try {
        const autoEnabled = await api.isAutoLaunchEnabled();
        if (!autoLaunchDirtyRef.current) {
          setLaunchAtLogin(autoEnabled);
          latestStateRef.current = { ...latestStateRef.current, autoLaunch: autoEnabled };
        }
      } catch {}
    })();

    const loadSystemInfo = (async () => {
      try {
        const sys = await api.getSystemInfo();
        if (sys) {
          setSystemInfo(sys);
          setSystemInfoLoaded(true);
          if (sys.app_version) {
            setAppVersion(sys.app_version);
          }
        }
      } catch (e) {
        console.warn('Settings system info load fallback:', e);
      }
    })();

    const loadAppVersion = (async () => {
      try {
        const ver = await api.getAppVersion();
        if (ver) setAppVersion(ver);
      } catch {
        // ignore fallback
      }
    })();

    await Promise.all([loadConfig, loadAutoLaunch, loadSystemInfo, loadAppVersion]);
  }, [enqueueSave]);

  useEffect(() => {
    loadConfigAndSystem();
  }, [loadConfigAndSystem]);

  useEffect(() => {
    const onZoomChange = (e: Event) => {
      const custom = e as CustomEvent<number>;
      if (typeof custom.detail === 'number' && Number.isFinite(custom.detail)) {
        setUiZoom(snapToClosestZoom(custom.detail));
      }
    };
    window.addEventListener('app-ui-zoom-change', onZoomChange);
    return () => window.removeEventListener('app-ui-zoom-change', onZoomChange);
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void api.getUpdateState().then((snap) => {
      if (!disposed) setUpdateSnapshot(snap);
    }).catch(() => {});

    if (isTauri()) {
      import('@tauri-apps/api/event').then(async ({ listen }) => {
        const off = await listen<UpdateSnapshot>('updater://state', (evt) => {
          if (!disposed && evt.payload) {
            setUpdateSnapshot(evt.payload);
          }
        });
        if (disposed) {
          off();
        } else {
          unlisten = off;
        }
      });
    }

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // 当用户调节设置时，自动持久化写回 config.json
  const persistConfig = useCallback(async (overrides?: ConfigOverrides) => {
    if (overrides && 'autoLaunch' in overrides) {
      autoLaunchDirtyRef.current = true;
    }
    if (!configLoadedRef.current) {
      pendingOverridesRef.current = {
        ...(pendingOverridesRef.current || {}),
        ...(overrides || {}),
      };
      return;
    }

    const next: PersistedSettingsState = {
      ...latestStateRef.current,
      ...(overrides || {}),
    };
    latestStateRef.current = next;
    await enqueueSave(next);
  }, [enqueueSave]);

  const handleCopy = (cmd: string) => {
    navigator.clipboard?.writeText(cmd);
    setCopiedCmd(cmd);
    setTimeout(() => setCopiedCmd(null), 1500);
  };

  const showToast = useCallback((type: 'success' | 'error', message: string) => {
    if (pageToastTimer.current) clearTimeout(pageToastTimer.current);
    setPageToast({ type, message });
    pageToastTimer.current = setTimeout(() => setPageToast(null), 3500);
  }, []);

  useEffect(() => {
    return () => {
      if (pageToastTimer.current) clearTimeout(pageToastTimer.current);
    };
  }, []);

  useEffect(() => {
    if (!showPruneConfirm) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setShowPruneConfirm(false);
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [showPruneConfirm]);

  const handleExportBackup = async () => {
    try {
      const data = await api.exportAccountsBackup();
      const blob = new Blob([data], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `antigravity-accounts-backup-${new Date().toISOString().slice(0, 10)}.json`;
      a.click();
      URL.revokeObjectURL(url);
    } catch (e: any) {
      showToast('error', tUi(lang, 'toast_export_failed') + (e?.message || String(e)));
    }
  };

  const handleImportBackup = () => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.json';
    input.onchange = async (e: any) => {
      const file = e.target.files?.[0];
      if (!file) return;
      const reader = new FileReader();
      reader.onload = async (evt) => {
        try {
          const content = evt.target?.result as string;
          const res = await api.importAccountsBackup(content);
          showToast(
            'success',
            tUi(lang, 'toast_import_report', {
              imported: res.imported,
              overwritten: res.overwritten,
              skipped: res.skipped,
            })
          );
        } catch (err: any) {
          showToast('error', tUi(lang, 'toast_import_failed') + (err?.message || String(err)));
        }
      };
      reader.readAsText(file);
    };
    input.click();
  };

  const handlePruneLogs = () => {
    setShowPruneConfirm(true);
  };

  const executePruneLogs = async () => {
    setShowPruneConfirm(false);
    try {
      await api.pruneLogs(30);
      showToast('success', tUi(lang, 'settings_saved'));
    } catch (e: any) {
      showToast('error', tUi(lang, 'settings_prune_logs_failed') + (e?.message || String(e)));
    }
  };

  const handlePickClientFolder = async () => {
    if (!isTauri() || clientPathBusy) return;
    setClientPathBusy(true);
    try {
      const folder = await api.pickWorkspaceFolder();
      if (folder) {
        const next = { app: folder };
        setCustomPaths(next);
        void persistConfig({ customPaths: next });
      }
    } catch (e) {
      console.warn('pick client folder failed:', e);
    } finally {
      setClientPathBusy(false);
    }
  };

  const navItems: { id: SettingsSection; label: string; icon: React.FC<{ className?: string }> }[] = [
    {
      id: 'general',
      label: tUi(lang, 'settings_tab_general'),
      icon: Settings2,
    },
    {
      id: 'quota',
      label: tUi(lang, 'settings_tab_quota'),
      icon: RefreshCw,
    },
    {
      id: 'client',
      label: tUi(lang, 'settings_tab_client'),
      icon: Cpu,
    },
    {
      id: 'data',
      label: tUi(lang, 'settings_tab_data'),
      icon: Database,
    },
  ];

  return (
    <div className="w-full max-w-[1400px] mx-auto px-4 py-3 flex flex-col gap-3 select-none animate-in fade-in-30 duration-200">
      {/* 顶部极简 Tab 导航栏 */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="inline-flex items-center p-1 rounded-xl bg-slate-200/70 dark:bg-[#16181e] border border-slate-200/80 dark:border-white/[0.09] shadow-2xs overflow-x-auto">
          {navItems.map((item) => {
            const Icon = item.icon;
            const isSelected = activeSection === item.id;
            return (
              <button
                key={item.id}
                onClick={() => setActiveSection(item.id)}
                className={`px-3.5 py-1.5 rounded-lg text-[11.5px] font-medium transition-all flex items-center gap-1.5 shrink-0 cursor-pointer ${
                  isSelected
                    ? 'bg-white dark:bg-[#1f2128] text-blue-600 dark:text-blue-400 font-semibold shadow-xs'
                    : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-200'
                }`}
              >
                <Icon className="w-3.5 h-3.5" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>

        {/* 仅在正在保存 / 已保存 / 失败时给出轻量反馈，不再常驻 config.json 技术胶囊 */}
        {(saveError || savedNotice) && (
          <div className="px-2.5 py-1 rounded-full bg-white dark:bg-[#16181e] border border-slate-200/80 dark:border-white/[0.10] text-[10px] flex items-center gap-1.5 shrink-0 shadow-2xs">
            {saveError ? (
              <span role="alert" className="text-red-600 dark:text-red-400 font-medium">{saveError}</span>
            ) : (
              <span className="text-emerald-600 dark:text-emerald-400 flex items-center gap-0.5 font-sans font-semibold">
                <Check className="w-3 h-3" />
                {tUi(lang, 'settings_saved')}
              </span>
            )}
          </div>
        )}
      </div>

      {/* 主设置内容区 */}
      <section className="flex flex-col gap-3">
        {/* ========================================================= */}
        {/* TAB 1: 通用偏好 (静默轮询 + 系统行为 + 宿主路径自定义)     */}
        {/* ========================================================= */}
        {activeSection === 'general' && (
          <div className="flex flex-col gap-3">
            {/* 配额保鲜与系统行为卡片 */}
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-2xs flex flex-col gap-3">
              <div className="pb-1.5 border-b border-gray-100 dark:border-white/5">
                <h3 className="text-xs font-bold text-gray-900 dark:text-zinc-100">
                  {tUi(lang, 'settings_tab_general')}
                </h3>
              </div>

              {/* 界面与字体等比例缩放 */}
              <div className="flex flex-wrap items-center justify-between gap-4 py-1">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-1.5 sm:gap-2">
                    <span className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, 'settings_ui_zoom_title')}
                    </span>
                    <span className="px-1.5 py-0.5 rounded bg-gray-100 dark:bg-white/[0.06] text-[9.5px] font-mono text-gray-500 dark:text-zinc-400 whitespace-nowrap shrink-0">
                      {platform === 'mac' ? 'Cmd + / - / 0' : 'Ctrl + / - / 0'}
                    </span>
                  </div>
                  <div className="text-[10px] text-gray-400">
                    {tUi(lang, 'settings_ui_zoom_desc')}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <select
                    aria-label={tUi(lang, 'settings_ui_zoom_title')}
                    value={uiZoom}
                    onChange={(e) => {
                      const nextZoom = snapToClosestZoom(Number(e.target.value));
                      setUiZoom(nextZoom);
                      applyZoom(nextZoom);
                      saveUiZoom(nextZoom);
                      triggerSaved();
                    }}
                    className="px-2.5 py-1.5 rounded-lg bg-gray-100 dark:bg-[#22242b] border border-gray-200/80 dark:border-white/[0.08] text-[11px] font-mono font-semibold text-gray-800 dark:text-zinc-100 focus:outline-none focus:ring-2 focus:ring-blue-500/40 cursor-pointer"
                  >
                    {ZOOM_LEVELS.map((level) => (
                      <option key={level} value={level}>
                        {level}%
                        {level === DEFAULT_ZOOM
                          ? ` (${tUi(lang, 'settings_ui_zoom_default')})`
                          : level === 100
                            ? ` (${tUi(lang, 'settings_ui_zoom_standard')})`
                            : ''}
                      </option>
                    ))}
                  </select>
                  {uiZoom !== DEFAULT_ZOOM && (
                    <button
                      type="button"
                      onClick={() => {
                        setUiZoom(DEFAULT_ZOOM);
                        applyZoom(DEFAULT_ZOOM);
                        saveUiZoom(DEFAULT_ZOOM);
                        triggerSaved();
                      }}
                      title={tUi(lang, 'settings_ui_zoom_reset')}
                      className="px-2 py-1 rounded-md text-[10px] font-medium bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/[0.10] text-gray-600 dark:text-zinc-300 transition-colors cursor-pointer"
                    >
                      {tUi(lang, 'settings_ui_zoom_reset')}
                    </button>
                  )}
                </div>
              </div>

              {/* 开机自启动 + 免打扰启动（留在托盘） */}
              <div className="flex flex-col gap-2.5 pt-2 border-t border-gray-100 dark:border-white/5">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, 'settings_launch_at_login')}
                    </div>
                    <div className="text-[10px] text-gray-400">
                      {tUi(lang, 'settings_launch_at_login_desc')}
                    </div>
                  </div>
                  <Toggle
                    checked={launchAtLogin}
                    onChange={async (v) => {
                      setLaunchAtLogin(v);
                      try {
                        await api.toggleAutoLaunch(v);
                      } catch (e) {
                        console.warn('toggleAutoLaunch failed:', e);
                      }
                      persistConfig({ autoLaunch: v });
                    }}
                  />
                </div>

                {launchAtLogin && (
                  <div className="ml-3 pl-3 border-l-2 border-blue-500/20 dark:border-blue-400/20 flex items-center justify-between gap-4">
                    <div>
                      <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                        {tUi(lang, 'settings_quiet_autostart')}
                      </div>
                      <div className="text-[9.5px] text-gray-400 leading-relaxed">
                        {tUi(lang, 'settings_quiet_autostart_desc')}
                      </div>
                    </div>
                    <Toggle
                      checked={quietAutostart}
                      onChange={(v) => {
                        setQuietAutostart(v);
                        persistConfig({ quietAutostart: v });
                      }}
                    />
                  </div>
                )}
              </div>

              {/* 菜单栏常驻与自定义点击行为 */}
              <div className="flex flex-col gap-2.5 pt-2 border-t border-gray-100 dark:border-white/5">
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, platform === 'mac' ? 'settings_menubar_popover' : 'settings_tray_win_title')}
                    </div>
                    <div className="text-[10px] text-gray-400">
                      {tUi(lang, platform === 'mac' ? 'settings_menubar_popover_desc' : 'settings_tray_win_desc')}
                    </div>
                  </div>
                  <Toggle
                    checked={trayMode}
                    onChange={(v) => {
                      setTrayMode(v);
                      persistConfig({ trayEnabled: v });
                    }}
                  />
                </div>

                {trayMode && (
                  <div className="ml-3 pl-3 border-l-2 border-blue-500/20 dark:border-blue-400/20 flex flex-col gap-2">
                    {/* 托盘左键点击行为 */}
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div>
                        <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                          {tUi(lang, 'settings_tray_click_title')}
                        </div>
                        <div className="text-[9.5px] text-gray-400">
                          {tUi(lang, 'settings_tray_click_desc')}
                        </div>
                      </div>
                      <div className="inline-flex p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                        {(
                          [
                            { id: 'popover', key: 'settings_tray_click_popover' },
                            { id: 'main', key: 'settings_tray_click_main' },
                            { id: 'menu', key: 'settings_tray_click_menu' },
                          ] as const
                        ).map((item) => (
                          <button
                            key={item.id}
                            onClick={() => {
                              setTrayClickAction(item.id);
                              persistConfig({ trayClick: item.id });
                            }}
                            className={`px-2.5 py-1 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                              trayClickAction === item.id
                                ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                                : 'text-gray-500 dark:text-zinc-400'
                            }`}
                          >
                            {tUi(lang, item.key)}
                          </button>
                        ))}
                      </div>
                    </div>

                    {/* 主窗口关闭按钮行为 */}
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div>
                        <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                          {tUi(lang, 'settings_close_action_title')}
                        </div>
                        <div className="text-[9.5px] text-gray-400">
                          {tUi(lang, 'settings_close_action_desc')}
                        </div>
                      </div>
                      <div className="inline-flex p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                        {(
                          [
                            { val: true, key: 'settings_close_hide' },
                            { val: false, key: 'settings_close_quit' },
                          ] as const
                        ).map((item) => (
                          <button
                            key={String(item.val)}
                            onClick={() => {
                              setCloseToTray(item.val);
                              persistConfig({ closeToTray: item.val });
                            }}
                            className={`px-2.5 py-1 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                              closeToTray === item.val
                                ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                                : 'text-gray-500 dark:text-zinc-400'
                            }`}
                          >
                            {tUi(lang, item.key)}
                          </button>
                        ))}
                      </div>
                    </div>
                    {/* 轻量模式（释放前端进程） */}
                    <div className="flex items-center justify-between gap-4 pt-1 border-t border-gray-100/80 dark:border-white/[0.04]">
                      <div>
                        <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                          {tUi(lang, 'settings_lightweight_title')}
                        </div>
                        <div className="text-[9.5px] text-gray-400">
                          {tUi(lang, 'settings_lightweight_desc')}
                        </div>
                      </div>
                      <Toggle
                        checked={lightweightMode}
                        onChange={(v) => {
                          setLightweightMode(v);
                          persistConfig({ lightweightMode: v });
                        }}
                      />
                    </div>
                  </div>
                )}
              </div>
            </div>
          </div>
        )}

        {activeSection === 'quota' && (
          <div className="flex flex-col gap-3">
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-2xs flex flex-col gap-3">
              <div className="pb-1.5 border-b border-gray-100 dark:border-white/5">
                <h3 className="text-xs font-bold text-gray-900 dark:text-zinc-100">
                  {tUi(lang, 'settings_tab_quota')}
                </h3>
              </div>
              {/* 静默配额轮询 */}
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0">
                  <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                    {tUi(lang, 'settings_polling_title')}
                  </div>
                  <div className="text-[10px] text-gray-400">
                    {tUi(lang, 'settings_polling_desc')}
                  </div>
                </div>
                <div className="inline-flex max-w-full overflow-x-auto no-scrollbar p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                  {(['5m', '15m', '30m', 'manual'] as const).map((intv) => (
                    <button
                      key={intv}
                      type="button"
                      onClick={() => {
                        setPollInterval(intv);
                        persistConfig({ pollInterval: intv });
                      }}
                      className={`px-2.5 py-1 rounded-md text-[10px] font-mono font-semibold whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                        pollInterval === intv
                          ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                          : 'text-gray-500 dark:text-zinc-400'
                      }`}
                    >
                      {intv === 'manual' ? tUi(lang, 'settings_manual') : intv}
                    </button>
                  ))}
                </div>
              </div>

              {/* 配额耗尽自动切号 */}
              <div className="flex flex-col gap-2.5 pt-2 border-t border-gray-100 dark:border-white/5">
                <div className="flex items-center justify-between gap-4">
                  <div>
                    <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, 'settings_auto_switch_title')}
                    </div>
                    <div className="text-[10px] text-gray-400">
                      {tUi(lang, 'settings_auto_switch_desc')}
                    </div>
                  </div>
                  <Toggle
                    checked={autoSwitchEnabled}
                    onChange={(v) => {
                      setAutoSwitchEnabled(v);
                      persistConfig({ autoSwitchEnabled: v });
                    }}
                  />
                </div>

                {autoSwitchEnabled && (
                  <div className="ml-3 pl-3 border-l-2 border-blue-500/20 dark:border-blue-400/20 flex flex-col gap-2.5">
                    {/* 触发切号阈值 */}
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div>
                        <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                          {tUi(lang, 'settings_auto_switch_threshold_title')}
                        </div>
                        <div className="text-[9.5px] text-gray-400">
                          {tUi(lang, 'settings_auto_switch_threshold_desc')}
                        </div>
                      </div>
                      <div className="flex items-center gap-2">
                        <div className="inline-flex p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                          {([5, 10, 15, 20] as const).map((pct) => (
                            <button
                              key={pct}
                              type="button"
                              onClick={() => {
                                setAutoSwitchThreshold(pct);
                                setAutoSwitchThresholdInput(String(pct));
                                persistConfig({ autoSwitchThreshold: pct });
                              }}
                              className={`px-2 py-1 rounded-md text-[10px] font-mono font-semibold transition-all cursor-pointer ${
                                autoSwitchThreshold === pct
                                  ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                                  : 'text-gray-500 dark:text-zinc-400'
                              }`}
                            >
                              {pct}%
                            </button>
                          ))}
                        </div>
                        <div className="inline-flex items-center gap-0.5 px-2 py-1 rounded-lg bg-gray-100 dark:bg-[#22242b] border border-gray-200/80 dark:border-white/[0.08]">
                          <input
                            type="number"
                            min={1}
                            max={50}
                            step={1}
                            aria-label={tUi(lang, 'settings_auto_switch_threshold_title')}
                            value={autoSwitchThresholdInput}
                            onChange={(e) => {
                              const raw = e.target.value;
                              if (raw === '' || /^\d{0,2}$/.test(raw)) {
                                setAutoSwitchThresholdInput(raw);
                              }
                            }}
                            onBlur={() => {
                              const parsed = Number(autoSwitchThresholdInput);
                              const clamped =
                                autoSwitchThresholdInput.trim() === '' || Number.isNaN(parsed)
                                  ? autoSwitchThreshold
                                  : Math.min(50, Math.max(1, Math.round(parsed)));
                              setAutoSwitchThreshold(clamped);
                              setAutoSwitchThresholdInput(String(clamped));
                              if (clamped !== autoSwitchThreshold) {
                                persistConfig({ autoSwitchThreshold: clamped });
                              }
                            }}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') {
                                const parsed = Number(autoSwitchThresholdInput);
                                const clamped =
                                  autoSwitchThresholdInput.trim() === '' || Number.isNaN(parsed)
                                    ? autoSwitchThreshold
                                    : Math.min(50, Math.max(1, Math.round(parsed)));
                                setAutoSwitchThreshold(clamped);
                                setAutoSwitchThresholdInput(String(clamped));
                                if (clamped !== autoSwitchThreshold) {
                                  persistConfig({ autoSwitchThreshold: clamped });
                                }
                              } else if (e.key === 'Escape') {
                                setAutoSwitchThresholdInput(String(autoSwitchThreshold));
                                e.currentTarget.blur();
                              }
                            }}
                            className="w-8 bg-transparent text-right text-[10.5px] font-mono font-semibold text-gray-800 dark:text-zinc-100 focus:outline-none"
                          />
                          <span className="text-[10px] font-mono text-gray-400">%</span>
                        </div>
                      </div>
                    </div>

                    {/* 切号完成系统通知 */}
                    <div className="flex items-center justify-between gap-3">
                      <div>
                        <div className="text-[11px] font-medium text-gray-700 dark:text-zinc-300">
                          {tUi(lang, 'settings_auto_switch_notify_title')}
                        </div>
                        <div className="text-[9.5px] text-gray-400">
                          {tUi(lang, 'settings_auto_switch_notify_desc')}
                        </div>
                      </div>
                      <Toggle
                        checked={autoSwitchNotify}
                        onChange={(v) => {
                          setAutoSwitchNotify(v);
                          persistConfig({ autoSwitchNotify: v });
                        }}
                      />
                    </div>
                  </div>
                )}
              </div>

              {/* 默认智能选号策略 */}
              <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-gray-100 dark:border-white/5">
                <div className="min-w-0">
                  <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                    {tUi(lang, 'settings_default_strategy_title')}
                  </div>
                  <div className="text-[10px] text-gray-400">
                    {tUi(lang, 'settings_default_strategy_desc')}
                  </div>
                </div>
                <div className="inline-flex max-w-full overflow-x-auto no-scrollbar p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                  {([
                    { id: 'max-quota', key: 'strategy_max_quota' },
                    { id: 'expiring-soon', key: 'strategy_expiring_soon' },
                    { id: 'tier-first', key: 'strategy_tier_first' },
                    { id: 'least-used', key: 'strategy_least_used' },
                    { id: 'custom-order', key: 'strategy_custom_order' },
                  ] as const).map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => {
                        setDefaultStrategy(item.id);
                        persistConfig({ strategy: item.id });
                      }}
                      className={`px-2.5 py-1 rounded-md text-[10px] font-semibold whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                        defaultStrategy === item.id
                          ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                          : 'text-gray-500 dark:text-zinc-400'
                      }`}
                    >
                      {tUi(lang, item.key)}
                    </button>
                  ))}
                </div>
              </div>

              {/* 默认偏好模型池（隐藏 Claude 配额时一并隐藏，避免仅剩无效选项） */}
              {!hideClaudeQuota && (
                <div className="flex flex-wrap items-center justify-between gap-3 pt-2 border-t border-gray-100 dark:border-white/5">
                  <div className="min-w-0">
                    <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, 'settings_default_pool_title')}
                    </div>
                    <div className="text-[10px] text-gray-400">
                      {tUi(lang, 'settings_default_pool_desc')}
                    </div>
                  </div>
                  <div className="inline-flex max-w-full overflow-x-auto no-scrollbar p-0.5 rounded-lg bg-gray-100 dark:bg-white/[0.05]">
                    {([
                      { id: 'balanced', label: tUi(lang, 'pool_balanced') },
                      { id: 'claude', label: 'Claude' },
                      { id: 'gemini', label: 'Gemini' },
                    ] as const).map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        onClick={() => {
                          setDefaultPool(item.id);
                          persistConfig({ pool: item.id });
                        }}
                        className={`px-2.5 py-1 rounded-md text-[10px] font-semibold whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                          defaultPool === item.id
                            ? 'bg-white dark:bg-[#22242b] text-blue-600 dark:text-blue-400 shadow-2xs'
                            : 'text-gray-500 dark:text-zinc-400'
                        }`}
                      >
                        {item.label}
                      </button>
                    ))}
                  </div>
                </div>
              )}

              {/* 隐藏 Claude & GPT 配额显示 */}
              <div className="flex items-center justify-between pt-2 border-t border-gray-100 dark:border-white/5">
                <div>
                  <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                    {tUi(lang, 'settings_hide_claude_gpt_quota')}
                  </div>
                  <div className="text-[10px] text-gray-400">
                    {tUi(lang, 'settings_hide_claude_gpt_quota_desc')}
                  </div>
                </div>
                <Toggle
                  checked={hideClaudeQuota}
                  onChange={(v) => setHideClaudeQuota(v)}
                />
              </div>

            </div>
          </div>
        )}

        {activeSection === 'client' && (
          <div className="flex flex-col gap-3">
            {/* 自定义执行模型（Executor-Only BYOM） */}
            <ExecutorModelCard lang={lang} showToast={showToast} />

            {/* 宿主配置存储路径 (不轮询扫描状态，仅展示路径并支持自定义修改) */}
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-2xs flex flex-col gap-3">
              <div className="flex items-center justify-between pb-1.5 border-b border-gray-100 dark:border-white/5">
                <div>
                  <h3 className="text-xs font-bold text-gray-900 dark:text-zinc-100">
                    {tUi(lang, 'settings_storage_paths_title')}
                  </h3>
                  <p className="text-[10px] text-gray-400">
                    {tUi(lang, 'settings_storage_paths_desc')}
                  </p>
                </div>
                <button
                  onClick={() => {
                    const defaults = {
                      app: '',
                    };
                    setCustomPaths(defaults);
                    void persistConfig({ customPaths: defaults });
                  }}
                  className="px-2.5 py-1 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/10 text-[10px] font-semibold text-gray-600 dark:text-zinc-300 transition-colors cursor-pointer"
                >
                  {tUi(lang, 'settings_reset_defaults')}
                </button>
              </div>

              <div className="flex flex-col gap-2.5">
                {[
                  {
                    key: 'app' as const,
                    name: 'Antigravity App',
                    desc: tUi(lang, 'settings_desktop_desc'),
                    icon: AppWindow,
                  },
                ].map((item) => {
                  const Icon = item.icon;
                  return (
                    <div
                      key={item.key}
                      className="p-2.5 rounded-xl bg-gray-50/80 dark:bg-white/[0.02] border border-gray-100 dark:border-white/5 flex flex-col md:flex-row md:items-center justify-between gap-2.5"
                    >
                      <div className="flex items-center gap-2.5 md:w-[240px] lg:w-[260px] shrink-0">
                        <div className="w-7 h-7 rounded-lg bg-blue-500/10 text-blue-600 dark:text-blue-400 flex items-center justify-center shrink-0">
                          <Icon className="w-3.5 h-3.5" />
                        </div>
                        <div className="min-w-0">
                          <div className="text-[11px] font-semibold text-gray-900 dark:text-zinc-100">
                            {item.name}
                          </div>
                          <div className="text-[9.5px] text-gray-400">{item.desc}</div>
                        </div>
                      </div>

                      {/* 路径输入框 (可自由修改) */}
                      <div className="flex-1 flex items-center gap-2">
                        <input
                          type="text"
                          value={customPaths[item.key]}
                          onChange={(e) => {
                            const val = e.target.value;
                            setCustomPaths((prev) => ({ ...prev, [item.key]: val }));
                          }}
                          onBlur={() => persistConfig({ customPaths })}
                          className="w-full px-2.5 py-1.5 rounded-lg bg-white dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[10.5px] font-mono text-gray-800 dark:text-zinc-200 focus:outline-none focus:border-blue-500 transition-colors"
                          placeholder={systemInfo[`${item.key}_path`] || tUi(lang, 'settings_custom_path_placeholder')}
                        />
                        <button
                          type="button"
                          disabled={!isTauri() || clientPathBusy}
                          onClick={() => void handlePickClientFolder()}
                          title={!isTauri() ? tUi(lang, 'settings_browse_folder_desktop_only') : undefined}
                          className="px-2 py-1.5 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/[0.10] text-[10px] font-medium text-gray-700 dark:text-zinc-200 disabled:opacity-45 disabled:cursor-not-allowed shrink-0 inline-flex items-center gap-1 transition-colors cursor-pointer"
                        >
                          <FolderOpen className="w-3 h-3" />
                          <span>{tUi(lang, 'settings_browse_folder')}</span>
                        </button>
                        <button
                          onClick={() => handleCopy(customPaths[item.key] || systemInfo[`${item.key}_path`])}
                          title={tUi(lang, 'settings_copy_path')}
                          className="p-1.5 rounded-lg hover:bg-gray-200/80 dark:hover:bg-white/10 text-gray-400 hover:text-gray-700 dark:hover:text-zinc-200 shrink-0 cursor-pointer"
                        >
                          {copiedCmd === (customPaths[item.key] || systemInfo[`${item.key}_path`]) ? (
                            <Check className="w-3.5 h-3.5 text-emerald-500" />
                          ) : (
                            <Copy className="w-3.5 h-3.5" />
                          )}
                        </button>
                      </div>
                    </div>
                  );
                })}

                {/* 客户端启动参数 (launch_args)：重启切号时自动透传 */}
                <div className="p-2.5 rounded-xl bg-gray-50/80 dark:bg-white/[0.02] border border-gray-100 dark:border-white/5 flex flex-col md:flex-row md:items-center justify-between gap-2.5">
                  <div className="flex items-center gap-2.5 md:w-[240px] lg:w-[260px] shrink-0">
                    <div className="w-7 h-7 rounded-lg bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 flex items-center justify-center shrink-0">
                      <Terminal className="w-3.5 h-3.5" />
                    </div>
                    <div className="min-w-0">
                      <div className="text-[11px] font-semibold text-gray-900 dark:text-zinc-100">
                        {tUi(lang, 'settings_launch_args_title')}
                      </div>
                      <div className="text-[9.5px] text-gray-400">{tUi(lang, 'settings_launch_args_desc')}</div>
                    </div>
                  </div>

                  <div className="flex-1 flex items-center gap-2">
                    <input
                      type="text"
                      value={launchArgsText}
                      onChange={(e) => {
                        const val = e.target.value;
                        setLaunchArgsText(val);
                      }}
                      onBlur={() => persistConfig({ launchArgsText })}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') {
                          (e.target as HTMLInputElement).blur();
                        }
                      }}
                      className="w-full px-2.5 py-1.5 rounded-lg bg-white dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[10.5px] font-mono text-gray-800 dark:text-zinc-200 focus:outline-none focus:border-blue-500 transition-colors"
                      placeholder={tUi(lang, 'settings_launch_args_placeholder')}
                    />
                  </div>
                </div>
              </div>
            </div>
          </div>
        )}


        {/* ========================================================= */}
        {/* TAB 3: 数据存储与关于 (本地 SQLite 备份 + 版本与开源赞助)    */}
        {/* ========================================================= */}
        {activeSection === 'data' && (
          <div className="flex flex-col gap-3">
            {/* 本地 SQLite 存储与备份管理 */}
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-2xs flex flex-col gap-3">
              <div className="pb-2 border-b border-gray-100 dark:border-white/5">
                <h3 className="text-xs font-bold text-gray-900 dark:text-zinc-100">
                  {tUi(lang, 'settings_storage_backup_title')}
                </h3>
                <p className="text-[10px] text-gray-400">
                  {tUi(lang, 'settings_storage_backup_desc')}
                </p>
              </div>

              <div className="grid grid-cols-2 gap-2.5">
                <div className="p-2.5 rounded-lg bg-gray-50/90 dark:bg-white/[0.03] border border-gray-100 dark:border-white/5">
                  <span className="text-[9.5px] text-gray-400 block">{tUi(lang, 'settings_db_size')}</span>
                  <span className="text-sm font-bold font-mono tabular-nums text-gray-900 dark:text-zinc-100">
                    {systemInfoLoaded ? systemInfo.db_size_formatted : '--'}
                  </span>
                </div>
                <div className="p-2.5 rounded-lg bg-gray-50/90 dark:bg-white/[0.03] border border-gray-100 dark:border-white/5">
                  <span className="text-[9.5px] text-gray-400 block">{tUi(lang, 'settings_logged_reqs')}</span>
                  <span className="text-sm font-bold font-mono tabular-nums text-blue-600 dark:text-blue-400">
                    {systemInfoLoaded ? systemInfo.total_logged_requests.toLocaleString() : '--'}
                  </span>
                </div>

              </div>

              <div className="flex flex-wrap items-center gap-2 pt-2 border-t border-gray-100 dark:border-white/5">
                <button
                  type="button"
                  onClick={handleExportBackup}
                  className="px-3 py-1.5 rounded-lg bg-blue-600 hover:bg-blue-500 text-white text-[11px] font-semibold flex items-center gap-1.5 transition-colors cursor-pointer"
                >
                  <Download className="w-3.5 h-3.5" />
                  <span>{tUi(lang, 'settings_export_backup')}</span>
                </button>
                <button
                  type="button"
                  onClick={handleImportBackup}
                  className="px-3 py-1.5 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/10 text-gray-800 dark:text-zinc-200 text-[11px] font-semibold flex items-center gap-1.5 transition-colors cursor-pointer"
                >
                  <Upload className="w-3.5 h-3.5" />
                  <span>{tUi(lang, 'settings_import_backup')}</span>
                </button>
                <button
                  type="button"
                  onClick={handlePruneLogs}
                  className="px-3 py-1.5 rounded-lg bg-rose-50 hover:bg-rose-100 dark:bg-rose-500/10 dark:hover:bg-rose-500/20 text-rose-600 dark:text-rose-400 text-[11px] font-semibold flex items-center gap-1.5 transition-colors sm:ml-auto cursor-pointer"
                >
                  <Trash2 className="w-3.5 h-3.5" />
                  <span>{tUi(lang, 'settings_prune_logs')}</span>
                </button>
              </div>
              <p className="text-[10px] text-amber-700/90 dark:text-amber-400/90 leading-relaxed">
                {tUi(lang, 'settings_export_security_hint')}
              </p>
            </div>

            {/* 后台日志防膨胀 */}
            <TaskLogGuardCard
              lang={lang}
              showToast={(msg, isError) => showToast(isError ? 'error' : 'success', msg)}
            />

            {/* 关于与开源社区 */}
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-5 shadow-2xs flex flex-col items-center gap-5">
              <div className="text-center space-y-2.5">
                <div className="relative inline-block group">
                  <div className="absolute inset-0 bg-blue-500/20 rounded-3xl blur-xl group-hover:blur-2xl transition-all duration-500" />
                  <img
                    src="/icon.png"
                    onError={(e) => {
                      (e.currentTarget as HTMLImageElement).src = '/logo.png';
                    }}
                    alt="Antigravity Manager"
                    className="w-16 h-16 rounded-2xl shadow-xl relative z-10 transition-transform duration-300 group-hover:scale-105"
                  />
                </div>
                <div>
                  <h2 className="text-base font-black text-gray-900 dark:text-zinc-100 tracking-tight">
                    Antigravity Manager
                  </h2>
                  <div className="flex items-center justify-center gap-2 mt-1">
                    <span className="px-2 py-0.5 rounded-md bg-blue-50 dark:bg-blue-500/10 text-blue-600 dark:text-blue-400 text-[10px] font-mono font-bold">
                      v{appVersion}
                    </span>
                    <span className="text-[10px] text-gray-400">{tUi(lang, 'settings_about_tagline')}</span>
                  </div>
                </div>
              </div>

              {/* 维护者 / 源码 / 反馈 */}
              <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-3 w-full max-w-4xl">
                {/* 1. 维护者 */}
                <div className="bg-gray-50/80 dark:bg-white/[0.03] p-3 rounded-xl border border-gray-100 dark:border-white/5 flex flex-col items-center text-center gap-2">
                  <div className="p-2.5 bg-blue-50 dark:bg-blue-500/10 rounded-xl">
                    <User className="w-4 h-4 text-blue-500" />
                  </div>
                  <div>
                    <div className="text-[9.5px] text-gray-400 uppercase tracking-wider font-semibold">
                      {tUi(lang, 'settings_author')}
                    </div>
                    <div className="text-xs font-bold text-gray-900 dark:text-zinc-100 mt-0.5">haxsd</div>
                  </div>
                </div>

                {/* 2. 开源地址 */}
                <a
                  href="https://github.com/haxsd/antigravity-manager"
                  target="_blank"
                  rel="noreferrer"
                  onClick={(e) => {
                    e.preventDefault();
                    void api.openExternalUrl('https://github.com/haxsd/antigravity-manager');
                  }}
                  className="bg-gray-50/80 dark:bg-white/[0.03] p-3 rounded-xl border border-gray-100 dark:border-white/5 hover:border-gray-400/60 dark:hover:border-white/20 transition-all group flex flex-col items-center text-center gap-2 cursor-pointer"
                >
                  <div className="p-2.5 bg-gray-100 dark:bg-white/10 rounded-xl group-hover:scale-105 transition-transform">
                    <Github className="w-4 h-4 text-gray-800 dark:text-zinc-100" />
                  </div>
                  <div>
                    <div className="text-[9.5px] text-gray-400 uppercase tracking-wider font-semibold">
                      {tUi(lang, 'settings_github')}
                    </div>
                    <div className="text-xs font-bold text-gray-900 dark:text-zinc-100 mt-0.5 flex items-center gap-0.5 justify-center">
                      <span>{tUi(lang, 'settings_view_code')}</span>
                      <ExternalLink className="w-2.5 h-2.5 text-gray-400" />
                    </div>
                  </div>
                </a>

                {/* 3. 使用教程 */}
                <a
                  href="https://github.com/haxsd/antigravity-manager#readme"
                  target="_blank"
                  rel="noreferrer"
                  onClick={(e) => {
                    e.preventDefault();
                    void api.openExternalUrl('https://github.com/haxsd/antigravity-manager#readme');
                  }}
                  className="bg-gray-50/80 dark:bg-white/[0.03] p-3 rounded-xl border border-gray-100 dark:border-white/5 hover:border-violet-300/70 dark:hover:border-violet-500/40 transition-all group flex flex-col items-center text-center gap-2 cursor-pointer"
                >
                  <div className="p-2.5 bg-violet-50 dark:bg-violet-500/10 rounded-xl group-hover:scale-105 transition-transform">
                    <BookOpen className="w-4 h-4 text-violet-500" />
                  </div>
                  <div>
                    <div className="text-[9.5px] text-gray-400 uppercase tracking-wider font-semibold">
                      {tUi(lang, 'settings_guide')}
                    </div>
                    <div className="text-xs font-bold text-violet-600 dark:text-violet-400 mt-0.5 flex items-center gap-0.5 justify-center">
                      <span>{tUi(lang, 'settings_open_guide')}</span>
                      <ExternalLink className="w-2.5 h-2.5" />
                    </div>
                  </div>
                </a>

                {/* 4. 问题反馈 */}
                <a
                  href="https://github.com/haxsd/antigravity-manager/issues"
                  target="_blank"
                  rel="noreferrer"
                  onClick={(e) => {
                    e.preventDefault();
                    void api.openExternalUrl('https://github.com/haxsd/antigravity-manager/issues');
                  }}
                  className="bg-gray-50/80 dark:bg-white/[0.03] p-3 rounded-xl border border-gray-100 dark:border-white/5 hover:border-emerald-300/70 dark:hover:border-emerald-500/40 transition-all group flex flex-col items-center text-center gap-2 cursor-pointer"
                >
                  <div className="p-2.5 bg-emerald-50 dark:bg-emerald-500/10 rounded-xl group-hover:scale-105 transition-transform">
                    <MessageCircle className="w-4 h-4 text-emerald-500" />
                  </div>
                  <div>
                    <div className="text-[9.5px] text-gray-400 uppercase tracking-wider font-semibold">
                      {tUi(lang, 'settings_issues')}
                    </div>
                    <div className="text-xs font-bold text-emerald-600 dark:text-emerald-400 mt-0.5 flex items-center gap-0.5 justify-center">
                      <span>{tUi(lang, 'settings_open_issue')}</span>
                      <ExternalLink className="w-2.5 h-2.5" />
                    </div>
                  </div>
                </a>
              </div>

              {/* 技术栈徽章 + 自动检查与两阶段热更新控制台 */}
              {(() => {
                const phase = updateSnapshot?.phase ?? 'idle';
                const info = updateSnapshot?.info ?? null;
                const installChannel = updateSnapshot?.install_channel ?? info?.install_channel ?? 'native';
                const isChecking = phase === 'checking';
                const isDownloading = phase === 'downloading';
                const isInstalling = phase === 'installing';
                const isReady = phase === 'ready';
                const isBusy = isChecking || isDownloading || isInstalling;
                const pct = updateSnapshot?.progress_pct ?? 0;
                const errText = phase === 'error' ? updateSnapshot?.error : null;

                return (
                  <div className="w-full pt-3 border-t border-gray-100 dark:border-white/5 flex flex-col gap-2.5">
                    {/* 自动检查更新开关（贴合关于/更新上下文） */}
                    <div className="flex items-center justify-between gap-3 px-3 py-2 rounded-xl bg-gray-50/70 dark:bg-white/[0.025] border border-gray-100 dark:border-white/5">
                      <div className="min-w-0 text-left">
                        <div className="text-[11.5px] font-semibold text-gray-800 dark:text-zinc-200">
                          {tUi(lang, 'settings_update_auto_check')}
                        </div>
                        <div className="text-[10px] text-gray-500 dark:text-zinc-400 mt-0.5">
                          {tUi(lang, 'settings_update_auto_check_desc')}
                        </div>
                      </div>
                      <Toggle
                        checked={autoCheckUpdates}
                        onChange={(next) => {
                          setAutoCheckUpdates(next);
                          void persistConfig({ autoCheckUpdates: next });
                        }}
                      />
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div className="flex items-center gap-1.5">
                        {['Tauri v2', 'Rust am-core', 'Rust am-bridge (MCP)', 'React 18', 'TypeScript'].map((tech) => (
                          <span
                            key={tech}
                            className="px-2.5 py-0.5 rounded-md bg-gray-100/80 dark:bg-white/[0.04] text-[10px] font-mono text-gray-500 dark:text-zinc-400"
                          >
                            {tech}
                          </span>
                        ))}
                      </div>

                      <div className="flex flex-wrap items-center gap-2 text-[10.5px]">
                        <span className="px-2 py-0.5 rounded-md bg-blue-500/10 text-blue-600 dark:text-blue-400 text-[10px] font-semibold">
                          {tUi(lang, 'settings_channel_stable')}
                        </span>
                        <button
                          onClick={() => {
                            void api.checkForUpdates().catch(() => {});
                          }}
                          disabled={isBusy}
                          className="px-2.5 py-1 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/10 text-gray-700 dark:text-zinc-200 text-[10px] font-semibold inline-flex items-center gap-1 transition-colors cursor-pointer disabled:opacity-50"
                        >
                          <RefreshCw className={`w-3 h-3 ${isChecking ? 'animate-spin text-blue-500' : ''}`} />
                          <span>
                            {isChecking
                              ? tUi(lang, 'settings_update_checking')
                              : tUi(lang, 'settings_update_check')}
                          </span>
                        </button>

                        {info && !isChecking && (
                          info.has_update ? (
                            <div className="inline-flex items-center gap-1.5 flex-wrap">
                              {isReady ? (
                                <button
                                  onClick={() => {
                                    void api.applyAndRestartUpdate().catch(() => {});
                                  }}
                                  className="px-2.5 py-1 rounded-lg bg-emerald-500 hover:bg-emerald-600 text-white text-[10px] font-semibold inline-flex items-center gap-1 transition-colors cursor-pointer shadow-2xs"
                                >
                                  <RotateCcw className="w-3 h-3" />
                                  <span>{tUi(lang, 'settings_update_ready', { version: info.latest_version })}</span>
                                </button>
                              ) : installChannel === 'manual' ? (
                                <button
                                  onClick={() => void api.openExternalUrl(info.download_url)}
                                  className="px-2.5 py-1 rounded-lg bg-blue-500 hover:bg-blue-600 text-white text-[10px] font-semibold inline-flex items-center gap-1 transition-colors cursor-pointer shadow-2xs"
                                >
                                  <ExternalLink className="w-3 h-3" />
                                  <span>{tUi(lang, 'settings_update_manual_btn', { version: info.latest_version })}</span>
                                </button>
                              ) : (
                                <>
                                  <button
                                    disabled={isDownloading || isInstalling}
                                    onClick={() => {
                                      void api.downloadUpdate(false).catch(() => {});
                                    }}
                                    className="px-2.5 py-1 rounded-lg bg-emerald-500 hover:bg-emerald-600 disabled:opacity-60 text-white text-[10px] font-semibold inline-flex items-center gap-1 transition-colors cursor-pointer shadow-2xs"
                                  >
                                    {isDownloading || isInstalling ? (
                                      <RefreshCw className="w-3 h-3 animate-spin" />
                                    ) : installChannel === 'homebrew' ? (
                                      <Terminal className="w-3 h-3" />
                                    ) : (
                                      <Download className="w-3 h-3" />
                                    )}
                                    <span>
                                      {isInstalling
                                        ? tUi(lang, 'settings_update_applying')
                                        : isDownloading
                                          ? updateSnapshot?.updated_via_brew
                                            ? tUi(lang, 'settings_update_brew_upgrading')
                                            : tUi(lang, 'settings_update_installing', {
                                                pct: pct > 0 ? `${pct}%` : '...',
                                              })
                                          : installChannel === 'homebrew'
                                            ? tUi(lang, 'settings_update_brew_btn')
                                            : tUi(lang, 'settings_update_available', { version: info.latest_version })}
                                    </span>
                                  </button>
                                  {installChannel === 'homebrew' && !isDownloading && !isInstalling && (
                                    <button
                                      onClick={() => {
                                        void api.downloadUpdate(true).catch(() => {});
                                      }}
                                      className="px-2 py-1 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/10 text-blue-600 dark:text-blue-400 text-[10px] font-medium transition-colors cursor-pointer"
                                    >
                                      {tUi(lang, 'settings_update_switch_native')}
                                    </button>
                                  )}
                                </>
                              )}
                              <button
                                onClick={() => void api.openExternalUrl(info.download_url)}
                                title={tUi(lang, 'settings_update_manual_download')}
                                className="p-1 rounded-lg bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/10 text-gray-600 dark:text-zinc-300 transition-colors cursor-pointer"
                              >
                                <ExternalLink className="w-3 h-3" />
                              </button>
                            </div>
                          ) : (
                            <span className="text-[10px] font-semibold text-emerald-600 dark:text-emerald-400 inline-flex items-center gap-1">
                              <Check className="w-3 h-3" />
                              {tUi(lang, 'settings_update_latest', { version: info.latest_version })}
                            </span>
                          )
                        )}
                      </div>
                    </div>

                    {errText && !isChecking && (
                      <div className="px-3 py-2 rounded-xl bg-rose-50/90 dark:bg-rose-500/10 border border-rose-200/70 dark:border-rose-500/20 text-[10.5px] text-rose-700 dark:text-rose-300 text-left break-words">
                        {errText}
                      </div>
                    )}

                    {info && !isChecking && info.release_notes.trim().length > 0 && (
                      <ReleaseNotesView
                        notes={info.release_notes}
                        lang={lang}
                        title={tUi(lang, 'settings_update_release_notes', { version: info.latest_version })}
                        publishedAt={info.published_at}
                        variant="comfortable"
                      />
                    )}
                  </div>
                );
              })()}

              <div className="text-center text-[10px] text-gray-400 dark:text-zinc-500 font-sans pt-1">
                {tUi(lang, 'settings_about_license')}
              </div>
              <div className="text-center text-[10px] text-gray-400 dark:text-zinc-500 font-sans">
                Copyright © 2025-2026 Antigravity. All rights reserved.
              </div>
            </div>

          </div>
        )}
      </section>

      {/* 页面级浮动提示 */}
      {pageToast && (
        <div
          role="status"
          className={`fixed bottom-6 left-1/2 -translate-x-1/2 z-50 px-4 py-2 rounded-full text-xs font-medium shadow-2xl backdrop-blur-xl flex items-center gap-2.5 pointer-events-none ${
            pageToast.type === 'error'
              ? 'bg-rose-600/95 text-white border border-rose-400/30'
              : 'bg-zinc-900/90 text-white dark:bg-white/95 dark:text-zinc-900 border border-white/10'
          }`}
        >
          <span className="tracking-wide">{pageToast.message}</span>
        </div>
      )}

      {/* 清理旧流水确认弹窗（取代原生 confirm） */}
      {showPruneConfirm && (
        <div className="fixed inset-0 z-50 bg-black/40 backdrop-blur-sm flex items-center justify-center p-4">
          <div className="w-full max-w-sm bg-white dark:bg-[#16181e] border border-slate-200 dark:border-white/[0.10] rounded-2xl shadow-2xl p-5 space-y-4">
            <div className="flex items-center gap-2.5">
              <div className="w-8 h-8 rounded-xl bg-amber-50 dark:bg-amber-500/10 text-amber-600 dark:text-amber-400 flex items-center justify-center font-bold">
                <Trash2 className="w-4 h-4" />
              </div>
              <h3 className="text-sm font-bold text-gray-900 dark:text-zinc-100">
                {tUi(lang, 'settings_prune_logs')}
              </h3>
            </div>
            <p className="text-xs text-gray-600 dark:text-zinc-300">
              {tUi(lang, 'settings_prune_logs_confirm_desc')}
            </p>
            <div className="flex justify-end gap-2 pt-1">
              <button
                onClick={() => setShowPruneConfirm(false)}
                className="px-4 py-2 rounded-xl bg-gray-100 hover:bg-gray-200 dark:bg-zinc-800 dark:hover:bg-zinc-700 text-gray-700 dark:text-zinc-200 text-xs font-semibold transition-colors cursor-pointer"
              >
                {tUi(lang, 'common_cancel')}
              </button>
              <button
                onClick={executePruneLogs}
                className="px-4 py-2 rounded-xl bg-amber-600 hover:bg-amber-700 text-white text-xs font-semibold transition-colors cursor-pointer"
              >
                {tUi(lang, 'common_confirm')}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
