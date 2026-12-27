import { tUi } from "../i18n/ui";
import { api, isTauri, type LocalUsageReport, type OpsAnalyticsReport } from "../api";
import type { PageNavIntent } from '../utils/uxHelpers';
import { LocalUsagePanel } from '../components/stats/LocalUsagePanel';
import { resolveLocalUsageRange, type TimeRange } from '../components/stats/localUsageRange';
import { OpsAnalyticsView } from '../components/stats/OpsAnalyticsView';
import { ModelAnalyticsView } from '../components/stats/ModelAnalyticsView';
import { ProjectAnalyticsView } from '../components/stats/ProjectAnalyticsView';
import React, { useState, useMemo, useEffect, useCallback, useRef } from 'react';
import {
  TrendingUp,
  Activity,
  Sparkles,
  ShieldCheck,
  Calendar,
  Search,
  Terminal,
  X,
  RefreshCw,
  FolderGit2,
  Cpu,
  ChevronRight,
  ChevronLeft,
  ChevronDown,
  History,
  Layers,
  AlertTriangle,
} from 'lucide-react';

interface StatsProps {
  lang: string;
  navIntent?: PageNavIntent | null;
}

type StatsView = 'overview' | 'ops' | 'model' | 'project' | 'ledger';
type LocalUsageState = { kind: 'loading' | 'error' } | { kind: 'ready'; report: LocalUsageReport };

export interface ProjectUsageGroup {
  workspaceName: string;
  path: string;
  totalSteps: number;
  conversationCount: number;
  totalTokens: number;
  estimatedCostUsd: number;
  preferredModel: string;
  modelBreakdown: [string, number][];
  lastActiveTime: string;
  sessionTitles: string[];
}

export interface ModelPerformanceGroup {
  requestedModel: string;
  physicalModel: string;
  totalRequests: number;
  totalTokens: number;
  totalThinkingTokens?: number;
  cacheHitRate: number;
  sharePercentage: number;
  avgTps?: number;
  peakTps?: number;
  avgTtftMs?: number;
  avgDurationMs?: number;
  isDowngraded?: boolean;
  topWorkspaces?: [string, number][];
}

export interface RequestRecord {
  id: string;
  timestamp?: number;
  time: string;
  requestedModel: string;
  physicalModel?: string;
  isDowngraded?: boolean;
  inputTokens: number;
  cachedTokens: number;
  outputTokens: number;
  workspace: string;
  sessionId: string;
  sessionTitle?: string;
  thinkingTokens?: number;
  tokensPerSecond: number;
  ttftMs: number;
  streamingDurationMs?: number;
  durationMs: number;
  contextUsedTokens?: number;
  contextBudgetTokens?: number;
}

export interface ToolCallMetric {
  toolName: string;
  callCount: number;
  errorCount: number;
  sharePct: number;
}

export interface AgentHierarchyStats {
  totalConversations: number;
  runningCount: number;
  mainSessions: number;
  subagentSessions: number;
  totalSteps: number;
}

export interface ApiErrorEvent {
  timestamp: number;
  timeStr: string;
  code: string;
  model: string;
  workspaceName: string;
  sessionTitle: string;
  conversationId: string;
  message: string;
}

export interface SessionContextItem {
  sessionId: string;
  title: string;
  workspace: string;
  model: string;
  usedTokens: number;
  budgetTokens: number;
  usagePct: number;
  checkpointCount: number;
  isRunning: boolean;
  lastActiveTime: string;
}

export interface TimeBreakdownStats {
  ttftMs: number;
  streamingMs: number;
  toolExecMs: number;
}

export interface PoolSplitStats {
  geminiTokens: number;
  claudeTokens: number;
  geminiRequests: number;
  claudeRequests: number;
}

export interface MasterAnalyticsReport {
  totalRequests: number;
  totalTokens: number;
  totalPromptTokens: number;
  totalCachedTokens: number;
  totalOutputTokens: number;
  totalThinkingTokens?: number;
  globalCacheHitRate: number;
  totalEstimatedCostUsd?: number;
  totalSavedCostUsd: number;
  avgSpeedTps?: number;
  peakSpeedTps?: number;
  avgTtftMs?: number;
  avgDurationMs?: number;
  userPromptCount?: number;
  checkpointCount?: number;
  byProject: ProjectUsageGroup[];
  byModel: ModelPerformanceGroup[];
  recentTraffic: RequestRecord[];
  toolMetrics: ToolCallMetric[];
  agentHierarchy?: AgentHierarchyStats;
  timeBreakdown?: TimeBreakdownStats;
  poolSplit?: PoolSplitStats;
  apiErrors?: ApiErrorEvent[];
  sessionContexts?: SessionContextItem[];
}

interface SpectrumMetricLine {
  id: string;
  label: string;
  series: (number | null)[];
  fixedMax?: number;
  color: string;
  format: (v: number) => string;
  avgVal?: number;
  avgLabel?: string;
}

