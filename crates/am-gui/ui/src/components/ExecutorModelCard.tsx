import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronDown,
  Cpu,
  Eye,
  EyeOff,
  Loader2,
  Play,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
} from 'lucide-react';
import {
  api,
  DiscoveredExecutorModel,
  ExecutorConfig,
  ExecutorStatus,
  ExecutorTestResult,
} from '../api';
import { tUi } from '../i18n/ui';

const DEFAULT_EXECUTOR_CONFIG: ExecutorConfig = {
  enabled: false,
  port: 43126,
  protocol: 'openai-chat',
  base_url: '',
  api_key: '',
  model_id: '',
  display_name: '',
  context_window: 128000,
  max_output_tokens: 16384,
  supports_thinking: false,
  reasoning_effort: '',
  supports_images: false,
};

const CONTEXT_PRESETS: Array<{ label: string; value: number }> = [
  { label: '128K', value: 128000 },
  { label: '200K', value: 200000 },
  { label: '600K', value: 600000 },
  { label: '1M', value: 1000000 },
];

function parseClampedInt(raw: string, min: number, max: number, fallback: number): number {
  const cleaned = raw.trim();
  if (!cleaned) return fallback;
  const num = Number(cleaned);
  if (!Number.isFinite(num)) return fallback;
  return Math.min(max, Math.max(min, Math.round(num)));
}

function formatCompactTokens(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1000000) {
    const m = tokens / 1000000;
    return Number.isInteger(m) ? `${m}M` : `${m.toFixed(1)}M`;
  }
  if (tokens >= 1000) {
    const k = tokens / 1000;
    return Number.isInteger(k) ? `${k}K` : `${k.toFixed(1)}K`;
  }
  return String(tokens);
}

