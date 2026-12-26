// Antigravity Manager 前后端全量通信桥接层 (Tauri 2 IPC + Browser Dev Fallback)
import packageJson from '../../package.json';

export const APP_VERSION_FALLBACK = packageJson.version;

export type HostTarget = 'app';

export interface ActiveHostStatus {
  app_account?: string | null;
  app_running: boolean;
  app_version?: string | null;
}

export interface ModelQuota {
  name: string;
  percentage: number;
  reset_time?: string;
  display_name?: string;
}

export interface QuotaBucket {
  bucket_id?: string;
  window?: string;
  remaining_fraction?: number;
  reset_time?: string;
  observed_at?: number;
  display_name?: string;
  description?: string;
}

export interface QuotaGroup {
  display_name?: string;
  description?: string;
  buckets: QuotaBucket[];
}

export interface QuotaSummary {
  gemini_percentage?: number;
  claude_percentage?: number;
  subscription_tier?: string;
  raw_tier?: string;
  is_forbidden?: boolean;
  forbidden_reason?: string;
  quota_groups?: QuotaGroup[];
  models: ModelQuota[];
  last_updated?: number;
}

export interface DeviceProfile {
  machine_id: string;
  mac_machine_id: string;
  dev_device_id: string;
  sqm_id: string;
}

export interface TokenInfo {
  /** 是否已保存 refresh token（后端脱敏 DTO 只暴露该布尔位，绝不返回明文凭据） */
  has_refresh_token?: boolean;
  expires_in?: number;
  token_type?: string;
  expiry_timestamp?: number;
  project_id?: string;
  is_gcp_tos?: boolean;
  oauth_client_key?: string;
  channel_keys?: string[];
  unified_compatible?: boolean;
}

export interface BackendAccount {
  id: string;
  email: string;
  name?: string;
  priority?: number;
  token: TokenInfo;
  device_profile?: DeviceProfile;
  quota?: QuotaSummary;
  tags: string[];
  disabled: boolean;
  disabled_reason?: string;
  disabled_at?: number;
  banned: boolean;
  banned_reason?: string;
  banned_at?: number;
  banned_code?: string;
  proxy_disabled?: boolean;
  proxy_disabled_reason?: string;
  proxy_disabled_at?: number;
  manual_proxy_disabled?: boolean;
  validation_blocked?: boolean;
  validation_blocked_until?: number;
  validation_blocked_reason?: string;
  validation_url?: string;
  ban_appeal_url?: string;
  created_at?: number;
  last_used?: number;
}

export interface QuotaPollingConfig {
  enabled: boolean;
  interval_minutes: number;
  active_only: boolean;
}

export interface AutoSwitchConfig {
  enabled: boolean;
  trigger_exhaustion_threshold: number;
  trigger_on_rate_limit: boolean;
  strategy: string;
  pool: string;
  desktop_notification: boolean;
}

export interface CustomPathsConfig {
  app?: string;
}

export type TrayClickAction = 'popover' | 'main' | 'menu';

export interface TrayConfig {
  enabled: boolean;
  left_click_action: TrayClickAction;
  close_to_tray: boolean;
  auto_launch?: boolean;
  quiet_autostart?: boolean;
  lightweight_mode?: boolean;
}

export interface UiStateConfig {
  last_tab?: string;
  dashboard_host?: string;
  dashboard_pick_strategy?: string;
  dashboard_pool_preference?: string;
  accounts_sort_mode?: string;
  accounts_view_mode?: string;
  ui_zoom?: number;
}

export interface UpdateConfig {
  auto_check: boolean;
  check_interval_hours?: number;
  last_check_time?: number;
  skipped_version?: string | null;
}

export interface AppConfig {
  quota_polling: QuotaPollingConfig;
  auto_switch: AutoSwitchConfig;
  custom_paths?: CustomPathsConfig;
  tray?: TrayConfig;
  ui_state?: UiStateConfig;
  update?: UpdateConfig;
  bridge?: BridgeConfig;
  executor?: ExecutorConfig;
  launch_args?: string[];
}

export type ExecutorProtocol = 'openai-chat' | 'openai-responses' | 'anthropic';

export interface ExecutorConfig {
  enabled: boolean;
  port: number;
  protocol: ExecutorProtocol | string;
  base_url: string;
  api_key: string;
  model_id: string;
  display_name: string;
  context_window: number;
  max_output_tokens: number;
  supports_thinking: boolean;
  reasoning_effort: string;
  supports_images: boolean;
}

export interface ExecutorStatus {
  running: boolean;
  port: number;
  endpoint?: string | null;
  catalog_model_key?: string | null;
  display_name?: string | null;
  last_error?: string | null;
  has_residual_config: boolean;
  catalog_fetches?: number;
  experiments_fetches?: number;
  last_catalog_fetch_at?: number | null;
  executor_requests?: number;
}

export interface ExecutorTestResult {
  ok: boolean;
  latency_ms: number;
  status_code?: number | null;
  message: string;
}

export interface DiscoveredExecutorModel {
  id: string;
  display_name: string;
  context_window?: number | null;
  max_output_tokens?: number | null;
  supports_thinking?: boolean | null;
  supports_images?: boolean | null;
}

export interface ExecutorFetchModelsResult {
  ok: boolean;
  endpoint: string;
  models: DiscoveredExecutorModel[];
  message: string;
}