const InteractiveSpectrumChart: React.FC<{
  lines: SpectrumMetricLine[];
  focusedId: string | null;
  labels?: string[];
  height?: number;
  zoomTooltip?: string;
  footerRight?: string;
}> = ({ lines, focusedId, labels, height = 104, zoomTooltip, footerRight }) => {
  const [activeIdx, setActiveIdx] = useState<number | null>(null);
  const totalCount = Math.max(2, ...lines.map((l) => l.series.length));
  const [viewRange, setViewRange] = useState<[number, number] | null>(null);

  useEffect(() => {
    setViewRange(null);
  }, [totalCount]);

  const [startIdx, endIdx] = useMemo<[number, number]>(() => {
    if (viewRange) {
      const s = Math.max(0, Math.min(totalCount - 2, viewRange[0]));
      const e = Math.max(s + 2, Math.min(totalCount, viewRange[1]));
      return [s, e];
    }
    return [0, totalCount];
  }, [viewRange, totalCount]);

  const count = Math.max(2, endIdx - startIdx);
  const zoomRatio = totalCount / count;
  const W = 420;
  const H = height;
  const padX = 6;
  const padY = 10;

  const visibleLines = useMemo(
    () => (focusedId ? lines.filter((l) => l.id === focusedId) : lines),
    [lines, focusedId]
  );
  const isSolo = visibleLines.length === 1;

  const built = visibleLines.map((line) => {
    const sliced = line.series.slice(startIdx, endIdx);
    const numericSliced = sliced.filter((v): v is number => v !== null);
    const localMax = Math.max(...numericSliced, isSolo ? line.avgVal ?? 0 : 0, 1);
    const safeMax = line.fixedMax ?? Math.max(localMax * 1.15, 1);

    const pts = Array.from({ length: count }, (_, i) => {
      const v = sliced[i] ?? null;
      const x = padX + (i / (count - 1)) * (W - padX * 2);
      const y =
        v === null
          ? null
          : H - padY - (Math.min(Math.max(v, 0), safeMax) / safeMax) * (H - padY * 2);
      return { x, y, v };
    });

    // 将连续的非 null 点拆分为独立段，遇 null 自动断线，绝不回落画底部零线
    const segments: Array<Array<{ x: number; y: number; v: number; idx: number }>> = [];
    let currentSeg: Array<{ x: number; y: number; v: number; idx: number }> = [];
    pts.forEach((p, idx) => {
      if (p.v !== null && p.y !== null) {
        currentSeg.push({ x: p.x, y: p.y, v: p.v, idx });
      } else {
        if (currentSeg.length > 0) {
          segments.push(currentSeg);
          currentSeg = [];
        }
      }
    });
    if (currentSeg.length > 0) segments.push(currentSeg);

    const builtSegs = segments.map((seg) => {
      if (seg.length === 1) {
        return { d: '', areaD: '', single: seg[0] };
      }
      let d = `M ${seg[0].x.toFixed(1)} ${seg[0].y.toFixed(1)}`;
      for (let i = 0; i < seg.length - 1; i++) {
        const p0 = seg[i];
        const p1 = seg[i + 1];
        const mx = ((p0.x + p1.x) / 2).toFixed(1);
        d += ` C ${mx} ${p0.y.toFixed(1)}, ${mx} ${p1.y.toFixed(1)}, ${p1.x.toFixed(1)} ${p1.y.toFixed(1)}`;
      }
      const areaD = `${d} L ${seg[seg.length - 1].x.toFixed(1)} ${H - 1} L ${seg[0].x.toFixed(1)} ${H - 1} Z`;
      return { d, areaD, single: null };
    });

    const avgY =
      isSolo && line.avgVal !== undefined && line.avgVal > 0
        ? H - padY - (Math.min(Math.max(line.avgVal, 0), safeMax) / safeMax) * (H - padY * 2)
        : null;

    return { ...line, pts, builtSegs, avgY };
  });

  const chartRef = useRef<HTMLDivElement>(null);
  const wheelHandlerRef = useRef<(e: WheelEvent) => void>(() => {});
  wheelHandlerRef.current = (e: WheelEvent) => {
    if (totalCount <= 6) return;
    e.preventDefault();
    const zoomIn = e.deltaY < 0;
    const step = Math.max(2, Math.round(count * 0.2));
    const nextCount = zoomIn
      ? Math.max(6, count - step)
      : Math.min(totalCount, count + step);
    if (nextCount >= totalCount) {
      setViewRange(null);
      return;
    }
    const anchorRatio = activeIdx !== null ? activeIdx / Math.max(1, count - 1) : 0.5;
    const anchorGlobal = startIdx + Math.round(anchorRatio * (count - 1));
    let nextStart = Math.round(anchorGlobal - anchorRatio * (nextCount - 1));
    nextStart = Math.max(0, Math.min(totalCount - nextCount, nextStart));
    setViewRange([nextStart, nextStart + nextCount]);
  };

  useEffect(() => {
    const el = chartRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => wheelHandlerRef.current(e);
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, []);

  const activeX = activeIdx !== null ? built[0]?.pts[activeIdx]?.x ?? null : null;
  const globalActiveIdx = activeIdx !== null ? startIdx + activeIdx : null;
  const soloLine = isSolo ? built[0] : null;

  const visLabels = labels ? labels.slice(startIdx, endIdx) : [];
  const firstTick = visLabels[0] || '00:00';
  const midTick = visLabels[Math.floor(Math.max(0, visLabels.length - 1) / 2)] || '12:00';
  const lastTick = visLabels[visLabels.length - 1] || '23:00';

  return (
    <div className="flex flex-col gap-1.5 w-full">
      <div
        ref={chartRef}
        style={{ height }}
        className="relative w-full overflow-hidden select-none cursor-crosshair"
        onMouseLeave={() => setActiveIdx(null)}
        onDoubleClick={() => setViewRange(null)}
        title={zoomTooltip}
      >
        <svg viewBox={`0 0 ${W} ${H}`} className="w-full h-full block" preserveAspectRatio="none">
          <defs>
            {built.map((l) => (
              <linearGradient
                key={l.id}
                id={`sc-${l.id}`}
                gradientUnits="userSpaceOnUse"
                x1="0"
                y1={padY}
                x2="0"
                y2={H}
              >
                <stop offset="0%" stopColor={l.color} stopOpacity={isSolo ? '0.36' : '0.26'} />
                <stop offset="52%" stopColor={l.color} stopOpacity={isSolo ? '0.11' : '0.07'} />
                <stop offset="100%" stopColor={l.color} stopOpacity="0.0" />
              </linearGradient>
            ))}
          </defs>
          {[0.25, 0.5, 0.75].map((ratio) => (
            <line
              key={ratio}
              x1={padX}
              y1={H - padY - ratio * (H - padY * 2)}
              x2={W - padX}
              y2={H - padY - ratio * (H - padY * 2)}
              stroke="rgba(255,255,255,0.07)"
              strokeWidth="1"
            />
          ))}
          {soloLine && soloLine.avgY !== null && (
            <line
              x1={padX}
              y1={soloLine.avgY}
              x2={W - padX}
              y2={soloLine.avgY}
              stroke={soloLine.color}
              strokeOpacity="0.55"
              strokeDasharray="3 3"
              strokeWidth="1"
              vectorEffect="non-scaling-stroke"
            />
          )}
          {built.map((l, idx) =>
            isSolo || idx === 0
              ? l.builtSegs.map((seg, sIdx) =>
                  seg.areaD ? <path key={`area-${l.id}-${sIdx}`} d={seg.areaD} fill={`url(#sc-${l.id})`} /> : null
                )
              : null
          )}
          {built.map((l) =>
            l.builtSegs.map((seg, sIdx) =>
              seg.single ? (
                <circle
                  key={`dot-${l.id}-${sIdx}`}
                  cx={seg.single.x}
                  cy={seg.single.y}
                  r="2.5"
                  fill={l.color}
                />
              ) : (
                <path
                  key={`line-${l.id}-${sIdx}`}
                  d={seg.d}
                  fill="none"
                  stroke={l.color}
                  strokeWidth={isSolo ? '2.1' : '1.85'}
                  strokeOpacity="1"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  vectorEffect="non-scaling-stroke"
                />
              )
            )
          )}
          {activeX !== null && (
            <line
              x1={activeX}
              y1={padY}
              x2={activeX}
              y2={H - padY}
              stroke="rgba(255,255,255,0.28)"
              strokeDasharray="2 2"
              strokeWidth="1"
              vectorEffect="non-scaling-stroke"
            />
          )}
        </svg>

        {soloLine && soloLine.avgY !== null && soloLine.avgLabel && activeX === null && (
          <div
            style={{
              top: `${Math.min(76, Math.max(8, (soloLine.avgY / H) * 100 - 11))}%`,
              color: soloLine.color,
            }}
            className="absolute right-1.5 px-1.5 py-0.5 rounded bg-[#141720]/85 border border-white/10 text-[8.5px] font-mono font-semibold pointer-events-none"
          >
            {soloLine.avgLabel}
          </div>
        )}

        <div className="absolute inset-0 flex">
          {Array.from({ length: count }, (_, idx) => (
            <div
              key={idx}
              className="flex-1 h-full"
              onMouseEnter={() => setActiveIdx(idx)}
              onClick={() => setActiveIdx((prev) => (prev === idx ? null : idx))}
            />
          ))}
        </div>

        {zoomRatio > 1.05 && (
          <div className="absolute bottom-1 right-1.5 px-1.5 py-0.5 rounded bg-black/45 text-[8px] font-mono text-slate-300/90 pointer-events-none">
            {zoomRatio.toFixed(1)}x · {count}/{totalCount}
          </div>
        )}

        {activeIdx !== null && globalActiveIdx !== null && activeX !== null && (
          <>
            {built.map((l) => {
              const pt = l.pts[activeIdx];
              if (!pt || pt.v === null || pt.y === null) return null;
              return (
                <div
                  key={l.id}
                  style={{
                    left: `${(pt.x / W) * 100}%`,
                    top: `${(pt.y / H) * 100}%`,
                    backgroundColor: l.color,
                  }}
                  className="absolute w-2 h-2 -ml-1 -mt-1 rounded-full ring-2 ring-[#191c25] shadow-sm pointer-events-none"
                />
              );
            })}
            <div
              style={{
                left: `${Math.min(74, Math.max(26, (activeX / W) * 100))}%`,
              }}
              className="absolute top-0.5 -translate-x-1/2 px-2 py-0.5 rounded-md bg-[#12151e]/95 backdrop-blur-md border border-white/12 text-[8.5px] font-mono text-slate-100 shadow-lg pointer-events-none whitespace-nowrap z-20 flex items-center gap-2"
            >
              <span className="text-slate-400">
                {labels?.[globalActiveIdx] ?? `${String(globalActiveIdx).padStart(2, '0')}:00`}
              </span>
              {built.map((l) => {
                const val = l.pts[activeIdx]?.v ?? null;
                return (
                  <span key={l.id} style={{ color: l.color }} className="font-semibold">
                    {val === null ? '-' : l.format(val)}
                  </span>
                );
              })}
            </div>
          </>
        )}
      </div>

      <div className="flex items-center justify-between text-[9.5px] tabular-nums text-slate-300/80 pt-1 border-t border-white/[0.08]">
        <span>{firstTick}</span>
        <span>{midTick}</span>
        <span>{lastTick}</span>
        {footerRight && <span className="text-slate-300/90">{footerRight}</span>}
      </div>
    </div>
  );
};

export const Stats: React.FC<StatsProps> = ({ lang, navIntent }) => {
  const todayStr = useMemo(() => {
    const d = new Date();
    return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
  }, []);

  const [activeView, setActiveView] = useState<StatsView>('overview');
  const [localUsage, setLocalUsage] = useState<LocalUsageState>({ kind: 'loading' });
  const [localRefresh, setLocalRefresh] = useState(0);
  const [timeRange, setTimeRange] = useState<TimeRange>('today');
  const [customStartDate, setCustomStartDate] = useState<string>(todayStr);
  const [customEndDate, setCustomEndDate] = useState<string>(todayStr);
  const [datePickerOpen, setDatePickerOpen] = useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [statsError, setStatsError] = useState<string | null>(null);
  const datePickerRef = useRef<HTMLDivElement>(null);

  const [opsReport, setOpsReport] = useState<OpsAnalyticsReport | null>(null);

  // 统计聚合与筛选状态
  const [selectedProjectName, setSelectedProjectName] = useState<string>('__ALL__');
  const [overviewRightTab, setOverviewRightTab] = useState<'tools' | 'context' | 'alerts'>('alerts');
  const rightTabTouchedRef = useRef(false);
  const [spectrumFocus, setSpectrumFocus] = useState<'tok' | 'tps' | 'ttft' | 'cache'>('tok');
  const [spectrumZoom, setSpectrumZoom] = useState<'active' | '24h'>('active');
  const [selectedModelFilter, setSelectedModelFilter] = useState<string>('__ALL__');
  const [ledgerCacheFilter, setLedgerCacheFilter] = useState<'all' | 'miss'>('all');
  const [ledgerMode, setLedgerMode] = useState<'requests' | 'sessions' | 'local'>('requests');
  const isLocalLedger = activeView === 'ledger' && ledgerMode === 'local';
  const [ledgerPage, setLedgerPage] = useState<number>(1);
  const [expandedSessions, setExpandedSessions] = useState<Record<string, boolean>>({});

  // 会话流水过滤与详情弹窗
  const [workspaceFilter, setWorkspaceFilter] = useState<string>('all');
  const [searchQuery, setSearchQuery] = useState('');
  const [selectedRecord, setSelectedRecord] = useState<RequestRecord | null>(null);

  useEffect(() => {
    if (!navIntent || navIntent.tab !== 'stats') return;
    if (navIntent.statsView) {
      setActiveView(navIntent.statsView);
    }
  }, [navIntent]);

  useEffect(() => {
    if (!datePickerOpen && !selectedRecord) return;

    const handlePointerDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (datePickerOpen && datePickerRef.current && !datePickerRef.current.contains(target)) {
        setDatePickerOpen(false);
      }
    };

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setDatePickerOpen(false);
        setSelectedRecord(null);
      }
    };

    document.addEventListener('mousedown', handlePointerDown);
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      document.removeEventListener('mousedown', handlePointerDown);
      document.removeEventListener('keydown', handleKeyDown);
    };
  }, [datePickerOpen, selectedRecord]);

  // 真实本地数据库报告状态
  const [reportData, setReportData] = useState<MasterAnalyticsReport>({
    totalRequests: 0,
    totalTokens: 0,
    totalPromptTokens: 0,
    totalCachedTokens: 0,
    totalOutputTokens: 0,
    totalThinkingTokens: 0,
    globalCacheHitRate: 0,
    totalEstimatedCostUsd: 0,
    totalSavedCostUsd: 0,
    avgSpeedTps: 0,
    peakSpeedTps: 0,
    avgTtftMs: 0,
    avgDurationMs: 0,
    userPromptCount: 0,
    checkpointCount: 0,
    byProject: [],
    byModel: [],
    recentTraffic: [],
    toolMetrics: [],
    apiErrors: [],
    sessionContexts: [],
  });

  const rangeBounds = useMemo(() => {
    const parseStart = (ymd: string) => {
      const [y, m, d] = ymd.split('-').map(Number);
      return new Date(y, (m || 1) - 1, d || 1, 0, 0, 0, 0).getTime();
    };
    const parseEnd = (ymd: string) => {
      const [y, m, d] = ymd.split('-').map(Number);
      return new Date(y, (m || 1) - 1, d || 1, 23, 59, 59, 999).getTime();
    };
    const now = new Date();
    if (timeRange === 'today') {
      const startTsMs = new Date(now.getFullYear(), now.getMonth(), now.getDate(), 0, 0, 0, 0).getTime();
      return { startTsMs, endTsMs: null as number | null, isSingleDay: true };
    }
    if (timeRange === '7days') {
      const startTsMs = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 6, 0, 0, 0, 0).getTime();
      return { startTsMs, endTsMs: null as number | null, isSingleDay: false };
    }
    if (timeRange === '30days') {
      const startTsMs = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 29, 0, 0, 0, 0).getTime();
      return { startTsMs, endTsMs: null as number | null, isSingleDay: false };
    }
    if (timeRange === 'custom') {
      const sDate = customStartDate || todayStr;
      const eDate = customEndDate || sDate;
      const [minD, maxD] = sDate <= eDate ? [sDate, eDate] : [eDate, sDate];
      return {
        startTsMs: parseStart(minD),
        endTsMs: parseEnd(maxD),
        isSingleDay: minD === maxD,
      };
    }
    return { startTsMs: null as number | null, endTsMs: null as number | null, isSingleDay: false };
  }, [timeRange, customStartDate, customEndDate, todayStr]);

  const fetchReport = useCallback(async () => {
    setIsLoading(true);
    setStatsError(null);
    try {
      const [data, opsData] = await Promise.all([
        api.getStatsReport({
          startTsMs: rangeBounds.startTsMs,
          endTsMs: rangeBounds.endTsMs,
        }),
        api.getOpsAnalytics({
          startTsMs: rangeBounds.startTsMs,
          endTsMs: rangeBounds.endTsMs,
        }).catch(() => null),
      ]);
      if (opsData) {
        setOpsReport(opsData);
      }
      if (data) {
        const projects: ProjectUsageGroup[] = Array.isArray(data.byProject) ? data.byProject : [];
        setReportData({
          totalRequests: data.totalRequests ?? 0,
          totalTokens: data.totalTokens ?? 0,
          totalPromptTokens: data.totalPromptTokens ?? 0,
          totalCachedTokens: data.totalCachedTokens ?? 0,
          totalOutputTokens: data.totalOutputTokens ?? 0,
          totalThinkingTokens: Number(data.totalThinkingTokens || 0),
          globalCacheHitRate: data.globalCacheHitRate ?? 0,
          totalEstimatedCostUsd: Number(data.totalEstimatedCostUsd || 0),
          totalSavedCostUsd: data.totalSavedCostUsd ?? 0,
          avgSpeedTps: Number(data.avgSpeedTps || 0),
          peakSpeedTps: Number(data.peakSpeedTps || 0),
          avgTtftMs: Number(data.avgTtftMs || 0),
          avgDurationMs: Number(data.avgDurationMs || 0),
          userPromptCount: Number(data.userPromptCount || 0),
          checkpointCount: Number(data.checkpointCount || 0),
          byProject: projects,
          byModel: Array.isArray(data.byModel) ? data.byModel : [],
          toolMetrics: Array.isArray(data.toolMetrics) ? data.toolMetrics : [],
          agentHierarchy: data.agentHierarchy,
          timeBreakdown: data.timeBreakdown,
          poolSplit: data.poolSplit,
          apiErrors: Array.isArray(data.apiErrors) ? data.apiErrors : [],
          sessionContexts: Array.isArray(data.sessionContexts) ? data.sessionContexts : [],
          recentTraffic: Array.isArray(data.recentTraffic)
            ? data.recentTraffic.map((r: any) => ({
                id: r.id,
                timestamp: Number(r.timestamp || 0),
                time: r.timeStr || r.time || '-',
                requestedModel: r.requestedModel || 'unknown',
                physicalModel: r.physicalModel || undefined,
                isDowngraded: Boolean(r.isDowngraded),
                inputTokens: r.promptTokens || r.inputTokens || 0,
                cachedTokens: r.cachedTokens || 0,
                outputTokens: r.completionTokens || r.outputTokens || 0,
                workspace: r.workspaceName || r.workspace || 'default',
                sessionId: r.conversationId || r.sessionId || '',
                sessionTitle: r.sessionTitle,
                thinkingTokens: r.thinkingTokens || 0,
                tokensPerSecond: Number(r.tokensPerSecond || 0),
                ttftMs: Number(r.ttftMs || 0),
                streamingDurationMs: Number(r.streamingDurationMs || 0),
                durationMs: Number(r.durationMs || 0),
                contextUsedTokens: Number(r.contextUsedTokens || 0),
                contextBudgetTokens: Number(r.contextBudgetTokens || 0),
              }))
            : [],
        });
        if (projects.length > 0 && !selectedProjectName) {
          setSelectedProjectName(projects[0].workspaceName);
        }
      }
    } catch (e: any) {
      setStatsError(e instanceof Error ? e.message : String(e || 'Failed to load stats'));
    } finally {
      setIsLoading(false);
    }
  }, [rangeBounds.startTsMs, rangeBounds.endTsMs, selectedProjectName]);

  useEffect(() => {
    void fetchReport();
  }, [fetchReport]);

  useEffect(() => {
    if (!isLocalLedger) return;
    let current = true;
    setLocalUsage({ kind: 'loading' });
    const bounds = resolveLocalUsageRange(timeRange, customStartDate, customEndDate);
    api.getLocalRecordedUsage(bounds).then(
      report => { if (current) setLocalUsage({ kind: 'ready', report }); },
      () => { if (current) setLocalUsage({ kind: 'error' }); },
    );
    return () => { current = false; };
  }, [isLocalLedger, localRefresh, timeRange, customStartDate, customEndDate]);

  useEffect(() => {
    setLedgerPage(1);
  }, [timeRange, customStartDate, customEndDate, workspaceFilter, ledgerCacheFilter, searchQuery, ledgerMode]);

  const allProjectsAggregated = useMemo<ProjectUsageGroup | null>(() => {
    if (reportData.byProject.length === 0) return null;
    const totalSteps = reportData.byProject.reduce((acc, p) => acc + p.totalSteps, 0);
    const conversationCount = reportData.byProject.reduce((acc, p) => acc + p.conversationCount, 0);
    const totalTokens = reportData.totalTokens || reportData.byProject.reduce((acc, p) => acc + p.totalTokens, 0);
    const estimatedCostUsd = reportData.byProject.reduce((acc, p) => acc + p.estimatedCostUsd, 0);
    const sessionTitles = reportData.byProject.flatMap((p) => p.sessionTitles).slice(0, 12);
    const lastActiveTime = reportData.byProject[0]?.lastActiveTime || '';
    const modelBreakdown: [string, number][] = reportData.byModel.map((m) => [m.requestedModel, m.sharePercentage]);
    return {
      workspaceName: '__ALL__',
      path: tUi(lang, 'stats_all_projects_summary', { count: reportData.byProject.length }),
      totalSteps,
      conversationCount,
      totalTokens,
      estimatedCostUsd,
      preferredModel: reportData.byModel[0]?.requestedModel || reportData.byProject[0]?.preferredModel || 'Gemini',
      modelBreakdown: modelBreakdown.length > 0 ? modelBreakdown : reportData.byProject[0]?.modelBreakdown || [],
      lastActiveTime,
      sessionTitles,
    };
  }, [reportData, lang]);

  const selectableProjects = useMemo(() => {
    if (!allProjectsAggregated) return reportData.byProject;
    return [allProjectsAggregated, ...reportData.byProject];
  }, [allProjectsAggregated, reportData.byProject]);

  const currentProject = useMemo(() => {
    if (selectedProjectName === '__ALL__' && allProjectsAggregated) return allProjectsAggregated;
    return (
      reportData.byProject.find((p) => p.workspaceName === selectedProjectName) ||
      allProjectsAggregated ||
      reportData.byProject[0]
    );
  }, [reportData.byProject, selectedProjectName, allProjectsAggregated]);

  const totalToolCalls = useMemo(
    () => reportData.toolMetrics.reduce((acc, t) => acc + t.callCount, 0),
    [reportData.toolMetrics]
  );

  const computePerfSeries = (records: RequestRecord[], range: TimeRange) => {
    const dayMs = 86400_000;
    const isSingleDay = rangeBounds.isSingleDay;

    let bucketCount = 12;
    let minTs = rangeBounds.startTsMs ?? Date.now() - 29 * dayMs;
    let maxTs = rangeBounds.endTsMs ?? Date.now();

    if (isSingleDay) {
      bucketCount = 24;
    } else if (range === '7days') {
      bucketCount = 7;
    } else if (range === '30days') {
      bucketCount = 10;
    } else if (range === 'custom') {
      const spanDays = Math.max(2, Math.round((maxTs - minTs) / dayMs));
      bucketCount = Math.min(14, spanDays);
    } else {
      bucketCount = 12;
      let earliest = Number.POSITIVE_INFINITY;
      let latest = 0;
      for (const r of records) {
        const ts = r.timestamp || Date.parse(r.time.replace(' ', 'T'));
        if (!Number.isNaN(ts) && ts > 0) {
          if (ts < earliest) earliest = ts;
          if (ts > latest) latest = ts;
        }
      }
      if (earliest < Number.POSITIVE_INFINITY && latest >= earliest) {
        minTs = earliest;
        maxTs = Math.max(latest, earliest + dayMs);
      }
    }

    const tokSeries = new Array(bucketCount).fill(0);
    const cacheSum = new Array(bucketCount).fill(0);
    const promptSum = new Array(bucketCount).fill(0);
    const bucketReqCnt = new Array(bucketCount).fill(0);
    const bucketOutTok = new Array(bucketCount).fill(0);
    const bucketDurMs = new Array(bucketCount).fill(0);
    const tpsSum = new Array(bucketCount).fill(0);
    const tpsCnt = new Array(bucketCount).fill(0);
    const ttftSum = new Array(bucketCount).fill(0);
    const ttftCnt = new Array(bucketCount).fill(0);

    let totalCached = 0;
    let totalPrompt = 0;
    let totalMeasuredOut = 0;
    let totalMeasuredDurMs = 0;
    let totalMeasuredDurCnt = 0;
    let totalTps = 0;
    let totalTpsCnt = 0;
    let singlePeakTps = 0;

    for (const r of records) {
      let bIdx = -1;
      const ts = r.timestamp || Date.parse(r.time.replace(' ', 'T'));
      if (isSingleDay) {
        if (ts > 0 && !Number.isNaN(ts)) {
          bIdx = new Date(ts).getHours();
        } else {
          const m = r.time.match(/(\d{2}):\d{2}/);
          if (m) bIdx = Math.min(23, Math.max(0, parseInt(m[1], 10)));
        }
      } else if (!Number.isNaN(ts) && ts > 0) {
        if (range === '7days' && rangeBounds.startTsMs) {
          const dIdx = Math.floor((ts - rangeBounds.startTsMs) / dayMs);
          if (dIdx >= 0 && dIdx < 7) bIdx = dIdx;
        } else {
          const span = Math.max(1, maxTs - minTs);
          bIdx = Math.min(bucketCount - 1, Math.max(0, Math.floor(((ts - minTs) / span) * bucketCount)));
        }
      }

      const hasMeasuredDur = r.durationMs > 0 && r.outputTokens > 0;
      if (bIdx >= 0 && bIdx < bucketCount) {
        bucketReqCnt[bIdx] += 1;
        tokSeries[bIdx] += r.inputTokens + r.cachedTokens + r.outputTokens;
        cacheSum[bIdx] += r.cachedTokens;
        promptSum[bIdx] += r.inputTokens + r.cachedTokens;
        if (hasMeasuredDur) {
          bucketOutTok[bIdx] += r.outputTokens;
          bucketDurMs[bIdx] += r.durationMs;
        }
        if (r.tokensPerSecond > 0) {
          tpsSum[bIdx] += r.tokensPerSecond;
          tpsCnt[bIdx] += 1;
        }
        if (r.ttftMs > 0) {
          ttftSum[bIdx] += r.ttftMs;
          ttftCnt[bIdx] += 1;
        }
      }
      totalCached += r.cachedTokens;
      totalPrompt += r.inputTokens + r.cachedTokens;
      if (hasMeasuredDur) {
        totalMeasuredOut += r.outputTokens;
        totalMeasuredDurMs += r.durationMs;
        totalMeasuredDurCnt += 1;
      }
      if (r.tokensPerSecond > 0) {
        totalTps += r.tokensPerSecond;
        totalTpsCnt += 1;
        if (r.tokensPerSecond > singlePeakTps) {
          singlePeakTps = r.tokensPerSecond;
        }
      }
    }

    const fmtMd = (ms: number) => {
      const d = new Date(ms);
      return `${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
    };

    const bucketLabels: string[] = isSingleDay
      ? Array.from({ length: 24 }, (_, h) => `${String(h).padStart(2, '0')}:00`)
      : Array.from({ length: bucketCount }, (_, i) => {
          if (range === '7days' && rangeBounds.startTsMs) {
            return fmtMd(rangeBounds.startTsMs + i * dayMs);
          }
          const step = Math.max(1, maxTs - minTs) / bucketCount;
          return fmtMd(minTs + i * step);
        });

    // 空桶保留 null 断点，绝不补 0 捏造贴底横线
    const cacheSeries: (number | null)[] = promptSum.map((p, i) =>
      bucketReqCnt[i] > 0 && p > 0 ? Math.round((cacheSum[i] / p) * 1000) / 10 : null
    );
    const tpsSeries: (number | null)[] = tpsCnt.map((c, i) => {
      if (bucketReqCnt[i] === 0) return null;
      if (bucketDurMs[i] > 0 && bucketOutTok[i] > 0) {
        return Math.round(((bucketOutTok[i] * 1000) / bucketDurMs[i]) * 10) / 10;
      }
      return c > 0 ? Math.round((tpsSum[i] / c) * 10) / 10 : null;
    });
    const ttftSeries: (number | null)[] = ttftCnt.map((c, i) =>
      bucketReqCnt[i] > 0 && c > 0 ? Math.round((ttftSum[i] / c / 1000) * 100) / 100 : null
    );

    const avgCache = totalPrompt > 0 ? (totalCached / totalPrompt) * 100 : 0;
    const avgTps =
      totalMeasuredDurMs > 0 && totalMeasuredOut > 0
        ? (totalMeasuredOut * 1000) / totalMeasuredDurMs
        : totalTpsCnt > 0
        ? totalTps / totalTpsCnt
        : 0;
    const avgDurationMs = totalMeasuredDurCnt > 0 ? totalMeasuredDurMs / totalMeasuredDurCnt : 0;
    const numericTps = tpsSeries.filter((v): v is number => v !== null);
    const seriesPeakTps = numericTps.length > 0 ? Math.max(...numericTps, 0) : 0;
    const rangeLabel =
      range === 'today'
        ? tUi(lang, 'stats_range_today_zero')
        : range === '7days'
        ? tUi(lang, 'stats_range_7d')
        : range === '30days'
        ? tUi(lang, 'stats_range_30d')
        : range === 'all'
        ? tUi(lang, 'stats_range_all')
        : customStartDate === customEndDate
        ? customStartDate
        : `${customStartDate.slice(5)} ~ ${customEndDate.slice(5)}`;

    const zoomLabel = isSingleDay ? '24h' : range === '7days' ? '7d' : range === '30days' ? '30d' : tUi(lang, 'stats_zoom_full');

    return {
      tokSeries,
      bucketLabels,
      cacheSeries,
      tpsSeries,
      ttftSeries,
      avgCache,
      peakCache: cacheSeries.filter((v): v is number => v !== null).reduce((a, b) => Math.max(a, b), 0),
      avgTps,
      avgDurationMs,
      peakTps: singlePeakTps,
      seriesPeakTps,
      count: records.length,
      rangeLabel,
      zoomLabel,
    };
  };

  // 预计算大盘异常/上下文，供右侧卡片排序与自动默认 Tab 使用
  const overviewAlertInfo = useMemo(() => {
    const alertRecords = reportData.recentTraffic.filter((r) => {
      const totalIn = r.inputTokens + r.cachedTokens;
      const cPct = totalIn > 0 ? (r.cachedTokens / totalIn) * 100 : 100;
      const midSessionCacheDrop = totalIn >= 30_000 && cPct < 30;
      const severeSlowOutput = r.outputTokens >= 200 && r.tokensPerSecond > 0 && r.tokensPerSecond < 12;
      return midSessionCacheDrop || severeSlowOutput;
    });
    const apiErrors = reportData.apiErrors ?? [];
    const sessionContexts = reportData.sessionContexts ?? [];
    const totalAlertCount = apiErrors.length + alertRecords.length;
    return { alertRecords, apiErrors, sessionContexts, totalAlertCount };
  }, [reportData.recentTraffic, reportData.apiErrors, reportData.sessionContexts]);

  useEffect(() => {
    if (rightTabTouchedRef.current || isLoading) return;
    if (overviewAlertInfo.totalAlertCount > 0) {
      setOverviewRightTab('alerts');
    } else if (overviewAlertInfo.sessionContexts.length > 0) {
      setOverviewRightTab('context');
    } else {
      setOverviewRightTab('tools');
    }
  }, [isLoading, overviewAlertInfo.totalAlertCount, overviewAlertInfo.sessionContexts.length]);

  const filteredRecords = useMemo(() => {
    return reportData.recentTraffic.filter((r) => {
      if (workspaceFilter !== 'all' && r.workspace !== workspaceFilter) return false;
      if (!searchQuery.trim()) return true;
      const q = searchQuery.toLowerCase();
      return (
        (r.sessionTitle || '').toLowerCase().includes(q) ||
        r.requestedModel.toLowerCase().includes(q) ||
        r.workspace.toLowerCase().includes(q) ||
        r.sessionId.toLowerCase().includes(q)
      );
    });
  }, [reportData.recentTraffic, workspaceFilter, searchQuery]);

  const fmtTok = (n: number) => {
    if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
    if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
    return `${n}`;
  };

  const fmtUsd = (n: number) => {
    if (n >= 100) return `$${n.toFixed(0)}`;
    if (n >= 10) return `$${n.toFixed(1)}`;
    if (n >= 0.01) return `$${n.toFixed(2)}`;
    return '$0';
  };

  const fmtDurCompact = (ms: number) => {
    if (ms >= 3_600_000) return `${(ms / 3_600_000).toFixed(1)}h`;
    if (ms >= 60_000) return `${Math.round(ms / 60_000)}m`;
    if (ms >= 1_000) return `${(ms / 1_000).toFixed(1)}s`;
    return `${ms}ms`;
  };

  return (
    <div className="w-full max-w-[1400px] mx-auto px-4 py-3 flex flex-col gap-3 select-none">
      {/* ============================================================== */}
      {/* 顶部 5 视角药丸导航栏                                                */}
      {/* ============================================================== */}
      <div className="relative z-40 bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-xl p-2 px-3 shadow-2xs flex flex-wrap items-center justify-between gap-2.5">
        <div className="w-full md:w-auto max-w-full overflow-x-auto no-scrollbar fade-mask-right">
          <div className="inline-flex items-center p-0.5 pr-4 md:pr-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.04] border border-gray-200/50 dark:border-white/5">
            <button
              type="button"
              onClick={() => setActiveView('overview')}
              className={`px-2.5 sm:px-3 py-1 rounded-md text-[11px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1.5 transition-all cursor-pointer ${
                activeView === 'overview'
                  ? 'bg-white dark:bg-[#202126] text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-100'
              }`}
            >
              <TrendingUp className="w-3.5 h-3.5 shrink-0" />
              <span>{tUi(lang, 'stats_tab_overview')}</span>
            </button>

            <button
              type="button"
              onClick={() => setActiveView('ops')}
              className={`px-2.5 sm:px-3 py-1 rounded-md text-[11px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1.5 transition-all cursor-pointer ${
                activeView === 'ops'
                  ? 'bg-white dark:bg-[#202126] text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-100'
              }`}
            >
              <History className="w-3.5 h-3.5 shrink-0" />
              <span>{tUi(lang, 'stats_tab_ops')}</span>
              <span className="px-1.5 py-0 rounded text-[9px] bg-amber-500/12 text-amber-700 dark:bg-amber-500/20 dark:text-amber-300 font-bold tabular-nums">
                {opsReport?.totalSwitches ?? 0}
              </span>
            </button>

            <button
              type="button"
              onClick={() => setActiveView('model')}
              className={`px-2.5 sm:px-3 py-1 rounded-md text-[11px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1.5 transition-all cursor-pointer ${
                activeView === 'model'
                  ? 'bg-white dark:bg-[#202126] text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-100'
              }`}
            >
              <Cpu className="w-3.5 h-3.5 shrink-0" />
              <span>{tUi(lang, 'stats_tab_models')}</span>
              <span className="px-1.5 py-0 rounded text-[9px] bg-purple-500/12 text-purple-700 dark:bg-purple-500/20 dark:text-purple-300 font-bold tabular-nums">
                {reportData.byModel.length}
              </span>
            </button>

            <button
              type="button"
              onClick={() => setActiveView('project')}
              className={`px-2.5 sm:px-3 py-1 rounded-md text-[11px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1.5 transition-all cursor-pointer ${
                activeView === 'project'
                  ? 'bg-white dark:bg-[#202126] text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-100'
              }`}
            >
              <FolderGit2 className="w-3.5 h-3.5 shrink-0" />
              <span>{tUi(lang, 'stats_tab_projects')}</span>
              <span className="px-1.5 py-0 rounded text-[9px] bg-indigo-500/12 text-indigo-700 dark:bg-indigo-500/20 dark:text-indigo-300 font-bold tabular-nums">
                {reportData.byProject.length}
              </span>
            </button>

            <button
              type="button"
              onClick={() => setActiveView('ledger')}
              className={`px-2.5 sm:px-3 py-1 rounded-md text-[11px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1.5 transition-all cursor-pointer ${
                activeView === 'ledger'
                  ? 'bg-white dark:bg-[#202126] text-blue-600 dark:text-blue-400 font-semibold shadow-2xs'
                  : 'text-gray-600 dark:text-zinc-400 hover:text-gray-900 dark:hover:text-zinc-100'
              }`}
            >
              <Activity className="w-3.5 h-3.5 shrink-0" />
              <span>{tUi(lang, 'stats_tab_ledger')}</span>
              <span className="px-1.5 py-0 rounded text-[9px] bg-blue-500/12 text-blue-700 dark:bg-blue-500/20 dark:text-blue-300 font-bold tabular-nums">
                {reportData.recentTraffic.length}
              </span>
            </button>
          </div>
        </div>

        <div className="flex items-center gap-2 relative">
          <div className="flex items-center gap-1 text-[11px] flex-wrap">
            <span className="text-[10px] text-gray-400 mr-1 flex items-center gap-1 font-medium">
              <Calendar className="w-3 h-3 opacity-60" />
              <span>{tUi(lang, 'stats_range_label')}</span>
            </span>
            {[
              { id: 'today' as TimeRange, label: tUi(lang, 'stats_range_today_zero') },
              { id: '7days' as TimeRange, label: tUi(lang, 'stats_range_7d') },
              { id: '30days' as TimeRange, label: tUi(lang, 'stats_range_30d') },
              { id: 'all' as TimeRange, label: tUi(lang, 'stats_range_all') },
            ].map((item) => (
              <button
                key={item.id}
                onClick={() => {
                  setTimeRange(item.id);
                  setDatePickerOpen(false);
                }}
                className={`px-2 py-0.5 rounded-md text-[10px] font-medium transition-all ${
                  timeRange === item.id
                    ? 'bg-blue-50 dark:bg-blue-500/10 text-blue-600 dark:text-blue-400 font-semibold border border-blue-200/60 dark:border-blue-500/20 shadow-2xs'
                    : 'text-gray-500 dark:text-zinc-400 hover:bg-gray-100 dark:hover:bg-zinc-800'
                }`}
              >
                {item.label}
              </button>
            ))}

            <div ref={datePickerRef} className="relative">
              <button
                onClick={() => setDatePickerOpen((v) => !v)}
                className={`px-2 py-0.5 rounded-md text-[10px] font-medium flex items-center gap-1 transition-all ${
                  timeRange === 'custom'
                    ? 'bg-blue-50 dark:bg-blue-500/10 text-blue-600 dark:text-blue-400 font-semibold border border-blue-200/60 dark:border-blue-500/20 shadow-2xs'
                    : 'text-gray-500 dark:text-zinc-400 hover:bg-gray-100 dark:hover:bg-zinc-800'
                }`}
              >
                <span>
                  {timeRange === 'custom'
                    ? customStartDate === customEndDate
                      ? customStartDate
                      : `${customStartDate.slice(5)} ~ ${customEndDate.slice(5)}`
                    : tUi(lang, 'stats_range_custom')}
                </span>
                <ChevronDown className="w-2.5 h-2.5 opacity-70" />
              </button>

              {datePickerOpen && (
                <div
                  className="absolute right-0 mt-1.5 z-40 w-64 p-3 rounded-xl bg-white/95 dark:bg-[#18191e]/95 backdrop-blur-xl border border-gray-200/80 dark:border-white/10 shadow-xl flex flex-col gap-2.5 text-[10.5px]"
                  onClick={(e) => e.stopPropagation()}
                >
                  <div className="flex items-center justify-between">
                    <span className="font-semibold text-gray-800 dark:text-zinc-200">
                      {tUi(lang, 'stats_range_custom')}
                    </span>
                    <div className="flex items-center gap-1">
                      <button
                        onClick={() => {
                          const yd = new Date();
                          yd.setDate(yd.getDate() - 1);
                          const yStr = `${yd.getFullYear()}-${String(yd.getMonth() + 1).padStart(2, '0')}-${String(yd.getDate()).padStart(2, '0')}`;
                          setCustomStartDate(yStr);
                          setCustomEndDate(yStr);
                          setTimeRange('custom');
                          setDatePickerOpen(false);
                        }}
                        className="px-1.5 py-0.5 rounded bg-gray-100 dark:bg-white/[0.06] hover:bg-blue-50 dark:hover:bg-blue-500/15 text-gray-600 dark:text-zinc-300 text-[9.5px]"
                      >
                        {tUi(lang, 'stats_date_yesterday')}
                      </button>
                      <button
                        onClick={() => {
                          const now = new Date();
                          const mStart = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-01`;
                          setCustomStartDate(mStart);
                          setCustomEndDate(todayStr);
                          setTimeRange('custom');
                          setDatePickerOpen(false);
                        }}
                        className="px-1.5 py-0.5 rounded bg-gray-100 dark:bg-white/[0.06] hover:bg-blue-50 dark:hover:bg-blue-500/15 text-gray-600 dark:text-zinc-300 text-[9.5px]"
                      >
                        {tUi(lang, 'stats_date_this_month')}
                      </button>
                    </div>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    <label className="flex items-center justify-between gap-2 text-gray-500 dark:text-zinc-400">
                      <span>{tUi(lang, 'stats_date_start')}</span>
                      <input
                        type="date"
                        value={customStartDate}
                        max={todayStr}
                        onChange={(e) => {
                          const v = e.target.value;
                          if (v) {
                            setCustomStartDate(v);
                            if (v > customEndDate) setCustomEndDate(v);
                            setTimeRange('custom');
                          }
                        }}
                        className="px-2 py-1 rounded-lg bg-gray-100 dark:bg-white/[0.06] border border-gray-200/70 dark:border-white/10 text-gray-900 dark:text-zinc-100 font-mono text-[10px] outline-none focus:border-blue-500"
                      />
                    </label>
                    <label className="flex items-center justify-between gap-2 text-gray-500 dark:text-zinc-400">
                      <span>{tUi(lang, 'stats_date_end')}</span>
                      <input
                        type="date"
                        value={customEndDate}
                        min={customStartDate}
                        max={todayStr}
                        onChange={(e) => {
                          const v = e.target.value;
                          if (v) {
                            setCustomEndDate(v);
                            if (v < customStartDate) setCustomStartDate(v);
                            setTimeRange('custom');
                          }
                        }}
                        className="px-2 py-1 rounded-lg bg-gray-100 dark:bg-white/[0.06] border border-gray-200/70 dark:border-white/10 text-gray-900 dark:text-zinc-100 font-mono text-[10px] outline-none focus:border-blue-500"
                      />
                    </label>
                  </div>

                  <div className="flex items-center justify-between pt-1 border-t border-gray-100 dark:border-white/5">
                    <span className="text-[9px] text-gray-400">
                      {customStartDate === customEndDate
                        ? tUi(lang, 'stats_date_single_day')
                        : tUi(lang, 'stats_date_inclusive_days')}
                    </span>
                    <button
                      onClick={() => {
                        setTimeRange('custom');
                        setDatePickerOpen(false);
                      }}
                      className="px-2.5 py-0.5 rounded-md bg-blue-600 hover:bg-blue-500 text-white font-semibold text-[10px]"
                    >
                      {tUi(lang, 'stats_date_apply')}
                    </button>
                  </div>
                </div>
              )}
            </div>
          </div>

          <button
            onClick={isLocalLedger ? () => setLocalRefresh(value => value + 1) : fetchReport}
            disabled={isLocalLedger ? localUsage.kind === 'loading' : isLoading}
            className="p-1 rounded-lg border border-gray-200/70 dark:border-white/5 hover:bg-gray-100 dark:hover:bg-zinc-800 text-gray-500 dark:text-zinc-400 transition-colors cursor-pointer"
            title={tUi(lang, 'stats_refresh_title')}
          >
            <RefreshCw className={`w-3.5 h-3.5 ${(isLocalLedger ? localUsage.kind === 'loading' : isLoading) ? 'animate-spin text-blue-500' : ''}`} />
          </button>
        </div>
      </div>

      {/* 统计服务异常横幅（明确区分接口失败与真实无数据空态） */}
      {statsError && !isLocalLedger && (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl border border-amber-500/30 bg-amber-500/[0.08] px-3.5 py-2.5 text-xs text-amber-800 dark:text-amber-200"
        >
          <div className="flex items-start gap-2 min-w-0 flex-1">
            <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5 text-amber-600 dark:text-amber-400" />
            <div className="min-w-0">
              <div className="font-semibold">
                {lang.startsWith('zh') ? '统计数据加载失败，当前显示占位数值' : 'Failed to load stats; showing placeholder values'}
              </div>
              <div className="text-[11px] opacity-80 font-mono break-all mt-0.5">{statsError}</div>
            </div>
          </div>
          <button
            type="button"
            onClick={() => void fetchReport()}
            disabled={isLoading}
            className="px-3 py-1 rounded-lg bg-amber-600 hover:bg-amber-700 disabled:opacity-60 text-white text-[11px] font-semibold inline-flex items-center gap-1.5 transition-colors cursor-pointer shrink-0"
          >
            <RefreshCw className={`w-3 h-3 ${isLoading ? 'animate-spin' : ''}`} />
            <span>{lang.startsWith('zh') ? '重试' : 'Retry'}</span>
          </button>
        </div>
      )}

      {/* ============================================================== */}
      {/* 视角 1：全局大盘                                                  */}
      {/* ============================================================== */}
      {activeView === 'overview' && (() => {
        const globalPerf = computePerfSeries(reportData.recentTraffic, timeRange);
        const ttftVals = reportData.recentTraffic.filter((r) => r.ttftMs > 0).map((r) => r.ttftMs);
        const avgTtftSec =
          (reportData.avgTtftMs ?? 0) > 0
            ? (reportData.avgTtftMs ?? 0) / 1000
            : ttftVals.length > 0
            ? ttftVals.reduce((a, b) => a + b, 0) / ttftVals.length / 1000
            : 0;
        const avgDurSec =
          (reportData.avgDurationMs ?? 0) > 0
            ? (reportData.avgDurationMs ?? 0) / 1000
            : globalPerf.avgDurationMs > 0
            ? globalPerf.avgDurationMs / 1000
            : 0;
        const displayGlobalTps = (reportData.avgSpeedTps ?? 0) > 0 ? (reportData.avgSpeedTps ?? 0) : globalPerf.avgTps;
        const displayGlobalPeakTps = Math.max(reportData.peakSpeedTps ?? 0, globalPerf.peakTps);
        const { alertRecords, apiErrors, sessionContexts, totalAlertCount } = overviewAlertInfo;
        const turnsPerPrompt =
          (reportData.userPromptCount ?? 0) > 0 && reportData.totalRequests > 0
            ? reportData.totalRequests / (reportData.userPromptCount ?? 1)
            : 0;
        const poolSplit = reportData.poolSplit;
        const poolTotalTok = (poolSplit?.geminiTokens ?? 0) + (poolSplit?.claudeTokens ?? 0);
        const geminiPoolPct = poolTotalTok > 0 ? Math.round(((poolSplit?.geminiTokens ?? 0) / poolTotalTok) * 100) : 0;
        const claudePoolPct = poolTotalTok > 0 ? 100 - geminiPoolPct : 0;
        const tb = reportData.timeBreakdown;
        const tbTotalMs = (tb?.ttftMs ?? 0) + (tb?.streamingMs ?? 0) + (tb?.toolExecMs ?? 0);

        const hasNoData =
          !isLoading && !statsError && reportData.totalRequests === 0 && reportData.totalTokens === 0;
        if (hasNoData) {
          return (
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] rounded-2xl p-10 shadow-xs flex flex-col items-center justify-center text-center gap-3 animate-in fade-in-30 duration-200">
              <div className="w-11 h-11 rounded-2xl bg-blue-500/10 text-blue-600 dark:text-blue-400 flex items-center justify-center">
                <Activity className="w-5 h-5" />
              </div>
              <div className="space-y-1 max-w-md">
                <h3 className="text-sm font-bold text-slate-900 dark:text-zinc-100">
                  {tUi(lang, 'stats_empty_title')}
                </h3>
                <p className="text-xs text-slate-500 dark:text-zinc-400 leading-relaxed">
                  {tUi(lang, 'stats_empty_desc')}
                </p>
              </div>
              <div className="flex flex-wrap items-center justify-center gap-2 pt-1">
                {timeRange !== '7days' && (
                  <button
                    type="button"
                    onClick={() => setTimeRange('7days')}
                    className="px-3.5 py-1.5 rounded-xl bg-blue-600 hover:bg-blue-700 text-white text-xs font-semibold cursor-pointer transition-colors"
                  >
                    {tUi(lang, 'stats_switch_7d')}
                  </button>
                )}
                {timeRange !== 'all' && (
                  <button
                    type="button"
                    onClick={() => setTimeRange('all')}
                    className="px-3.5 py-1.5 rounded-xl bg-gray-100 hover:bg-gray-200 dark:bg-white/[0.08] dark:hover:bg-white/[0.14] text-gray-800 dark:text-zinc-100 text-xs font-semibold cursor-pointer transition-colors"
                  >
                    {tUi(lang, 'stats_switch_all')}
                  </button>
                )}
              </div>
            </div>
          );
        }

        return (
          <div className="flex flex-col gap-3 animate-in fade-in-30 duration-200">
            {/* 第一层：4 列核心 KPI */}
            <div className="grid grid-cols-2 md:grid-cols-4 gap-2.5">
              <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
                <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
                  <span>{tUi(lang, 'stats_kpi_total_tokens')}</span>
                  <Sparkles className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
                </div>
                <div className="my-1.5 flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5 pr-0.5">
                  <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                    {fmtTok(reportData.totalTokens)}
                  </span>
                  <span className="text-[9.5px] font-medium text-slate-500 dark:text-zinc-400 font-mono">
                    {reportData.totalRequests} reqs
                  </span>
                  {(reportData.totalEstimatedCostUsd ?? 0) >= 0.01 && (
                    <span
                      title={tUi(lang, 'stats_api_equiv_hint')}
                      className="ml-auto shrink-0 text-[10px] font-mono font-medium text-slate-500 dark:text-zinc-400"
                    >
                      ≈ {fmtUsd(reportData.totalEstimatedCostUsd ?? 0)}
                    </span>
                  )}
                </div>
                <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
                  <span>{tUi(lang, 'stats_input')} {fmtTok(reportData.totalPromptTokens)}</span>
                  <span
                    title={
                      (reportData.totalThinkingTokens ?? 0) > 0
                        ? `${tUi(lang, 'stats_detail_thinking_tokens')}: ${fmtTok(reportData.totalThinkingTokens ?? 0)}`
                        : undefined
                    }
                    className="flex items-center gap-1"
                  >
                    <span>{tUi(lang, 'stats_output')} {fmtTok(reportData.totalOutputTokens)}</span>
                    {(reportData.totalThinkingTokens ?? 0) > 0 && reportData.totalOutputTokens > 0 && (
                      <span className="text-indigo-500/80 dark:text-indigo-400/80">
                        ({tUi(lang, 'stats_think_short')} {Math.round(((reportData.totalThinkingTokens ?? 0) / reportData.totalOutputTokens) * 100)}%)
                      </span>
                    )}
                  </span>
                </div>
              </div>

              <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
                <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
                  <span>{tUi(lang, 'stats_kpi_cache_hit')}</span>
                  <ShieldCheck className="w-3.5 h-3.5 text-emerald-500/80 dark:text-emerald-400/80" />
                </div>
                <div className="my-1.5 flex items-baseline gap-1.5">
                  <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                    {reportData.globalCacheHitRate.toFixed(1)}%
                  </span>
                  {apiErrors.length > 0 ? (
                    <button
                      onClick={() => {
                        rightTabTouchedRef.current = true;
                        setOverviewRightTab('alerts');
                      }}
                      className="text-[9px] font-mono font-semibold text-rose-500/90 dark:text-rose-400/90 hover:underline cursor-pointer"
                      title={tUi(lang, 'stats_alerts_count', { count: totalAlertCount })}
                    >
                      {apiErrors.length} API
                    </button>
                  ) : totalAlertCount > 0 ? (
                    <button
                      onClick={() => {
                        rightTabTouchedRef.current = true;
                        setOverviewRightTab('alerts');
                      }}
                      className="text-[9px] font-mono text-slate-400 dark:text-zinc-500 hover:text-slate-600 dark:hover:text-zinc-300 hover:underline cursor-pointer"
                    >
                      {tUi(lang, 'stats_alerts_count', { count: totalAlertCount })}
                    </button>
                  ) : (
                    <span className="text-[9px] font-mono text-emerald-600/80 dark:text-emerald-400/80">
                      {tUi(lang, 'stats_healthy')}
                    </span>
                  )}
                </div>
                <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
                  <span>{tUi(lang, 'stats_reused')} {fmtTok(reportData.totalCachedTokens)}</span>
                  <span className="text-emerald-600/85 dark:text-emerald-400/85 font-medium">
                    {reportData.totalSavedCostUsd >= 0.01
                      ? tUi(lang, 'stats_saved_usd', { val: fmtUsd(reportData.totalSavedCostUsd) })
                      : 'Prompt Cache'}
                  </span>
                </div>
              </div>

              <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
                <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
                  <span>{tUi(lang, 'stats_kpi_avg_speed')}</span>
                  <TrendingUp className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
                </div>
                <div className="my-1.5 flex items-baseline gap-1.5">
                  <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                    {displayGlobalTps.toFixed(1)}
                  </span>
                  <span className="text-[9.5px] font-mono text-slate-400 dark:text-zinc-500">tok/s</span>
                </div>
                <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
                  <span>{tUi(lang, 'stats_peak')} {displayGlobalPeakTps > 0 ? `${displayGlobalPeakTps.toFixed(0)} tok/s` : '-'}</span>
                  <span
                    title={
                      avgTtftSec > 0 && avgDurSec > 0
                        ? `TTFT ${avgTtftSec.toFixed(2)}s · ${tUi(lang, 'stats_avg_duration')} ${avgDurSec.toFixed(2)}s`
                        : undefined
                    }
                  >
                    {avgTtftSec > 0
                      ? `TTFT ${avgTtftSec.toFixed(1)}s`
                      : avgDurSec > 0
                      ? `${tUi(lang, 'stats_avg_duration')} ${avgDurSec.toFixed(1)}s`
                      : '-'}
                  </span>
                </div>
              </div>

              <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between min-w-0">
                <div className="flex items-center justify-between gap-1.5 text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
                  <span className="truncate">{tUi(lang, 'stats_kpi_steps_tools')}</span>
                  <Activity className="w-3.5 h-3.5 shrink-0 text-slate-400/80 dark:text-zinc-500" />
                </div>
                <div className="my-1.5 flex flex-wrap items-baseline gap-x-1.5 gap-y-0.5">
                  <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
                    {(reportData.agentHierarchy?.totalSteps ?? 0).toLocaleString()}
                  </span>
                  <span className="text-[9.5px] font-mono text-slate-500 dark:text-zinc-400 font-medium whitespace-nowrap">
                    {totalToolCalls.toLocaleString()} calls
                  </span>
                  {turnsPerPrompt > 0 && (
                    <span
                      title={`${reportData.userPromptCount ?? 0} → ${reportData.totalRequests} reqs`}
                      className="ml-auto text-[9.5px] font-mono text-slate-500 dark:text-zinc-400 font-medium whitespace-nowrap"
                    >
                      {tUi(lang, 'stats_turns_per_prompt', { val: turnsPerPrompt.toFixed(1) })}
                    </span>
                  )}
                </div>
                <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex flex-wrap items-center justify-between gap-x-2 gap-y-0.5 pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
                  <span className="whitespace-nowrap">{tUi(lang, 'stats_sessions_projects', { sessions: reportData.agentHierarchy?.totalConversations ?? 0, projects: reportData.byProject.length })}</span>
                  <span className="inline-flex items-center gap-1 whitespace-nowrap text-emerald-600/85 dark:text-emerald-400/85 font-medium">
                    {(reportData.agentHierarchy?.runningCount ?? 0) > 0 && (
                      <span className="w-1.5 h-1.5 rounded-full bg-emerald-500/85" />
                    )}
                    {tUi(lang, 'stats_running_count', { count: reportData.agentHierarchy?.runningCount ?? 0 })}
                  </span>
                </div>
              </div>
            </div>

            {/* 第二层：遥测光谱 + 3-Tab 工具/水位/预警 */}
            <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
              {(() => {
                const chron = [...reportData.recentTraffic].reverse();
                const useActive = spectrumZoom === 'active' && chron.length >= 2;

                let activeTok: number[] = [];
                let activeCache: number[] = [];
                let activeTps: number[] = [];
                let activeTtft: number[] = [];
                let activeLabels: string[] = [];

                if (useActive) {
                  const maxPts = 42;
                  if (chron.length <= maxPts) {
                    activeTok = chron.map((r) => r.inputTokens + r.cachedTokens + r.outputTokens);
                    activeCache = chron.map((r) =>
                      r.inputTokens + r.cachedTokens > 0 ? (r.cachedTokens / (r.inputTokens + r.cachedTokens)) * 100 : 0
                    );
                    activeTps = chron.map((r) => r.tokensPerSecond || 0);
                    activeTtft = chron.map((r) => (r.ttftMs > 0 ? Math.round((r.ttftMs / 1000) * 100) / 100 : 0));
                    activeLabels = chron.map((r) =>
                      rangeBounds.isSingleDay && r.time.includes(' ') ? r.time.split(' ')[1] : r.time.slice(5)
                    );
                  } else {
                    const step = chron.length / maxPts;
                    for (let i = 0; i < maxPts; i++) {
                      const s = Math.floor(i * step);
                      const e = Math.max(s + 1, Math.floor((i + 1) * step));
                      const slice = chron.slice(s, e);
                      let sumT = 0;
                      let sumC = 0;
                      let sumP = 0;
                      let sumOut = 0;
                      let sumDur = 0;
                      let sumSpd = 0;
                      let spdCnt = 0;
                      let sumTtft = 0;
                      let ttftCnt = 0;
                      for (const r of slice) {
                        sumT += r.inputTokens + r.cachedTokens + r.outputTokens;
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
                        if (r.ttftMs > 0) {
                          sumTtft += r.ttftMs;
                          ttftCnt += 1;
                        }
                      }
                      activeTok.push(sumT);
                      activeCache.push(sumP > 0 ? (sumC / sumP) * 100 : 0);
                      activeTps.push(
                        sumDur > 0 && sumOut > 0 ? (sumOut * 1000) / sumDur : spdCnt > 0 ? sumSpd / spdCnt : 0
                      );
                      activeTtft.push(ttftCnt > 0 ? Math.round((sumTtft / ttftCnt / 1000) * 100) / 100 : 0);
                      const lastR = slice[slice.length - 1];
                      activeLabels.push(
                        rangeBounds.isSingleDay && lastR.time.includes(' ')
                          ? lastR.time.split(' ')[1]
                          : lastR.time.slice(5)
                      );
                    }
                  }
                }

                const tokSeries: (number | null)[] = useActive ? activeTok : globalPerf.tokSeries;
                const cacheSeries: (number | null)[] = useActive ? activeCache : globalPerf.cacheSeries;
                const tpsSeries: (number | null)[] = useActive ? activeTps : globalPerf.tpsSeries;
                const ttftSeries: (number | null)[] = useActive ? activeTtft : globalPerf.ttftSeries;
                const timeLabels = useActive ? activeLabels : globalPerf.bucketLabels;

                const nonZeroTok = tokSeries.filter((v): v is number => v !== null && v > 0);
                const avgTokBucket =
                  nonZeroTok.length > 0 ? nonZeroTok.reduce((a, b) => a + b, 0) / nonZeroTok.length : 0;

                const avgPrefix = tUi(lang, 'stats_avg_ref');
                const metricList: SpectrumMetricLine[] = [
                  {
                    id: 'tok',
                    label: tUi(lang, 'stats_tok_short'),
                    series: tokSeries,
                    color: '#fb7185',
                    format: (v) => fmtTok(Math.round(v)),
                    avgVal: avgTokBucket,
                    avgLabel: avgTokBucket > 0 ? `${avgPrefix} ${fmtTok(Math.round(avgTokBucket))}` : undefined,
                  },
                  {
                    id: 'tps',
                    label: 'tok/s',
                    series: tpsSeries,
                    color: '#38bdf8',
                    format: (v) => `${v.toFixed(1)} t/s`,
                    avgVal: displayGlobalTps,
                    avgLabel: displayGlobalTps > 0 ? `${avgPrefix} ${displayGlobalTps.toFixed(1)} t/s` : undefined,
                  },
                  {
                    id: 'ttft',
                    label: 'TTFT',
                    series: ttftSeries,
                    color: '#c084fc',
                    format: (v) => `${v.toFixed(2)}s`,
                    avgVal: avgTtftSec,
                    avgLabel: avgTtftSec > 0 ? `${avgPrefix} ${avgTtftSec.toFixed(1)}s` : undefined,
                  },
                  {
                    id: 'cache',
                    label: tUi(lang, 'stats_cache'),
                    series: cacheSeries,
                    fixedMax: 100,
                    color: '#34d399',
                    format: (v) => `${v.toFixed(1)}%`,
                    avgVal: reportData.globalCacheHitRate,
                    avgLabel:
                      reportData.globalCacheHitRate > 0
                        ? `${avgPrefix} ${reportData.globalCacheHitRate.toFixed(1)}%`
                        : undefined,
                  },
                ];

                const ttftPct = tbTotalMs > 0 ? Math.round(((tb?.ttftMs ?? 0) / tbTotalMs) * 100) : 0;
                const streamPct = tbTotalMs > 0 ? Math.round(((tb?.streamingMs ?? 0) / tbTotalMs) * 100) : 0;
                const toolPct = tbTotalMs > 0 ? Math.max(0, 100 - ttftPct - streamPct) : 0;
                const chartFooterRight = useActive
                  ? `${chron.length} ${tUi(lang, 'stats_unit_reqs')} ${tUi(lang, 'stats_zoom_live')}`
                  : globalPerf.rangeLabel;

                const activeFocus: 'tok' | 'tps' | 'ttft' | 'cache' = spectrumFocus || 'tok';
                const activeMetric = metricList.find((def) => def.id === activeFocus) || metricList[0];
                const numericVals = activeMetric.series.filter((v): v is number => v !== null);
                const peakVal = numericVals.length > 0 ? Math.max(...numericVals) : 0;
                const avgVal = activeMetric.avgVal ?? 0;

                const ambientGlowRgb =
                  activeFocus === 'tok'
                    ? '251,113,133'
                    : activeFocus === 'tps'
                    ? '56,189,248'
                    : activeFocus === 'ttft'
                    ? '192,132,252'
                    : '52,211,153';

                return (
                  <div className="md:col-span-6 relative overflow-hidden p-3.5 rounded-2xl bg-gradient-to-br from-[#232734] via-[#1a1d27] to-[#141720] dark:from-[#07090e] dark:via-[#05070b] dark:to-[#030407] border border-slate-900/15 dark:border-white/[0.14] shadow-[inset_0_1px_0_rgba(255,255,255,0.10),0_14px_34px_-14px_rgba(15,23,42,0.28)] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.12),0_18px_40px_-14px_rgba(0,0,0,0.85)] text-white flex flex-col justify-between gap-2 min-h-[224px]">
                    <div
                      style={{
                        background: `radial-gradient(circle at 0% 0%, rgba(${ambientGlowRgb},0.16) 0%, rgba(${ambientGlowRgb},0) 62%), radial-gradient(circle at 100% 100%, rgba(56,189,248,0.09) 0%, rgba(56,189,248,0) 58%)`,
                      }}
                      className="pointer-events-none absolute inset-0 transition-all duration-300"
                    />

                    <div className="relative flex flex-wrap items-center justify-between gap-2 pb-1.5 border-b border-white/[0.08]">
                      <div className="flex items-center gap-2 min-w-0">
                        <span className="text-[10px] font-semibold text-slate-300 shrink-0">
                          {tUi(lang, 'stats_trend_title')}
                        </span>
                        <div className="inline-flex items-center max-w-full overflow-x-auto no-scrollbar p-0.5 rounded-lg bg-white/[0.06] border border-white/[0.08] gap-0.5">
                          {metricList.map((def) => {
                            const isFocused = activeFocus === def.id;
                            return (
                              <button
                                key={def.id}
                                type="button"
                                onClick={() => setSpectrumFocus(def.id as 'tok' | 'tps' | 'ttft' | 'cache')}
                                className={`px-2 py-0.5 rounded-md text-[9.5px] font-medium whitespace-nowrap shrink-0 flex items-center gap-1 transition-all cursor-pointer ${
                                  isFocused
                                    ? 'bg-white/[0.16] text-white shadow-2xs font-semibold'
                                    : 'text-slate-300/80 hover:text-white hover:bg-white/[0.07]'
                                }`}
                              >
                                <span
                                  style={{
                                    backgroundColor: def.color,
                                    boxShadow: isFocused ? `0 0 6px ${def.color}bb` : 'none',
                                  }}
                                  className="w-1.5 h-1.5 rounded-full shrink-0"
                                />
                                <span>{def.label}</span>
                              </button>
                            );
                          })}
                        </div>
                      </div>

                      <div className="flex items-center gap-2 shrink-0">
                        {numericVals.length > 0 && (
                          <span className="hidden sm:inline-flex items-center gap-1.5 text-[9.5px] font-mono text-slate-300/90 tabular-nums">
                            <span>{tUi(lang, 'stats_peak')} {activeMetric.format(peakVal)}</span>
                            <span className="opacity-40">·</span>
                            <span>{tUi(lang, 'stats_avg_ref')} {activeMetric.format(avgVal)}</span>
                          </span>
                        )}
                        <div className="inline-flex p-0.5 rounded-lg bg-white/[0.06] border border-white/[0.07] shrink-0">
                          <button
                            onClick={() => setSpectrumZoom('active')}
                            className={`px-1.5 py-0.5 rounded-md text-[8.5px] font-medium transition-all cursor-pointer ${
                              spectrumZoom === 'active'
                                ? 'bg-white/90 text-slate-900 shadow-2xs'
                                : 'text-slate-400 hover:text-white'
                            }`}
                          >
                            {tUi(lang, 'stats_zoom_active')}
                          </button>
                          <button
                            onClick={() => setSpectrumZoom('24h')}
                            className={`px-1.5 py-0.5 rounded-md text-[8.5px] font-medium transition-all cursor-pointer ${
                              spectrumZoom === '24h'
                                ? 'bg-white/90 text-slate-900 shadow-2xs'
                                : 'text-slate-400 hover:text-white'
                            }`}
                          >
                            {globalPerf.zoomLabel}
                          </button>
                        </div>
                      </div>
                    </div>

                    <div className="relative">
                      <InteractiveSpectrumChart
                        height={106}
                        labels={timeLabels}
                        zoomTooltip={tUi(lang, 'stats_chart_zoom_hint')}
                        lines={[activeMetric]}
                        focusedId={activeMetric.id}
                        footerRight={chartFooterRight}
                      />
                    </div>

                    {tbTotalMs > 0 && (
                      <div className="relative flex flex-col gap-1">
                        <div className="w-full h-1.5 rounded-full bg-white/[0.08] overflow-hidden flex gap-px">
                          {ttftPct > 0 && (
                            <div
                              style={{ width: `${ttftPct}%` }}
                              className="h-full bg-violet-400/80 first:rounded-l-full last:rounded-r-full"
                              title={`${tUi(lang, 'stats_time_ttft')} ${ttftPct}% (${fmtDurCompact(tb?.ttftMs ?? 0)})`}
                            />
                          )}
                          {streamPct > 0 && (
                            <div
                              style={{ width: `${streamPct}%` }}
                              className="h-full bg-sky-400/80 first:rounded-l-full last:rounded-r-full"
                              title={`${tUi(lang, 'stats_time_stream')} ${streamPct}% (${fmtDurCompact(tb?.streamingMs ?? 0)})`}
                            />
                          )}
                          {toolPct > 0 && (
                            <div
                              style={{ width: `${toolPct}%` }}
                              className="h-full bg-amber-300/80 first:rounded-l-full last:rounded-r-full"
                              title={`${tUi(lang, 'stats_time_tools')} ${toolPct}% (${fmtDurCompact(tb?.toolExecMs ?? 0)})`}
                            />
                          )}
                        </div>
                        <div className="flex items-center justify-between text-[9.5px] tabular-nums text-slate-200/90">
                          <span className="flex items-center gap-1">
                            <span className="w-1.5 h-1.5 rounded-full bg-violet-400" />
                            {tUi(lang, 'stats_time_ttft')} {ttftPct}%
                            <span className="text-slate-400">({fmtDurCompact(tb?.ttftMs ?? 0)})</span>
                          </span>
                          <span className="flex items-center gap-1">
                            <span className="w-1.5 h-1.5 rounded-full bg-sky-400" />
                            {tUi(lang, 'stats_time_stream')} {streamPct}%
                            <span className="text-slate-400">({fmtDurCompact(tb?.streamingMs ?? 0)})</span>
                          </span>
                          <span className="flex items-center gap-1">
                            <span className="w-1.5 h-1.5 rounded-full bg-amber-300" />
                            {tUi(lang, 'stats_time_tools')} {toolPct}%
                            <span className="text-slate-400">({fmtDurCompact(tb?.toolExecMs ?? 0)})</span>
                          </span>
                        </div>
                      </div>
                    )}
                  </div>
                );
              })()}

              {/* 右卡 (6 cols)：3-Tab 胶囊遥测卡 */}
              <div className="md:col-span-6 p-3.5 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between gap-2">
                <div className="flex flex-wrap items-center justify-between pb-1.5 border-b border-gray-100 dark:border-white/5 gap-2">
                  <div className="inline-flex p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.06] max-w-full overflow-x-auto no-scrollbar">
                    <button
                      onClick={() => {
                        rightTabTouchedRef.current = true;
                        setOverviewRightTab('alerts');
                      }}
                      className={`px-2 py-0.5 rounded-md text-[10px] font-semibold flex items-center gap-1 whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                        overviewRightTab === 'alerts'
                          ? 'bg-white dark:bg-zinc-800 text-slate-900 dark:text-white shadow-2xs'
                          : 'text-slate-500 dark:text-zinc-400 hover:text-slate-700 dark:hover:text-zinc-200'
                      }`}
                    >
                      <ShieldCheck className={`w-3 h-3 ${apiErrors.length > 0 ? 'text-rose-500/85' : overviewRightTab === 'alerts' ? 'text-slate-700 dark:text-zinc-200' : 'text-slate-400 dark:text-zinc-500'}`} />
                      <span>{`${tUi(lang, 'stats_alerts_title')} (${totalAlertCount})`}</span>
                    </button>
                    <button
                      onClick={() => {
                        rightTabTouchedRef.current = true;
                        setOverviewRightTab('context');
                      }}
                      className={`px-2 py-0.5 rounded-md text-[10px] font-semibold flex items-center gap-1 whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                        overviewRightTab === 'context'
                          ? 'bg-white dark:bg-zinc-800 text-slate-900 dark:text-white shadow-2xs'
                          : 'text-slate-500 dark:text-zinc-400 hover:text-slate-700 dark:hover:text-zinc-200'
                      }`}
                    >
                      <Layers className={`w-3 h-3 ${overviewRightTab === 'context' ? 'text-slate-700 dark:text-zinc-200' : 'text-slate-400 dark:text-zinc-500'}`} />
                      <span>{tUi(lang, 'stats_context_tab')}</span>
                    </button>
                    <button
                      onClick={() => {
                        rightTabTouchedRef.current = true;
                        setOverviewRightTab('tools');
                      }}
                      className={`px-2 py-0.5 rounded-md text-[10px] font-semibold flex items-center gap-1 whitespace-nowrap shrink-0 transition-all cursor-pointer ${
                        overviewRightTab === 'tools'
                          ? 'bg-white dark:bg-zinc-800 text-slate-900 dark:text-white shadow-2xs'
                          : 'text-slate-500 dark:text-zinc-400 hover:text-slate-700 dark:hover:text-zinc-200'
                      }`}
                    >
                      <Terminal className={`w-3 h-3 ${overviewRightTab === 'tools' ? 'text-slate-700 dark:text-zinc-200' : 'text-slate-400 dark:text-zinc-500'}`} />
                      <span>{tUi(lang, 'stats_tool_matrix')}</span>
                    </button>
                  </div>

                  <div className="flex items-center gap-1.5 text-[9px] text-gray-400 font-mono shrink-0">
                    {overviewRightTab === 'tools' && (
                      <>
                        {poolTotalTok > 0 && (poolSplit?.claudeTokens ?? 0) > 0 && (
                          <span
                            title={`Gemini ${fmtTok(poolSplit?.geminiTokens ?? 0)} · Claude ${fmtTok(poolSplit?.claudeTokens ?? 0)}`}
                            className="hidden xl:inline-flex px-1.5 py-0.5 rounded bg-gray-100 dark:bg-white/[0.06] text-gray-600 dark:text-zinc-300"
                          >
                            G {geminiPoolPct}% · C {claudePoolPct}%
                          </span>
                        )}
                        <span>{totalToolCalls.toLocaleString()} calls</span>
                      </>
                    )}
                    {overviewRightTab === 'context' && (
                      <span>
                        {(reportData.checkpointCount ?? 0) > 0
                          ? tUi(lang, 'stats_compactions_count', { count: reportData.checkpointCount ?? 0 })
                          : `${sessionContexts.length} ${tUi(lang, 'stats_unit_sessions')}`}
                      </span>
                    )}
                    {overviewRightTab === 'alerts' && apiErrors.length > 0 && (
                      <span className="px-1.5 py-0.5 rounded bg-rose-500/12 text-rose-600 dark:text-rose-400 font-semibold">
                        {apiErrors.length} API
                      </span>
                    )}
                  </div>
                </div>

                {overviewRightTab === 'tools' ? (
                  <div className="flex-1 grid grid-cols-2 gap-x-4 gap-y-2 content-center">
                    {reportData.toolMetrics.slice(0, 6).map((t, idx) => {
                      const filled = Math.max(1, Math.round((t.sharePct / Math.max(reportData.toolMetrics[0]?.sharePct || 1, 1)) * 8));
                      const segColors = [
                        'bg-blue-500/80 dark:bg-blue-400/85',
                        'bg-blue-500/60 dark:bg-blue-400/65',
                        'bg-indigo-400/75 dark:bg-indigo-400/70',
                        'bg-sky-400/75 dark:bg-sky-400/70',
                        'bg-slate-400/70 dark:bg-zinc-400/60',
                        'bg-slate-400/50 dark:bg-zinc-500/50',
                      ];
                      return (
                        <div key={t.toolName} className="flex flex-col gap-1">
                          <div className="flex items-center justify-between text-[10px] font-mono gap-1">
                            <span className="font-semibold text-slate-700 dark:text-zinc-200 truncate">{t.toolName}</span>
                            <span className="text-slate-500 dark:text-zinc-400 shrink-0 flex items-center gap-1">
                              <span>{t.callCount}</span>
                              {t.errorCount > 0 && (
                                <span
                                  title={`${t.errorCount} ${tUi(lang, 'errors')}`}
                                  className="px-1 py-0 rounded bg-rose-500/10 text-rose-600/85 dark:text-rose-400/85 text-[8.5px] font-medium"
                                >
                                  {t.errorCount}!
                                </span>
                              )}
                            </span>
                          </div>
                          <div className="grid grid-cols-8 gap-0.5">
                            {Array.from({ length: 8 }, (_, bIdx) => (
                              <div
                                key={bIdx}
                                className={`h-2 rounded-xs ${
                                  bIdx < filled ? segColors[idx % segColors.length] : 'bg-gray-100 dark:bg-white/[0.06]'
                                }`}
                              />
                            ))}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                ) : overviewRightTab === 'context' ? (
                  <div className="flex-1 flex flex-col justify-center gap-2">
                    {sessionContexts.slice(0, 4).map((sc) => {
                      const pct = Math.min(100, Math.max(0, sc.usagePct));
                      const barColor =
                        pct >= 80 ? 'bg-rose-500' : pct >= 60 ? 'bg-amber-500' : 'bg-indigo-500';
                      const textColor =
                        pct >= 80
                          ? 'text-rose-600 dark:text-rose-400'
                          : pct >= 60
                          ? 'text-amber-600 dark:text-amber-400'
                          : 'text-indigo-600 dark:text-indigo-400';
                      return (
                        <button
                          key={sc.sessionId}
                          onClick={() => {
                            setWorkspaceFilter('all');
                            setSearchQuery(sc.sessionId);
                            setLedgerMode('requests');
                            setActiveView('ledger');
                          }}
                          className="w-full text-left flex flex-col gap-1 px-2 py-1 rounded-lg hover:bg-gray-50 dark:hover:bg-white/[0.03] transition-colors cursor-pointer"
                          title={`${sc.title} · ${sc.model} · ${sc.lastActiveTime}`}
                        >
                          <div className="flex items-center justify-between gap-2 text-[10px] font-mono">
                            <div className="flex items-center gap-1.5 min-w-0">
                              {sc.isRunning && (
                                <span className="w-1.5 h-1.5 rounded-full bg-emerald-500 shrink-0" />
                              )}
                              <span className="px-1 py-0 rounded bg-gray-100 dark:bg-white/[0.07] text-gray-500 dark:text-zinc-400 text-[8.5px] shrink-0">
                                {sc.workspace}
                              </span>
                              <span className="font-semibold text-gray-800 dark:text-zinc-200 truncate">
                                {sc.title}
                              </span>
                            </div>
                            <div className="flex items-center gap-1.5 shrink-0">
                              {sc.checkpointCount > 0 && (
                                <span
                                  title={tUi(lang, 'stats_compactions_count', { count: sc.checkpointCount })}
                                  className="text-[8.5px] text-purple-500 dark:text-purple-400"
                                >
                                  ↻{sc.checkpointCount}
                                </span>
                              )}
                              <span className="text-gray-400">
                                {fmtTok(sc.usedTokens)}/{fmtTok(sc.budgetTokens)}
                              </span>
                              <span className={`font-bold ${textColor}`}>{pct.toFixed(0)}%</span>
                            </div>
                          </div>
                          <div className="w-full h-1 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden">
                            <div
                              style={{ width: `${Math.max(2, pct)}%` }}
                              className={`h-full rounded-full ${barColor}`}
                            />
                          </div>
                        </button>
                      );
                    })}
                    {sessionContexts.length === 0 && (
                      <div className="py-6 text-center text-[10.5px] text-gray-400 dark:text-zinc-500 font-medium">
                        {tUi(lang, 'stats_no_context_data')}
                      </div>
                    )}
                  </div>
                ) : (
                  <div className="flex-1 flex flex-col justify-center gap-1.5">
                    {apiErrors.slice(0, 4).map((e, idx) => (
                      <button
                        key={`${e.conversationId}-${e.timestamp}-${idx}`}
                        onClick={() => {
                          setWorkspaceFilter('all');
                          setSearchQuery(e.conversationId);
                          setLedgerMode('requests');
                          setActiveView('ledger');
                        }}
                        title={e.message}
                        className="w-full text-left px-2.5 py-1.5 rounded-xl bg-rose-50/70 dark:bg-rose-500/[0.07] border border-rose-200/60 dark:border-rose-500/20 flex items-center justify-between gap-2 text-[10px] font-mono cursor-pointer"
                      >
                        <div className="flex items-center gap-1.5 min-w-0">
                          <span className="px-1.5 py-0 rounded bg-rose-500/15 text-rose-600 dark:text-rose-400 font-bold text-[8.5px] shrink-0">
                            {e.code}
                          </span>
                          <span className="truncate font-semibold text-gray-800 dark:text-zinc-200">
                            {e.workspaceName} · {e.model}
                          </span>
                        </div>
                        <div className="flex items-center gap-2 shrink-0 text-[9px]">
                          <span className="text-rose-500/80 dark:text-rose-400/80 max-w-[110px] truncate hidden sm:inline">
                            {e.message}
                          </span>
                          <span className="text-gray-400">
                            {e.timeStr.includes(' ') ? e.timeStr.split(' ')[1] : e.timeStr}
                          </span>
                        </div>
                      </button>
                    ))}
                    {alertRecords.slice(0, Math.max(0, 4 - Math.min(4, apiErrors.length))).map((r) => {
                      const totalIn = r.inputTokens + r.cachedTokens;
                      const cPct = totalIn > 0 ? Math.round((r.cachedTokens / totalIn) * 100) : 0;
                      return (
                        <button
                          key={r.id}
                          onClick={() => {
                            setSelectedRecord(r);
                            setLedgerMode('requests');
                            setActiveView('ledger');
                          }}
                          className="w-full text-left px-2.5 py-1.5 rounded-xl bg-amber-50/70 dark:bg-amber-500/[0.06] border border-amber-200/60 dark:border-amber-500/20 flex items-center justify-between gap-2 text-[10px] font-mono cursor-pointer"
                        >
                          <span className="truncate font-semibold text-gray-800 dark:text-zinc-200">
                            {r.workspace} · {r.requestedModel}
                          </span>
                          <div className="flex items-center gap-2 shrink-0">
                            <span className="text-amber-600 dark:text-amber-400 font-bold">{cPct}% {tUi(lang, 'stats_cache')}</span>
                            <span className="text-sky-600 dark:text-sky-400">
                              {r.tokensPerSecond > 0 ? `${r.tokensPerSecond.toFixed(0)} t/s` : '-'}
                            </span>
                          </div>
                        </button>
                      );
                    })}
                    {totalAlertCount === 0 && (
                      <div className="py-6 text-center text-[10.5px] text-emerald-600 dark:text-emerald-400 font-medium">
                        {tUi(lang, 'stats_all_healthy')}
                      </div>
                    )}
                  </div>
                )}
              </div>
            </div>

            {/* 第三层：工程消耗排行 + 模型性能排行 */}
            <div className="grid grid-cols-1 md:grid-cols-12 gap-3.5 items-stretch">
              <div className="md:col-span-6 p-3.5 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col gap-2">
                <div className="flex items-center justify-between pb-1.5 border-b border-gray-100 dark:border-white/5">
                  <span className="text-[11px] font-semibold text-slate-900 dark:text-zinc-100 flex items-center gap-1.5">
                    <FolderGit2 className="w-3.5 h-3.5 text-slate-400 dark:text-zinc-500" />
                    <span>{tUi(lang, 'stats_top_workspaces')}</span>
                  </span>
                  <button onClick={() => setActiveView('project')} className="text-[9.5px] text-slate-500 dark:text-zinc-400 hover:text-blue-600 dark:hover:text-blue-400 transition-colors cursor-pointer">
                    {tUi(lang, 'stats_all_arrow')}
                  </button>
                </div>
                <div className="flex flex-col gap-1.5">
                  {reportData.byProject.slice(0, 4).map((p, idx) => {
                    const pct = reportData.totalTokens > 0 ? (p.totalTokens / reportData.totalTokens) * 100 : 0;
                    return (
                      <button
                        key={p.workspaceName}
                        onClick={() => {
                          setSelectedProjectName(p.workspaceName);
                          setActiveView('project');
                        }}
                        className="flex flex-col gap-1 text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] px-2 py-1 rounded-lg transition-colors cursor-pointer"
                      >
                        <div className="flex items-center justify-between text-[10.5px]">
                          <span className="flex items-center gap-1.5 min-w-0">
                            <span className="w-4 h-4 rounded-full bg-slate-100 dark:bg-white/[0.07] text-slate-600 dark:text-zinc-300 text-[9px] font-semibold flex items-center justify-center shrink-0">
                              {idx + 1}
                            </span>
                            <span className="font-semibold text-slate-800 dark:text-zinc-200 truncate">{p.workspaceName}</span>
                          </span>
                          <span className="tabular-nums shrink-0 flex items-center gap-1.5 text-[10.5px]">
                            {p.estimatedCostUsd >= 0.1 && (
                              <span className="text-[10px] font-normal text-slate-500 dark:text-zinc-400">
                                ≈ {fmtUsd(p.estimatedCostUsd)}
                              </span>
                            )}
                            <span className="font-semibold text-slate-900 dark:text-zinc-50">
                              {fmtTok(p.totalTokens)} <span className="text-slate-500 dark:text-zinc-400 font-normal">({pct.toFixed(0)}%)</span>
                            </span>
                          </span>
                        </div>
                        <div className="w-full h-1 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden">
                          <div style={{ width: `${Math.max(4, pct)}%` }} className="h-full rounded-full bg-gradient-to-r from-blue-500/80 to-indigo-400/75" />
                        </div>
                      </button>
                    );
                  })}
                </div>
              </div>

              <div className="md:col-span-6 p-3.5 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col gap-2">
                <div className="flex items-center justify-between pb-1.5 border-b border-gray-100 dark:border-white/5">
                  <span className="text-[11px] font-semibold text-slate-900 dark:text-zinc-100 flex items-center gap-1.5">
                    <Cpu className="w-3.5 h-3.5 text-slate-400 dark:text-zinc-500" />
                    <span>{tUi(lang, 'stats_top_models')}</span>
                  </span>
                  <button onClick={() => setActiveView('model')} className="text-[9.5px] text-slate-500 dark:text-zinc-400 hover:text-blue-600 dark:hover:text-blue-400 transition-colors cursor-pointer">
                    {tUi(lang, 'stats_compare_arrow')}
                  </button>
                </div>
                <div className="flex flex-col gap-1.5">
                  {reportData.byModel.slice(0, 4).map((m, idx) => (
                    <button
                      key={m.requestedModel}
                      onClick={() => {
                        setSelectedModelFilter(m.requestedModel);
                        setActiveView('model');
                      }}
                      className="flex items-center justify-between gap-2 text-left hover:bg-gray-50 dark:hover:bg-white/[0.03] px-2 py-1.5 rounded-lg transition-colors cursor-pointer"
                    >
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="w-4 h-4 rounded-full bg-slate-100 dark:bg-white/[0.07] text-slate-600 dark:text-zinc-300 text-[9px] font-semibold flex items-center justify-center shrink-0">
                          {idx + 1}
                        </span>
                        <span className="text-[10.5px] font-semibold font-mono text-slate-800 dark:text-zinc-200 truncate">
                          {m.requestedModel}
                        </span>
                      </div>
                      <div
                        className="flex items-center gap-2 tabular-nums text-[10px] shrink-0"
                        title={`${m.physicalModel} · ${fmtTok(m.totalTokens)} · ${m.totalRequests} reqs`}
                      >
                        <span className="px-1.5 py-0.5 rounded bg-emerald-500/[0.10] text-emerald-700 dark:text-emerald-400 font-medium">
                          {m.cacheHitRate.toFixed(0)}%
                        </span>
                        {(m.avgTtftMs || 0) > 0 && (
                          <span className="text-slate-500 dark:text-zinc-400 w-10 text-right">
                            {((m.avgTtftMs || 0) / 1000).toFixed(1)}s
                          </span>
                        )}
                        <span className="text-slate-700 dark:text-zinc-200 w-12 text-right font-medium">
                          {(m.avgTps || 0) > 0 ? `${(m.avgTps || 0).toFixed(0)} t/s` : '-'}
                        </span>
                        <span className="font-semibold text-slate-900 dark:text-zinc-50 w-9 text-right">
                          {m.sharePercentage.toFixed(0)}%
                        </span>
                      </div>
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>
        );
      })()}

      {/* ============================================================== */}
      {/* 视角 2：运维与配额账本                                            */}
      {/* ============================================================== */}
      {activeView === 'ops' && (
        <OpsAnalyticsView lang={lang} opsReport={opsReport} isLoading={isLoading} />
      )}

      {/* ============================================================== */}
      {/* 视角 3：模型性能对比                                              */}
      {/* ============================================================== */}
      {activeView === 'model' && (
        <ModelAnalyticsView
          lang={lang}
          reportData={reportData}
          selectedModelFilter={selectedModelFilter}
          onSelectModel={setSelectedModelFilter}
          onSelectProject={(ws) => {
            setSelectedProjectName(ws);
            setActiveView('project');
          }}
          onSelectRecord={setSelectedRecord}
          onOpenLedger={(search) => {
            setWorkspaceFilter('all');
            setSearchQuery(search);
            setLedgerMode('requests');
            setActiveView('ledger');
          }}
          fmtTok={fmtTok}
        />
      )}

      {/* ============================================================== */}
      {/* 视角 4：项目工程分析                                              */}
      {/* ============================================================== */}
      {activeView === 'project' && (
        <ProjectAnalyticsView
          lang={lang}
          reportData={reportData}
          selectableProjects={selectableProjects}
          currentProject={currentProject}
          selectedProjectName={selectedProjectName}
          onSelectProject={setSelectedProjectName}
          isSingleDay={rangeBounds.isSingleDay}
          rangeBounds={{ startTsMs: rangeBounds.startTsMs, endTsMs: rangeBounds.endTsMs }}
          onSelectModel={(model) => {
            setSelectedModelFilter(model);
            setActiveView('model');
          }}
          onSelectRecord={setSelectedRecord}
          onOpenLedgerForWorkspace={(workspace, search) => {
            setWorkspaceFilter(workspace || 'all');
            setSearchQuery(search || '');
            setLedgerMode('requests');
            setActiveView('ledger');
          }}
          fmtTok={fmtTok}
          fmtUsd={fmtUsd}
          fmtDurCompact={fmtDurCompact}
        />
      )}

      {/* ============================================================== */}
      {/* 视角 5：会话流水 & 本地用量收编                                    */}
      {/* ============================================================== */}
      {activeView === 'ledger' && (() => {
        const isLocalMode = ledgerMode === 'local';
        const displayRecords = filteredRecords.filter((r) => {
          if (ledgerCacheFilter === 'miss') {
            const totalIn = r.inputTokens + r.cachedTokens;
            const cPct = totalIn > 0 ? (r.cachedTokens / totalIn) * 100 : 0;
            return cPct < 50;
          }
          return true;
        });
        const sumTokens = displayRecords.reduce((acc, r) => acc + r.inputTokens + r.cachedTokens + r.outputTokens, 0);
        const sumCached = displayRecords.reduce((acc, r) => acc + r.cachedTokens, 0);
        const sumIn = displayRecords.reduce((acc, r) => acc + r.inputTokens + r.cachedTokens, 0);
        const filteredCachePct = sumIn > 0 ? (sumCached / sumIn) * 100 : 0;

        const fmtRowTime = (t: string) => {
          if (rangeBounds.isSingleDay) {
            return t.includes(' ') ? t.split(' ')[1] : t;
          }
          if (t.length >= 16 && t.includes('-')) {
            return t.slice(5, 16);
          }
          return t;
        };

        const sessionGroups = (() => {
          if (ledgerMode !== 'sessions') return [];
          const map = new Map<
            string,
            {
              sessionKey: string;
              sessionTitle: string;
              workspace: string;
              primaryModel: string;
              latestTime: string;
              inputTokens: number;
              cachedTokens: number;
              outputTokens: number;
              thinkingTokens: number;
              measuredOut: number;
              measuredDurMs: number;
              tpsSum: number;
              tpsCnt: number;
              records: RequestRecord[];
            }
          >();
          for (const r of displayRecords) {
            const key = r.sessionId || r.id;
            let g = map.get(key);
            if (!g) {
              g = {
                sessionKey: key,
                sessionTitle: r.sessionTitle || `#${key.slice(0, 8)}`,
                workspace: r.workspace,
                primaryModel: r.requestedModel,
                latestTime: r.time,
                inputTokens: 0,
                cachedTokens: 0,
                outputTokens: 0,
                thinkingTokens: 0,
                measuredOut: 0,
                measuredDurMs: 0,
                tpsSum: 0,
                tpsCnt: 0,
                records: [],
              };
              map.set(key, g);
            }
            if (!g.sessionTitle && r.sessionTitle) g.sessionTitle = r.sessionTitle;
            g.inputTokens += r.inputTokens;
            g.cachedTokens += r.cachedTokens;
            g.outputTokens += r.outputTokens;
            g.thinkingTokens += r.thinkingTokens ?? 0;
            if (r.durationMs > 0 && r.outputTokens > 0) {
              g.measuredOut += r.outputTokens;
              g.measuredDurMs += r.durationMs;
            }
            if (r.tokensPerSecond > 0) {
              g.tpsSum += r.tokensPerSecond;
              g.tpsCnt += 1;
            }
            g.records.push(r);
          }
          return Array.from(map.values());
        })();

        const pageSize = ledgerMode === 'requests' ? 50 : 25;
        const totalItems = ledgerMode === 'requests' ? displayRecords.length : sessionGroups.length;
        const totalPages = Math.max(1, Math.ceil(totalItems / pageSize));
        const safePage = Math.min(ledgerPage, totalPages);
        const pagedRequests =
          ledgerMode === 'requests' ? displayRecords.slice((safePage - 1) * pageSize, safePage * pageSize) : [];
        const pagedSessions =
          ledgerMode === 'sessions' ? sessionGroups.slice((safePage - 1) * pageSize, safePage * pageSize) : [];

        const renderRequestRow = (r: RequestRecord, isNested = false) => {
          const totalIn = r.inputTokens + r.cachedTokens;
          const cachePct = totalIn > 0 ? (r.cachedTokens / totalIn) * 100 : 0;
          const timeText = fmtRowTime(r.time);
          const ttftSec =
            r.ttftMs > 0 ? `${(r.ttftMs / 1000).toFixed(1)}s` : r.durationMs > 0 ? `${(r.durationMs / 1000).toFixed(1)}s` : '-';
          const timingTooltip =
            r.ttftMs > 0 || r.durationMs > 0
              ? [
                  r.ttftMs > 0 ? `TTFT ${(r.ttftMs / 1000).toFixed(2)}s` : null,
                  (r.streamingDurationMs ?? 0) > 0
                    ? `${tUi(lang, 'stats_detail_streaming')} ${((r.streamingDurationMs ?? 0) / 1000).toFixed(2)}s`
                    : null,
                  r.durationMs > 0 ? `${tUi(lang, 'stats_detail_total_dur')} ${(r.durationMs / 1000).toFixed(2)}s` : null,
                ]
                  .filter(Boolean)
                  .join(' · ')
              : undefined;
          return (
            <div
              key={r.id}
              onClick={() => setSelectedRecord(r)}
              className={`grid grid-cols-12 gap-2 px-4 py-2.5 items-center hover:bg-blue-50/40 dark:hover:bg-blue-500/[0.06] transition-colors cursor-pointer text-[10.5px] font-mono ${
                isNested ? 'bg-gray-50/55 dark:bg-white/[0.015] pl-7 border-l-2 border-blue-500/40' : ''
              }`}
            >
              <div className="col-span-1 text-gray-500 dark:text-zinc-400 truncate text-[9.5px]" title={r.time}>
                {timeText}
              </div>
              <div className="col-span-2 min-w-0 flex items-center gap-1.5">
                <span className="px-1.5 py-0.5 rounded-md bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 text-[9.5px] font-semibold truncate max-w-[84px]">
                  {r.workspace}
                </span>
                <span className="text-[9.5px] text-gray-400 truncate">
                  {r.sessionTitle || `#${r.id.slice(0, 6)}`}
                </span>
              </div>
              <div className="col-span-2 min-w-0 flex items-center gap-1.5">
                <span className="w-1.5 h-1.5 rounded-full bg-blue-500 shrink-0" />
                <span className="font-semibold text-gray-800 dark:text-zinc-200 truncate text-[10px]">
                  {r.requestedModel}
                </span>
              </div>
              <div className="col-span-1 text-right font-bold text-gray-800 dark:text-zinc-200">
                {fmtTok(totalIn)}
              </div>
              <div className="col-span-1 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                {r.cachedTokens > 0 ? fmtTok(r.cachedTokens) : '0'}
              </div>
              <div className="col-span-1 text-right text-gray-600 dark:text-zinc-300">
                {fmtTok(r.inputTokens)}
              </div>
              <div className="col-span-1 text-right flex flex-col items-end leading-tight">
                <span className="font-semibold text-gray-800 dark:text-zinc-200">{r.outputTokens.toLocaleString()}</span>
                {(r.thinkingTokens ?? 0) > 0 && (
                  <span className="text-[8.5px] px-1 rounded bg-purple-500/10 text-purple-600 dark:text-purple-400">
                    {tUi(lang, 'stats_think_short')} {fmtTok(r.thinkingTokens ?? 0)}
                  </span>
                )}
              </div>
              <div className="col-span-1 text-right flex flex-col items-end leading-tight" title={timingTooltip}>
                <span className="font-semibold text-gray-700 dark:text-zinc-300">{ttftSec}</span>
                <span className="text-[8.5px] text-sky-600 dark:text-sky-400">
                  {r.tokensPerSecond > 0 ? `${r.tokensPerSecond.toFixed(1)} tok/s` : '-'}
                </span>
              </div>
              <div className="col-span-2 flex items-center justify-end gap-2">
                <div className="w-10 h-1.5 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden hidden sm:block">
                  <div
                    style={{ width: `${Math.min(100, cachePct)}%` }}
                    className={`h-full rounded-full ${
                      cachePct >= 80 ? 'bg-emerald-500' : cachePct >= 40 ? 'bg-amber-400' : 'bg-rose-400'
                    }`}
                  />
                </div>
                <span className="text-[10px] font-bold text-gray-700 dark:text-zinc-300 w-10 text-right">
                  {cachePct.toFixed(1)}%
                </span>
                <span
                  className={`px-1.5 py-0.5 rounded text-[8.5px] font-sans font-semibold shrink-0 ${
                    cachePct >= 80
                      ? 'bg-emerald-500/10 text-emerald-600 dark:text-emerald-400'
                      : cachePct > 0
                      ? 'bg-amber-500/10 text-amber-600 dark:text-amber-400'
                      : 'bg-gray-100 dark:bg-white/[0.06] text-gray-400'
                  }`}
                >
                  {cachePct >= 80 ? tUi(lang, 'stats_cache_high') : cachePct > 0 ? tUi(lang, 'stats_cache_low') : tUi(lang, 'stats_cache_cold')}
                </span>
              </div>
            </div>
          );
        };

        return (
          <div className="flex flex-col gap-3 animate-in fade-in-30 duration-200">
            {/* 模式与筛选栏 */}
            <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-xl p-2 px-3 shadow-2xs flex flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-2 flex-wrap">
                <div className="inline-flex items-center p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.05] border border-gray-200/50 dark:border-white/[0.04]">
                  <button
                    onClick={() => setLedgerMode('requests')}
                    className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                      ledgerMode === 'requests'
                        ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 shadow-2xs dark:ring-1 dark:ring-white/[0.08]'
                        : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                    }`}
                  >
                    {tUi(lang, 'stats_ledger_mode_requests')}
                  </button>
                  <button
                    onClick={() => setLedgerMode('sessions')}
                    className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                      ledgerMode === 'sessions'
                        ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 shadow-2xs dark:ring-1 dark:ring-white/[0.08]'
                        : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                    }`}
                  >
                    {tUi(lang, 'stats_ledger_mode_sessions')}
                  </button>
                  {isTauri() && (
                    <button
                      onClick={() => setLedgerMode('local')}
                      className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all inline-flex items-center gap-1 cursor-pointer ${
                        ledgerMode === 'local'
                          ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 shadow-2xs dark:ring-1 dark:ring-white/[0.08]'
                          : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                      }`}
                    >
                      <Terminal className="w-3 h-3" />
                      <span>{tUi(lang, 'stats_ledger_mode_local')}</span>
                    </button>
                  )}
                </div>

                {!isLocalMode && (
                  <>
                    <div className="relative w-56">
                      <Search className="w-3.5 h-3.5 absolute left-2.5 top-1/2 -translate-y-1/2 text-gray-400" />
                      <input
                        type="text"
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        placeholder={tUi(lang, 'stats_ledger_search_placeholder')}
                        className="w-full pl-8 pr-6 py-1 text-[11px] rounded-lg bg-gray-100/90 dark:bg-white/[0.05] border border-transparent focus:border-blue-500/50 text-gray-900 dark:text-zinc-100 placeholder-gray-400 outline-none"
                      />
                      {searchQuery && (
                        <button onClick={() => setSearchQuery('')} className="absolute right-2 top-1/2 -translate-y-1/2 text-gray-400">
                          <X className="w-3 h-3" />
                        </button>
                      )}
                    </div>

                    <div className="inline-flex items-center p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.05] border border-gray-200/50 dark:border-white/[0.04]">
                      <button
                        onClick={() => setLedgerCacheFilter('all')}
                        className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                          ledgerCacheFilter === 'all'
                            ? 'bg-white dark:bg-zinc-800 text-gray-900 dark:text-zinc-100 shadow-2xs dark:ring-1 dark:ring-white/[0.08]'
                            : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                        }`}
                      >
                        {tUi(lang, 'stats_ledger_all_status')}
                      </button>
                      <button
                        onClick={() => setLedgerCacheFilter('miss')}
                        className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                          ledgerCacheFilter === 'miss' ? 'bg-amber-500 text-white shadow-2xs' : 'text-gray-500 dark:text-zinc-400 hover:text-amber-600 dark:hover:text-amber-400'
                        }`}
                      >
                        {tUi(lang, 'stats_ledger_cache_miss')}
                      </button>
                    </div>

                    <div className="inline-flex items-center p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.05] border border-gray-200/50 dark:border-white/[0.04]">
                      <button
                        onClick={() => setWorkspaceFilter('all')}
                        className={`px-2 py-0.5 rounded-md text-[10px] font-medium transition-all cursor-pointer ${
                          workspaceFilter === 'all' ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 font-semibold shadow-2xs dark:ring-1 dark:ring-white/[0.08]' : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                        }`}
                      >
                        {tUi(lang, 'stats_ledger_all_workspaces')}
                      </button>
                      {reportData.byProject.slice(0, 4).map((p) => (
                        <button
                          key={p.workspaceName}
                          onClick={() => setWorkspaceFilter(p.workspaceName)}
                          className={`px-2 py-0.5 rounded-md text-[10px] font-medium transition-all cursor-pointer ${
                            workspaceFilter === p.workspaceName ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 font-semibold shadow-2xs dark:ring-1 dark:ring-white/[0.08]' : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                          }`}
                        >
                          {p.workspaceName}
                        </button>
                      ))}
                    </div>
                  </>
                )}
              </div>

              {!isLocalMode && (
                <div className="flex items-center gap-2 text-[9.5px] font-mono">
                  {ledgerMode === 'sessions' && (
                    <span className="px-2 py-0.5 rounded-md bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 font-semibold">
                      {sessionGroups.length} {tUi(lang, 'stats_unit_sessions')}
                    </span>
                  )}
                  <span className="px-2 py-0.5 rounded-md bg-gray-100/80 dark:bg-white/[0.04] text-gray-600 dark:text-zinc-300">
                    {displayRecords.length} {tUi(lang, 'stats_unit_reqs')}
                  </span>
                  <span className="px-2 py-0.5 rounded-md bg-blue-500/10 text-blue-600 dark:text-blue-400 font-semibold">{fmtTok(sumTokens)}</span>
                  <span className="px-2 py-0.5 rounded-md bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 font-semibold">{filteredCachePct.toFixed(1)}% {tUi(lang, 'stats_cache')}</span>
                </div>
              )}
            </div>

            {isLocalMode ? (
              localUsage.kind === 'ready' ? (
                <LocalUsagePanel report={localUsage.report} lang={lang} />
              ) : (
                <p role={localUsage.kind === 'error' ? 'alert' : 'status'} className="px-3 py-2 text-sm text-slate-600 dark:text-zinc-400">
                  {tUi(lang, `local_usage_${localUsage.kind}`)}
                </p>
              )
            ) : (
              <div className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl overflow-hidden shadow-xs">
                <div className="grid grid-cols-12 gap-2 px-4 py-2.5 bg-gray-50/90 dark:bg-[#16171b]/90 border-b border-gray-200/60 dark:border-white/5 text-[10px] font-semibold text-gray-400 dark:text-zinc-500">
                  <div className="col-span-1">{tUi(lang, 'stats_th_time')}</div>
                  <div className="col-span-2">{tUi(lang, 'stats_th_workspace')}</div>
                  <div className="col-span-2">{tUi(lang, 'stats_th_model')}</div>
                  <div className="col-span-1 text-right">{tUi(lang, 'stats_th_context')}</div>
                  <div className="col-span-1 text-right">{tUi(lang, 'stats_th_cached')}</div>
                  <div className="col-span-1 text-right">{tUi(lang, 'stats_th_input')}</div>
                  <div className="col-span-1 text-right">{tUi(lang, 'stats_th_output')}</div>
                  <div className="col-span-1 text-right">{tUi(lang, 'stats_th_speed')}</div>
                  <div className="col-span-2 text-right">{tUi(lang, 'stats_th_cache_hit')}</div>
                </div>
                <div className="divide-y divide-gray-100/90 dark:divide-white/[0.05]">
                  {displayRecords.length === 0 ? (
                    <div className="py-12 text-center text-xs text-gray-400 dark:text-zinc-500">
                      {tUi(lang, 'stats_no_ledger_records')}
                    </div>
                  ) : ledgerMode === 'requests' ? (
                    pagedRequests.map((r) => renderRequestRow(r, false))
                  ) : (
                    pagedSessions.map((g) => {
                      const isExpanded = !!expandedSessions[g.sessionKey];
                      const gTotalIn = g.inputTokens + g.cachedTokens;
                      const gCachePct = gTotalIn > 0 ? (g.cachedTokens / gTotalIn) * 100 : 0;
                      const gAvgTps =
                        g.measuredDurMs > 0 && g.measuredOut > 0
                          ? (g.measuredOut * 1000) / g.measuredDurMs
                          : g.tpsCnt > 0
                          ? g.tpsSum / g.tpsCnt
                          : 0;
                      return (
                        <React.Fragment key={g.sessionKey}>
                          <div
                            onClick={() =>
                              setExpandedSessions((prev) => ({
                                ...prev,
                                [g.sessionKey]: !prev[g.sessionKey],
                              }))
                            }
                            className="grid grid-cols-12 gap-2 px-4 py-2.5 items-center hover:bg-indigo-50/40 dark:hover:bg-indigo-500/[0.06] transition-colors cursor-pointer text-[10.5px] font-mono"
                          >
                            <div className="col-span-1 text-gray-500 dark:text-zinc-400 truncate text-[9.5px] flex items-center gap-1" title={g.latestTime}>
                              {isExpanded ? (
                                <ChevronDown className="w-3 h-3 text-blue-500 shrink-0" />
                              ) : (
                                <ChevronRight className="w-3 h-3 text-gray-400 shrink-0" />
                              )}
                              <span className="truncate">{fmtRowTime(g.latestTime)}</span>
                            </div>
                            <div className="col-span-2 min-w-0 flex items-center gap-1.5">
                              <span className="px-1.5 py-0.5 rounded-md bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 text-[9.5px] font-semibold truncate max-w-[76px]">
                                {g.workspace}
                              </span>
                              <span className="text-[10px] font-sans font-semibold text-gray-800 dark:text-zinc-200 truncate">
                                {g.sessionTitle}
                              </span>
                              <span className="px-1 py-0 rounded bg-blue-500/10 text-blue-600 dark:text-blue-400 text-[8.5px] font-bold shrink-0">
                                {g.records.length}
                              </span>
                            </div>
                            <div className="col-span-2 min-w-0 flex items-center gap-1.5">
                              <span className="w-1.5 h-1.5 rounded-full bg-purple-500 shrink-0" />
                              <span className="font-semibold text-gray-800 dark:text-zinc-200 truncate text-[10px]">
                                {g.primaryModel}
                              </span>
                            </div>
                            <div className="col-span-1 text-right font-bold text-gray-800 dark:text-zinc-200">
                              {fmtTok(gTotalIn)}
                            </div>
                            <div className="col-span-1 text-right font-semibold text-emerald-600 dark:text-emerald-400">
                              {g.cachedTokens > 0 ? fmtTok(g.cachedTokens) : '0'}
                            </div>
                            <div className="col-span-1 text-right text-gray-600 dark:text-zinc-300">
                              {fmtTok(g.inputTokens)}
                            </div>
                            <div className="col-span-1 text-right flex flex-col items-end leading-tight">
                              <span className="font-semibold text-gray-800 dark:text-zinc-200">{fmtTok(g.outputTokens)}</span>
                              {g.thinkingTokens > 0 && (
                                <span className="text-[8.5px] px-1 rounded bg-purple-500/10 text-purple-600 dark:text-purple-400">
                                  {tUi(lang, 'stats_think_short')} {fmtTok(g.thinkingTokens)}
                                </span>
                              )}
                            </div>
                            <div className="col-span-1 text-right flex flex-col items-end leading-tight">
                              <span className="text-[9.5px] text-gray-500">{g.records.length} {tUi(lang, 'stats_unit_steps')}</span>
                              <span className="text-[8.5px] text-sky-600 dark:text-sky-400">
                                {gAvgTps > 0 ? `${gAvgTps.toFixed(1)} tok/s` : '-'}
                              </span>
                            </div>
                            <div className="col-span-2 flex items-center justify-end gap-2">
                              <div className="w-10 h-1.5 rounded-full bg-gray-100 dark:bg-white/[0.06] overflow-hidden hidden sm:block">
                                <div
                                  style={{ width: `${Math.min(100, gCachePct)}%` }}
                                  className={`h-full rounded-full ${
                                    gCachePct >= 80 ? 'bg-emerald-500' : gCachePct >= 40 ? 'bg-amber-400' : 'bg-rose-400'
                                  }`}
                                />
                              </div>
                              <span className="text-[10px] font-bold text-gray-700 dark:text-zinc-300 w-10 text-right">
                                {gCachePct.toFixed(1)}%
                              </span>
                            </div>
                          </div>
                          {isExpanded && g.records.map((r) => renderRequestRow(r, true))}
                        </React.Fragment>
                      );
                    })
                  )}
                </div>

                {totalPages > 1 && (
                  <div className="px-4 py-2.5 bg-gray-50/80 dark:bg-[#16171b]/80 border-t border-gray-200/60 dark:border-white/5 flex items-center justify-between text-[10.5px]">
                    <span className="text-gray-500 dark:text-zinc-400 font-mono">
                      {tUi(lang, 'stats_pagination_summary', {
                        start: (safePage - 1) * pageSize + 1,
                        end: Math.min(safePage * pageSize, totalItems),
                        total: totalItems,
                        unit: tUi(lang, ledgerMode === 'requests' ? 'stats_unit_reqs_full' : 'stats_unit_sessions_full'),
                      })}
                    </span>
                    <div className="flex items-center gap-1.5 font-mono">
                      <button
                        onClick={() => setLedgerPage(1)}
                        disabled={safePage <= 1}
                        className="px-2 py-0.5 rounded-md border border-gray-200/80 dark:border-white/10 disabled:opacity-40 hover:bg-white dark:hover:bg-white/10 text-gray-700 dark:text-zinc-300 transition-colors cursor-pointer"
                      >
                        1
                      </button>
                      <button
                        onClick={() => setLedgerPage((p) => Math.max(1, p - 1))}
                        disabled={safePage <= 1}
                        className="px-2 py-0.5 rounded-md border border-gray-200/80 dark:border-white/10 disabled:opacity-40 hover:bg-white dark:hover:bg-white/10 text-gray-700 dark:text-zinc-300 flex items-center gap-0.5 transition-colors cursor-pointer"
                      >
                        <ChevronLeft className="w-3 h-3" />
                        <span>{tUi(lang, 'stats_prev_page')}</span>
                      </button>
                      <span className="px-2.5 py-0.5 rounded-md bg-blue-500/10 text-blue-600 dark:text-blue-400 font-bold">
                        {safePage} / {totalPages}
                      </span>
                      <button
                        onClick={() => setLedgerPage((p) => Math.min(totalPages, p + 1))}
                        disabled={safePage >= totalPages}
                        className="px-2 py-0.5 rounded-md border border-gray-200/80 dark:border-white/10 disabled:opacity-40 hover:bg-white dark:hover:bg-white/10 text-gray-700 dark:text-zinc-300 flex items-center gap-0.5 transition-colors cursor-pointer"
                      >
                        <span>{tUi(lang, 'stats_next_page')}</span>
                        <ChevronRight className="w-3 h-3" />
                      </button>
                      <button
                        onClick={() => setLedgerPage(totalPages)}
                        disabled={safePage >= totalPages}
                        className="px-2 py-0.5 rounded-md border border-gray-200/80 dark:border-white/10 disabled:opacity-40 hover:bg-white dark:hover:bg-white/10 text-gray-700 dark:text-zinc-300 transition-colors cursor-pointer"
                      >
                        {totalPages}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}

            {selectedRecord && (() => {
              const thinkTok = Math.min(selectedRecord.thinkingTokens ?? 0, selectedRecord.outputTokens);
              const visibleOutTok = Math.max(0, selectedRecord.outputTokens - thinkTok);
              const totalTok = selectedRecord.inputTokens + selectedRecord.cachedTokens + selectedRecord.outputTokens;
              const pct = (v: number) => (totalTok > 0 && v > 0 ? Math.max(2, (v / totalTok) * 100) : 0);
              const hasTiming = selectedRecord.ttftMs > 0 || selectedRecord.durationMs > 0 || selectedRecord.tokensPerSecond > 0;
              const ctxBudget = selectedRecord.contextBudgetTokens ?? 0;
              const ctxUsed = selectedRecord.contextUsedTokens ?? 0;
              const ctxPct = ctxBudget > 0 ? Math.min(100, (ctxUsed / ctxBudget) * 100) : 0;
              return (
                <div className="fixed inset-0 z-50 bg-black/45 backdrop-blur-xs flex items-center justify-center p-4" onClick={() => setSelectedRecord(null)}>
                  <div className="w-full max-w-md bg-white/95 dark:bg-[#16171b]/95 backdrop-blur-2xl border border-gray-200/80 dark:border-white/10 rounded-2xl shadow-2xl p-4 flex flex-col gap-3 animate-in zoom-in-95 duration-150" onClick={(e) => e.stopPropagation()}>
                    <div className="flex items-center justify-between pb-2 border-b border-gray-200/60 dark:border-white/10">
                      <div className="min-w-0">
                        <div className="text-xs font-bold text-gray-900 dark:text-zinc-100 truncate">
                          {selectedRecord.sessionTitle || selectedRecord.workspace}
                        </div>
                        <div className="text-[9.5px] text-gray-400 font-mono">{selectedRecord.id} · {selectedRecord.time}</div>
                      </div>
                      <button onClick={() => setSelectedRecord(null)} className="p-1 rounded-lg hover:bg-gray-100 dark:hover:bg-white/10 text-gray-400"><X className="w-4 h-4" /></button>
                    </div>
                    <div className="p-3 rounded-xl bg-gray-50/80 dark:bg-white/[0.03] border border-gray-100 dark:border-white/5 flex flex-col gap-1.5 text-[10.5px]">
                      <div className="flex items-center justify-between"><span className="text-gray-400">Session ID</span><span className="font-mono text-gray-700 dark:text-zinc-300 truncate max-w-[220px]">{selectedRecord.sessionId}</span></div>
                      <div className="flex items-center justify-between">
                        <span className="text-gray-400">{tUi(lang, 'stats_detail_workspace')}</span>
                        <button onClick={() => { setSelectedProjectName(selectedRecord.workspace); setSelectedRecord(null); setActiveView('project'); }} className="font-mono text-indigo-600 dark:text-indigo-400 font-semibold hover:underline flex items-center gap-0.5 cursor-pointer">
                          <span>{selectedRecord.workspace}</span><ChevronRight className="w-3 h-3" />
                        </button>
                      </div>
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-gray-400 shrink-0">{tUi(lang, 'stats_detail_model')}</span>
                        <span className="font-mono font-bold text-purple-600 dark:text-purple-400 truncate">
                          {selectedRecord.requestedModel}
                          {selectedRecord.physicalModel && selectedRecord.physicalModel !== selectedRecord.requestedModel && (
                            <span className="text-[9px] font-normal text-gray-400 dark:text-zinc-500 ml-1.5">({selectedRecord.physicalModel})</span>
                          )}
                        </span>
                      </div>
                    </div>
                    {hasTiming && (
                      <div className="p-3 rounded-xl bg-gray-50/80 dark:bg-white/[0.03] border border-gray-100 dark:border-white/5 flex flex-col gap-2 text-[10px]">
                        <div className="grid grid-cols-4 gap-2 font-mono text-center">
                          <div className="p-1.5 rounded-lg bg-white/70 dark:bg-white/[0.04]">
                            <div className="text-[8.5px] text-gray-400">TTFT</div>
                            <div className="font-bold text-purple-600 dark:text-purple-400">
                              {selectedRecord.ttftMs > 0 ? `${(selectedRecord.ttftMs / 1000).toFixed(2)}s` : '-'}
                            </div>
                          </div>
                          <div className="p-1.5 rounded-lg bg-white/70 dark:bg-white/[0.04]">
                            <div className="text-[8.5px] text-gray-400">{tUi(lang, 'stats_detail_streaming')}</div>
                            <div className="font-bold text-emerald-600 dark:text-emerald-400">
                              {(selectedRecord.streamingDurationMs ?? 0) > 0 ? `${((selectedRecord.streamingDurationMs ?? 0) / 1000).toFixed(2)}s` : '-'}
                            </div>
                          </div>
                          <div className="p-1.5 rounded-lg bg-white/70 dark:bg-white/[0.04]">
                            <div className="text-[8.5px] text-gray-400">{tUi(lang, 'stats_detail_total_dur')}</div>
                            <div className="font-bold text-gray-800 dark:text-zinc-200">
                              {selectedRecord.durationMs > 0 ? `${(selectedRecord.durationMs / 1000).toFixed(2)}s` : '-'}
                            </div>
                          </div>
                          <div className="p-1.5 rounded-lg bg-white/70 dark:bg-white/[0.04]">
                            <div className="text-[8.5px] text-gray-400">{tUi(lang, 'stats_gen_speed')}</div>
                            <div className="font-bold text-sky-600 dark:text-sky-400">
                              {selectedRecord.tokensPerSecond > 0 ? `${selectedRecord.tokensPerSecond.toFixed(1)} t/s` : '-'}
                            </div>
                          </div>
                        </div>
                        {ctxBudget > 0 && (
                          <div className="flex flex-col gap-1 pt-1 border-t border-gray-200/60 dark:border-white/[0.06]">
                            <div className="flex items-center justify-between text-[9.5px] font-mono">
                              <span className="text-gray-400">{tUi(lang, 'stats_detail_context_window')}</span>
                              <span className="text-gray-700 dark:text-zinc-300 font-semibold">
                                {fmtTok(ctxUsed)} / {fmtTok(ctxBudget)} ({ctxPct.toFixed(1)}%)
                              </span>
                            </div>
                            <div className="w-full h-1.5 rounded-full bg-gray-200 dark:bg-white/[0.08] overflow-hidden">
                              <div
                                style={{ width: `${Math.max(2, ctxPct)}%` }}
                                className={`h-full rounded-full ${
                                  ctxPct > 80 ? 'bg-rose-500' : ctxPct > 60 ? 'bg-amber-400' : 'bg-indigo-500'
                                }`}
                              />
                            </div>
                          </div>
                        )}
                      </div>
                    )}
                    <div className="p-3 rounded-xl bg-gray-50/80 dark:bg-white/[0.03] border border-gray-100 dark:border-white/5 flex flex-col gap-2 text-[10.5px]">
                      <div className="flex items-center justify-between"><span className="font-semibold text-gray-700 dark:text-zinc-300">{tUi(lang, 'stats_detail_token_breakdown')}</span><span className="font-mono text-gray-400">{totalTok.toLocaleString()}</span></div>
                      <div className="w-full h-2 rounded-full bg-gray-200 dark:bg-white/[0.08] overflow-hidden flex">
                        <div style={{ width: `${pct(selectedRecord.cachedTokens)}%` }} className="h-full bg-emerald-500" />
                        <div style={{ width: `${pct(selectedRecord.inputTokens)}%` }} className="h-full bg-blue-500" />
                        <div style={{ width: `${pct(thinkTok)}%` }} className="h-full bg-purple-500" />
                        <div style={{ width: `${pct(visibleOutTok)}%` }} className="h-full bg-cyan-400" />
                      </div>
                      <div className="grid grid-cols-2 gap-x-4 gap-y-1 font-mono text-[10px]">
                        <div className="flex items-center justify-between"><span className="text-emerald-600 dark:text-emerald-400">● {tUi(lang, 'stats_detail_cache_read')}</span><span className="font-bold">{selectedRecord.cachedTokens.toLocaleString()}</span></div>
                        <div className="flex items-center justify-between"><span className="text-blue-600 dark:text-blue-400">● {tUi(lang, 'stats_detail_direct_input')}</span><span>{selectedRecord.inputTokens.toLocaleString()}</span></div>
                        <div className="flex items-center justify-between"><span className="text-purple-600 dark:text-purple-400">● {tUi(lang, 'stats_detail_thinking_tokens')}</span><span>{thinkTok.toLocaleString()}</span></div>
                        <div className="flex items-center justify-between"><span className="text-cyan-600 dark:text-cyan-400 font-semibold">● {tUi(lang, 'stats_detail_output_tokens')}</span><span className="font-bold">{visibleOutTok.toLocaleString()}</span></div>
                      </div>
                    </div>
                  </div>
                </div>
              );
            })()}
          </div>
        );
      })()}
    </div>
  );
};
