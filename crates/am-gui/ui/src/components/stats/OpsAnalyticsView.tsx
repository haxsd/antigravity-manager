import React, { useMemo, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Clock,
  History,
  RefreshCw,
  ShieldAlert,
  Users,
  Zap,
} from 'lucide-react';
import type { AccountOpsSummary, OpsAnalyticsReport, SwitchEventRecord } from '../../api';
import { tUi } from '../../i18n/ui';
import { useHideClaudeQuota } from '../../utils/quota';

interface OpsAnalyticsViewProps {
  lang: string;
  opsReport: OpsAnalyticsReport | null;
  isLoading?: boolean;
}

const triggerMeta = (trigger: string, lang: string) => {
  if (trigger === 'auto_rate_limit') {
    return {
      label: tUi(lang, 'ops_trigger_rate_limit'),
      cls: 'bg-rose-500/12 text-rose-600 dark:text-rose-400',
    };
  }
  if (trigger === 'auto_quota') {
    return {
      label: tUi(lang, 'ops_trigger_quota'),
      cls: 'bg-amber-500/12 text-amber-600 dark:text-amber-400',
    };
  }
  if (trigger === 'smart') {
    return {
      label: tUi(lang, 'ops_trigger_smart'),
      cls: 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400',
    };
  }
  return {
    label: tUi(lang, 'ops_trigger_manual'),
    cls: 'bg-blue-500/12 text-blue-600 dark:text-blue-400',
  };
};

const formatResetCountdown = (resetTs: number | null | undefined, lang: string): string => {
  if (!resetTs) return '--';
  const diffMs = resetTs - Date.now();
  if (diffMs <= 0) return tUi(lang, 'dash_ready');
  const totalMins = Math.floor(diffMs / 60000);
  const days = Math.floor(totalMins / 1440);
  const hrs = Math.floor((totalMins % 1440) / 60);
  const mins = totalMins % 60;
  if (days > 0) return tUi(lang, 'dash_reset_days_hrs', { days, hrs });
  if (hrs > 0) return tUi(lang, 'dash_reset_hrs_mins', { hrs, mins });
  return tUi(lang, 'dash_reset_mins', { mins });
};

const formatEta = (hours: number | null | undefined): string => {
  if (hours === null || hours === undefined || !Number.isFinite(hours)) return '-';
  if (hours >= 48) return `${(hours / 24).toFixed(1)}d`;
  return `${hours >= 10 ? hours.toFixed(0) : hours.toFixed(1)}h`;
};

const formatDrainPair = (
  geminiDrain: number | null | undefined,
  claudeDrain: number | null | undefined,
  hideClaude: boolean
): { text: string; sampling: boolean } => {
  const parts: string[] = [];
  if (!hideClaude && claudeDrain !== null && claudeDrain !== undefined) {
    parts.push(`C ${claudeDrain.toFixed(1)}%/h`);
  }
  if (geminiDrain !== null && geminiDrain !== undefined) {
    parts.push(`G ${geminiDrain.toFixed(1)}%/h`);
  }
  if (parts.length > 0) return { text: parts.join(' · '), sampling: false };
  return { text: '', sampling: true };
};

const formatEventTime = (tsMs: number, fullDate: boolean): string => {
  const d = new Date(tsMs);
  const mm = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  const hh = String(d.getHours()).padStart(2, '0');
  const mi = String(d.getMinutes()).padStart(2, '0');
  const ss = String(d.getSeconds()).padStart(2, '0');
  return fullDate ? `${mm}-${dd} ${hh}:${mi}:${ss}` : `${hh}:${mi}:${ss}`;
};