export type BridgeSecurityProfile = 'readonly' | 'standard' | 'power';

/** 远程 MCP 桥接配置（持久化于 config.json 的 bridge 字段） */
export interface BridgeConfig {
  enabled: boolean;
  port: number;
  workspace_root?: string | null;
  security_profile: BridgeSecurityProfile | string;
  writes_paused: boolean;
  auto_start_with_app: boolean;
  auto_tunnel_funnel: boolean;
  public_url_override?: string | null;
  health_watch_enabled?: boolean;
  /** 额外允许的 OAuth 回调域名（精确主机名）；默认已放行 Gemini / Claude / ChatGPT 官方回调与本机回环 */
  allowed_redirect_hosts?: string[];
}

export interface BridgeStatus {
  running: boolean;
  port: number;
  workspace_root?: string | null;
  security_profile: string;
  writes_paused: boolean;
  tool_count: number;
  public_base_url?: string | null;
  mcp_endpoint?: string | null;
  active_grants: number;
  error?: string | null;
  tunnel_provider?: BridgeTunnelProvider | string;
  tunnel_health?: BridgeTunnelHealth;
  quick_tunnel?: BridgeQuickTunnelStatus;
  funnel_activation?: BridgeFunnelActivation;
}

export interface BridgePairingCode {
  code: string;
  expires_at: number;
}

export interface BridgeOAuthGrant {
  family_id: string;
  client_id: string;
  client_name: string;
  redirect_host: string;
  alias?: string | null;
  created_at: number;
  last_seen_at: number;
}

export interface BridgeAuditEntry {
  id: number;
  ts: number;
  tool_name: string;
  summary: string;
  ok: boolean;
  duration_ms: number;
}

export interface BridgeCheckpointSummary {
  id: string;
  action: string;
  rel_path: string;
  existed: boolean;
  original_size: number;
  created_at: number;
}

export interface BridgeCheckpointDiff {
  id: string;
  rel_path: string;
  action: string;
  before?: string | null;
  after?: string | null;
  diff: string;
  truncated?: boolean;
}

export interface BridgeTunnelStatus {
  installed: boolean;
  backend_state: string;
  dns_name?: string | null;
  public_url?: string | null;
  funnel_active: boolean;
  funnel_target?: string | null;
  error?: string | null;
}

export interface BridgeFunnelActivation {
  state: 'idle' | 'starting' | 'awaiting_approval' | 'completed' | 'failed' | string;
  activation_url?: string | null;
  message?: string | null;
  started_at?: number | null;
  expires_at?: number | null;
}

export type BridgeTunnelProvider =
  | 'none'
  | 'tailscale_funnel'
  | 'cloudflared_quick'
  | 'manual_override';

export interface BridgeTunnelHealth {
  state: 'idle' | 'warming' | 'healthy' | 'degraded' | 'reconnecting' | 'offline' | string;
  provider: BridgeTunnelProvider | string;
  public_url?: string | null;
  last_checked_at?: number | null;
  last_ok_at?: number | null;
  latency_ms?: number | null;
  consecutive_failures: number;
  reconnect_attempts: number;
  last_reconnect_at?: number | null;
  last_error?: string | null;
  activation_url?: string | null;
  grace_until?: number | null;
}

export interface BridgeQuickTunnelStatus {
  installed: boolean;
  managed_bin_path?: string | null;
  running: boolean;
  downloading: boolean;
  public_url?: string | null;
  target_port?: number | null;
  error?: string | null;
}

export interface BridgeStartQuickTunnelResult {
  ok: boolean;
  public_url?: string | null;
  downloaded: boolean;
  message: string;
  status: BridgeQuickTunnelStatus;
}

export interface BridgeEnableFunnelResult {
  ok: boolean;
  pending_approval?: boolean;
  activation_url?: string | null;
  message: string;
  status: BridgeTunnelStatus;
}

export interface BridgePublicProbeResult {
  reachable: boolean;
  status_code?: number | null;
  latency_ms?: number | null;
  error?: string | null;
}

export type InstallChannel = 'native' | 'homebrew' | 'manual';

export type UpdatePhase =
  | 'idle'
  | 'checking'
  | 'up_to_date'
  | 'available'
  | 'downloading'
  | 'installing'
  | 'ready'
  | 'error';

export interface UpdateInfo {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  download_url: string;
  release_notes: string;
  published_at: string;
  install_channel?: InstallChannel;
}

export interface UpdateSnapshot {
  phase: UpdatePhase;
  info: UpdateInfo | null;
  install_channel: InstallChannel;
  progress_pct: number;
  downloaded_bytes: number;
  total_bytes: number;
  error: string | null;
  banner_dismissed: boolean;
  triggered_by_auto: boolean;
  updated_via_brew: boolean;
}

export interface TaskLogEntry {
  source: string;
  sessionId: string;
  fileName: string;
  path: string;
  dirPath: string;
  sizeBytes: number;
  sizeDeltaBytes: number;
  isActive: boolean;
  estimatedWriteRateBps: number;
  modifiedEpochSecs: number;
}

export interface TaskLogScanReport {
  thresholdMb: number;
  totalLogsScanned: number;
  oversizedCount: number;
  activeOversizedCount: number;
  totalOversizedBytes: number;
  ruleInstalled: boolean;
  rulePath: string;
  entries: TaskLogEntry[];
}

