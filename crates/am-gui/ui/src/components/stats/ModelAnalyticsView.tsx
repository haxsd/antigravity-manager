import React, { useMemo, useState } from 'react';
import {
  AlertTriangle,
  ChevronRight,
  Cpu,
  FolderGit2,
  Layers,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import { tUi } from '../../i18n/ui';
import type {
  MasterAnalyticsReport,
  ModelPerformanceGroup,
  RequestRecord,
} from '../../pages/Stats';

interface ModelAnalyticsViewProps {
  lang: string;
  reportData: MasterAnalyticsReport;
  selectedModelFilter: string;
  onSelectModel: (model: string) => void;
  onSelectProject: (workspaceName: string) => void;
  onSelectRecord: (record: RequestRecord) => void;
  onOpenLedger: (search: string) => void;
  fmtTok: (n: number) => string;
}

const MODEL_COLORS = [
  '#6366f1',
  '#0ea5e9',
  '#10b981',
  '#f59e0b',
  '#a855f7',
  '#ec4899',
  '#14b8a6',
  '#f97316',
];

interface ActivePoint {
  label: string;
  tps: number;
  cachePct: number;
  tokens: number;
}

export const ModelAnalyticsView: React.FC<ModelAnalyticsViewProps> = ({
  lang,
  reportData,
  selectedModelFilter,
  onSelectModel,
  onSelectProject,
  onSelectRecord,
  onOpenLedger,
  fmtTok,
}) => {
  const [detailTab, setDetailTab] = useState<'workspaces' | 'requests'>('workspaces');
  const [hoveredPointIdx, setHoveredPointIdx] = useState<number | null>(null);

  const models = reportData.byModel;
  const isAll = selectedModelFilter === '__ALL__';

  const scopedRecords = useMemo(() => {
    const list = reportData.recentTraffic;
    if (isAll) return list;
    return list.filter((r) => r.requestedModel === selectedModelFilter);
  }, [reportData.recentTraffic, isAll, selectedModelFilter]);

  const focusedModel = useMemo<ModelPerformanceGroup | null>(() => {
    if (isAll) return null;
    return models.find((m) => m.requestedModel === selectedModelFilter) || null;
  }, [models, isAll, selectedModelFilter]);

  // Token 构成拆解：汇总当前模型范围
  const composition = useMemo(() => {
    let cached = 0;
    let directIn = 0;
    let thinking = 0;
    let visibleOut = 0;

    if (isAll) {
      for (const m of models) {
        const totalT = m.totalTokens || 0;
        const c = Math.round(totalT * Math.min(1, Math.max(0, m.cacheHitRate / 100)));
        const th = Math.min(m.totalThinkingTokens || 0, totalT);
        cached += c;
        thinking += th;
      }
      for (const r of scopedRecords) {
        cached += r.cachedTokens;
        directIn += r.inputTokens;
        thinking += r.thinkingTokens || 0;
        visibleOut += Math.max(0, r.outputTokens - (r.thinkingTokens || 0));
      }
      if (scopedRecords.length === 0) {
        cached = reportData.totalCachedTokens;
        directIn = reportData.totalPromptTokens;
        thinking = Math.min(reportData.totalThinkingTokens || 0, reportData.totalOutputTokens);
        visibleOut = Math.max(0, reportData.totalOutputTokens - thinking);
      }
    } else if (focusedModel) {
      for (const r of scopedRecords) {
        cached += r.cachedTokens;
        directIn += r.inputTokens;
        thinking += r.thinkingTokens || 0;
        visibleOut += Math.max(0, r.outputTokens - (r.thinkingTokens || 0));
      }
      if (scopedRecords.length === 0) {
        cached = Math.round(focusedModel.totalTokens * (focusedModel.cacheHitRate / 100));
        directIn = Math.max(0, focusedModel.totalTokens - cached);
        thinking = Math.min(focusedModel.totalThinkingTokens || 0, focusedModel.totalTokens);
        visibleOut = Math.max(0, focusedModel.totalTokens - cached - directIn - thinking);
      }
    }

    const items = [
      {
        id: 'cached',
        label: tUi(lang, 'stats_detail_cache_read'),
        value: cached,
        color: 'bg-emerald-500',
        dot: 'bg-emerald-400',
        text: 'text-emerald-600 dark:text-emerald-400',
      },
      {
        id: 'input',
        label: tUi(lang, 'stats_detail_direct_input'),
        value: directIn,
        color: 'bg-blue-500',
        dot: 'bg-blue-400',
        text: 'text-blue-600 dark:text-blue-400',
      },
      {
        id: 'thinking',
        label: tUi(lang, 'stats_detail_thinking_tokens'),
        value: thinking,
        color: 'bg-purple-500',
        dot: 'bg-purple-400',
        text: 'text-purple-600 dark:text-purple-400',
      },
      {
        id: 'output',
        label: tUi(lang, 'stats_detail_output_tokens'),
        value: visibleOut,
        color: 'bg-cyan-400',
        dot: 'bg-cyan-400',
        text: 'text-cyan-600 dark:text-cyan-400',
      },
    ];
    const total = items.reduce((acc, it) => acc + it.value, 0);
    return {
      total,
      items: items.map((it) => ({
        ...it,
        pct: total > 0 ? (it.value / total) * 100 : 0,
      })),
    };
  }, [isAll, models, focusedModel, scopedRecords, reportData, lang]);

  // 单模型活跃请求采样：绝不补 0 桶
  const activePoints = useMemo<ActivePoint[]>(() => {
    if (isAll) return [];
    const chron = [...scopedRecords].reverse().filter((r) => r.tokensPerSecond > 0 || r.inputTokens + r.cachedTokens > 0);
    if (chron.length === 0) return [];
    const maxPts = 36;
    if (chron.length <= maxPts) {
      return chron.map((r) => {
        const totalIn = r.inputTokens + r.cachedTokens;
        return {
          label: r.time.includes(' ') ? r.time.split(' ')[1] : r.time.slice(5),
          tps: r.tokensPerSecond || 0,
          cachePct: totalIn > 0 ? Math.round((r.cachedTokens / totalIn) * 1000) / 10 : 0,
          tokens: totalIn + r.outputTokens,
        };
      });
    }
    const step = chron.length / maxPts;
    const out: ActivePoint[] = [];
    for (let i = 0; i < maxPts; i++) {
      const s = Math.floor(i * step);
      const e = Math.max(s + 1, Math.floor((i + 1) * step));
      const slice = chron.slice(s, e);
      let sumC = 0;
      let sumP = 0;
      let sumOut = 0;
      let sumDur = 0;
      let sumSpd = 0;
      let spdCnt = 0;
      let sumTok = 0;
      for (const r of slice) {
        sumTok += r.inputTokens + r.cachedTokens + r.outputTokens;
        sumC += r.cachedTokens;
        sumP += r.inputTokens + r.cachedTokens;
        if (r.durationMs > 0 && r.outputTokens > 0) {
          sumOut += r.outputTokens;
          sumDur += r.durationMs;
        }
        if (r.tokensPerSecond > 0) {
          sumSpd += r.tokensPerSecond;
          spdCnt += 1;
        }
      }
      const last = slice[slice.length - 1];
      out.push({
        label: last.time.includes(' ') ? last.time.split(' ')[1] : last.time.slice(5),
        tps: sumDur > 0 && sumOut > 0 ? (sumOut * 1000) / sumDur : spdCnt > 0 ? sumSpd / spdCnt : 0,
        cachePct: sumP > 0 ? Math.round((sumC / sumP) * 1000) / 10 : 0,
        tokens: sumTok,
      });
    }
    return out;
  }, [isAll, scopedRecords]);

  const activeStats = useMemo(() => {
    if (activePoints.length === 0) return null;
    const tpsVals = activePoints.map((p) => p.tps).filter((v) => v > 0);
    const cacheVals = activePoints.map((p) => p.cachePct).filter((v) => v > 0);
    const minTps = tpsVals.length > 0 ? Math.min(...tpsVals) : 0;
    const maxTps = tpsVals.length > 0 ? Math.max(...tpsVals) : 0;
    const avgTps =
      tpsVals.length > 0 ? tpsVals.reduce((a, b) => a + b, 0) / tpsVals.length : 0;
    const avgCache =
      cacheVals.length > 0 ? cacheVals.reduce((a, b) => a + b, 0) / cacheVals.length : 0;
    return { minTps, maxTps, avgTps, avgCache };
  }, [activePoints]);

  // 汇总核心指标
  const summary = useMemo(() => {
    if (focusedModel) {
      return {
        tokens: focusedModel.totalTokens,
        requests: focusedModel.totalRequests,
        avgTps: focusedModel.avgTps || 0,
        peakTps: focusedModel.peakTps || 0,
        avgTtftMs: focusedModel.avgTtftMs || 0,
        physicalModel: focusedModel.physicalModel,
        isDowngraded: Boolean(focusedModel.isDowngraded),
        topWorkspace: focusedModel.topWorkspaces?.[0]?.[0] || '—',
      };
    }
    const active = models.filter((m) => m.totalRequests > 0);
    const totalTokens = reportData.totalTokens || models.reduce((a, m) => a + m.totalTokens, 0);
    const weightedTps = active.reduce((a, m) => a + (m.avgTps || 0) * m.totalRequests, 0);
    const totalReqs = reportData.totalRequests || active.reduce((a, m) => a + m.totalRequests, 0);
    const maxPeak = Math.max(
      reportData.peakSpeedTps || 0,
      ...models.map((m) => m.peakTps || 0),
      0
    );
    return {
      tokens: totalTokens,
      requests: totalReqs,
      avgTps: reportData.avgSpeedTps || (totalReqs > 0 ? weightedTps / totalReqs : 0),
      peakTps: maxPeak,
      avgTtftMs: reportData.avgTtftMs || 0,
      physicalModel: '',
      isDowngraded: false,
      topWorkspace: reportData.byProject[0]?.workspaceName || '—',
    };
  }, [focusedModel, models, reportData]);

  let cursorPct = 0;
  const modelSegments = models.map((m, idx) => {
    const pct = Math.max(0, m.sharePercentage || 0);
    const seg = { model: m.requestedModel, pct, offset: cursorPct, color: MODEL_COLORS[idx % MODEL_COLORS.length] };
    cursorPct += pct;
    return seg;
  });

  return (
    <div className="flex flex-col gap-3 animate-in fade-in-30 duration-200">
      {/* 顶部模型筛选 Pill 条 */}
      <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-xl px-3 py-2 shadow-2xs flex flex-wrap items-center gap-1.5">
        <button
          type="button"
          onClick={() => onSelectModel('__ALL__')}
          className={`px-2.5 py-1 rounded-lg text-[11px] font-semibold transition-all cursor-pointer ${
            isAll
              ? 'bg-blue-600 text-white shadow-2xs'
              : 'bg-gray-100/90 dark:bg-white/[0.05] text-gray-600 dark:text-zinc-300 hover:bg-gray-200/80 dark:hover:bg-white/[0.09]'
          }`}
        >
          {tUi(lang, 'stats_model_filter_all')} ({models.length})
        </button>
        {models.map((m, idx) => (
          <button
            key={m.requestedModel}
            type="button"
            onClick={() => onSelectModel(m.requestedModel)}
            className={`px-2.5 py-1 rounded-lg text-[11px] font-semibold font-mono transition-all cursor-pointer inline-flex items-center gap-1.5 ${
              selectedModelFilter === m.requestedModel
                ? 'bg-blue-600 text-white shadow-2xs'
                : 'bg-gray-100/90 dark:bg-white/[0.05] text-gray-700 dark:text-zinc-200 hover:bg-gray-200/80 dark:hover:bg-white/[0.09]'
            }`}
          >
            <span
              className="w-1.5 h-1.5 rounded-full shrink-0"
              style={{ backgroundColor: MODEL_COLORS[idx % MODEL_COLORS.length] }}
            />
            <span>{m.requestedModel}</span>
          </button>
        ))}
      </div>

      {/* 第一层：左 5 列性能总览 + Token 构成拆解 | 右 7 列模型对比 / 活跃请求分布 */}
      <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
        {/* 左卡 (5 cols)：核心吞吐 + 清晰的 Token 构成拆解（替代原双同心环） */}
        <section className="md:col-span-5 rounded-2xl p-4 bg-gradient-to-br from-[#232734] via-[#1a1d27] to-[#141720] dark:from-[#07090e] dark:via-[#05070b] dark:to-[#030407] border border-slate-900/15 dark:border-white/[0.14] shadow-[inset_0_1px_0_rgba(255,255,255,0.10),0_14px_34px_-14px_rgba(15,23,42,0.28)] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.12),0_18px_40px_-14px_rgba(0,0,0,0.85)] text-white flex flex-col justify-between gap-3">
          <div className="flex items-center justify-between gap-2 pb-2 border-b border-white/[0.08]">
            <span className="text-xs font-bold flex items-center gap-1.5">
              <Sparkles className="w-3.5 h-3.5 text-purple-400" />
              <span>
                {focusedModel ? focusedModel.requestedModel : tUi(lang, 'stats_model_overview_all')}
              </span>
            </span>
            <span className="px-2 py-0.5 rounded-full bg-white/[0.08] text-[9.5px] font-mono text-slate-300">
              {summary.requests} {tUi(lang, 'stats_unit_reqs')}
            </span>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <div>
              <div className="text-[10px] text-emerald-400 font-medium flex items-center gap-1">
                <span className="w-1.5 h-1.5 rounded-full bg-emerald-400" />
                {tUi(lang, 'stats_total_throughput')}
              </div>
              <div className="text-2xl font-black font-mono tabular-nums mt-1 text-white leading-none">
                {fmtTok(summary.tokens)}
              </div>
              <div className="text-[10px] text-slate-400 mt-1 font-mono">
                {summary.requests} {tUi(lang, 'stats_unit_reqs')}
              </div>
            </div>
            <div className="flex flex-col justify-between text-[10.5px] font-mono">
              <div className="flex items-center justify-between">
                <span className="text-sky-400">{tUi(lang, 'stats_avg_speed_short')}</span>
                <span className="font-bold text-white">
                  {summary.avgTps > 0 ? `${summary.avgTps.toFixed(1)} tok/s` : '-'}
                </span>
              </div>
              <div className="flex items-center justify-between">
                <span className="text-amber-400">{tUi(lang, 'stats_peak_speed_short')}</span>
                <span className="font-bold text-white">
                  {summary.peakTps > 0 ? `${summary.peakTps.toFixed(1)} tok/s` : '-'}
                </span>
              </div>
              <div className="flex items-center justify-between">
                <span className="text-purple-400">TTFT</span>
                <span className="font-bold text-white">
                  {summary.avgTtftMs > 0 ? `${(summary.avgTtftMs / 1000).toFixed(2)}s` : '-'}
                </span>
              </div>
            </div>
          </div>

          {focusedModel && (
            <div className="flex flex-wrap items-center gap-2 text-[10px] font-mono px-2.5 py-1.5 rounded-xl bg-white/[0.05] border border-white/[0.08]">
              <span className="text-slate-400">{tUi(lang, 'stats_physical_backend')}</span>
              <span className="text-slate-100 font-semibold truncate">
                {summary.physicalModel || focusedModel.requestedModel}
              </span>
              {summary.isDowngraded && (
                <span className="ml-auto px-1.5 py-[1px] rounded bg-amber-500/20 text-amber-300 font-sans font-semibold inline-flex items-center gap-1">
                  <AlertTriangle className="w-2.5 h-2.5" />
                  {tUi(lang, 'stats_downgraded_badge')}
                </span>
              )}
            </div>
          )}

          {/* Token 构成拆解：4 项清晰可读的横向明细条 */}
          <div className="pt-2.5 border-t border-white/[0.08] flex flex-col gap-2">
            <div className="flex items-center justify-between text-[10px]">
              <span className="text-slate-300 font-semibold">
                {tUi(lang, 'stats_token_composition')}
              </span>
              <span className="font-mono text-slate-400">
                {fmtTok(composition.total)} total
              </span>
            </div>

            <div className="w-full h-2 rounded-full bg-white/[0.08] overflow-hidden flex gap-px">
              {composition.items.map((it) =>
                it.pct > 0 ? (
                  <div
                    key={it.id}
                    style={{ width: `${it.pct}%` }}
                    className={`h-full ${it.color} first:rounded-l-full last:rounded-r-full`}
                    title={`${it.label}: ${fmtTok(it.value)} (${it.pct.toFixed(1)}%)`}
                  />
                ) : null
              )}
            </div>

            <div className="grid grid-cols-2 gap-x-3 gap-y-1.5 text-[10px] font-mono">
              {composition.items.map((it) => (
                <div key={it.id} className="flex items-center justify-between gap-1.5">
                  <span className="flex items-center gap-1.5 text-slate-300 truncate">
                    <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${it.dot}`} />
                    <span className="truncate">{it.label}</span>
                  </span>
                  <span className="shrink-0 text-right tabular-nums">
                    <span className="text-white font-semibold">{fmtTok(it.value)}</span>
                    <span className="text-slate-400 ml-1">({it.pct.toFixed(0)}%)</span>
                  </span>
                </div>
              ))}
            </div>
          </div>
        </section>

        {/* 右卡 (7 cols)：全部模型时展示横向对比；单模型时仅展示真实活跃请求分布（绝不补 0） */}
        <section className="md:col-span-7 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl p-4 shadow-xs flex flex-col justify-between gap-3 min-h-[240px]">
          {isAll ? (
            <>
              <div className="flex items-center justify-between gap-2 pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
                  <Cpu className="w-3.5 h-3.5 text-indigo-500" />
                  <span>{tUi(lang, 'stats_compare_models_table')}</span>
                </span>
                <span className="text-[10px] text-gray-400 font-mono">
                  {models.length} {tUi(lang, 'stats_unit_models')}
                </span>
              </div>

              {models.length === 0 ? (
                <div className="flex-1 flex items-center justify-center text-xs text-gray-400 py-8">
                  {tUi(lang, 'stats_no_model_data')}
                </div>
              ) : (
                <div className="flex flex-col gap-2.5">
                  {/* 模型占比汇总条 */}
                  <div className="w-full h-2 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden flex gap-px">
                    {modelSegments.map((s) => (
                      <div
                        key={s.model}
                        style={{ width: `${s.pct}%`, backgroundColor: s.color }}
                        title={`${s.model}: ${s.pct.toFixed(1)}%`}
                      />
                    ))}
                  </div>
                  <div className="grid grid-cols-12 gap-2 text-[9.5px] font-semibold text-gray-400 pb-1">
                    <div className="col-span-4">{tUi(lang, 'stats_th_model')}</div>
                    <div className="col-span-3">{tUi(lang, 'stats_avg_speed_short')}</div>
                    <div className="col-span-3">{tUi(lang, 'stats_th_cache_hit')}</div>
                    <div className="col-span-1 text-right">TTFT</div>
                    <div className="col-span-1 text-right">{tUi(lang, 'stats_th_share')}</div>
                  </div>
                  {(() => {
                    const maxModelTps = Math.max(...models.map((m) => m.avgTps || 0), 1);
                    return models.map((m, idx) => {
                      const color = MODEL_COLORS[idx % MODEL_COLORS.length];
                      const tps = m.avgTps || 0;
                      return (
                        <button
                          key={m.requestedModel}
                          type="button"
                          onClick={() => onSelectModel(m.requestedModel)}
                          className="grid grid-cols-12 gap-2 items-center px-2.5 py-2 rounded-xl border border-gray-100/80 dark:border-white/[0.05] bg-gray-50/80 dark:bg-white/[0.025] hover:border-blue-400/50 dark:hover:border-blue-500/40 transition-all text-left cursor-pointer"
                        >
                          <div className="col-span-4 min-w-0 flex items-center gap-2">
                            <span
                              className="w-2 h-2 rounded-full shrink-0"
                              style={{ backgroundColor: color }}
                            />
                            <div className="min-w-0">
                              <div className="text-[11px] font-bold font-mono text-gray-900 dark:text-zinc-100 truncate">
                                {m.requestedModel}
                              </div>
                              <div className="text-[9px] text-gray-400 font-mono truncate">
                                {fmtTok(m.totalTokens)} · {m.totalRequests} req
                              </div>
                            </div>
                          </div>

                          <div className="col-span-3 flex flex-col gap-1">
                            <span className="text-[10.5px] font-mono font-bold text-sky-600 dark:text-sky-400">
                              {tps > 0 ? `${tps.toFixed(1)} tok/s` : '-'}
                            </span>
                            <div className="w-full h-1.5 rounded-full bg-gray-200/70 dark:bg-white/[0.07] overflow-hidden">
                              <div
                                style={{ width: `${Math.max(4, Math.min(100, (tps / maxModelTps) * 100))}%` }}
                                className="h-full rounded-full bg-sky-500"
                              />
                            </div>
                          </div>

                          <div className="col-span-3 flex flex-col gap-1">
                            <span className="text-[10.5px] font-mono font-bold text-emerald-600 dark:text-emerald-400">
                              {m.cacheHitRate.toFixed(1)}%
                            </span>
                            <div className="w-full h-1.5 rounded-full bg-gray-200/70 dark:bg-white/[0.07] overflow-hidden">
                              <div
                                style={{ width: `${Math.max(0, Math.min(100, m.cacheHitRate))}%` }}
                                className="h-full rounded-full bg-emerald-500"
                              />
                            </div>
                          </div>

                          <div className="col-span-1 text-right font-mono text-[10.5px] text-gray-600 dark:text-zinc-300">
                            {(m.avgTtftMs || 0) > 0 ? `${((m.avgTtftMs || 0) / 1000).toFixed(1)}s` : '-'}
                          </div>
                          <div className="col-span-1 text-right font-mono text-[10.5px] font-bold text-gray-900 dark:text-zinc-100">
                            {m.sharePercentage.toFixed(0)}%
                          </div>
                        </button>
                      );
                    });
                  })()}
                </div>
              )}
            </>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-2 pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
                  <ShieldCheck className="w-3.5 h-3.5 text-emerald-500" />
                  <span>{tUi(lang, 'stats_active_req_dist')}</span>
                </span>
                <span className="text-[10px] font-mono text-gray-500 dark:text-zinc-400">
                  {tUi(lang, 'stats_active_points_hint', { count: activePoints.length })}
                </span>
              </div>

              {activePoints.length < 2 || !activeStats ? (
                <div className="flex-1 flex flex-col items-center justify-center text-center gap-2 py-8">
                  {activeStats && (
                    <div className="text-xs font-mono text-gray-600 dark:text-zinc-300">
                      {tUi(lang, 'stats_avg_speed_short')} {activeStats.avgTps.toFixed(1)} tok/s ·{' '}
                      {tUi(lang, 'stats_th_cache_hit')} {activeStats.avgCache.toFixed(1)}%
                    </div>
                  )}
                  <p className="text-[11px] text-gray-400 dark:text-zinc-500">
                    {tUi(lang, 'stats_no_active_curve')}
                  </p>
                </div>
              ) : (
                <div className="flex flex-col gap-3 flex-1 justify-center">
                  {/* 速率真实活跃分布（按请求点绘制，无 0 值补点） */}
                  <div className="flex flex-col gap-1.5">
                    <div className="flex items-center justify-between text-[10px] font-mono">
                      <span className="font-semibold text-gray-700 dark:text-zinc-200">
                        {tUi(lang, 'stats_gen_speed')} (tok/s)
                      </span>
                      <span className="text-gray-500 dark:text-zinc-400">
                        min {activeStats.minTps.toFixed(1)} · avg {activeStats.avgTps.toFixed(1)} · peak{' '}
                        <strong className="text-sky-600 dark:text-sky-400">
                          {activeStats.maxTps.toFixed(1)}
                        </strong>
                      </span>
                    </div>
                    <div
                      className="h-20 flex items-end gap-1 px-1 py-1 rounded-xl bg-gray-50/90 dark:bg-white/[0.025] border border-gray-100/80 dark:border-white/[0.05]"
                      onMouseLeave={() => setHoveredPointIdx(null)}
                    >
                      {activePoints.map((pt, idx) => {
                        const hPct =
                          activeStats.maxTps > 0
                            ? Math.max(6, Math.round((pt.tps / activeStats.maxTps) * 100))
                            : 6;
                        const isHovered = hoveredPointIdx === idx;
                        return (
                          <div
                            key={idx}
                            className="flex-1 h-full flex items-end justify-center relative cursor-pointer"
                            onMouseEnter={() => setHoveredPointIdx(idx)}
                          >
                            <div
                              style={{ height: `${hPct}%` }}
                              className={`w-full max-w-[10px] rounded-t transition-all ${
                                isHovered
                                  ? 'bg-sky-500 ring-2 ring-sky-300/60'
                                  : pt.tps >= activeStats.avgTps
                                  ? 'bg-sky-500/85'
                                  : 'bg-sky-400/55'
                              }`}
                            />
                          </div>
                        );
                      })}
                      {hoveredPointIdx !== null && activePoints[hoveredPointIdx] && (
                        <div className="absolute top-1 right-2 px-2 py-0.5 rounded bg-[#12151e]/95 text-slate-100 text-[9.5px] font-mono border border-white/12 pointer-events-none">
                          {activePoints[hoveredPointIdx].label} ·{' '}
                          {activePoints[hoveredPointIdx].tps.toFixed(1)} tok/s ·{' '}
                          {activePoints[hoveredPointIdx].cachePct.toFixed(0)}% cache
                        </div>
                      )}
                    </div>
                  </div>

                  {/* 缓存率真实活跃采样分布 */}
                  <div className="flex flex-col gap-1.5">
                    <div className="flex items-center justify-between text-[10px] font-mono">
                      <span className="font-semibold text-gray-700 dark:text-zinc-200">
                        {tUi(lang, 'stats_th_cache_hit')} (%)
                      </span>
                      <span className="text-emerald-600 dark:text-emerald-400 font-semibold">
                        avg {activeStats.avgCache.toFixed(1)}%
                      </span>
                    </div>
                    <div className="h-14 flex items-end gap-1 px-1 py-1 rounded-xl bg-gray-50/90 dark:bg-white/[0.025] border border-gray-100/80 dark:border-white/[0.05]">
                      {activePoints.map((pt, idx) => {
                        const hPct = Math.max(4, Math.min(100, Math.round(pt.cachePct)));
                        const isHovered = hoveredPointIdx === idx;
                        return (
                          <div
                            key={idx}
                            className="flex-1 h-full flex items-end justify-center cursor-pointer"
                            onMouseEnter={() => setHoveredPointIdx(idx)}
                            onMouseLeave={() => setHoveredPointIdx(null)}
                            title={`${pt.label} · ${pt.cachePct.toFixed(1)}%`}
                          >
                            <div
                              style={{ height: `${hPct}%` }}
                              className={`w-full max-w-[10px] rounded-t transition-all ${
                                isHovered
                                  ? 'bg-emerald-500'
                                  : pt.cachePct >= 70
                                  ? 'bg-emerald-500/80'
                                  : pt.cachePct >= 40
                                  ? 'bg-amber-400/75'
                                  : 'bg-rose-400/70'
                              }`}
                            />
                          </div>
                        );
                      })}
                    </div>
                  </div>
                </div>
              )}
            </>
          )}
        </section>
      </div>

      {/* 第二层：全部模型时直出主力工程 + 最近调用（不重复列模型榜）；单模型时左侧速切榜 + 右侧双 Tab */}
      <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
        {isAll ? (
          <>
            <section className="md:col-span-6 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
              <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
                  <FolderGit2 className="w-3.5 h-3.5 text-indigo-500" />
                  <span>{tUi(lang, 'stats_top_workspaces_dist')}</span>
                </span>
                <span className="text-[10px] font-mono text-gray-400">
                  {tUi(lang, 'stats_tab_workspaces_short')} ({reportData.byProject.length})
                </span>
              </div>
              {reportData.byProject.length === 0 ? (
                <div className="py-8 text-center text-xs text-gray-400">
                  {tUi(lang, 'stats_no_project_data')}
                </div>
              ) : (
                <div className="flex flex-col gap-1.5">
                  {reportData.byProject.slice(0, 5).map((p) => {
                    const pct = reportData.totalTokens > 0 ? (p.totalTokens / reportData.totalTokens) * 100 : 0;
                    return (
                      <button
                        key={p.workspaceName}
                        type="button"
                        onClick={() => onSelectProject(p.workspaceName)}
                        className="flex flex-col gap-1 px-2 py-1.5 rounded-lg text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors cursor-pointer"
                      >
                        <div className="flex items-center justify-between text-[11px]">
                          <span className="flex items-center gap-1.5 font-semibold text-gray-800 dark:text-zinc-200 truncate">
                            <FolderGit2 className="w-3 h-3 text-indigo-500 shrink-0" />
                            <span className="truncate">{p.workspaceName}</span>
                          </span>
                          <span className="font-mono text-gray-600 dark:text-zinc-300 shrink-0">
                            {fmtTok(p.totalTokens)} ({pct.toFixed(0)}%)
                          </span>
                        </div>
                        <div className="w-full h-1 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden">
                          <div
                            style={{ width: `${Math.max(3, pct)}%` }}
                            className="h-full rounded-full bg-indigo-500/80"
                          />
                        </div>
                      </button>
                    );
                  })}
                </div>
              )}
            </section>

            <section className="md:col-span-6 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
              <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100">
                  {tUi(lang, 'stats_recent_calls')}
                </span>
                <button
                  type="button"
                  onClick={() => onOpenLedger('')}
                  className="text-[10px] text-blue-600 dark:text-blue-400 font-semibold hover:underline inline-flex items-center gap-0.5 cursor-pointer"
                >
                  <span>{tUi(lang, 'stats_view_ledger')}</span>
                  <ChevronRight className="w-3 h-3" />
                </button>
              </div>
              <div className="flex flex-col gap-1.5">
                {scopedRecords.slice(0, 6).map((r) => (
                  <button
                    key={r.id}
                    type="button"
                    onClick={() => onSelectRecord(r)}
                    className="flex items-center justify-between gap-2 px-2 py-1.5 rounded-lg text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors font-mono text-[10.5px] cursor-pointer"
                  >
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="text-gray-400 shrink-0">{r.time.includes(' ') ? r.time.split(' ')[1] : r.time}</span>
                      <span className="px-1.5 py-0.5 rounded bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 text-[9.5px] font-semibold truncate max-w-[96px]">
                        {r.workspace}
                      </span>
                      <span className="truncate text-gray-800 dark:text-zinc-200 font-semibold">
                        {r.sessionTitle || r.requestedModel}
                      </span>
                    </div>
                    <div className="flex items-center gap-2 shrink-0 text-[10px]">
                      <span className="text-gray-700 dark:text-zinc-300">
                        {r.tokensPerSecond > 0 ? `${r.tokensPerSecond.toFixed(0)} t/s` : '-'}
                      </span>
                      <span className="text-emerald-600 dark:text-emerald-400">
                        {fmtTok(r.inputTokens + r.cachedTokens + r.outputTokens)}
                      </span>
                    </div>
                  </button>
                ))}
                {scopedRecords.length === 0 && (
                  <div className="py-8 text-center text-xs text-gray-400">
                    {tUi(lang, 'stats_no_ledger_records')}
                  </div>
                )}
              </div>
            </section>
          </>
        ) : (
          <>
            <section className="md:col-span-6 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
              <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5">
                <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
                  <Layers className="w-3.5 h-3.5 text-indigo-500" />
                  <span>{tUi(lang, 'stats_top_models')}</span>
                </span>
                <span className="text-[10px] font-mono text-gray-400">
                  {fmtTok(summary.tokens)}
                </span>
              </div>

              {models.length === 0 ? (
                <div className="py-8 text-center text-xs text-gray-400">
                  {tUi(lang, 'stats_no_model_data')}
                </div>
              ) : (
                <div className="flex flex-col gap-2.5">
                  {/* 连续占比条 */}
                  <div className="w-full h-2 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden flex gap-px">
                    {modelSegments.map((s) => (
                      <div
                        key={s.model}
                        style={{ width: `${s.pct}%`, backgroundColor: s.color }}
                        title={`${s.model}: ${s.pct.toFixed(1)}%`}
                      />
                    ))}
                  </div>

                  <div className="flex flex-col gap-1">
                    {models.map((m, idx) => (
                      <button
                        key={m.requestedModel}
                        type="button"
                        onClick={() => onSelectModel(m.requestedModel)}
                        className={`flex items-center justify-between gap-2 px-2 py-1.5 rounded-lg text-left transition-colors cursor-pointer ${
                          selectedModelFilter === m.requestedModel
                            ? 'bg-blue-50 dark:bg-blue-500/10'
                            : 'hover:bg-gray-50 dark:hover:bg-white/[0.03]'
                        }`}
                      >
                        <div className="flex items-center gap-2 min-w-0 flex-1">
                          <span
                            className="w-2 h-2 rounded-full shrink-0"
                            style={{ backgroundColor: MODEL_COLORS[idx % MODEL_COLORS.length] }}
                          />
                          <span className="text-[11px] font-semibold font-mono text-gray-900 dark:text-zinc-100 truncate">
                            {m.requestedModel}
                          </span>
                        </div>
                        <div className="flex items-center gap-3 font-mono text-[10.5px] tabular-nums shrink-0">
                          <span className="text-gray-500 dark:text-zinc-400 w-12 text-right">
                            {fmtTok(m.totalTokens)}
                          </span>
                          <span className="text-emerald-600 dark:text-emerald-400 w-11 text-right font-semibold">
                            {m.cacheHitRate.toFixed(0)}%
                          </span>
                          <span className="text-gray-600 dark:text-zinc-300 w-10 text-right">
                            {(m.avgTtftMs || 0) > 0 ? `${((m.avgTtftMs || 0) / 1000).toFixed(1)}s` : '-'}
                          </span>
                          <span className="text-sky-600 dark:text-sky-400 w-14 text-right font-semibold">
                            {(m.avgTps || 0) > 0 ? `${(m.avgTps || 0).toFixed(0)} t/s` : '-'}
                          </span>
                          <span className="text-gray-500 dark:text-zinc-400 w-9 text-right">
                            {m.sharePercentage.toFixed(0)}%
                          </span>
                        </div>
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </section>

            <section className="md:col-span-6 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
              <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5 gap-2">
                <div className="inline-flex p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.06]">
                  <button
                    type="button"
                    onClick={() => setDetailTab('workspaces')}
                    className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                      detailTab === 'workspaces'
                        ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-white shadow-2xs'
                        : 'text-gray-500 dark:text-zinc-400'
                    }`}
                  >
                    {tUi(lang, 'stats_tab_workspaces_short')}
                  </button>
                  <button
                    type="button"
                    onClick={() => setDetailTab('requests')}
                    className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                      detailTab === 'requests'
                        ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-white shadow-2xs'
                        : 'text-gray-500 dark:text-zinc-400'
                    }`}
                  >
                    {tUi(lang, 'stats_recent_calls')}
                  </button>
                </div>
                <button
                  type="button"
                  onClick={() => onOpenLedger(focusedModel ? focusedModel.requestedModel : '')}
                  className="text-[10px] text-blue-600 dark:text-blue-400 font-semibold hover:underline inline-flex items-center gap-0.5 cursor-pointer"
                >
                  <span>{tUi(lang, 'stats_view_ledger')}</span>
                  <ChevronRight className="w-3 h-3" />
                </button>
              </div>

              {detailTab === 'workspaces' ? (
                <div className="flex flex-col gap-1.5">
                  {(focusedModel?.topWorkspaces?.length ?? 0) > 0 ? (
                    (focusedModel?.topWorkspaces || []).slice(0, 5).map(([ws, tok]) => {
                      const pct = focusedModel && focusedModel.totalTokens > 0 ? (tok / focusedModel.totalTokens) * 100 : 0;
                      return (
                        <button
                          key={ws}
                          type="button"
                          onClick={() => onSelectProject(ws)}
                          className="flex flex-col gap-1 px-2 py-1.5 rounded-lg text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors cursor-pointer"
                        >
                          <div className="flex items-center justify-between text-[11px]">
                            <span className="flex items-center gap-1.5 font-semibold text-gray-800 dark:text-zinc-200 truncate">
                              <FolderGit2 className="w-3 h-3 text-indigo-500 shrink-0" />
                              <span className="truncate">{ws}</span>
                            </span>
                            <span className="font-mono text-gray-600 dark:text-zinc-300 shrink-0">
                              {fmtTok(tok)} ({pct.toFixed(0)}%)
                            </span>
                          </div>
                          <div className="w-full h-1 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden">
                            <div
                              style={{ width: `${Math.max(3, pct)}%` }}
                              className="h-full rounded-full bg-indigo-500/80"
                            />
                          </div>
                        </button>
                      );
                    })
                  ) : (
                    <div className="py-8 text-center text-xs text-gray-400">
                      {tUi(lang, 'stats_no_project_data')}
                    </div>
                  )}
                </div>
              ) : (
                <div className="flex flex-col gap-1.5">
                  {scopedRecords.slice(0, 6).map((r) => (
                    <button
                      key={r.id}
                      type="button"
                      onClick={() => onSelectRecord(r)}
                      className="flex items-center justify-between gap-2 px-2 py-1.5 rounded-lg text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors font-mono text-[10.5px] cursor-pointer"
                    >
                      <div className="flex items-center gap-2 min-w-0">
                        <span className="text-gray-400 shrink-0">{r.time.includes(' ') ? r.time.split(' ')[1] : r.time}</span>
                        <span className="px-1.5 py-0.5 rounded bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 text-[9.5px] font-semibold truncate max-w-[96px]">
                          {r.workspace}
                        </span>
                        <span className="truncate text-gray-800 dark:text-zinc-200 font-semibold">
                          {r.sessionTitle || r.requestedModel}
                        </span>
                      </div>
                      <div className="flex items-center gap-2 shrink-0 text-[10px]">
                        <span className="text-gray-700 dark:text-zinc-300">
                          {r.tokensPerSecond > 0 ? `${r.tokensPerSecond.toFixed(0)} t/s` : '-'}
                        </span>
                        <span className="text-emerald-600 dark:text-emerald-400">
                          {fmtTok(r.inputTokens + r.cachedTokens + r.outputTokens)}
                        </span>
                      </div>
                    </button>
                  ))}
                  {scopedRecords.length === 0 && (
                    <div className="py-8 text-center text-xs text-gray-400">
                      {tUi(lang, 'stats_no_ledger_records')}
                    </div>
                  )}
                </div>
              )}
            </section>
          </>
        )}
      </div>
    </div>
  );
};
