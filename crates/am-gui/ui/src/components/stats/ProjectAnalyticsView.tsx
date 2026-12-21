import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  Calendar,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Clock,
  Cpu,
  FolderGit2,
  Search,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import { tUi } from '../../i18n/ui';
import type {
  MasterAnalyticsReport,
  ProjectUsageGroup,
  RequestRecord,
} from '../../pages/Stats';

interface ProjectAnalyticsViewProps {
  lang: string;
  reportData: MasterAnalyticsReport;
  selectableProjects: ProjectUsageGroup[];
  currentProject?: ProjectUsageGroup;
  selectedProjectName: string;
  onSelectProject: (name: string) => void;
  isSingleDay: boolean;
  rangeBounds: { startTsMs: number | null; endTsMs: number | null };
  onSelectModel: (model: string) => void;
  onSelectRecord: (record: RequestRecord) => void;
  onOpenLedgerForWorkspace: (workspace: string, search?: string) => void;
  fmtTok: (n: number) => string;
  fmtUsd: (n: number) => string;
  fmtDurCompact: (ms: number) => string;
}

const MODEL_COLORS = [
  '#6366f1',
  '#0ea5e9',
  '#10b981',
  '#f59e0b',
  '#a855f7',
  '#ec4899',
];

export const ProjectAnalyticsView: React.FC<ProjectAnalyticsViewProps> = ({
  lang,
  reportData,
  selectableProjects,
  currentProject,
  selectedProjectName,
  onSelectProject,
  isSingleDay,
  rangeBounds,
  onSelectModel,
  onSelectRecord,
  onOpenLedgerForWorkspace,
  fmtTok,
  fmtUsd,
  fmtDurCompact,
}) => {
  const [dropdownOpen, setDropdownOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [activityTab, setActivityTab] = useState<'milestones' | 'requests'>('milestones');
  const [hoveredBarIdx, setHoveredBarIdx] = useState<number | null>(null);
  const dropdownRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!dropdownOpen) return;
    const onDown = (e: MouseEvent) => {
      if (dropdownRef.current && !dropdownRef.current.contains(e.target as Node)) {
        setDropdownOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setDropdownOpen(false);
    };
    document.addEventListener('mousedown', onDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [dropdownOpen]);

  const formatProjectLabel = (name?: string): string => {
    if (!name) return '—';
    if (name === '__ALL__') return tUi(lang, 'stats_all_projects_agg');
    return name;
  };

  const filteredProjects = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return selectableProjects;
    return selectableProjects.filter((p) => {
      const label =
        p.workspaceName === '__ALL__'
          ? tUi(lang, 'stats_all_projects_agg')
          : p.workspaceName;
      return (
        label.toLowerCase().includes(q) ||
        p.workspaceName.toLowerCase().includes(q) ||
        p.path.toLowerCase().includes(q) ||
        p.preferredModel.toLowerCase().includes(q)
      );
    });
  }, [selectableProjects, searchQuery, lang]);

  const currentIndex = useMemo(
    () => selectableProjects.findIndex((p) => p.workspaceName === selectedProjectName),
    [selectableProjects, selectedProjectName]
  );

  const isAll = selectedProjectName === '__ALL__';

  // 当前工程范围内的真实请求
  const projectRecords = useMemo(() => {
    if (isAll) return reportData.recentTraffic;
    return reportData.recentTraffic.filter((r) => r.workspace === currentProject?.workspaceName);
  }, [isAll, currentProject, reportData.recentTraffic]);

  const projectStats = useMemo(() => {
    const recs = projectRecords;
    let cached = 0;
    let input = 0;
    let cachedOrIn = 0;
    let output = 0;
    let thinking = 0;
    let totalTokens = 0;
    let durationMs = 0;
    for (const r of recs) {
      cached += r.cachedTokens;
      input += r.inputTokens;
      cachedOrIn += r.cachedTokens + r.inputTokens;
      output += r.outputTokens;
      thinking += r.thinkingTokens || 0;
      totalTokens += r.inputTokens + r.cachedTokens + r.outputTokens;
      durationMs += r.durationMs || 0;
    }
    const cachePct = cachedOrIn > 0 ? (cached / cachedOrIn) * 100 : 0;
    const thinkPct = output > 0 ? Math.min(100, (thinking / output) * 100) : 0;
    const visibleOut = Math.max(0, output - thinking);
    return {
      totalTokens: isAll ? reportData.totalTokens || totalTokens : currentProject?.totalTokens || totalTokens,
      estimatedCostUsd: isAll ? (reportData.totalEstimatedCostUsd || 0) : (currentProject?.estimatedCostUsd || 0),
      cached,
      input,
      output,
      thinking,
      visibleOut,
      thinkPct,
      cachePct,
      totalRequests: recs.length,
      durationMs,
      steps: currentProject?.totalSteps || 0,
      conversations: currentProject?.conversationCount || 0,
    };
  }, [isAll, projectRecords, reportData, currentProject]);

  // 模型消耗分布
  const modelRows = useMemo(() => {
    if (!currentProject || currentProject.modelBreakdown.length === 0) return [];
    const byModelMap = new Map(reportData.byModel.map((m) => [m.requestedModel, m]));
    const sumPct = currentProject.modelBreakdown.reduce((acc, [, v]) => acc + v, 0) || 1;
    return currentProject.modelBreakdown.map(([name, rawV], idx) => {
      const meta = byModelMap.get(name);
      const sharePercentage =
        (rawV / sumPct) * 100 <= 100 && currentProject.modelBreakdown.some(([, x]) => x <= 100)
          ? (rawV / sumPct) * 100
          : rawV;
      const estTokens = Math.round(currentProject.totalTokens * (sharePercentage / 100));
      return {
        model: name,
        sharePercentage,
        tokens: estTokens,
        cacheHitRate: meta?.cacheHitRate ?? 0,
        avgTps: meta?.avgTps ?? 0,
        avgTtftMs: meta?.avgTtftMs ?? 0,
        color: MODEL_COLORS[idx % MODEL_COLORS.length],
      };
    });
  }, [currentProject, reportData.byModel]);

  // 算力活跃分布柱状图（单日 24h / 多日按天，空桶只留浅底、不补 0 曲线）
  const activityBuckets = useMemo(() => {
    const recs = projectRecords;
    if (recs.length === 0) return [];

    const dayMs = 86400_000;
    let count = isSingleDay ? 24 : 7;
    let minTs = rangeBounds.startTsMs ?? 0;
    let maxTs = rangeBounds.endTsMs ?? Date.now();

    if (!isSingleDay) {
      let earliest = Number.POSITIVE_INFINITY;
      let latest = 0;
      for (const r of recs) {
        const ts = r.timestamp || Date.parse(r.time.replace(' ', 'T'));
        if (!Number.isNaN(ts) && ts > 0) {
          if (ts < earliest) earliest = ts;
          if (ts > latest) latest = ts;
        }
      }
      if (minTs) {
        maxTs = maxTs || Date.now();
        count = Math.max(2, Math.min(14, Math.ceil((maxTs - minTs) / dayMs) || 7));
      } else if (earliest < Number.POSITIVE_INFINITY && latest >= earliest) {
        minTs = earliest;
        maxTs = Math.max(latest, earliest + dayMs);
        count = Math.max(2, Math.min(14, Math.ceil((maxTs - minTs) / dayMs) || 7));
      }
    }

    const tokensArr = new Array<number>(count).fill(0);
    const countArr = new Array<number>(count).fill(0);

    for (const r of recs) {
      const tok = r.inputTokens + r.cachedTokens + r.outputTokens;
      let idx = -1;
      const ts = r.timestamp || Date.parse(r.time.replace(' ', 'T'));
      if (isSingleDay) {
        if (ts > 0 && !Number.isNaN(ts)) idx = new Date(ts).getHours();
        else {
          const m = r.time.match(/(\d{2}):\d{2}/);
          if (m) idx = Math.min(23, Math.max(0, parseInt(m[1], 10)));
        }
      } else if (ts > 0 && !Number.isNaN(ts)) {
        const span = Math.max(dayMs, maxTs - minTs);
        idx = Math.min(count - 1, Math.max(0, Math.floor(((ts - minTs) / span) * count)));
      }
      if (idx >= 0 && idx < count) {
        tokensArr[idx] += tok;
        countArr[idx] += 1;
      }
    }

    const fmtMd = (ms: number) => {
      const d = new Date(ms);
      return `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    };

    return tokensArr.map((tok, i) => {
      const label = isSingleDay
        ? `${String(i).padStart(2, '0')}:00`
        : fmtMd(minTs + (i + 0.5) * ((maxTs - minTs) / count));
      return { label, tokens: tok, requests: countArr[i] };
    });
  }, [projectRecords, isSingleDay, rangeBounds.startTsMs, rangeBounds.endTsMs]);

  const maxBucketTokens = useMemo(
    () => Math.max(...activityBuckets.map((b) => b.tokens), 0),
    [activityBuckets]
  );

  const sessionTitles = currentProject?.sessionTitles ?? [];

  return (
    <div className="flex flex-col gap-3 animate-in fade-in-30 duration-200">
      {/* 顶部工程选择器栏 */}
      <div className="relative z-30 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-xl p-2 px-3 shadow-2xs flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex items-center gap-2 min-w-0 flex-1">
          <span className="text-[11px] font-semibold text-gray-500 dark:text-zinc-400 shrink-0 flex items-center gap-1.5">
            <FolderGit2 className="w-3.5 h-3.5 text-indigo-500" />
            <span>{tUi(lang, 'stats_target_project')}</span>
          </span>

          <div ref={dropdownRef} className="relative min-w-[200px] max-w-[320px] w-full">
            <button
              type="button"
              onClick={() => setDropdownOpen((v) => !v)}
              className="w-full px-2.5 py-1 rounded-lg bg-gray-100/90 dark:bg-white/[0.05] border border-gray-200/60 dark:border-white/[0.08] text-[11px] font-semibold text-gray-900 dark:text-zinc-100 flex items-center justify-between gap-2 cursor-pointer hover:border-blue-400/60 transition-colors"
            >
              <span className="truncate">{formatProjectLabel(currentProject?.workspaceName)}</span>
              <ChevronDown className="w-3 h-3 opacity-60 shrink-0" />
            </button>

            {dropdownOpen && (
              <div className="absolute left-0 mt-1.5 z-50 w-72 p-2 rounded-xl bg-white dark:bg-[#18191e] border border-gray-200/90 dark:border-white/10 shadow-xl flex flex-col gap-1.5">
                <div className="relative">
                  <Search className="w-3.5 h-3.5 absolute left-2.5 top-1/2 -translate-y-1/2 text-gray-400" />
                  <input
                    type="text"
                    autoFocus
                    value={searchQuery}
                    onChange={(e) => setSearchQuery(e.target.value)}
                    placeholder={tUi(lang, 'stats_search_project_placeholder')}
                    className="w-full pl-7 pr-2 py-1 text-[11px] rounded-lg bg-gray-100 dark:bg-white/[0.06] border border-transparent focus:border-blue-500/50 text-gray-900 dark:text-zinc-100 outline-none"
                  />
                </div>
                <div className="max-h-56 overflow-y-auto flex flex-col gap-0.5">
                  {filteredProjects.map((p) => (
                    <button
                      key={p.workspaceName}
                      type="button"
                      onClick={() => {
                        onSelectProject(p.workspaceName);
                        setDropdownOpen(false);
                        setSearchQuery('');
                      }}
                      className={`px-2 py-1.5 rounded-lg text-left text-[11px] flex items-center justify-between gap-2 cursor-pointer ${
                        p.workspaceName === selectedProjectName
                          ? 'bg-blue-50 dark:bg-blue-500/15 text-blue-600 dark:text-blue-400 font-semibold'
                          : 'text-gray-700 dark:text-zinc-300 hover:bg-gray-100 dark:hover:bg-white/[0.05]'
                      }`}
                    >
                      <span className="truncate font-medium">{formatProjectLabel(p.workspaceName)}</span>
                      <span className="font-mono text-[10px] text-gray-400 shrink-0">
                        {fmtTok(p.totalTokens)}
                      </span>
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>

          <div className="flex items-center gap-1 shrink-0">
            <button
              type="button"
              disabled={selectableProjects.length <= 1}
              onClick={() => {
                const prevIdx = currentIndex <= 0 ? selectableProjects.length - 1 : currentIndex - 1;
                onSelectProject(selectableProjects[prevIdx]?.workspaceName || '__ALL__');
              }}
              className="p-1 rounded-lg border border-gray-200/70 dark:border-white/10 hover:bg-gray-100 dark:hover:bg-white/[0.06] disabled:opacity-40 cursor-pointer"
              title={tUi(lang, 'stats_prev_page')}
            >
              <ChevronLeft className="w-3.5 h-3.5 text-gray-500 dark:text-zinc-400" />
            </button>
            <button
              type="button"
              disabled={selectableProjects.length <= 1}
              onClick={() => {
                const nextIdx = (currentIndex + 1) % selectableProjects.length;
                onSelectProject(selectableProjects[nextIdx]?.workspaceName || '__ALL__');
              }}
              className="p-1 rounded-lg border border-gray-200/70 dark:border-white/10 hover:bg-gray-100 dark:hover:bg-white/[0.06] disabled:opacity-40 cursor-pointer"
              title={tUi(lang, 'stats_next_page')}
            >
              <ChevronRight className="w-3.5 h-3.5 text-gray-500 dark:text-zinc-400" />
            </button>
          </div>
        </div>

        <div className="flex items-center gap-2.5 text-[10px] text-gray-500 dark:text-zinc-400 font-mono truncate">
          {currentProject?.path && (
            <span className="truncate max-w-[260px]" title={currentProject.path}>
              {currentProject.path}
            </span>
          )}
          {currentProject?.lastActiveTime && (
            <span className="shrink-0 text-gray-400">
              {currentProject.lastActiveTime}
            </span>
          )}
        </div>
      </div>

      {/* 第一层：4 张工程 KPI 卡 */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-2.5">
        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'stats_kpi_total_tokens')}</span>
            <Sparkles className="w-3.5 h-3.5 text-slate-400/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {fmtTok(projectStats.totalTokens)}
            </span>
            {projectStats.estimatedCostUsd >= 0.01 && (
              <span className="ml-auto text-[10px] font-mono text-slate-500 dark:text-zinc-400">
                ≈ {fmtUsd(projectStats.estimatedCostUsd)}
              </span>
            )}
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            {projectStats.totalRequests} {tUi(lang, 'stats_unit_reqs')} · {currentProject?.preferredModel || '—'}
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'stats_kpi_cache_hit')}</span>
            <ShieldCheck className="w-3.5 h-3.5 text-emerald-500/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {projectStats.cachePct.toFixed(1)}%
            </span>
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            {tUi(lang, 'stats_reused')} {fmtTok(projectStats.cached)}
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'stats_project_active_time')}</span>
            <Clock className="w-3.5 h-3.5 text-slate-400/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {projectStats.durationMs > 0 ? fmtDurCompact(projectStats.durationMs) : '0ms'}
            </span>
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            {tUi(lang, 'stats_project_steps_sessions', {
              steps: projectStats.steps,
              sessions: projectStats.conversations,
            })}
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'stats_project_net_io')}</span>
            <Activity className="w-3.5 h-3.5 text-slate-400/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-2 font-mono tabular-nums">
            <span className="text-base font-bold text-blue-600 dark:text-blue-400">
              {fmtTok(projectStats.input)}
            </span>
            <span className="text-slate-400 text-xs">→</span>
            <span className="text-base font-bold text-cyan-600 dark:text-cyan-400">
              {fmtTok(projectStats.visibleOut)}
            </span>
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            {tUi(lang, 'stats_output')} {fmtTok(projectStats.output)}
            {projectStats.thinking > 0 && (
              <span className="text-indigo-500 ml-1">({tUi(lang, 'stats_think_short')} {projectStats.thinkPct.toFixed(0)}%)</span>
            )}
          </div>
        </div>
      </div>

      {/* 第二层：左 6 列项目模型消耗分布 | 右 6 列关键会话里程碑 & 最近请求 */}
      <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
        <section className="md:col-span-6 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
          <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5">
            <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
              <Cpu className="w-3.5 h-3.5 text-purple-500" />
              <span>{tUi(lang, 'stats_top_models')}</span>
            </span>
            <span className="text-[10px] font-mono text-gray-400">
              {modelRows.length} {tUi(lang, 'stats_unit_models')}
            </span>
          </div>

          {modelRows.length === 0 ? (
            <div className="py-8 text-center text-xs text-gray-400">
              {tUi(lang, 'stats_no_model_data')}
            </div>
          ) : (
            <div className="flex flex-col gap-2.5">
              <div className="w-full h-2 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden flex gap-px">
                {modelRows.map((m) => (
                  <div
                    key={m.model}
                    style={{ width: `${m.sharePercentage}%`, backgroundColor: m.color }}
                    title={`${m.model}: ${m.sharePercentage.toFixed(1)}%`}
                  />
                ))}
              </div>

              <div className="flex flex-col gap-1">
                {modelRows.map((m) => (
                  <button
                    key={m.model}
                    type="button"
                    onClick={() => onSelectModel(m.model)}
                    className="flex items-center justify-between gap-2 px-2 py-1.5 rounded-lg text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors cursor-pointer"
                  >
                    <div className="flex items-center gap-2 min-w-0 flex-1">
                      <span
                        className="w-2 h-2 rounded-full shrink-0"
                        style={{ backgroundColor: m.color }}
                      />
                      <span className="text-[11px] font-semibold font-mono text-gray-900 dark:text-zinc-100 truncate">
                        {m.model}
                      </span>
                    </div>
                    <div className="flex items-center gap-2.5 font-mono text-[10.5px] tabular-nums shrink-0">
                      <span className="text-gray-600 dark:text-zinc-300">{fmtTok(m.tokens)}</span>
                      <span className="text-emerald-600 dark:text-emerald-400">{m.cacheHitRate.toFixed(0)}%</span>
                      <span className="text-sky-600 dark:text-sky-400">
                        {m.avgTps > 0 ? `${m.avgTps.toFixed(0)} t/s` : '-'}
                      </span>
                      <span className="font-bold text-gray-900 dark:text-zinc-100 w-10 text-right">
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
                onClick={() => setActivityTab('milestones')}
                className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                  activityTab === 'milestones'
                    ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-white shadow-2xs'
                    : 'text-gray-500 dark:text-zinc-400'
                }`}
              >
                {tUi(lang, 'stats_project_milestones')}
              </button>
              <button
                type="button"
                onClick={() => setActivityTab('requests')}
                className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                  activityTab === 'requests'
                    ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-white shadow-2xs'
                    : 'text-gray-500 dark:text-zinc-400'
                }`}
              >
                {tUi(lang, 'stats_recent_calls')}
              </button>
            </div>
            {!isAll && currentProject && (
              <button
                type="button"
                onClick={() => onOpenLedgerForWorkspace(currentProject.workspaceName)}
                className="text-[10px] text-blue-600 dark:text-blue-400 font-semibold hover:underline inline-flex items-center gap-0.5 cursor-pointer"
              >
                <span>{tUi(lang, 'stats_view_ledger')}</span>
                <ChevronRight className="w-3 h-3" />
              </button>
            )}
          </div>

          {activityTab === 'milestones' ? (
            <div className="flex flex-col gap-1.5">
              {sessionTitles.slice(0, 8).map((title, idx) => (
                <button
                  key={`${title}-${idx}`}
                  type="button"
                  onClick={() => onOpenLedgerForWorkspace(isAll ? 'all' : currentProject?.workspaceName || 'all', title)}
                  className="w-full text-left px-2.5 py-1.5 rounded-lg hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors flex items-center justify-between gap-2 text-[11px] cursor-pointer"
                >
                  <span className="truncate font-medium text-gray-800 dark:text-zinc-200">
                    {title}
                  </span>
                  <ChevronRight className="w-3 h-3 text-gray-400 shrink-0" />
                </button>
              ))}
              {sessionTitles.length === 0 && (
                <div className="py-8 text-center text-xs text-gray-400">
                  {tUi(lang, 'stats_no_session_records')}
                </div>
              )}
            </div>
          ) : (
            <div className="flex flex-col gap-1.5">
              {projectRecords.slice(0, 6).map((r) => (
                <button
                  key={r.id}
                  type="button"
                  onClick={() => onSelectRecord(r)}
                  className="w-full text-left px-2.5 py-1.5 rounded-lg hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors flex items-center justify-between gap-2 font-mono text-[10.5px] cursor-pointer"
                >
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="text-gray-400 shrink-0">{r.time.includes(' ') ? r.time.split(' ')[1] : r.time}</span>
                    <span className="truncate font-semibold text-gray-800 dark:text-zinc-200">
                      {r.requestedModel}
                    </span>
                  </div>
                  <div className="flex items-center gap-2 shrink-0">
                    <span className="text-emerald-600 dark:text-emerald-400">
                      {fmtTok(r.inputTokens + r.cachedTokens + r.outputTokens)}
                    </span>
                    <span className="text-sky-600 dark:text-sky-400">
                      {r.tokensPerSecond > 0 ? `${r.tokensPerSecond.toFixed(0)} t/s` : '-'}
                    </span>
                  </div>
                </button>
              ))}
              {projectRecords.length === 0 && (
                <div className="py-8 text-center text-xs text-gray-400">
                  {tUi(lang, 'stats_no_ledger_records')}
                </div>
              )}
            </div>
          )}
        </section>
      </div>

      {/* 第三层：算力活跃分布柱状图（仅真实流量，不画 0 值速率曲线） */}
      {activityBuckets.some((b) => b.requests > 0) && (
        <section className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-4 shadow-xs flex flex-col gap-3">
          <div className="flex items-center justify-between pb-2 border-b border-gray-100 dark:border-white/5">
            <span className="text-xs font-semibold text-gray-900 dark:text-zinc-100 flex items-center gap-1.5">
              <Calendar className="w-3.5 h-3.5 text-blue-500" />
              <span>{tUi(lang, 'stats_project_activity_dist')}</span>
            </span>
            <span className="text-[10px] text-gray-400 font-mono">
              {isSingleDay ? '24h' : `${activityBuckets.length}`} · max {fmtTok(maxBucketTokens)}
            </span>
          </div>

          <div
            className="relative h-32 flex items-end gap-1 px-1 pt-4"
            onMouseLeave={() => setHoveredBarIdx(null)}
          >
            {activityBuckets.map((b, idx) => {
              const hasData = b.requests > 0 && b.tokens > 0;
              const hPct =
                hasData && maxBucketTokens > 0
                  ? Math.max(6, Math.round((b.tokens / maxBucketTokens) * 100))
                  : 0;
              const isHovered = hoveredBarIdx === idx;
              return (
                <div
                  key={idx}
                  className="flex-1 h-full flex flex-col justify-end items-center gap-1 relative cursor-pointer"
                  onMouseEnter={() => setHoveredBarIdx(idx)}
                >
                  {hasData ? (
                    <div
                      style={{ height: `${hPct}%` }}
                      className={`w-full max-w-[24px] rounded-t-md transition-all ${
                        isHovered ? 'bg-blue-600' : 'bg-blue-500/75'
                      }`}
                    />
                  ) : (
                    <div className="w-full max-w-[24px] h-[2px] rounded bg-gray-200/70 dark:bg-white/[0.08]" />
                  )}
                  <span className={`text-[8.5px] font-mono shrink-0 ${isHovered ? 'text-blue-600 dark:text-blue-400 font-bold' : 'text-gray-400'}`}>
                    {isSingleDay ? String(idx).padStart(2, '0') : b.label.slice(3)}
                  </span>
                </div>
              );
            })}
            {hoveredBarIdx !== null && activityBuckets[hoveredBarIdx] && (
              <div className="absolute top-0 right-2 px-2 py-0.5 rounded-md bg-gray-900/95 dark:bg-zinc-100/95 text-white dark:text-zinc-900 text-[9.5px] font-mono font-bold shadow-md pointer-events-none">
                {activityBuckets[hoveredBarIdx].label} · {fmtTok(activityBuckets[hoveredBarIdx].tokens)} ·{' '}
                {activityBuckets[hoveredBarIdx].requests} {tUi(lang, 'stats_unit_reqs')}
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  );
};