export interface CleanTaskLogsResult {
  removedCount: number;
  freedBytes: number;
  skippedActiveCount: number;
}

export interface SystemInfo {
  app_version?: string;
  platform?: string;
  am_cli_path?: string | null;
  am_in_path?: boolean;
  db_size_bytes: number;
  db_size_formatted: string;
  total_logged_requests: number;
  memory_usage_mb: number;
  config_path: string;
  app_installed: boolean;
  app_path: string;
  app_live: boolean;
}

export interface ImportReport {
  imported: number;
  overwritten: number;
  skipped: number;
}

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function invokeTauri<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke<T>(cmd, args);
}

export type LocalUsageSummary = {
  recorded_turns: number;
  sessions: number;
  tokens: Record<'prompt' | 'uncached_prompt' | 'output' | 'cached' | 'thoughts' | 'tool_prompt' | 'total', number | null>;
};

export type LocalUsageReport = {
  sources: {
    source: 'antigravity';
    status: 'complete' | 'partial' | 'unconfigured';
    skipped_files: number;
    skipped_records: number;
    summary: LocalUsageSummary;
    daily: (LocalUsageSummary & { date: string })[];
    models: (LocalUsageSummary & { model: string | null })[];
  }[];
};

export type SwitchEventRecord = {
  id: number;
  tsMs: number;
  fromAccountId?: string | null;
  fromEmail?: string | null;
  toAccountId: string;
  toEmail: string;
  trigger: 'manual' | 'smart' | 'auto_quota' | 'auto_rate_limit' | string;
  reason?: string | null;
  success: boolean;
  durationMs: number;
  errorMessage?: string | null;
};

export type QuotaSnapshotPoint = {
  tsMs: number;
  accountId: string;
  email: string;
  geminiPct?: number | null;
  claudePct?: number | null;
  isRateLimited: boolean;
};

export type AccountOpsSummary = {
  accountId: string;
  email: string;
  tier: string;
  isRestricted: boolean;
  geminiPct?: number | null;
  claudePct?: number | null;
  earliestResetAt?: number | null;
  switchInCount: number;
  autoSwitchOutCount: number;
  rateLimitCount: number;
  geminiDrainPerHour?: number | null;
  claudeDrainPerHour?: number | null;
  estGeminiHoursLeft?: number | null;
  estClaudeHoursLeft?: number | null;
  snapshotCount: number;
  lastSnapshotTsMs?: number | null;
};

export type OpsAnalyticsReport = {
  totalSwitches: number;
  manualSwitches: number;
  smartSwitches: number;
  autoSwitches: number;
  failedSwitches: number;
  rateLimitEvents: number;
  avgSwitchDurationMs: number;
  trackedAccountCount: number;
  recentSwitches: SwitchEventRecord[];
  accountHealth: AccountOpsSummary[];
  quotaSeries: QuotaSnapshotPoint[];
};