export const ExecutorModelCard: React.FC<{
  lang: string;
  showToast: (type: 'success' | 'error', message: string) => void;
}> = ({ lang, showToast }) => {
  const [config, setConfig] = useState<ExecutorConfig>(DEFAULT_EXECUTOR_CONFIG);
  const [contextInput, setContextInput] = useState(String(DEFAULT_EXECUTOR_CONFIG.context_window));
  const [maxOutputInput, setMaxOutputInput] = useState(
    String(DEFAULT_EXECUTOR_CONFIG.max_output_tokens)
  );
  const [portInput, setPortInput] = useState(String(DEFAULT_EXECUTOR_CONFIG.port));

  const [status, setStatus] = useState<ExecutorStatus | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [showKey, setShowKey] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [cleaning, setCleaning] = useState(false);
  const [testResult, setTestResult] = useState<ExecutorTestResult | null>(null);

  const [discoveredModels, setDiscoveredModels] = useState<DiscoveredExecutorModel[]>([]);
  const [modelsDropdownOpen, setModelsDropdownOpen] = useState(false);
  const [modelFilter, setModelFilter] = useState('');
  const [modelsError, setModelsError] = useState<string | null>(null);
  const lastAutoDisplayNameRef = useRef<string>('');
  const dropdownBoxRef = useRef<HTMLDivElement | null>(null);

  const syncNumericDrafts = (cfg: ExecutorConfig) => {
    setContextInput(String(cfg.context_window));
    setMaxOutputInput(String(cfg.max_output_tokens));
    setPortInput(String(cfg.port));
  };

  useEffect(() => {
    let active = true;
    void Promise.all([api.executorGetConfig(), api.executorGetStatus()])
      .then(([cfg, st]) => {
        if (!active) return;
        setConfig(cfg);
        syncNumericDrafts(cfg);
        setStatus(st);
        setExpanded(cfg.enabled || st.has_residual_config);
        setLoaded(true);
      })
      .catch(() => {
        if (active) setLoaded(true);
      });
    return () => {
      active = false;
    };
  }, []);

  // 运行且展开时轻轮询连通指标，便于确认 Antigravity 是否已接入并注入目录
  useEffect(() => {
    if (!expanded || !status?.running) return;
    let active = true;
    const timer = window.setInterval(() => {
      void api
        .executorGetStatus()
        .then((st) => {
          if (active) setStatus(st);
        })
        .catch(() => {});
    }, 5000);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, [expanded, status?.running]);

  useEffect(() => {
    if (!modelsDropdownOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (dropdownBoxRef.current && !dropdownBoxRef.current.contains(e.target as Node)) {
        setModelsDropdownOpen(false);
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => document.removeEventListener('mousedown', onPointerDown);
  }, [modelsDropdownOpen]);

  const buildSanitizedConfig = (overrideEnabled?: boolean): ExecutorConfig => ({
    ...config,
    enabled: overrideEnabled ?? config.enabled,
    base_url: config.base_url.trim(),
    api_key: config.api_key.trim(),
    model_id: config.model_id.trim(),
    display_name: config.display_name.trim(),
    port: parseClampedInt(portInput, 1024, 65535, config.port || 43126),
    context_window: parseClampedInt(
      contextInput,
      4096,
      10000000,
      config.context_window || 128000
    ),
    max_output_tokens: parseClampedInt(
      maxOutputInput,
      256,
      262144,
      config.max_output_tokens || 16384
    ),
  });

  const handleToggleEnabled = async () => {
    if (!loaded || saving) return;
    const nextEnabled = !config.enabled;
    const candidate = buildSanitizedConfig(nextEnabled);
    if (nextEnabled && (!candidate.base_url || !candidate.model_id)) {
      setConfig(candidate);
      syncNumericDrafts(candidate);
      setExpanded(true);
      showToast('error', tUi(lang, 'settings_executor_need_fields'));
      return;
    }
    setSaving(true);
    try {
      const st = await api.executorUpdateConfig(candidate, false);
      setConfig(candidate);
      syncNumericDrafts(candidate);
      setStatus(st);
      if (nextEnabled) {
        setExpanded(true);
        showToast('success', tUi(lang, 'settings_executor_enabled_toast'));
      } else {
        showToast('success', tUi(lang, 'settings_executor_disabled_toast'));
      }
    } catch (e: any) {
      showToast('error', e?.message || String(e));
    } finally {
      setSaving(false);
    }
  };

  const handleSave = async (restartApp: boolean) => {
    if (saving) return;
    const sanitized = buildSanitizedConfig();
    if (sanitized.enabled && (!sanitized.base_url || !sanitized.model_id)) {
      showToast('error', tUi(lang, 'settings_executor_need_fields'));
      return;
    }
    setSaving(true);
    try {
      const st = await api.executorUpdateConfig(sanitized, restartApp);
      setConfig(sanitized);
      syncNumericDrafts(sanitized);
      setStatus(st);
      showToast(
        'success',
        restartApp
          ? tUi(lang, 'settings_executor_saved_restarted')
          : tUi(lang, 'settings_executor_saved')
      );
    } catch (e: any) {
      showToast('error', e?.message || String(e));
    } finally {
      setSaving(false);
    }
  };

  const handleTest = async () => {
    if (testing) return;
    setTesting(true);
    setTestResult(null);
    try {
      const res = await api.executorTestConnection(buildSanitizedConfig());
      setTestResult(res);
    } catch (e: any) {
      setTestResult({
        ok: false,
        latency_ms: 0,
        status_code: null,
        message: e?.message || String(e),
      });
    } finally {
      setTesting(false);
    }
  };

  const handleFetchModels = async () => {
    if (fetchingModels) return;
    const candidate = buildSanitizedConfig();
    if (!candidate.base_url) {
      showToast('error', tUi(lang, 'settings_executor_need_base_url'));
      return;
    }
    setFetchingModels(true);
    setModelsError(null);
    try {
      const res = await api.executorFetchModels(candidate);
      if (res.ok) {
        setDiscoveredModels(res.models);
        setModelFilter('');
        setModelsDropdownOpen(true);
      } else {
        setModelsError(res.message);
        setModelsDropdownOpen(true);
      }
    } catch (e: any) {
      setModelsError(e?.message || String(e));
      setModelsDropdownOpen(true);
    } finally {
      setFetchingModels(false);
    }
  };

  const handleSelectDiscoveredModel = (m: DiscoveredExecutorModel) => {
    const prevAuto = lastAutoDisplayNameRef.current;
    const nextDisplayName =
      !config.display_name.trim() || config.display_name.trim() === prevAuto
        ? m.display_name || m.id
        : config.display_name;
    lastAutoDisplayNameRef.current = m.display_name || m.id;

    const nextContext = m.context_window
      ? Math.min(10000000, Math.max(4096, m.context_window))
      : config.context_window;
    const nextMaxOut = m.max_output_tokens
      ? Math.min(262144, Math.max(256, m.max_output_tokens))
      : config.max_output_tokens;

    setConfig((prev) => ({
      ...prev,
      model_id: m.id,
      display_name: nextDisplayName,
      context_window: nextContext,
      max_output_tokens: nextMaxOut,
      supports_thinking:
        typeof m.supports_thinking === 'boolean' ? m.supports_thinking : prev.supports_thinking,
      supports_images:
        typeof m.supports_images === 'boolean' ? m.supports_images : prev.supports_images,
    }));
    if (m.context_window) setContextInput(String(nextContext));
    if (m.max_output_tokens) setMaxOutputInput(String(nextMaxOut));
    setModelsDropdownOpen(false);
  };

  const handleCleanupResidual = async () => {
    if (cleaning) return;
    setCleaning(true);
    try {
      const st = await api.executorCleanupResidual();
      setStatus(st);
      showToast('success', tUi(lang, 'settings_executor_residual_cleaned'));
    } catch (e: any) {
      showToast('error', e?.message || String(e));
    } finally {
      setCleaning(false);
    }
  };

  const filteredModels = useMemo(() => {
    const q = modelFilter.trim().toLowerCase();
    if (!q) return discoveredModels;
    return discoveredModels.filter(
      (m) => m.id.toLowerCase().includes(q) || m.display_name.toLowerCase().includes(q)
    );
  }, [discoveredModels, modelFilter]);

  const currentCtxValue = parseClampedInt(
    contextInput,
    4096,
    10000000,
    config.context_window || 128000
  );
  const isRunning = Boolean(status?.running);
  const showResidualBanner = !isRunning && Boolean(status?.has_residual_config);
  const catalogFetches = status?.catalog_fetches ?? 0;
  const executorRequests = status?.executor_requests ?? 0;

  return (
    <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-2xs flex flex-col gap-3">
      {/* 头部：标题 + 运行状态 + 全局开关 */}
      <div className="flex flex-wrap sm:flex-nowrap items-start sm:items-center justify-between gap-3">
        <div className="flex items-center gap-2.5 flex-1 min-w-0">
          <div
            className={`w-7 h-7 rounded-lg flex items-center justify-center shrink-0 ${
              isRunning
                ? 'bg-blue-500/10 text-blue-600 dark:text-blue-400'
                : 'bg-slate-100 dark:bg-white/[0.06] text-slate-500 dark:text-zinc-400'
            }`}
          >
            <Cpu className="w-4 h-4" />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <h3 className="text-xs font-bold text-gray-900 dark:text-zinc-100">
                {tUi(lang, 'settings_executor_title')}
              </h3>
              <span
                className={`px-1.5 py-0.5 rounded-full text-[9.5px] font-semibold ${
                  isRunning
                    ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                    : 'bg-slate-100 dark:bg-white/[0.06] text-slate-500 dark:text-zinc-400'
                }`}
              >
                {isRunning
                  ? tUi(lang, 'settings_executor_badge_running', { port: status?.port ?? config.port })
                  : tUi(lang, 'settings_executor_badge_off')}
              </span>
            </div>
            <p className="text-[10px] text-gray-400 mt-0.5">
              {tUi(lang, 'settings_executor_desc')}
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2.5 shrink-0">
          <button
            type="button"
            onClick={() => setExpanded((v) => !v)}
            className="px-2.5 py-1 rounded-lg text-[10.5px] font-medium bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/[0.10] text-gray-700 dark:text-zinc-300 transition-colors cursor-pointer"
          >
            {expanded ? tUi(lang, 'settings_executor_collapse') : tUi(lang, 'settings_executor_configure')}
          </button>
          <button
            type="button"
            role="switch"
            aria-checked={config.enabled}
            disabled={!loaded || saving}
            onClick={handleToggleEnabled}
            className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 focus:outline-none disabled:opacity-50 ${
              config.enabled ? 'bg-blue-600' : 'bg-gray-200 dark:bg-white/15'
            }`}
          >
            <span
              className={`pointer-events-none inline-block h-4 w-4 transform rounded-full bg-white shadow-sm transition duration-200 ${
                config.enabled ? 'translate-x-4' : 'translate-x-0'
              }`}
            />
          </button>
        </div>
      </div>

      {/* 残留检测告警横幅 */}
      {showResidualBanner && (
        <div className="p-2.5 rounded-xl bg-amber-500/10 border border-amber-500/25 flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 text-[10.5px] text-amber-800 dark:text-amber-300">
            <ShieldAlert className="w-4 h-4 shrink-0" />
            <span>{tUi(lang, 'settings_executor_residual_banner')}</span>
          </div>
          <button
            type="button"
            disabled={cleaning}
            onClick={handleCleanupResidual}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[10.5px] font-semibold bg-amber-600 hover:bg-amber-700 text-white transition-colors cursor-pointer disabled:opacity-60"
          >
            <Trash2 className="w-3 h-3" />
            {tUi(lang, 'settings_executor_btn_clean_residual')}
          </button>
        </div>
      )}

      {/* 折叠详情区 */}
      {expanded && (
        <div className="pt-2.5 border-t border-gray-100 dark:border-white/[0.06] flex flex-col gap-3">
          {/* 安全边界提示条 */}
          <div className="px-2.5 py-2 rounded-xl bg-emerald-500/5 border border-emerald-500/20 text-[10px] text-emerald-700 dark:text-emerald-300 flex items-center gap-2">
            <ShieldCheck className="w-3.5 h-3.5 shrink-0" />
            <span>{tUi(lang, 'settings_executor_safety_note')}</span>
          </div>

          {/* 第一行：协议 + Base URL */}
          <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_protocol')}
              </label>
              <select
                value={config.protocol}
                onChange={(e) => setConfig((prev) => ({ ...prev, protocol: e.target.value }))}
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-medium text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              >
                <option value="openai-chat">OpenAI Chat Completions (DeepSeek / Compatible)</option>
                <option value="openai-responses">OpenAI Responses API</option>
                <option value="anthropic">Anthropic Messages API</option>
              </select>
            </div>
            <div className="md:col-span-2 flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_base_url')}
              </label>
              <input
                type="text"
                value={config.base_url}
                onChange={(e) => setConfig((prev) => ({ ...prev, base_url: e.target.value }))}
                placeholder="https://api.deepseek.com"
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              />
            </div>
          </div>

          {/* 第二行：API Key + 模型 ID（带一键获取下拉） + 显示名称 */}
          <div className="grid grid-cols-1 md:grid-cols-3 gap-2.5">
            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_api_key')}
              </label>
              <div className="relative">
                <input
                  type={showKey ? 'text' : 'password'}
                  value={config.api_key}
                  onChange={(e) => setConfig((prev) => ({ ...prev, api_key: e.target.value }))}
                  placeholder="sk-..."
                  className="w-full pr-8 px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
                />
                <button
                  type="button"
                  onClick={() => setShowKey((v) => !v)}
                  className="absolute right-2 top-1/2 -translate-y-1/2 text-gray-400 hover:text-gray-600 dark:hover:text-zinc-200 cursor-pointer"
                >
                  {showKey ? <EyeOff className="w-3.5 h-3.5" /> : <Eye className="w-3.5 h-3.5" />}
                </button>
              </div>
            </div>

            <div className="flex flex-col gap-1 relative" ref={dropdownBoxRef}>
              <div className="flex items-center justify-between gap-2">
                <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                  {tUi(lang, 'settings_executor_model_id')}
                </label>
                <button
                  type="button"
                  disabled={fetchingModels}
                  onClick={handleFetchModels}
                  className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-[9.5px] font-semibold text-blue-600 dark:text-blue-400 hover:bg-blue-500/10 transition-colors cursor-pointer disabled:opacity-50"
                >
                  {fetchingModels ? (
                    <Loader2 className="w-2.5 h-2.5 animate-spin" />
                  ) : (
                    <RefreshCw className="w-2.5 h-2.5" />
                  )}
                  {tUi(lang, 'settings_executor_btn_fetch_models')}
                </button>
              </div>
              <div className="relative">
                <input
                  type="text"
                  value={config.model_id}
                  onChange={(e) => setConfig((prev) => ({ ...prev, model_id: e.target.value }))}
                  placeholder="deepseek-chat"
                  className={`w-full px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500 ${
                    discoveredModels.length > 0 ? 'pr-7' : ''
                  }`}
                />
                {discoveredModels.length > 0 && (
                  <button
                    type="button"
                    onClick={() => setModelsDropdownOpen((v) => !v)}
                    className="absolute right-2 top-1/2 -translate-y-1/2 text-gray-400 hover:text-gray-600 dark:hover:text-zinc-200 cursor-pointer"
                  >
                    <ChevronDown className="w-3.5 h-3.5" />
                  </button>
                )}
              </div>

              {modelsDropdownOpen && (
                <div className="absolute left-0 right-0 top-full mt-1 z-30 bg-white dark:bg-[#1c1e26] border border-gray-200 dark:border-zinc-700 rounded-xl shadow-xl p-2 flex flex-col gap-1.5">
                  {modelsError ? (
                    <div className="text-[10px] text-rose-600 dark:text-rose-400 px-1 py-1 break-words">
                      {modelsError}
                    </div>
                  ) : (
                    <>
                      <div className="relative">
                        <Search className="w-3 h-3 text-gray-400 absolute left-2 top-1/2 -translate-y-1/2" />
                        <input
                          type="text"
                          value={modelFilter}
                          onChange={(e) => setModelFilter(e.target.value)}
                          placeholder={tUi(lang, 'settings_executor_models_search')}
                          className="w-full pl-6 pr-2 py-1 rounded-md bg-gray-50 dark:bg-[#14161c] border border-gray-200 dark:border-zinc-800 text-[10.5px] text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
                        />
                      </div>
                      <div className="text-[9.5px] text-gray-400 px-1">
                        {tUi(lang, 'settings_executor_models_found', {
                          count: filteredModels.length,
                        })}
                      </div>
                      <div className="max-h-48 overflow-y-auto flex flex-col gap-0.5 pr-0.5">
                        {filteredModels.length === 0 ? (
                          <div className="text-[10px] text-gray-400 px-2 py-2 text-center">
                            {tUi(lang, 'settings_executor_models_empty')}
                          </div>
                        ) : (
                          filteredModels.map((m) => {
                            const selected = m.id === config.model_id.trim();
                            const ctxBadge = formatCompactTokens(m.context_window);
                            const outBadge = formatCompactTokens(m.max_output_tokens);
                            return (
                              <button
                                key={m.id}
                                type="button"
                                onClick={() => handleSelectDiscoveredModel(m)}
                                className={`w-full text-left px-2 py-1.5 rounded-lg flex items-center justify-between gap-2 transition-colors cursor-pointer ${
                                  selected
                                    ? 'bg-blue-500/10 text-blue-600 dark:text-blue-400'
                                    : 'hover:bg-gray-100 dark:hover:bg-white/[0.06] text-gray-800 dark:text-zinc-200'
                                }`}
                              >
                                <div className="min-w-0 flex-1">
                                  <div className="text-[10.5px] font-mono truncate">{m.id}</div>
                                  <div className="flex items-center gap-1 flex-wrap mt-0.5">
                                    {ctxBadge && (
                                      <span className="px-1 py-0 rounded bg-slate-100 dark:bg-white/[0.08] text-[9px] text-slate-600 dark:text-zinc-400">
                                        {ctxBadge}
                                      </span>
                                    )}
                                    {outBadge && (
                                      <span className="px-1 py-0 rounded bg-slate-100 dark:bg-white/[0.08] text-[9px] text-slate-600 dark:text-zinc-400">
                                        out {outBadge}
                                      </span>
                                    )}
                                    {m.supports_thinking && (
                                      <span className="px-1 py-0 rounded bg-purple-500/10 text-[9px] text-purple-600 dark:text-purple-400">
                                        Thinking
                                      </span>
                                    )}
                                    {m.supports_images && (
                                      <span className="px-1 py-0 rounded bg-sky-500/10 text-[9px] text-sky-600 dark:text-sky-400">
                                        Vision
                                      </span>
                                    )}
                                  </div>
                                </div>
                                {selected && <Check className="w-3.5 h-3.5 shrink-0" />}
                              </button>
                            );
                          })
                        )}
                      </div>
                    </>
                  )}
                </div>
              )}
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_display_name')}
              </label>
              <input
                type="text"
                value={config.display_name}
                onChange={(e) => setConfig((prev) => ({ ...prev, display_name: e.target.value }))}
                placeholder="DeepSeek Executor"
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              />
            </div>
          </div>

          {/* 第三行：思考/图片/上下文/输出/端口 */}
          <div className="grid grid-cols-2 md:grid-cols-5 gap-2.5 items-start">
            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400 flex items-center gap-1">
                <Sparkles className="w-3 h-3 text-blue-500" />
                {tUi(lang, 'settings_executor_thinking')}
              </label>
              <div className="flex items-center gap-2 h-[30px]">
                <input
                  type="checkbox"
                  checked={config.supports_thinking}
                  onChange={(e) =>
                    setConfig((prev) => ({ ...prev, supports_thinking: e.target.checked }))
                  }
                  className="rounded border-gray-300 text-blue-600 focus:ring-blue-500 cursor-pointer"
                />
                <select
                  disabled={!config.supports_thinking}
                  value={config.reasoning_effort}
                  onChange={(e) =>
                    setConfig((prev) => ({ ...prev, reasoning_effort: e.target.value }))
                  }
                  className="flex-1 px-2 py-1 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[10.5px] text-gray-800 dark:text-zinc-100 disabled:opacity-50"
                >
                  <option value="">Default</option>
                  <option value="low">Low</option>
                  <option value="medium">Medium</option>
                  <option value="high">High</option>
                  <option value="max">Max</option>
                </select>
              </div>
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_images')}
              </label>
              <label className="flex items-center gap-2 h-[30px] text-[10.5px] text-gray-700 dark:text-zinc-300 cursor-pointer">
                <input
                  type="checkbox"
                  checked={config.supports_images}
                  onChange={(e) =>
                    setConfig((prev) => ({ ...prev, supports_images: e.target.checked }))
                  }
                  className="rounded border-gray-300 text-blue-600 focus:ring-blue-500 cursor-pointer"
                />
                <span>{tUi(lang, 'settings_executor_images_enable')}</span>
              </label>
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_context')}
              </label>
              <input
                type="text"
                inputMode="numeric"
                value={contextInput}
                onChange={(e) => {
                  const raw = e.target.value;
                  if (/^\d*$/.test(raw)) {
                    setContextInput(raw);
                  }
                }}
                onBlur={() => {
                  const parsed = parseClampedInt(
                    contextInput,
                    4096,
                    10000000,
                    config.context_window || 128000
                  );
                  setContextInput(String(parsed));
                  setConfig((prev) => ({ ...prev, context_window: parsed }));
                }}
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              />
              <div className="flex items-center gap-1 flex-wrap">
                {CONTEXT_PRESETS.map((preset) => (
                  <button
                    key={preset.label}
                    type="button"
                    onClick={() => {
                      setContextInput(String(preset.value));
                      setConfig((prev) => ({ ...prev, context_window: preset.value }));
                    }}
                    className={`px-1.5 py-0.5 rounded text-[9px] font-mono transition-colors cursor-pointer ${
                      currentCtxValue === preset.value
                        ? 'bg-blue-600 text-white'
                        : 'bg-gray-100 dark:bg-white/[0.06] text-gray-600 dark:text-zinc-400 hover:bg-gray-200 dark:hover:bg-white/[0.12]'
                    }`}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_max_output')}
              </label>
              <input
                type="text"
                inputMode="numeric"
                value={maxOutputInput}
                onChange={(e) => {
                  const raw = e.target.value;
                  if (/^\d*$/.test(raw)) {
                    setMaxOutputInput(raw);
                  }
                }}
                onBlur={() => {
                  const parsed = parseClampedInt(
                    maxOutputInput,
                    256,
                    262144,
                    config.max_output_tokens || 16384
                  );
                  setMaxOutputInput(String(parsed));
                  setConfig((prev) => ({ ...prev, max_output_tokens: parsed }));
                }}
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              />
            </div>

            <div className="flex flex-col gap-1">
              <label className="text-[10px] font-semibold text-gray-600 dark:text-zinc-400">
                {tUi(lang, 'settings_executor_port')}
              </label>
              <input
                type="text"
                inputMode="numeric"
                value={portInput}
                onChange={(e) => {
                  const raw = e.target.value;
                  if (/^\d*$/.test(raw)) {
                    setPortInput(raw);
                  }
                }}
                onBlur={() => {
                  const parsed = parseClampedInt(portInput, 1024, 65535, config.port || 43126);
                  setPortInput(String(parsed));
                  setConfig((prev) => ({ ...prev, port: parsed }));
                }}
                className="px-2.5 py-1.5 rounded-lg bg-gray-50 dark:bg-[#1a1b20] border border-gray-200 dark:border-zinc-800 text-[11px] font-mono text-gray-800 dark:text-zinc-100 focus:outline-none focus:border-blue-500"
              />
            </div>
          </div>

          {/* 连通测试反馈 */}
          {testResult && (
            <div
              className={`px-2.5 py-1.5 rounded-lg text-[10.5px] font-mono flex items-center justify-between gap-2 ${
                testResult.ok
                  ? 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-300'
                  : 'bg-rose-500/10 text-rose-700 dark:text-rose-300'
              }`}
            >
              <span className="truncate">{testResult.message}</span>
              {testResult.latency_ms > 0 && (
                <span className="shrink-0 opacity-80">{testResult.latency_ms} ms</span>
              )}
            </div>
          )}

          {/* 底部状态反馈与动作栏 */}
          <div className="flex flex-wrap items-center justify-between gap-2 pt-1">
            <div className="flex flex-col gap-0.5 text-[10px]">
              {status?.catalog_model_key && (
                <span className="font-mono text-gray-400">
                  Executor key: {status.catalog_model_key}
                </span>
              )}
              {isRunning && (
                <span
                  className={
                    catalogFetches > 0
                      ? 'text-emerald-600 dark:text-emerald-400 font-medium'
                      : 'text-amber-600 dark:text-amber-400'
                  }
                >
                  {catalogFetches > 0
                    ? tUi(lang, 'settings_executor_status_connected', {
                        fetches: catalogFetches,
                        requests: executorRequests,
                      })
                    : tUi(lang, 'settings_executor_status_waiting')}
                </span>
              )}
              {status?.last_error && (
                <div className="mt-1 px-2 py-1 rounded-md bg-rose-500/10 border border-rose-500/20 text-[10px] font-mono text-rose-600 dark:text-rose-400 break-words max-w-xl">
                  {status.last_error}
                </div>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={testing}
                onClick={handleTest}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11px] font-medium bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.06] dark:hover:bg-white/[0.10] text-gray-700 dark:text-zinc-200 transition-colors cursor-pointer disabled:opacity-50"
              >
                {testing ? (
                  <Loader2 className="w-3 h-3 animate-spin" />
                ) : (
                  <Play className="w-3 h-3" />
                )}
                {tUi(lang, 'settings_executor_btn_test')}
              </button>
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSave(false)}
                className="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11px] font-semibold bg-slate-800 hover:bg-slate-900 dark:bg-white/[0.12] dark:hover:bg-white/[0.18] text-white transition-colors cursor-pointer disabled:opacity-50"
              >
                <Save className="w-3 h-3" />
                {tUi(lang, 'settings_executor_btn_save')}
              </button>
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSave(true)}
                className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-[11px] font-semibold bg-blue-600 hover:bg-blue-700 text-white shadow-2xs transition-colors cursor-pointer disabled:opacity-50"
              >
                <RotateCcw className="w-3 h-3" />
                {tUi(lang, 'settings_executor_btn_save_restart')}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