export const OpsAnalyticsView: React.FC<OpsAnalyticsViewProps> = ({
  lang,
  opsReport,
  isLoading = false,
}) => {
  const [hideClaudeQuota] = useHideClaudeQuota();
  const [eventFilter, setEventFilter] = useState<'all' | 'auto' | 'failed'>('all');

  const healthRows = useMemo<AccountOpsSummary[]>(() => {
    if (!opsReport) return [];
    return [...opsReport.accountHealth].sort((a, b) => {
      if (a.isRestricted !== b.isRestricted) return a.isRestricted ? 1 : -1;
      return ((b.geminiPct ?? -1) + (b.claudePct ?? -1)) - ((a.geminiPct ?? -1) + (a.claudePct ?? -1));
    });
  }, [opsReport]);

  const healthCounts = useMemo(() => {
    let ok = 0;
    let low = 0;
    let restricted = 0;
    for (const h of healthRows) {
      if (h.isRestricted) restricted++;
      else if ((h.geminiPct !== null && h.geminiPct !== undefined && h.geminiPct < 30) ||
               (!hideClaudeQuota && h.claudePct !== null && h.claudePct !== undefined && h.claudePct < 30)) {
        low++;
      } else ok++;
    }
    return { ok, low, restricted };
  }, [healthRows, hideClaudeQuota]);

  const filteredEvents = useMemo<SwitchEventRecord[]>(() => {
    const list = opsReport?.recentSwitches ?? [];
    if (eventFilter === 'auto') return list.filter((e) => e.trigger.startsWith('auto_'));
    if (eventFilter === 'failed') return list.filter((e) => !e.success);
    return list;
  }, [opsReport, eventFilter]);

  const totalSwitches = opsReport?.totalSwitches ?? 0;
  const failedSwitches = opsReport?.failedSwitches ?? 0;
  const successRate =
    totalSwitches > 0 ? ((totalSwitches - failedSwitches) / totalSwitches) * 100 : null;
  const avgDuration = opsReport ? Math.round(opsReport.avgSwitchDurationMs) : null;
  const rateLimitEvents = opsReport?.rateLimitEvents ?? 0;

  return (
    <div className="flex flex-col gap-3 animate-in fade-in-30 duration-200">
      {/* 第一层：4 张运维核心 KPI */}
      <div className="grid grid-cols-2 md:grid-cols-4 gap-2.5">
        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'ops_kpi_total_switches')}</span>
            <History className="w-3.5 h-3.5 text-blue-500/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {totalSwitches}
            </span>
            {opsReport && opsReport.smartSwitches > 0 && (
              <span className="text-[9.5px] font-mono text-emerald-600 dark:text-emerald-400">
                {tUi(lang, 'ops_trigger_smart')} {opsReport.smartSwitches}
              </span>
            )}
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            <span>{tUi(lang, 'ops_trigger_manual')} {opsReport?.manualSwitches ?? 0}</span>
            <span>{tUi(lang, 'ops_trigger_smart')} {opsReport?.smartSwitches ?? 0}</span>
            <span>{tUi(lang, 'ops_auto_switches')} {opsReport?.autoSwitches ?? 0}</span>
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'ops_kpi_auto_limits')}</span>
            <Zap className="w-3.5 h-3.5 text-amber-500/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-2">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {opsReport?.autoSwitches ?? 0}
            </span>
            {rateLimitEvents > 0 && (
              <span className="px-1.5 py-0.5 rounded-md bg-rose-500/12 text-rose-600 dark:text-rose-400 text-[10px] font-mono font-semibold">
               429 × {rateLimitEvents}
              </span>
            )}
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            <span>{tUi(lang, 'ops_trigger_quota')} {Math.max(0, (opsReport?.autoSwitches ?? 0) - rateLimitEvents)}</span>
            <span className={rateLimitEvents > 0 ? 'text-rose-600 dark:text-rose-400 font-semibold' : ''}>
              {tUi(lang, 'ops_rate_limits')} {rateLimitEvents}
            </span>
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'ops_kpi_success_rate')}</span>
            <Activity className="w-3.5 h-3.5 text-emerald-500/80" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {successRate === null ? '--' : `${successRate.toFixed(1)}%`}
            </span>
            {avgDuration !== null && (
              <span className="text-[9.5px] font-mono text-slate-500 dark:text-zinc-400 font-medium">
                {avgDuration}ms
              </span>
            )}
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            <span>{tUi(lang, 'ops_avg_duration')} {avgDuration !== null ? `${avgDuration}ms` : '--'}</span>
            <span className={failedSwitches > 0 ? 'text-rose-600 dark:text-rose-400 font-semibold' : 'text-emerald-600 dark:text-emerald-400'}>
              {tUi(lang, 'ops_failed')} {failedSwitches}
            </span>
          </div>
        </div>

        <div className="p-3 rounded-2xl bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] shadow-xs flex flex-col justify-between">
          <div className="flex items-center justify-between text-[10px] text-slate-500 dark:text-zinc-400 font-medium">
            <span>{tUi(lang, 'ops_kpi_tracked_accounts')}</span>
            <Users className="w-3.5 h-3.5 text-slate-400/80 dark:text-zinc-500" />
          </div>
          <div className="my-1.5 flex items-baseline gap-1.5">
            <span className="text-2xl font-bold font-mono tabular-nums tracking-tight text-slate-900 dark:text-zinc-50">
              {opsReport?.trackedAccountCount ?? healthRows.length}
            </span>
            <span className="text-[9.5px] font-mono text-emerald-600/85 dark:text-emerald-400/85 font-medium">
              {healthCounts.ok} {tUi(lang, 'ops_status_ok')}
            </span>
          </div>
          <div className="text-[10px] text-slate-500 dark:text-zinc-400 tabular-nums flex items-center justify-between pt-1.5 border-t border-slate-100 dark:border-white/[0.08]">
            <span className="text-amber-600 dark:text-amber-400">{tUi(lang, 'ops_status_low')} {healthCounts.low}</span>
            <span className="text-rose-600 dark:text-rose-400">{tUi(lang, 'ops_status_restricted')} {healthCounts.restricted}</span>
          </div>
        </div>
      </div>

      {/* 第二层：账号配额健康与消耗节奏表 */}
      <section className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl overflow-hidden shadow-xs">
        <div className="px-3.5 py-2.5 border-b border-gray-100 dark:border-white/5 flex items-center justify-between gap-2">
          <span className="text-xs font-semibold text-slate-900 dark:text-zinc-100 flex items-center gap-1.5">
            <ShieldAlert className="w-3.5 h-3.5 text-blue-500" />
            <span>{tUi(lang, 'ops_table_title')}</span>
          </span>
          {isLoading && (
            <span className="inline-flex items-center gap-1 text-[10px] text-slate-400">
              <RefreshCw className="w-3 h-3 animate-spin" />
            </span>
          )}
        </div>

        {healthRows.length === 0 ? (
          <div className="py-10 text-center text-xs text-gray-400 dark:text-zinc-500">
            {tUi(lang, 'ops_no_events')}
          </div>
        ) : (
          <div className="overflow-x-auto">
            <div className="min-w-[860px]">
              <div className="grid grid-cols-12 gap-2 px-4 py-2 bg-gray-50/90 dark:bg-[#16171b]/90 border-b border-gray-200/60 dark:border-white/5 text-[10px] font-semibold text-gray-400 dark:text-zinc-500">
                <div className="col-span-3">{tUi(lang, 'ops_col_account')}</div>
                <div className="col-span-3">{tUi(lang, 'ops_col_quota')}</div>
                <div className="col-span-2">{tUi(lang, 'ops_col_reset')}</div>
                <div className="col-span-2">{tUi(lang, 'ops_col_drain')}</div>
                <div className="col-span-1 text-right">{tUi(lang, 'ops_col_switches')}</div>
                <div className="col-span-1 text-right">{tUi(lang, 'ops_col_limits')}</div>
              </div>
              <div className="divide-y divide-gray-100/90 dark:divide-white/[0.05]">
                {healthRows.map((row) => {
                  const gPct = row.geminiPct ?? null;
                  const cPct = row.claudePct ?? null;
                  const isLow =
                    (gPct !== null && gPct < 30) || (!hideClaudeQuota && cPct !== null && cPct < 30);
                  const statusText = row.isRestricted
                    ? tUi(lang, 'ops_status_restricted')
                    : isLow
                    ? tUi(lang, 'ops_status_low')
                    : tUi(lang, 'ops_status_ok');
                  const statusCls = row.isRestricted
                    ? 'bg-rose-500/12 text-rose-600 dark:text-rose-400'
                    : isLow
                    ? 'bg-amber-500/12 text-amber-600 dark:text-amber-400'
                    : 'bg-emerald-500/12 text-emerald-600 dark:text-emerald-400';
                  const drain = formatDrainPair(
                    row.geminiDrainPerHour,
                    row.claudeDrainPerHour,
                    hideClaudeQuota
                  );
                  const etaParts: string[] = [];
                  if (!hideClaudeQuota && row.estClaudeHoursLeft !== null && row.estClaudeHoursLeft !== undefined) {
                    etaParts.push(`C ${formatEta(row.estClaudeHoursLeft)}`);
                  }
                  if (row.estGeminiHoursLeft !== null && row.estGeminiHoursLeft !== undefined) {
                    etaParts.push(`G ${formatEta(row.estGeminiHoursLeft)}`);
                  }
                  return (
                    <div
                      key={row.accountId || row.email}
                      className="grid grid-cols-12 gap-2 px-4 py-2.5 items-center text-[11px] hover:bg-blue-50/30 dark:hover:bg-blue-500/[0.04] transition-colors"
                    >
                      <div className="col-span-3 min-w-0 flex items-center gap-2">
                        {row.isRestricted ? (
                          <AlertTriangle className="w-3.5 h-3.5 text-rose-500 shrink-0" />
                        ) : isLow ? (
                          <AlertTriangle className="w-3.5 h-3.5 text-amber-500 shrink-0" />
                        ) : (
                          <CheckCircle2 className="w-3.5 h-3.5 text-emerald-500 shrink-0" />
                        )}
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5 min-w-0">
                            <span className="font-semibold text-gray-900 dark:text-zinc-100 truncate">
                              {row.email}
                            </span>
                          </div>
                          <div className="flex items-center gap-1.5 mt-0.5">
                            <span className="px-1 py-[1px] rounded bg-gray-100 dark:bg-white/[0.06] text-[9px] font-mono text-gray-600 dark:text-zinc-300">
                              {row.tier || 'FREE'}
                            </span>
                            <span className={`px-1.5 py-[1px] rounded text-[9px] font-semibold ${statusCls}`}>
                              {statusText}
                            </span>
                          </div>
                        </div>
                      </div>

                      <div className="col-span-3 flex flex-col gap-1.5 pr-2">
                        {!hideClaudeQuota && (
                          <div className="flex items-center gap-1.5 text-[10px] font-mono">
                            <span className="w-3 text-purple-500 font-bold shrink-0">C</span>
                            <div className="flex-1 h-1.5 rounded-full bg-gray-100 dark:bg-white/[0.07] overflow-hidden">
                              <div
                                style={{ width: `${cPct !== null ? Math.max(0, Math.min(100, cPct)) : 0}%` }}
                                className={`h-full rounded-full ${cPct !== null && cPct < 30 ? 'bg-amber-400' : 'bg-purple-500'}`}
                              />
                            </div>
                            <span className="w-8 text-right tabular-nums text-gray-700 dark:text-zinc-300">
                              {cPct === null ? '--' : `${Math.round(cPct)}%`}
                            </span>
                          </div>
                        )}
                        <div className="flex items-center gap-1.5 text-[10px] font-mono">
                          <span className="w-3 text-sky-500 font-bold shrink-0">G</span>
                          <div className="flex-1 h-1.5 rounded-full bg-gray-100 dark:bg-white/[0.07] overflow-hidden">
                            <div
                              style={{ width: `${gPct !== null ? Math.max(0, Math.min(100, gPct)) : 0}%` }}
                              className={`h-full rounded-full ${gPct !== null && gPct < 30 ? 'bg-amber-400' : 'bg-sky-500'}`}
                            />
                          </div>
                          <span className="w-8 text-right tabular-nums text-gray-700 dark:text-zinc-300">
                            {gPct === null ? '--' : `${Math.round(gPct)}%`}
                          </span>
                        </div>
                      </div>

                      <div className="col-span-2 font-mono text-[10.5px] text-gray-600 dark:text-zinc-300 flex items-center gap-1">
                        <Clock className="w-3 h-3 text-gray-400 shrink-0" />
                        <span>{formatResetCountdown(row.earliestResetAt, lang)}</span>
                      </div>

                      <div className="col-span-2 font-mono text-[10px] text-gray-600 dark:text-zinc-300">
                        {drain.sampling ? (
                          <span className="text-gray-400 dark:text-zinc-500">
                            {tUi(lang, 'ops_drain_sampling')}
                          </span>
                        ) : (
                          <div className="flex flex-col leading-tight gap-0.5">
                            <span>{drain.text}</span>
                            <span className="text-[9.5px] text-blue-600 dark:text-blue-400">
                              {etaParts.length > 0 ? `${tUi(lang, 'ops_col_eta')} ${etaParts.join(' · ')}` : `${tUi(lang, 'ops_col_eta')} -`}
                            </span>
                          </div>
                        )}
                      </div>

                      <div className="col-span-1 text-right font-mono text-[10.5px] text-gray-700 dark:text-zinc-200">
                        <div>{row.switchInCount}</div>
                        <div className="text-[9px] text-amber-600 dark:text-amber-400">
                          {row.autoSwitchOutCount > 0 ? `↓${row.autoSwitchOutCount}` : ''}
                        </div>
                      </div>

                      <div className="col-span-1 text-right font-mono text-[10.5px]">
                        <span
                          className={
                            row.rateLimitCount > 0
                              ? 'text-rose-600 dark:text-rose-400 font-bold'
                              : 'text-gray-400'
                          }
                        >
                          {row.rateLimitCount}
                        </span>
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </section>

      {/* 第三层：切号与轮转事件时间线 */}
      <section className="bg-white dark:bg-[#16181e] border border-slate-200/90 dark:border-white/[0.10] dark:shadow-[inset_0_1px_0_rgba(255,255,255,0.04)] rounded-2xl overflow-hidden shadow-xs">
        <div className="px-3.5 py-2.5 border-b border-gray-100 dark:border-white/5 flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-semibold text-slate-900 dark:text-zinc-100 flex items-center gap-1.5">
            <History className="w-3.5 h-3.5 text-indigo-500" />
            <span>{tUi(lang, 'ops_timeline_title')}</span>
            <span className="px-1.5 py-0.5 rounded-full bg-gray-100 dark:bg-white/[0.06] text-[9.5px] font-mono text-gray-500 dark:text-zinc-400">
              {filteredEvents.length}
            </span>
          </span>

          <div className="inline-flex p-0.5 rounded-lg bg-gray-100/90 dark:bg-white/[0.06] border border-gray-200/50 dark:border-white/[0.04]">
            {([
              { id: 'all', key: 'ops_filter_all' },
              { id: 'auto', key: 'ops_filter_auto' },
              { id: 'failed', key: 'ops_filter_failed' },
            ] as const).map((f) => (
              <button
                key={f.id}
                onClick={() => setEventFilter(f.id)}
                className={`px-2 py-0.5 rounded-md text-[10px] font-semibold transition-all cursor-pointer ${
                  eventFilter === f.id
                    ? 'bg-white dark:bg-zinc-800 text-blue-600 dark:text-blue-400 shadow-2xs'
                    : 'text-gray-500 dark:text-zinc-400 hover:text-gray-800 dark:hover:text-zinc-200'
                }`}
              >
                {tUi(lang, f.key)}
              </button>
            ))}
          </div>
        </div>

        {filteredEvents.length === 0 ? (
          <div className="py-12 text-center text-xs text-gray-400 dark:text-zinc-500">
            {tUi(lang, 'ops_no_events')}
          </div>
        ) : (
          <div className="divide-y divide-gray-100/90 dark:divide-white/[0.05]">
            {filteredEvents.map((ev) => {
              const meta = triggerMeta(ev.trigger, lang);
              return (
                <div
                  key={ev.id}
                  className="px-4 py-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] hover:bg-gray-50/70 dark:hover:bg-white/[0.02]"
                >
                  <div className="flex items-center gap-2.5 min-w-0 flex-1">
                    <span
                      className={`w-2 h-2 rounded-full shrink-0 ${ev.success ? 'bg-emerald-500' : 'bg-rose-500'}`}
                    />
                    <span className="font-mono text-[10px] text-gray-400 dark:text-zinc-500 tabular-nums shrink-0">
                      {formatEventTime(ev.tsMs, true)}
                    </span>
                    <span className="font-semibold text-gray-900 dark:text-zinc-100 truncate">
                      {ev.fromEmail || '—'}
                    </span>
                    <ArrowRight className="w-3 h-3 text-gray-400 shrink-0" />
                    <span className="font-semibold text-gray-900 dark:text-zinc-100 truncate">
                      {ev.toEmail || '—'}
                    </span>
                    {ev.reason && (
                      <span
                        title={ev.reason}
                        className="text-[10px] text-gray-500 dark:text-zinc-400 truncate max-w-[280px]"
                      >
                        {ev.reason}
                      </span>
                    )}
                  </div>

                  <div className="flex items-center gap-2 shrink-0 font-mono text-[10px]">
                    <span className={`px-1.5 py-0.5 rounded font-sans font-semibold ${meta.cls}`}>
                      {meta.label}
                    </span>
                    <span className="text-gray-500 dark:text-zinc-400 tabular-nums">
                      {ev.durationMs}ms
                    </span>
                    {ev.success ? (
                      <span className="px-1.5 py-0.5 rounded bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 font-sans font-semibold">
                        {tUi(lang, 'ops_success')}
                      </span>
                    ) : (
                      <span
                        title={ev.errorMessage || undefined}
                        className="px-1.5 py-0.5 rounded bg-rose-500/12 text-rose-600 dark:text-rose-400 font-sans font-semibold max-w-[180px] truncate"
                      >
                        {tUi(lang, 'ops_fail')}
                        {ev.errorMessage ? `: ${ev.errorMessage}` : ''}
                      </span>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>
    </div>
  );
};