export const api = {
  getLocalRecordedUsage(range: { startTsMs: number | null; endTsMs: number | null }) {
    if (!isTauri()) {
      return Promise.reject(new Error('Local recorded usage requires desktop app'));
    }
    return invokeTauri<LocalUsageReport>('get_local_recorded_usage', range);
  },

  // 1.1 获取账号运维与配额账本报告（切号历史 + 配额掉电速率 + 限流统计）
  async getOpsAnalytics(range?: {
    startTsMs?: number | null;
    endTsMs?: number | null;
  }): Promise<OpsAnalyticsReport | null> {
    if (!isTauri()) return null;
    return invokeTauri<OpsAnalyticsReport>('get_ops_analytics', {
      startTsMs: range?.startTsMs ?? null,
      endTsMs: range?.endTsMs ?? null,
    });
  },

  // 1. 获取全景统计报告（可选传入毫秒级时间范围 startTsMs / endTsMs）
  async getStatsReport(range?: { startTsMs?: number | null; endTsMs?: number | null }): Promise<any> {
    if (isTauri()) {
      return invokeTauri<any>('get_stats_report', {
        startTsMs: range?.startTsMs ?? null,
        endTsMs: range?.endTsMs ?? null,
      });
    }
    const res = await fetch('/api/stats');
    if (!res.ok) {
      let detail = `HTTP ${res.status}`;
      try {
        const body = await res.json();
        if (body?.error) detail = `${detail}: ${String(body.error)}`;
      } catch {
        // ignore non-json error body
      }
      throw new Error(detail);
    }
    return await res.json();
  },

  // 2. 获取多端宿主激活状态
  async getActiveHosts(): Promise<ActiveHostStatus | null> {
    if (isTauri()) {
      return invokeTauri<ActiveHostStatus>('get_active_hosts');
    }
    try {
      const res = await fetch('/api/hosts');
      if (res.ok) return await res.json();
    } catch {}
    return null;
  },

  // 3. 列出所有完整账号
  async getAccounts(): Promise<BackendAccount[] | null> {
    if (isTauri()) {
      return invokeTauri<BackendAccount[]>('get_accounts');
    }
    try {
      const res = await fetch('/api/accounts');
      if (res.ok) return await res.json();
    } catch {}
    return null;
  },

  // 4. 切换特定宿主的账号
  async switchAccount(account: string, target: HostTarget, restart?: boolean): Promise<BackendAccount> {
    if (!isTauri()) {
      console.warn('[Web Mock] switchAccount invoked in browser mode:', { account, target, restart });
      return {
        id: account,
        email: account.includes('@') ? account : `${account}@example.com`,
        token: { has_refresh_token: false },
        tags: [],
        disabled: false,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('switch_account', {
      account,
      target,
      restart: restart ?? false,
    });
  },

  // 5. 智能为宿主选号
  async smartPickAccount(
    target: HostTarget,
    strategy?: string,
    prefer?: string,
    tag?: string
  ): Promise<BackendAccount | null> {
    if (!isTauri()) {
      console.warn('[Web Mock] smartPickAccount in browser mode');
      return null;
    }
    return invokeTauri<BackendAccount | null>('smart_pick_account', {
      target,
      strategy,
      prefer,
      tag,
    });
  },

  // 6. 刷新单账号配额
  async refreshAccountQuota(accountId: string): Promise<QuotaSummary> {
    if (!isTauri()) {
      console.warn('[Web Mock] refreshAccountQuota:', accountId);
      return { models: [] };
    }
    return invokeTauri<QuotaSummary>('refresh_account_quota', { accountId });
  },

  // 7. 刷新全量账号配额
  async refreshAllQuotas(): Promise<Array<[string, boolean]>> {
    if (!isTauri()) {
      console.warn('[Web Mock] refreshAllQuotas in browser mode');
      return [];
    }
    return invokeTauri<Array<[string, boolean]>>('refresh_all_quotas');
  },

  // 8. 重新持久化账号排序
  async reorderAccounts(accountIds: string[]): Promise<void> {
    if (!isTauri()) {
      console.warn('[Web Mock] reorderAccounts in browser mode:', accountIds);
      return;
    }
    return invokeTauri<void>('reorder_accounts', { accountIds });
  },

  // 9. 删除账号
  async deleteAccount(accountId: string): Promise<boolean> {
    if (!isTauri()) {
      console.warn('[Web Mock] deleteAccount in browser mode:', accountId);
      return true;
    }
    return invokeTauri<boolean>('delete_account', { accountId });
  },

  // 9. 批量删除账号
  async deleteAccounts(accountIds: string[]): Promise<number> {
    if (!isTauri()) {
      console.warn('[Web Mock] deleteAccounts in browser mode:', accountIds);
      return accountIds.length;
    }
    return invokeTauri<number>('delete_accounts', { accountIds });
  },

  // 10. 设置账号标签
  async setAccountTags(accountId: string, tags: string[]): Promise<BackendAccount> {
    if (!isTauri()) {
      console.warn('[Web Mock] setAccountTags in browser mode:', accountId, tags);
      return {
        id: accountId,
        email: 'mock@example.com',
        token: { has_refresh_token: false },
        tags,
        disabled: false,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('set_account_tags', { accountId, tags });
  },

  // 11. 手工根据 Refresh Token 添加账号
  async addAccountByToken(
    refreshToken: string,
    tags: string[] = [],
    oauthClientKey?: string | null
  ): Promise<BackendAccount> {
    if (!isTauri()) {
      console.warn('[Web Mock] addAccountByToken in browser mode');
      return {
        id: 'mock_token_acc',
        email: 'token_user@example.com',
        token: { has_refresh_token: Boolean(refreshToken) },
        tags,
        disabled: false,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('add_account_by_token', {
      refreshToken,
      tags,
      oauthClientKey: oauthClientKey ?? null,
    });
  },

  // 12. Google OAuth 授权登录 (预生成链接 / 打开浏览器 / 等待完成 / 取消 / 手动提交码)
  async prepareOAuthUrl(oauthClientKey?: string | null): Promise<string> {
    if (!isTauri()) throw new Error('OAuth login requires native Tauri runtime');
    return invokeTauri<string>('prepare_oauth_url', {
      oauthClientKey: oauthClientKey ?? null,
    });
  },

  async startOAuthLogin(oauthClientKey?: string | null): Promise<BackendAccount> {
    if (!isTauri()) throw new Error('OAuth login requires native Tauri runtime');
    return invokeTauri<BackendAccount>('start_oauth_login', {
      oauthClientKey: oauthClientKey ?? null,
    });
  },

  async completeOAuthLogin(): Promise<BackendAccount> {
    if (!isTauri()) throw new Error('OAuth login requires native Tauri runtime');
    return invokeTauri<BackendAccount>('complete_oauth_login');
  },

  async cancelOAuthLogin(): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('cancel_oauth_login');
  },

  async submitOAuthCode(code: string, state?: string | null): Promise<BackendAccount> {
    if (!isTauri()) throw new Error('OAuth login requires native Tauri runtime');
    return invokeTauri<BackendAccount>('submit_oauth_code', {
      code,
      state: state ?? null,
    });
  },

  // 12.1 从本地 Antigravity/IDE/CLI 或自定义 state.vscdb 导入账号
  async importFromLocalDb(): Promise<BackendAccount[]> {
    if (!isTauri()) throw new Error('Storage import only works in desktop app.');
    return invokeTauri<BackendAccount[]>('import_from_local_db');
  },

  async importFromCustomDb(dbPath: string): Promise<BackendAccount> {
    if (!isTauri()) throw new Error('Storage import only works in desktop app.');
    return invokeTauri<BackendAccount>('import_from_custom_db', { dbPath });
  },

  async pickVscdbFile(): Promise<string | null> {
    if (!isTauri()) return null;
    const selected = await invokeTauri<string | string[] | null>('plugin:dialog|open', {
      options: {
        multiple: false,
        filters: [
          { name: 'VSCode DB', extensions: ['vscdb'] },
          { name: 'All Files', extensions: ['*'] },
        ],
      },
    });
    return typeof selected === 'string' ? selected : null;
  },

  // 13.1 手动解除账号 403 锁定与验证限制
  async clearAccountForbidden(accountId: string): Promise<BackendAccount> {
    if (!isTauri()) {
      console.warn('[Web Mock] clearAccountForbidden:', accountId);
      return {
        id: accountId,
        email: 'mock@example.com',
        token: { has_refresh_token: false },
        tags: [],
        disabled: false,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('clear_account_forbidden', { accountId });
  },

  // 14. 禁用账号
  async disableAccount(accountId: string, reason?: string): Promise<BackendAccount> {
    if (!isTauri()) {
      return {
        id: accountId,
        email: 'mock@example.com',
        token: { has_refresh_token: false },
        tags: [],
        disabled: true,
        disabled_reason: reason,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('disable_account', { accountId, reason });
  },

  // 15. 启用账号
  async enableAccount(accountId: string): Promise<BackendAccount> {
    if (!isTauri()) {
      return {
        id: accountId,
        email: 'mock@example.com',
        token: { has_refresh_token: false },
        tags: [],
        disabled: false,
        banned: false,
      };
    }
    return invokeTauri<BackendAccount>('enable_account', { accountId });
  },

  // 16. 导出备份包 JSON 字符串
  async exportAccountsBackup(accountIds?: string[]): Promise<string> {
    if (!isTauri()) return JSON.stringify([], null, 2);
    return invokeTauri<string>('export_accounts_backup', { accountIds });
  },

  // 17. 导入备份包
  async importAccountsBackup(backupJson: string, overwrite: boolean = false): Promise<ImportReport> {
    if (!isTauri()) {
      return { imported: 1, overwritten: 0, skipped: 0 };
    }
    return invokeTauri<ImportReport>('import_accounts_backup', { backupJson, overwrite });
  },

  // 18. 获取全局管理配置
  async getAppConfig(): Promise<AppConfig | null> {
    if (!isTauri()) return null;
    return invokeTauri<AppConfig>('get_app_config');
  },

  // 19. 保存全局管理配置
  async saveAppConfig(config: AppConfig): Promise<void> {
    if (!isTauri()) {
      console.warn('[Web Mock] saveAppConfig in browser mode:', config);
      return;
    }
    return invokeTauri<void>('save_app_config', { config });
  },

  // 19.1 增量持久化 UI 记忆状态到 config.json
  async patchUiState(patch: UiStateConfig): Promise<UiStateConfig | null> {
    if (!isTauri()) return patch;
    return invokeTauri<UiStateConfig>('patch_ui_state', { patch });
  },

  // 20. 获取系统宿主与遥测库状态
  async getSystemInfo(): Promise<SystemInfo | null> {
    if (!isTauri()) return null;
    return invokeTauri<SystemInfo>('get_system_info');
  },

  // 20.1 获取应用版本号
  async getAppVersion(): Promise<string> {
    if (!isTauri()) return APP_VERSION_FALLBACK;
    return invokeTauri<string>('get_app_version');
  },

  // 21. 打开系统外部默认浏览器链接
  async openExternalUrl(url: string): Promise<void> {
    if (isTauri()) {
      try {
        await invokeTauri<void>('open_external_url', { url });
        return;
      } catch (e) {
        console.warn('invoke open_external_url failed, falling back to window.open:', e);
      }
    }
    window.open(url, '_blank', 'noreferrer,noopener');
  },

  // 22. 清理过期流水日志
  async pruneLogs(days?: number): Promise<number> {
    if (!isTauri()) return 0;
    return invokeTauri<number>('prune_logs', { days });
  },

  // 23. 检查 GitHub Releases 最新正式版在线更新 (Stable Only)
  async getUpdateState(): Promise<UpdateSnapshot> {
    if (!isTauri()) {
      return {
        phase: 'idle',
        info: null,
        install_channel: 'native',
        progress_pct: 0,
        downloaded_bytes: 0,
        total_bytes: 0,
        error: null,
        banner_dismissed: false,
        triggered_by_auto: false,
        updated_via_brew: false,
      };
    }
    return invokeTauri<UpdateSnapshot>('get_update_state');
  },

  async checkForUpdates(): Promise<UpdateInfo> {
    if (!isTauri()) {
      return {
        current_version: APP_VERSION_FALLBACK,
        latest_version: APP_VERSION_FALLBACK,
        has_update: false,
        download_url: 'https://github.com/haxsd/antigravity-manager/releases/latest',
        release_notes: '',
        published_at: '',
        install_channel: 'native',
      };
    }
    return invokeTauri<UpdateInfo>('check_for_updates');
  },

  // 23.1 第一阶段：下载并验签（或通过 Homebrew Cask 升级），不提前覆盖磁盘应用包
  async downloadUpdate(forceNative = false): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('download_update', { forceNative });
  },

  // 23.2 第二阶段：将已验签的更新落盘替换并安全重启
  async applyAndRestartUpdate(): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('apply_and_restart_update');
  },

  async dismissUpdateBanner(): Promise<UpdateSnapshot | null> {
    if (!isTauri()) return null;
    return invokeTauri<UpdateSnapshot>('dismiss_update_banner');
  },

  async skipUpdateVersion(version: string): Promise<UpdateSnapshot | null> {
    if (!isTauri()) return null;
    return invokeTauri<UpdateSnapshot>('skip_update_version', { version });
  },

  // 23.3 兼容接口：应用内一键下载、验签、安装并重启更新
  async installUpdate(forceNative = false): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('install_update', { forceNative });
  },

  // 24. 托盘与悬浮窗控制接口
  async showMainWindow(
    tab?: 'dashboard' | 'accounts' | 'stats' | 'bridge' | 'settings'
  ): Promise<void> {
    if (tab && typeof window !== 'undefined') {
      try {
        localStorage.setItem('am_pending_tab', JSON.stringify({ tab, ts: Date.now() }));
      } catch {}
    }
    if (!isTauri()) return;
    return invokeTauri<void>('show_main_window', { tab: tab ?? null });
  },

  async hideMiniPopover(): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('hide_mini_popover');
  },

  async setMiniPinned(pinned: boolean): Promise<boolean> {
    if (!isTauri()) return pinned;
    return invokeTauri<boolean>('set_mini_pinned', { pinned });
  },

  async getMiniPinned(): Promise<boolean> {
    if (!isTauri()) return false;
    return invokeTauri<boolean>('get_mini_pinned');
  },

  async quitApp(): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('quit_app');
  },

  async toggleAutoLaunch(enable: boolean): Promise<boolean> {
    if (!isTauri()) return enable;
    return invokeTauri<boolean>('toggle_auto_launch', { enable });
  },

  async isAutoLaunchEnabled(): Promise<boolean> {
    if (!isTauri()) return false;
    return invokeTauri<boolean>('is_auto_launch_enabled');
  },

  async syncUiPreferences(prefs: { lang?: string; theme?: string }): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('sync_ui_preferences', prefs);
  },

  // ---------------- 25. 远程 MCP 桥接 ----------------

  /** 原生目录选择器（工作区根目录） */
  async pickWorkspaceFolder(): Promise<string | null> {
    if (!isTauri()) return null;
    const selected = await invokeTauri<string | string[] | null>('plugin:dialog|open', {
      options: { directory: true, multiple: false },
    });
    return typeof selected === 'string' ? selected : null;
  },

  async bridgeGetConfig(): Promise<BridgeConfig> {
    if (!isTauri()) return MOCK_BRIDGE_CONFIG;
    return invokeTauri<BridgeConfig>('bridge_get_config');
  },

  async bridgeGetStatus(): Promise<BridgeStatus> {
    if (!isTauri()) return MOCK_BRIDGE_STATUS;
    return invokeTauri<BridgeStatus>('bridge_get_status');
  },

  async bridgeStart(): Promise<BridgeStatus> {
    if (!isTauri()) {
      MOCK_BRIDGE_STATUS = { ...MOCK_BRIDGE_STATUS, running: true };
      return MOCK_BRIDGE_STATUS;
    }
    return invokeTauri<BridgeStatus>('bridge_start');
  },

  async bridgeStop(): Promise<BridgeStatus> {
    if (!isTauri()) {
      MOCK_BRIDGE_STATUS = { ...MOCK_BRIDGE_STATUS, running: false };
      return MOCK_BRIDGE_STATUS;
    }
    return invokeTauri<BridgeStatus>('bridge_stop');
  },

  async bridgeUpdateConfig(config: BridgeConfig): Promise<BridgeStatus> {
    if (!isTauri()) {
      MOCK_BRIDGE_CONFIG = config;
      MOCK_BRIDGE_STATUS = {
        ...MOCK_BRIDGE_STATUS,
        port: config.port,
        workspace_root: config.workspace_root ?? null,
        security_profile: config.security_profile,
        writes_paused: config.writes_paused,
        tool_count: config.security_profile === 'readonly' ? 8 : config.security_profile === 'power' ? 14 : 13,
      };
      return MOCK_BRIDGE_STATUS;
    }
    return invokeTauri<BridgeStatus>('bridge_update_config', { config });
  },

  async bridgeGeneratePairingCode(): Promise<BridgePairingCode> {
    if (!isTauri()) {
      return { code: 'ABCD-2345', expires_at: Math.floor(Date.now() / 1000) + 120 };
    }
    return invokeTauri<BridgePairingCode>('bridge_generate_pairing_code');
  },

  async bridgeListGrants(): Promise<BridgeOAuthGrant[]> {
    if (!isTauri()) return [];
    return invokeTauri<BridgeOAuthGrant[]>('bridge_list_grants');
  },

  async bridgeRevokeGrant(familyId: string): Promise<boolean> {
    if (!isTauri()) return true;
    return invokeTauri<boolean>('bridge_revoke_grant', { familyId });
  },

  async bridgeRevokeAllGrants(): Promise<number> {
    if (!isTauri()) return 0;
    return invokeTauri<number>('bridge_revoke_all_grants');
  },

  async bridgeDetectTunnel(): Promise<BridgeTunnelStatus> {
    if (!isTauri()) {
      return {
        installed: false,
        backend_state: 'not-installed',
        dns_name: null,
        public_url: null,
        funnel_active: false,
        funnel_target: null,
        error: null,
      };
    }
    return invokeTauri<BridgeTunnelStatus>('bridge_detect_tunnel');
  },

  async bridgeEnableFunnel(): Promise<BridgeEnableFunnelResult> {
    if (!isTauri()) {
      return {
        ok: false,
        pending_approval: false,
        activation_url: null,
        message: '仅桌面端可用',
        status: {
          installed: false,
          backend_state: 'not-installed',
          dns_name: null,
          public_url: null,
          funnel_active: false,
          funnel_target: null,
          error: null,
        },
      };
    }
    return invokeTauri<BridgeEnableFunnelResult>('bridge_enable_funnel');
  },

  async bridgeDisableFunnel(): Promise<string> {
    if (!isTauri()) return '';
    return invokeTauri<string>('bridge_disable_funnel');
  },

  async bridgeCancelFunnelActivation(): Promise<BridgeFunnelActivation> {
    if (!isTauri()) {
      return {
        state: 'idle',
        activation_url: null,
        message: null,
        started_at: null,
        expires_at: null,
      };
    }
    return invokeTauri<BridgeFunnelActivation>('bridge_cancel_funnel_activation');
  },

  async bridgeDetectQuickTunnel(): Promise<BridgeQuickTunnelStatus> {
    if (!isTauri()) {
      return {
        installed: false,
        managed_bin_path: null,
        running: false,
        downloading: false,
        public_url: null,
        target_port: null,
        error: null,
      };
    }
    return invokeTauri<BridgeQuickTunnelStatus>('bridge_detect_quick_tunnel');
  },

  async bridgeStartQuickTunnel(): Promise<BridgeStartQuickTunnelResult> {
    if (!isTauri()) {
      return {
        ok: false,
        public_url: null,
        downloaded: false,
        message: '仅桌面端可用',
        status: {
          installed: false,
          managed_bin_path: null,
          running: false,
          downloading: false,
          public_url: null,
          target_port: null,
          error: '仅桌面端可用',
        },
      };
    }
    return invokeTauri<BridgeStartQuickTunnelResult>('bridge_start_quick_tunnel');
  },

  async bridgeStopQuickTunnel(): Promise<BridgeQuickTunnelStatus> {
    if (!isTauri()) {
      return {
        installed: false,
        managed_bin_path: null,
        running: false,
        downloading: false,
        public_url: null,
        target_port: null,
        error: null,
      };
    }
    return invokeTauri<BridgeQuickTunnelStatus>('bridge_stop_quick_tunnel');
  },

  async bridgeProbePublic(baseUrl?: string | null): Promise<BridgePublicProbeResult> {
    if (!isTauri()) return { reachable: false, status_code: null, latency_ms: null, error: '仅桌面端可用' };
    return invokeTauri<BridgePublicProbeResult>('bridge_probe_public', {
      baseUrl: baseUrl ?? null,
    });
  },

  async bridgeListAuditLogs(limit = 50): Promise<BridgeAuditEntry[]> {
    if (!isTauri()) return [];
    return invokeTauri<BridgeAuditEntry[]>('bridge_list_audit_logs', { limit });
  },

  async bridgeListCheckpoints(limit = 30): Promise<BridgeCheckpointSummary[]> {
    if (!isTauri()) return [];
    return invokeTauri<BridgeCheckpointSummary[]>('bridge_list_checkpoints', { limit });
  },

  async bridgeGetCheckpointDiff(id: string): Promise<BridgeCheckpointDiff> {
    if (!isTauri()) throw new Error('仅桌面端可用');
    return invokeTauri<BridgeCheckpointDiff>('bridge_get_checkpoint_diff', { id });
  },

  /** 文件在 AI 改动后又被改过时会以 `restore conflict:` 开头的错误拒绝，需 force 才覆盖 */
  async bridgeRestoreCheckpoint(id: string, force = false): Promise<BridgeCheckpointSummary> {
    if (!isTauri()) throw new Error('仅桌面端可用');
    return invokeTauri<BridgeCheckpointSummary>('bridge_restore_checkpoint', { id, force });
  },

  // ---------------- 26. 后台任务日志守护 ----------------

  async scanTaskLogs(thresholdMb = 5): Promise<TaskLogScanReport> {
    if (!isTauri()) {
      return {
        thresholdMb,
        totalLogsScanned: 0,
        oversizedCount: 0,
        activeOversizedCount: 0,
        totalOversizedBytes: 0,
        ruleInstalled: false,
        rulePath: '~/.gemini/GEMINI.md',
        entries: [],
      };
    }
    return invokeTauri<TaskLogScanReport>('scan_task_logs', { thresholdMb });
  },

  async cleanStaleTaskLogs(thresholdMb = 5): Promise<CleanTaskLogsResult> {
    if (!isTauri()) {
      return { removedCount: 0, freedBytes: 0, skippedActiveCount: 0 };
    }
    return invokeTauri<CleanTaskLogsResult>('clean_stale_task_logs', { thresholdMb });
  },

  async setTaskLogGuardRule(enabled: boolean): Promise<boolean> {
    if (!isTauri()) return enabled;
    return invokeTauri<boolean>('set_task_log_guard_rule', { enabled });
  },

  async openTaskLogDir(dirPath: string): Promise<void> {
    if (!isTauri()) return;
    return invokeTauri<void>('open_task_log_dir', { dirPath });
  },

  // ---------------- 27. 自定义执行模型 (Executor-Only BYOM) ----------------

  async executorGetConfig(): Promise<ExecutorConfig> {
    if (!isTauri()) return MOCK_EXECUTOR_CONFIG;
    return invokeTauri<ExecutorConfig>('executor_get_config');
  },

  async executorGetStatus(): Promise<ExecutorStatus> {
    if (!isTauri()) return MOCK_EXECUTOR_STATUS;
    return invokeTauri<ExecutorStatus>('executor_get_status');
  },

  async executorUpdateConfig(
    config: ExecutorConfig,
    restartApp = false
  ): Promise<ExecutorStatus> {
    if (!isTauri()) {
      MOCK_EXECUTOR_CONFIG = config;
      MOCK_EXECUTOR_STATUS = {
        running: config.enabled,
        port: config.port,
        endpoint: config.enabled ? `http://127.0.0.1:${config.port}` : null,
        catalog_model_key: config.enabled && config.model_id ? `am-exec/${config.model_id}` : null,
        display_name: config.display_name || config.model_id || null,
        last_error: null,
        has_residual_config: false,
        catalog_fetches: 0,
        last_catalog_fetch_at: null,
        executor_requests: 0,
      };
      return MOCK_EXECUTOR_STATUS;
    }
    return invokeTauri<ExecutorStatus>('executor_update_config', { config, restartApp });
  },

  async executorTestConnection(config: ExecutorConfig): Promise<ExecutorTestResult> {
    if (!isTauri()) {
      return { ok: true, latency_ms: 42, status_code: 200, message: 'Mock connected' };
    }
    return invokeTauri<ExecutorTestResult>('executor_test_connection', { config });
  },

  async executorFetchModels(config: ExecutorConfig): Promise<ExecutorFetchModelsResult> {
    if (!isTauri()) {
      return {
        ok: true,
        endpoint: `${config.base_url || 'https://api.deepseek.com'}/v1/models`,
        models: [
          {
            id: 'deepseek-chat',
            display_name: 'DeepSeek Chat',
            context_window: 128000,
            max_output_tokens: 8192,
            supports_thinking: false,
            supports_images: false,
          },
          {
            id: 'deepseek-reasoner',
            display_name: 'DeepSeek Reasoner',
            context_window: 128000,
            max_output_tokens: 32768,
            supports_thinking: true,
            supports_images: false,
          },
        ],
        message: 'Fetched 2 model(s)',
      };
    }
    return invokeTauri<ExecutorFetchModelsResult>('executor_fetch_models', { config });
  },

  async executorCleanupResidual(): Promise<ExecutorStatus> {
    if (!isTauri()) {
      MOCK_EXECUTOR_STATUS = { ...MOCK_EXECUTOR_STATUS, has_residual_config: false };
      return MOCK_EXECUTOR_STATUS;
    }
    return invokeTauri<ExecutorStatus>('executor_cleanup_residual');
  },

};

let MOCK_EXECUTOR_CONFIG: ExecutorConfig = {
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

let MOCK_EXECUTOR_STATUS: ExecutorStatus = {
  running: false,
  port: 43126,
  endpoint: null,
  catalog_model_key: null,
  display_name: null,
  last_error: null,
  has_residual_config: false,
  catalog_fetches: 0,
  experiments_fetches: 0,
  last_catalog_fetch_at: null,
  executor_requests: 0,
};

// 浏览器开发态（非 Tauri）下的桥接占位数据
let MOCK_BRIDGE_CONFIG: BridgeConfig = {
  enabled: false,
  port: 8787,
  workspace_root: null,
  security_profile: 'standard',
  writes_paused: false,
  auto_start_with_app: true,
  auto_tunnel_funnel: false,
  public_url_override: null,
  health_watch_enabled: true,
};

let MOCK_BRIDGE_STATUS: BridgeStatus = {
  running: false,
  port: 8787,
  workspace_root: null,
  security_profile: 'standard',
  writes_paused: false,
  tool_count: 13,
  public_base_url: null,
  mcp_endpoint: null,
  active_grants: 0,
  error: null,
  tunnel_provider: 'none',
  tunnel_health: {
    state: 'idle',
    provider: 'none',
    public_url: null,
    last_checked_at: null,
    last_ok_at: null,
    latency_ms: null,
    consecutive_failures: 0,
    reconnect_attempts: 0,
    last_reconnect_at: null,
    last_error: null,
    activation_url: null,
    grace_until: null,
  },
  quick_tunnel: {
    installed: false,
    managed_bin_path: null,
    running: false,
    downloading: false,
    public_url: null,
    target_port: null,
    error: null,
  },
  funnel_activation: {
    state: 'idle',
    activation_url: null,
    message: null,
    started_at: null,
    expires_at: null,
  },
};
