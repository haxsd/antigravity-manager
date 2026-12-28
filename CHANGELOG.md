# Changelog / 更新日志

> This changelog exclusively tracks **Antigravity Manager** (`antigravity-manager` branch, `am-core` + `am-cli` + `am-gui` workspace).  
> 本更新日志仅记录 **Antigravity Manager**（`antigravity-manager` 分支，`am-core` + `am-cli` + `am-gui` 架构）的版本演进。

---

## v1.6.5 (2026-12-28)

### 中文

**六大核心页面用户视角交互重构、账号列表列宽与双栏配额池优化、前端单测纳入 CI**

- **仪表盘与账号管理体验升级**：仪表盘移除无交互的本地算力卡片、收敛主卡占位与假脚注，补齐 5h/7d 配额展示、0 账号引导、KPI 快捷跳转与备用账号原生下拉；账号管理隐藏 0 数量档位与冗余徽章，限制仅手柄拖拽排序、防误触当前使用账号、修复批量刷新并补齐空态与导入导出交互；调整列表列宽比例（放宽邮箱与右侧快捷控制台）并将 Gemini / Claude 配额池双栏断点提前至 `960px`，兼顾默认窗口、高 DPI 缩放与窄屏无溢出。
- **统计、桥接、设置与悬浮小窗重构**：统计页重构趋势卡为单指标切换、去重模型榜、修正窄屏 Tab 换行，本地用量聚焦 Antigravity 桌面端；网页桥接收敛为日常就绪紧凑总览，移除重复启动按钮与端点框并折叠空管理区；设置页重构为 4 个清晰标签页并适配平台文案与文件夹选择；迷你悬浮窗在隐藏 Claude 池时保留切号错误提示。
- **导航、多语言与工程质量**：移除顶栏常驻检查更新按钮，同步补齐中/英/日/俄 4 语言包文案；新增 `uxHelpers` 前端纯逻辑单测并纳入 GitHub Actions CI，对齐发布工作流 Node 22 基线。

### English

**User-Focused Redesign Across 6 Core Views, Balanced Accounts Table Layout, and Frontend Unit Tests in CI**

- **Dashboard & Accounts UX Overhaul**: removed the non-interactive local compute card from Dashboard, streamlined hero placeholders and footnotes, and added 5h/7d quota visibility, zero-account onboarding, KPI jump shortcuts, and a native reserve-account selector; hid zero-count tier tabs and redundant badges in Accounts, restricted drag-to-reorder to the handle, prevented accidental clicks on the active account, fixed batch refresh, completed empty states and import/export flows, and rebalanced table column widths (widening email and right-side quick controls) with a `960px` two-column breakpoint for Gemini/Claude quota pools.
- **Stats, Bridge, Settings & Mini Popover Streamlining**: converted the Stats trend card to single-metric switching, deduplicated the model leaderboard, fixed narrow-screen tab wrapping, and focused local usage on Antigravity Desktop; simplified Bridge into a compact daily-ready overview by removing duplicate start buttons/endpoint boxes and collapsing empty management sections; reorganized Settings into 4 focused tabs with platform-aware labels and folder pickers; preserved switch-error notices in the Mini Popover when Claude pools are hidden.
- **Navbar, 4-Locale Sync & CI Hygiene**: removed the persistent navbar update button and updated zh/en/ja/ru locale packs; added pure-logic `uxHelpers` tests to CI and aligned the release workflow on Node 22.

## v1.6.4 (2026-12-26)

### 中文

**远程桥接 Funnel 授权链接流式托管与零孤儿进程回收，首次使用单主路径引导重构**

- **Funnel 授权等待与零孤儿进程回收**：`tailscale funnel --bg` 改为按块流式读取，立即捕获浏览器授权链接（支持无换行输出兜底与 ANSI 转义/标点清洗）；所有一次性命令强制 `kill_on_drop(true)`，超时或取消时显式 `kill().await` / `wait().await` 并中止读取任务，从根源消除超时后残留多个 `tailscale.exe` 的问题；新增受管待批准会话（同端口幂等复用、5 分钟超时自动回收、授权通过后自动探测并完成启用），并在停止服务、取消等待、关闭 Funnel 或切换隧道时全链路回收子进程；修复 `detect_tailscale` 在找到可执行文件但 `status` 失败时返回错误导致界面保留旧「未安装」状态的问题，补充 Windows 多目录 Tailscale 探测路径。
- **首次使用单主路径引导与状态同步**：桥接页按本机环境默认只展示一条推荐主路径（未安装/未运行 Tailscale 主推 Cloudflare 零配置临时隧道，已运行主推 Tailscale Funnel），备选通道与两行成本对比收纳在折叠切换中；点击 Funnel 后自动打开浏览器授权页并展示「等待你在浏览器批准」卡片（重新打开 / 复制链接 / 取消等待），以 2 秒轮询自动继续并无需刷新；默认保持「标准读写」，切换「全能开发」弹出无命令白名单风险确认弹窗；状态栏与第 2 步明确区分「仅本机运行」「公网链路已通，等待网页端授权」「已连接」，网页端批准配对码后自动同步授权列表并收起配对码；第 3 步内嵌 Gemini / Claude 入口指引、快捷地址复制与只读验证示例提示词，同步补齐中/英/日/俄 4 语言包。
- **文档推荐口径统一**：更新 `README.md`、`README_EN.md`、`docs/BRIDGE_GUIDE_ZH.md` 与 `docs/BRIDGE_GUIDE.md`，统一「方案 A Cloudflare 零配置临时隧道（首次免注册、重启换域名）+ 方案 B Tailscale Funnel（长期固定域名、自动等待浏览器批准）」对比表与操作步骤，并补充「公网链路已通 / 等待网页端授权 / 已连接」及 Funnel 等待批准的常见问题说明。

### English

**Streaming Tailscale Funnel Authorization with Zero-Orphan Cleanup and Single-Primary-Path Onboarding Redesign**

- **Streaming Funnel Approval & Zero-Orphan Process Cleanup**: switched `tailscale funnel --bg` to chunked streaming reads so the browser activation URL is captured immediately (with no-newline deadline fallback plus ANSI and trailing-punctuation cleanup); enforced `kill_on_drop(true)` with explicit `kill().await` / `wait().await` and reader task aborts on timeout or cancellation, eliminating accumulated orphan `tailscale.exe` processes; added a managed pending-approval session (idempotent reuse per port, 5-minute timeout cleanup, automatic activation re-check after approval) cleaned up on stop, cancel, disable, and tunnel switch; fixed `detect_tailscale` returning an error when the binary exists but `status` fails (which left the UI stuck showing not-installed) and expanded Windows Tailscale binary lookup paths.
- **Single Primary Path Onboarding & Automatic State Sync**: the Bridge page now shows one primary recommended tunnel path by default (Cloudflare zero-config Quick Tunnel when Tailscale is absent/not running; Tailscale Funnel when running), with the alternative and a two-line cost comparison tucked behind a collapsed toggle; enabling Funnel auto-opens the browser approval page, displays an awaiting-approval card (reopen / copy link / cancel waiting), and auto-continues via 2-second polling without refresh; Standard read-write remains the default while selecting Full development opens an explicit risk-confirmation modal for un-allowlisted terminal commands; clearly separates Local only / Public tunnel ready — waiting for web client / Connected across header and step 2, auto-syncs grants after pairing approval, and embeds Gemini / Claude setup paths, quick endpoint copy, and a read-only verification prompt in step 3 (with all zh/en/ja/ru locale packs updated).
- **Documentation Alignment**: aligned `README.md`, `README_EN.md`, `docs/BRIDGE_GUIDE_ZH.md`, and `docs/BRIDGE_GUIDE.md` around Option A Cloudflare Quick Tunnel (first-time, no signup, domain changes on restart/reconnect) plus Option B Tailscale Funnel (stable domain, auto-waits for browser approval), updated step guides, and added troubleshooting entries for public-ready vs. connected and pending Funnel approval.

## v1.6.3 (2026-12-26)

### 中文

**远程桥接 OAuth 回调域名白名单、快照还原冲突保护与文档对齐**

- **OAuth 回调域名白名单与严格校验**：`redirect_uri` 回调默认仅放行 Gemini / Claude / ChatGPT 官方回调主机及本机回环地址，新增 `BridgeConfig.allowed_redirect_hosts`（旧配置向后兼容），在桥接高级设置中支持按逗号分隔追加精确域名；保存配置时校验并规整为合法 DNS 主机名并保序去重，注册、授权页与授权提交阶段均复核白名单，并拒绝控制字符、反斜杠、`#fragment` 及用户信息伪装；修复 IPv6 回环主机名提取截断问题。
- **快照还原前 SHA-256 冲突保护与孤儿清理**：快照元数据新增 `after_state`（改完后的文件 SHA-256 或已删除状态），还原时默认比对磁盘当前状态，检测到用户修改 / 删除 / 重建（含目录与悬空符号链接）时拒绝静默覆盖并支持 `force=true` 强制覆盖（兼容旧版无记录快照）；桌面端新增还原冲突确认弹窗，强制还原失败时在弹窗内直接展示错误并接入完整中英 i18n；所有写 / 删入口失败与批量 patch 回滚后自动清理孤儿快照，元数据改用原子写入，`.docx` 改为在阻塞线程直接基于内存字节计算哈希。
- **工具提示与文档对齐**：未知工具报错时按大小写不敏感的编辑距离提示当前档位下最接近的可用工具（对空名与超长名短路）；修正 `docs/BRIDGE_GUIDE_ZH.md`、`docs/BRIDGE_GUIDE.md`、授权确认页与语言包中关于 `shell_exec` 的描述，明确其无命令白名单、`allow_network` 暂不拦截联网，以及超时时仅 Windows 结束整个进程树、macOS / Linux 终止主进程。

### English

**Remote Bridge OAuth Callback Allowlist, Snapshot Restore Conflict Protection, and Documentation Alignment**

- **OAuth Callback Host Allowlist & Strict Validation**: restricted default `redirect_uri` callbacks to official Gemini / Claude / ChatGPT callback hosts and local loopback; added backward-compatible `BridgeConfig.allowed_redirect_hosts` configurable from Bridge advanced settings; validates, normalizes, and deduplicates DNS hostnames on save, re-checks the allowlist during registration, authorization page, and submit, rejects control characters, backslashes, `#fragment`, and userinfo spoofing, and fixes IPv6 loopback host extraction.
- **Snapshot Restore SHA-256 Conflict Protection & Orphan Cleanup**: recorded post-edit `after_state` (SHA-256 or absent) in checkpoint metadata; restore now rejects silent overwrites when files were modified, deleted, or recreated (including directories and dangling symlinks) unless `force=true` is passed, while legacy snapshots without `after_state` restore as before; added a desktop conflict confirmation modal with inline force-restore error display and full zh/en i18n; discarded orphan checkpoints on write/delete failures and batch-patch rollbacks, switched metadata writes to `atomic_write`, and computed `.docx` hashes in memory on the blocking thread.
- **Tool Hints & Doc Alignment**: unknown-tool errors now suggest the closest available tool for the active profile using case-insensitive edit distance (short-circuiting empty and overly long names); aligned `docs/BRIDGE_GUIDE_ZH.md`, `docs/BRIDGE_GUIDE.md`, the Power-mode consent page, and locale packs with actual `shell_exec` behavior (no command allowlist, `allow_network` reserved, process-tree kill on Windows vs. main process termination on macOS/Linux).

## v1.6.2 (2026-12-25)

### 中文

**全页面响应式布局重构、视觉层级与状态反馈优化**

- **全局导航与更新弹窗修复**：重构单份响应式顶栏 DOM（避免重复挂载与窄屏溢出），中窄桌面自动收起品牌文字防撞、移动端切换为双行顶栏并支持横向滚动胶囊导航；改用 `useLayoutEffect` 同步滑块并补齐键盘 `:focus-visible` 焦点环；修复更新弹窗空版本号显示、窄屏 `120%` 缩放下左缘裁切及点击触发按钮时的收起/重开竞态，支持 `Escape` 与点击外部关闭。
- **仪表盘与账号管理体验升级**：仪表盘深色切号中心补齐运行状态、策略与最近重置摘要以平衡留白，去除重复 `自动切号` 徽章，提升切号下拉层级（`z-[70]`），并优化 3 账号备用池的宽屏 3 列排布；账号管理页重构桌面单行/移动端分层工具栏消除重叠遮挡，放宽表格邮箱列并将通道徽标移至次行，切换按钮升级为带图标的「切换至 App / 已绑定 App」，筛选栏增加渐隐滚动提示；添加账号弹窗优化窄屏 Tab 排版与关闭按钮 `aria-label`。
- **统计分析与悬浮小窗优化**：前端区分统计接口失败态（可重试错误横幅/卡片）与真实无数据空态；修复窄屏 5 个子页签与图例胶囊挤压换行；悬浮小窗顶部由 4 列空壳精简为单宿主 `Antigravity App` 状态条；修复开发态 Vite 插件调用 `am stats --json` 的 `ENOBUFS` 缓冲限制（兼容 Windows `am.exe` 与 `release` 回退）。
- **远程桥接与系统设置抛光**：桥接页新增浏览器预览态提示横幅并修正窄屏留白；自定义执行模型卡片折叠态按钮稳居右上角；设置页统一应用路径与 `launch_args` 输入框左对齐，移除未加载时的硬编码占位数据（改显示 `--`），优化窄屏快捷键徽章、轮询间隔与选号策略分段条的横向滚动排布。

### English

**Full-Page Responsive Layout Overhaul, Visual Hierarchy, and State Feedback Polish**

- **Navbar & Update Popover Fixes**: consolidated responsive navbar into a single DOM tree (avoiding duplicate mounts and narrow-viewport overflow) with desktop anti-collision brand collapsing and a two-row mobile layout; switched tab indicator sync to `useLayoutEffect` and restored keyboard `:focus-visible` rings; fixed empty version display in `UpdatePopover`, mobile clipping under 120% CSS zoom, and trigger-button toggle race, adding `Escape` and outside-click dismissal.
- **Dashboard & Accounts Refinements**: balanced the Dashboard hero card with live host status, strategy, and next-reset summaries, removed duplicate auto-switch badges, raised the switch dropdown to `z-[70]`, and balanced 3-account reserve grids; refactored the Accounts toolbar for zero mobile overlap, widened table email columns while moving channel badges to the secondary row, upgraded switch buttons with clear icons and action labels, added fade-mask scroll cues to filters, and improved mobile tabs and close-button accessibility in `AddAccountDialog`.
- **Stats & Mini Popover Improvements**: separated stats request failure states (with retry banners/cards) from empty data states; fixed mobile wrapping on the 5 sub-tabs and chart legend pills; replaced the unused 4-column mini popover host bar with a single `Antigravity App` status row; fixed Vite dev middleware `ENOBUFS` buffering for `am stats --json` (supporting Windows `am.exe` and `release` fallback).
- **Bridge & Settings Polish**: added a browser-preview notice and mobile spacing fix in Bridge; anchored collapsed `ExecutorModelCard` actions to the top-right; aligned app path and `launch_args` inputs in Settings, replaced hardcoded initial storage metrics with neutral `--` placeholders, and prevented narrow-screen wrapping on shortcut badges and segmented controls.

## v1.6.1 (2026-12-24)

### 中文

**Antigravity 2.43.1 出站指纹同步、Windows 自定义安装探测、执行模型边界补齐与 `app_storage.json` 原子写**

- **出站指纹兜底基线同步至 2.43.1**：`OFFICIAL_HUB_VERSION` / `OFFICIAL_HUB_CL` 更新为 `2.43.1` / `1051944599`，本机未安装或自定义路径未命中动态指纹提取时保持最新官方基线。
- **Windows 自定义安装目录探测**：`am-proxy` 新增零第三方依赖的 `HKCU` 卸载注册表 `DisplayIcon` 回退探测（兼容引号、图标索引与含逗号路径），并在启动定位与版本查询阶段统一复用，解决使用 `/D=` 安装到非默认盘符且客户端未运行时的路径遗漏问题。
- **执行模型安全清洗路径补齐与 CI 覆盖**：`am-executor` 补齐 `setCodeAssistGlobalUserSetting`（设置写）、`streamGenerateChat` / `internalAtomicAgenticChat`（生成清洗）与 `uploadPerformanceProfile`（遥测）路径处理；CI 工作流同步将 `am-executor` 纳入 Windows 与跨平台测试矩阵。
- **`app_storage.json` 原子写防截断**：切号同步客户端条款/向导状态时优先使用 `atomic_write_secure` 原子替换（失败时保留直写回退），避免异常中断导致配置文件损坏。

### English

**Antigravity 2.43.1 Outbound Fingerprint Sync, Windows Custom Install Detection, Executor Boundary Hardening, and Atomic `app_storage.json` Writes**

- **2.43.1 Outbound Fingerprint Fallback Baseline**: updated `OFFICIAL_HUB_VERSION` / `OFFICIAL_HUB_CL` to `2.43.1` / `1051944599` so baseline fallback stays aligned when local dynamic fingerprint extraction is unavailable.
- **Windows Custom Install Path Detection**: added a zero-dependency `HKCU` Uninstall `DisplayIcon` fallback reader in `am-proxy` (handling quotes, icon indices, and comma-containing paths), reused across launcher binary resolution and version detection to cover `/D=` installs on non-default drives while the client is not running.
- **Executor Security Path Coverage & CI**: extended `am-executor` security routing to cover `setCodeAssistGlobalUserSetting` (settings write), `streamGenerateChat` / `internalAtomicAgenticChat` (generation sanitization), and `uploadPerformanceProfile` (telemetry); added `am-executor` to both Windows and cross-platform CI test jobs.
- **Atomic `app_storage.json` Writes**: onboarding/terms synchronization during switching now prefers `atomic_write_secure` with a direct-write fallback on error, reducing truncation risk on abrupt termination.

## v1.6.0 (2026-12-23)

### 中文

**2.40+ 双通道切号防 1h 退登、重启参数保留、消费级轨道自愈与远程桥接零配置临时隧道**

- **2.40+ 双通道 OAuth 与防 1 小时退登**：`TokenInfo` 新增 `channel_tokens` 双通道凭证并存，切换同邮箱新旧通道不再互相覆写；配额刷新与切号前自动保活即将过期/为空的子通道令牌，活跃账号识别同步支持按子通道 RT 反查；`antigravity_unified` / `antigravity_gcp`（884 客户端）授权链接对齐原生 `flexible-api` 作用域并移除 `include_granted_scopes=true`，旧 10710 个人客户端保持不变。
- **Unified 凭据槽位跨平台加固**：Antigravity 2.40+ 缺 `~/.gemini/antigravity-unified-session` 标志时自动补建；槽位缺失时按平台格式自动重建模板，旧通道账号切号时输出风险提醒但不阻断；补齐 Linux Secret Service（`login` collection 优先查询、双写与回退语义）；`jetski-standalone-oauth-token` 仅对 Unified 账号写入 `"unified": true`。
- **重启保留启动参数与 `launch_args` 配置**：2.x 完整重启切号自动按白名单继承运行中的 `--remote-debugging-port` / `--user-data-dir`；`AppConfig` 新增 `launch_args`（支持设置页、`am config --launch-args` 与 `AM_LAUNCH_ARGS` 环境变量覆盖），在 Windows / macOS / Linux 启动链路全平台透传并保留执行模型环境注入。
- **消费级轨道自愈与 Workspace Team 套餐识别**：`loadCodeAssist` 返回空项目且无套餐时自动携带 `X-Aicode-Account-Track: consumer` 重试一次；支持 `isWorkspaceUser` 判定 `ENTERPRISE` 与 `ws-gemini-teams-*-tier` 归一化（如 `TEAMS STANDARD` / `TEAMS PREMIUM`）；自动将 `project_id == "aicode-consumers"` 且误标为 `antigravity_gcp` / `is_gcp_tos: true` 的账号自愈为 `antigravity_unified` / `is_gcp_tos: false`，配额回填优先采用本次拉取的最新订阅等级。
- **远程桥接零配置临时隧道与后台探活重连**：桥接页签新增按需下载并启动官方 `cloudflared` 建立临时 HTTPS 隧道（无需注册账号或自建反代），新增后台公网 `/health` 定期探活、启动初始预热宽限期与连续失败 3 次自动重连受管隧道，并修复 Tailscale Funnel 状态同步与激活 URL 提取。
- **界面与 4 语言补齐**：账号管理页列表/卡片新增 `双通道` / `Unified` / `旧通道·点此补授` 徽标（点击旧通道徽标直接打开统一授权弹窗），添加账号弹窗默认推荐 Unified 通道授权；`getAccountTier` 兼容 `teams` / `ws-*` 判为 `ENTERPRISE`；中/英/日/俄 4 语言包全量补齐并修复旧键缺失。

### English

**Antigravity 2.40+ Dual-Channel Switch Hardening, Relaunch Argument Preservation, Consumer Track Self-Healing, and Zero-Config Bridge Quick Tunnel**

- **Antigravity 2.40+ Dual-Channel OAuth & 1h Sign-Out Prevention**: `TokenInfo` now persists a `channel_tokens` map so legacy and Unified credentials for the same email coexist without overwriting each other; quota refresh and pre-switch validation keepalive expiring/empty channel tokens, and active-account detection matches against all channel refresh tokens; `antigravity_unified` / `antigravity_gcp` (884 clients) now request only the native `flexible-api` scope without `include_granted_scopes=true`, while the legacy 10710 personal client keeps its original scope.
- **Cross-Platform Unified Slot Resilience**: automatically creates `~/.gemini/antigravity-unified-session` on 2.40+ when missing; rebuilds an empty Unified slot with platform-native template formats while warning (without blocking) on legacy-only accounts; adds Linux Secret Service support (`login` collection preferred for lookup, dual-write with clean-miss fallback); writes `"unified": true` into `jetski-standalone-oauth-token` only for Unified accounts.
- **Relaunch Launch Args Preservation & `launch_args` Config**: full-restart switches on 2.x now inherit allowlisted `--remote-debugging-port` / `--user-data-dir` arguments from the running client; added `AppConfig.launch_args` configurable via Settings, `am config --launch-args`, or `AM_LAUNCH_ARGS` override, forwarded on Windows / macOS / Linux alongside executor environment injection.
- **Consumer Track Self-Healing & Workspace Team Tiers**: `loadCodeAssist` retries once with `X-Aicode-Account-Track: consumer` when project and tier are empty; supports `isWorkspaceUser` → `ENTERPRISE` and `ws-gemini-teams-*-tier` normalization (`TEAMS STANDARD` / `TEAMS PREMIUM`); self-heals `aicode-consumers` accounts misclassified as `antigravity_gcp` / `is_gcp_tos: true` to `antigravity_unified` / `is_gcp_tos: false`; quota backfill now prefers freshly fetched subscription tiers.
- **Bridge Zero-Config Quick Tunnel & Health Watch Reconnect**: added on-demand official `cloudflared` download/launch for instant ephemeral HTTPS tunnels without account signup or custom reverse proxy, background public `/health` probing with startup warm-up grace window and automatic reconnect after 3 consecutive failures, plus Tailscale Funnel status sync and activation URL extraction fixes.
- **UI & 4-Locale Coverage**: account list/card views show `Dual` / `Unified` / `Legacy · Re-auth` channel badges (clicking a legacy badge opens the Unified re-auth dialog), and the Add Account dialog defaults to the Unified channel; `getAccountTier` recognizes `teams` / `ws-*` as `ENTERPRISE`; completed zh/en/ja/ru locale packs and filled previously missing keys.

## v1.5.1 (2026-12-21)

### 中文

**Unified 登录 AICode 配额协议适配、存量账号自愈与 2.x 项目统计修复**

- **AICode 配额与套餐协议适配**：在 CloudCode PA 返回 `403` 或缺失订阅等级（如 Unified 个人登录）时，自动回退调用 AICode `GET` 接口（`/v1alpha:fetchLicenses` 与 `/v1alpha/remote:getUserQuotaSummary`）拉取完整套餐等级与双轨配额；精确区分 `403 VALIDATION_REQUIRED` 与永久禁用，避免误判封禁。
- **本地 Unified 凭据识别与存量账号自愈**：导入本地凭据时区分 Unified 个人登录与企业 GCP 提示，按提示顺序刷新且仅在客户端不匹配时回退；配额刷新与后台轮询自动纠正历史误标为 `antigravity_gcp` / `is_gcp_tos: true` 的个人订阅账号，前端 `getAccountTier` 改为服务端明确等级优先。
- **账号持久化残留字段清理**：修复 `StorageManager::save_account` 合并写盘时不会移除已置为 `None` 的状态字段（如 `disabled_reason`、`validation_url` 等）的问题，同时完整保留未知扩展字段以兼容主分支元数据。
- **Antigravity 2.x 项目统计解析与展示修复**：兼容读取 `conversation_summaries` 中的 `project_id` 与 `parent_conversation_id`，结合 `~/.gemini/config/projects` 解析项目名称并支持子会话继承父会话归属，兼容 JSON 数组格式 `workspace_uris`；修复项目统计页下拉框与搜索直接显示内部标识 `__ALL__` 的问题。

### English

**Unified Login AICode Quota Protocol Support, Account State Self-Healing, and 2.x Project Analytics Fixes**

- **AICode Quota & License Fallback**: falls back to AICode `GET` endpoints (`/v1alpha:fetchLicenses` and `/v1alpha/remote:getUserQuotaSummary`) when CloudCode PA returns `403` or omits tier info (such as Unified consumer sign-in), restoring full tier and dual-pool quota data; distinguishes `403 VALIDATION_REQUIRED` from permanent account disablement.
- **Local Unified Credential Hints & Account Self-Healing**: differentiates Unified consumer sign-in from enterprise GCP hints during local credential import, refreshing in hint order and falling back only on client mismatch; quota refresh and background polling automatically heal legacy consumer accounts mislabeled as `antigravity_gcp` / `is_gcp_tos: true`, and `getAccountTier` prioritizes explicit server tiers over client heuristics.
- **Persisted Stale Field Cleanup**: fixed `StorageManager::save_account` so state fields cleared to `None` (such as `disabled_reason` and `validation_url`) are removed on merge-write while preserving unknown extension fields.
- **Antigravity 2.x Project Analytics & Label Fixes**: reads `project_id` and `parent_conversation_id` from `conversation_summaries`, resolves project names via `~/.gemini/config/projects` with parent-conversation inheritance and JSON-array `workspace_uris` support; fixed `__ALL__` showing as a raw internal token in the Project Analytics selector and search.

---

## v1.5.0 (2026-12-18)

### 中文

**高安全自定义执行模型（Executor-Only BYOM）与规划器交接加固**

- **高安全自定义执行模型（Executor-Only BYOM）**：新增独立 `am-executor` 本地回环网关（默认关闭、仅绑定 `127.0.0.1`），支持将自有模型（OpenAI Chat Completions / OpenAI Responses / Anthropic Messages 三协议及 `/models` 自动发现）仅注入 Antigravity 设置页「Executor Model」，不污染主对话模型列表与 Orchestrator 编排器槽位。
- **5 道安全隔离边界**：零私有签名（`thoughtSignature` 仅下发标准占位符，思维链与加密签名存于进程内存 LRU `ReplayCache`）、本地静默吞掉 REST/gRPC 遥测上报、剥离 `setUserSettings` 与生成请求中的自定义模型标识/合成签名、仅通过子进程环境变量注入不改系统全局变量，关闭开关或退出时自动清理 `~/.gemini/config/config.json` 残留。
- **规划器交接与协议加固**：完整保留 Gemini Planner 的 `thought` 思考链用于 DeepSeek `reasoning_content` 多轮工具调用交接；自动适配 `deepseek-flash` 的 `reasoning_effort`、思考模式 `tool_choice` 降级、MCP 空属性 JSON Schema / `call_id` / 多模态图片归一化与 gzip 请求解压；上游 4xx 错误精确直出并脱敏（不再伪装成 502 触发 9 次重试）。
- **设置页可视化配置与诊断**：设置页新增自定义执行模型折叠卡片，支持一键拉取上游 `/models` 列表、自定义上下文窗口（含 `128K / 200K / 600K / 1M` 快捷项）与最大输出、思考深度/传图开关、连接测试、「保存并重启 Antigravity」、实时接入计数与最近报错展示，同步补齐中/英/日/俄 4 语言包。

### English

**High-Security Custom Executor Model (Executor-Only BYOM) and Planner Handoff Hardening**

- **High-Security Custom Executor Model (Executor-Only BYOM)**: added the standalone `am-executor` loopback gateway (disabled by default, bound to `127.0.0.1` only) supporting OpenAI Chat Completions, OpenAI Responses, and Anthropic Messages protocols plus `/models` discovery, injecting the custom model exclusively into Antigravity's Settings → Executor Model slot without polluting the main chat picker or Orchestrator slot.
- **Five Security Isolation Boundaries**: zero private signatures (outbound `thoughtSignature` always uses the standard placeholder while reasoning chains and encrypted signatures stay in an in-memory LRU `ReplayCache`), local swallowing of REST/gRPC telemetry, stripping custom model markers and synthetic signatures from `setUserSettings` and generation requests, child-process-only environment injection, and automatic cleanup of `~/.gemini/config/config.json` residue on disable or exit.
- **Planner Handoff & Protocol Hardening**: preserves Gemini Planner `thought` blocks for DeepSeek `reasoning_content` multi-turn tool handoffs; adapts `deepseek-flash` `reasoning_effort`, downgrades forced `tool_choice` under thinking mode, normalizes MCP empty-property JSON Schemas / `call_id` / inline image MIME & base64, decompresses gzip request bodies, and surfaces sanitized 4xx upstream errors directly instead of masking them as 502 retry loops.
- **Settings Card & Diagnostics**: added the collapsible custom executor card in Settings with one-click `/models` discovery, configurable context window (with `128K / 200K / 600K / 1M` presets) and max output tokens, thinking depth/vision toggles, connection probe, save & restart Antigravity, live fetch/request counters, and last-error display, alongside zh/en/ja/ru locale updates.

---

## v1.4.0 (2026-12-17)

### 中文

**同步上游 2.40+ 原地更新、文件锁单实例、设置页竞态修复与任务日志守护**

- **Antigravity 2.40+ Unified Keychain 原地更新**：切号时直接原地更新 `gemini:antigravity-unified` 槽位负载（支持 Windows 凭据管理器与 macOS Keychain 及跨平台同步），保留客户端写入的元数据，不再删除 unified 条目或清除 `~/.gemini/antigravity-unified-session` 标志。
- **文件锁单实例守卫**：使用数据目录独占文件锁 `gui.instance.lock`、系统分配回环端口 `gui.instance.endpoint` 与 2 秒交接门替代固定端口，避免 Windows 保留端口引发单实例启动冲突。
- **设置页竞态与自动切号设置**：配置、开机启动、系统信息与版本改为并发独立加载；串行保存队列合并加载前修改并保留 `bridge` 字段避免误覆盖；新增自动切号开关、触发阈值（1~50%，含 5/10/15/20 快捷项）及切号通知配置。
- **选号策略与首页增强**：新增 `custom-order` 自定义顺序策略，按双池（Gemini / Claude）短板水位配额计算与可用性排序；Dashboard 并行拉取宿主与账号并完整支持自定义顺序。
- **任务日志守护**：新增 2 秒双采样大日志检测/清理（仅限 Antigravity App 的 `brain` 目录），提供 GUI「设置 → 关于」卡片与 `am log-guard` CLI，并支持一键安装/卸载 `~/.gemini/GEMINI.md` 守护规则。
- **运维与跨平台修复**：本地用量统计新增分叉会话前缀去重与工作区继承；账号查找支持唯一邮箱前缀（歧义仍报错）；Windows 启动器脱离控制台隐藏窗口；Chromium 代理包装器同步注入 `--proxy-server` 与 `--proxy-bypass-list`；中/英/日/俄 4 语言包补齐 26 项新文案。

### English

**Sync Upstream 2.40+ In-Place Keyring Update, File-Locked Single Instance, Settings Race Fix, and Task Log Guard**

- **Antigravity 2.40+ Unified Keychain In-Place Update**: account switching now updates the `gemini:antigravity-unified` payload in place (Windows Credential Manager and macOS Keychain with cross-platform sync), preserving client-written metadata instead of deleting the unified entry or clearing `~/.gemini/antigravity-unified-session`.
- **File-Locked Single Instance Guard**: replaced the fixed-port check with a data-dir exclusive file lock (`gui.instance.lock`), OS-assigned loopback port (`gui.instance.endpoint`), and a 2s handoff gate to prevent Windows reserved-port conflicts.
- **Settings Race Fix & Auto-Switch Controls**: Settings now loads config, auto-launch, system info, and version independently in parallel; a serialized save queue merges pre-load edits and preserves the `bridge` section. Added auto-switch enable toggle, threshold (1–50%, with 5/10/15/20 presets), and switch notification controls.
- **Pick Strategy & Dashboard**: added `custom-order` strategy and bottleneck quota calculation/availability across both Gemini and Claude pools; Dashboard fetches hosts and accounts in parallel and supports custom order.
- **Task Log Guard**: added two-sample stale task log scan/cleanup scoped to the Antigravity App `brain` directory, exposed via the Settings → About card and `am log-guard` CLI, with one-click install/uninstall of the `~/.gemini/GEMINI.md` guard rule.
- **Ops & Cross-Platform Fixes**: deduplicated forked session prefixes and inherited workspace metadata in local usage stats; supported unique email-prefix account lookup (still rejecting ambiguous matches); detached the Windows launcher from console windows; added `--proxy-server` and `--proxy-bypass-list` injection to Chromium proxy wrappers; completed 26 new i18n keys across zh/en/ja/ru locale packs.

---

## v1.3.4 (2026-12-17)

### 中文

**出站指纹与配额刷新收敛 + 本地只读导入主推 + macOS 桥接路径修复**

- 修复 Windows 与跨平台动态指纹探测：基线升级至 `2.41.1` / `cl=1044616450` 并动态生成 OS/Arch，Windows 优先读取本机 `Antigravity.exe` 的 PE 版本号，不再回退过期的 `2.33.0` 兜底。
- 移除 `.sandbox.googleapis.com` 备用端点，缓存 `loadCodeAssist` 并将并发三连请求改为顺序调用（401/403 短路并间隔 150ms）；OAuth 请求补齐 User-Agent 并收紧客户端回退逻辑，取消盲撞默认客户端 ID。
- 取消托盘小窗打开时的静默自动刷配额；全量刷新与轮询跳过已禁用账号，加入 60 秒冷却去重与 1.5~3.5 秒随机抖动。
- 新增账号弹窗主推「官方客户端登录 → 本地只读导入」，内置 OAuth 降为次选备选（重授权场景默认切回 OAuth 标签），并同步更新中/英/日/俄 4 语言包。
- 下线对 Antigravity 2.x 桌面端无效的独立设备指纹隔离功能（移除相关 UI、CLI、Tauri 命令及 `serviceMachineId` 写入），保留 `types.rs` 的 `device_profile` 字段以兼容旧 `accounts/*.json`。
- 修复 macOS 远程桥接目录沙箱误拦 `/private/tmp` 与 `/private/var/folders` 的问题，改为精确判定 `/private` 保护目录。

### English

**Outbound Fingerprint & Quota Refresh Hardening + Local Read-Only Import Flow + macOS Bridge Path Fix**

- Fixed dynamic fingerprint detection on Windows and cross-platform: updated the baseline to `2.41.1` / `cl=1044616450` with dynamic OS/Arch, and Windows now reads the PE version of local `Antigravity.exe` first instead of falling back to stale `2.33.0`.
- Removed the `.sandbox.googleapis.com` fallback endpoint, cached `loadCodeAssist`, and replaced concurrent triple fan-out with sequential requests (short-circuiting on 401/403 with 150ms pacing); added consistent User-Agent headers to OAuth requests and tightened client fallback to stop blind default client ID probing.
- Disabled silent auto quota refresh when opening the tray mini popover; full refresh and polling now skip disabled accounts, deduplicate with a 60-second cooldown, and add 1.5–3.5s random jitter.
- Promoted "Official App Sign-in → Local Read-Only Import" as the primary flow in the Add Account dialog, demoted built-in OAuth to a secondary fallback (defaulting to the OAuth tab for re-auth), and updated zh/en/ja/ru locale packs.
- Retired the ineffective standalone device profile isolation feature for Antigravity 2.x desktop (removed UI, CLI, Tauri command, and `serviceMachineId` writes) while preserving the `device_profile` field in `types.rs` for backward compatibility with existing `accounts/*.json`.
- Fixed macOS remote bridge sandbox checks to accurately guard `/private` directories while allowing `/private/tmp` and `/private/var/folders`.

---

## v1.3.3 (2026-12-16)

### 中文

**统计与首页重构 + 切号与配额运维账本 + 精简 4 语言**

- 新增本地运维账本（`ops_ledger.db`）：持久化记录每次手动/智能/自动切号事件（含耗时、触发原因与失败信息）及 5 分钟去重的配额快照，实时统计掉电速率（%/h）、预计可用时长（ETA）与 429 限流次数；设置页清理日志同步清理历史账本。
- 首页精简去噪：移除实时请求等化器频谱与 180° 仪表盘，改为双池（Gemini / Claude）简洁进度条、最近切号动态与备用账号池余量/ETA 卡片。
- 统计页升级为五视角（总览 / 运维账本 / 模型分析 / 项目分析 / 流水账本）：移除双同心环、极坐标玫瑰图与战报海报，收编本地用量至流水账本；吞吐/缓存曲线对无采样时段保留真实断点不再补零画横线。
- 多语言精简为简体中文、英语、俄语、日语 4 种（移除其余 8 份语言包），旧配置语言代码自动回退，托盘菜单与新增运维统计文案 4 语言全量补齐。

### English

**Dashboard & Stats Redesign + Switch/Quota Ops Ledger + Slimmed to 4 Locales**

- Added a local ops ledger (`ops_ledger.db`): persists every manual/smart/auto switch event (with duration, trigger and failure reason) plus 5-minute deduplicated quota snapshots to compute drain rate (%/h), estimated time available (ETA) and 429 rate-limit counts; pruning logs in Settings now also clears the ledger history.
- Decluttered the Dashboard: removed the live request equalizer spectrum and 180° gauge in favor of clean dual-pool (Gemini / Claude) progress bars, recent switch activity and backup pool headroom/ETA cards.
- Upgraded Stats into five perspectives (Overview / Ops / Model / Project / Ledger): removed the dual concentric rings, polar rose chart and poster card, folded local usage into the Ledger view, and preserved real `null` gaps instead of zero-filling lines on unsampled periods.
- Slimmed localization to 4 languages (Simplified Chinese, English, Russian, Japanese), removing the other 8 locale packs, auto-falling back legacy language codes, and completing tray menu and new ops copy across all 4 locales.

---

## v1.3.2 (2026-12-14)

### 中文

**远程桥接体积优化：降低网页端额度消耗**

- 新增 `files_outline` 工具：按语言（Markdown / Rust / TS / Vue / Python / Go / Java / TOML / YAML / JSON）提取符号与标题大纲，只返回 `行号: 结构`，替代「先整文件读取再自己找位置」的高消耗路径。权限档位工具数同步为 `readonly 8 / standard 13 / power 14`。
- `files_read` 支持 `files=[{path,start_line,end_line}]` 批量读取，单次可读 8 个文件、合计 1000 行 / 36000 字符；单文件默认从 800 行降为 200 行，并新增字符预算，避免一次拉入超长文档。
- 修复 `files_glob` 花括号展开（`*.{ts,tsx}`、`src/{a,b}/*.rs`）与字符类（`[0-9]`、`[!a]`），此前花括号被当成字面量导致远程端需要反复补发查询。
- `files_search` 结果不再同时返回重复的 `text` / `context` 字段，超长行按 300 字符截断、总输出上限 16000 字符，命中预算耗尽时正确标记 `truncated`。
- MCP 工具结果由 pretty JSON 改为紧凑 JSON（`ok()`），固定开销显著下降。
- `shell_exec` 输出上限由 32 KiB 降为 16 KiB，截断策略改为保留头 25% + 提示标记 + 尾 75%，既能看到命令开头也能看到最终结论。
- 移除 `read_file` 结果中的冗余元数据，行号前缀压缩为 `N: ` 形式，并返回 `next_start_line` 便于精确续读。
- GUI 桥接页展示的工具数量与审计日志标签同步支持 `files_outline`。

### English

**Slimmer Remote Bridge Output to Cut Web Quota Burn**

- New `files_outline` tool: extracts symbol / heading outlines for Markdown, Rust, TS, Vue, Python, Go, Java, TOML, YAML, and JSON, returning only `line: structure` so remote agents no longer need a full-file read just to locate code. Profile tool counts are now `readonly 8 / standard 13 / power 14`.
- `files_read` accepts `files=[{path,start_line,end_line}]` batch reads (up to 8 files, 1000 lines, 36000 chars per call); the default window dropped from 800 to 200 lines and single-file output is now character-budgeted.
- Fixed `files_glob` brace expansion (`*.{ts,tsx}`, `src/{a,b}/*.rs`) and character classes (`[0-9]`, `[!a]`); braces were previously matched literally, forcing remote clients to re-issue queries.
- `files_search` no longer duplicates `text` / `context` payloads, truncates overly long lines at 300 chars with a 16000-char total budget, and reports `truncated` when the budget runs out.
- MCP tool results switched from pretty-printed to compact JSON, removing fixed per-call overhead.
- `shell_exec` output cap lowered from 32 KiB to 16 KiB with head-25% / marker / tail-75% truncation so both the command start and final result survive.
- Removed redundant `read_file` metadata, compacted line prefixes to `N: `, and added `next_start_line` for precise follow-up reads.
- The GUI bridge page and audit log labels now cover `files_outline`.

---

## v1.3.1 (2026-12-13)

### 中文

**Antigravity 2.40.0+ 双槽位凭据与切号修复**

- 适配 Antigravity 2.40.0 `slottedTokenStorage` 双槽位机制：当 `~/.gemini/antigravity-unified-session` 存在时优先读取系统凭据库中的 `gemini:antigravity-unified`，解决「原生端」当前账号显示与实际客户端不一致的问题。
- 切号写入目标账号凭据时主动清除 `~/.gemini/antigravity-unified-session` 与 `gemini:antigravity-unified`，并补齐清理应用数据根目录下的 `credential-user-scope` 与 `needs-auth-cache-*`，确保切号真实生效。
- Antigravity 2.x（及版本未知场景）切号默认改为完整重启客户端，通过进程树清理与 `wait_for_classic_app_exit` 等待旧进程完全退出后再补写凭据与拉起，解决仅杀 `language_server` 热切导致模型列表异常及 Orchestrator 设置丢失的问题。
- `import_accounts_from_local_db` 同时扫描活跃、Legacy 与 Unified Keyring 槽位并去重。
- 包含 Linux 与 macOS 跨平台条件编译修复。

### English

**Antigravity 2.40.0+ Dual-Slot Credentials & Account Switching Fix**

- Adapted to Antigravity 2.40.0 `slottedTokenStorage`: prioritize `gemini:antigravity-unified` when `~/.gemini/antigravity-unified-session` exists, fixing the mismatch between the detected active desktop account and the actual logged-in account.
- Clear `~/.gemini/antigravity-unified-session`, `gemini:antigravity-unified`, and app data root `credential-user-scope` / `needs-auth-cache-*` files on account switch so the legacy slot takes effect cleanly.
- Default Antigravity 2.x (and unknown-version) switching to full client restart with full process-tree termination and `wait_for_classic_app_exit`, eliminating broken model lists and missing Orchestrator settings caused by killing only `language_server`.
- Updated `import_accounts_from_local_db` to scan active, legacy, and unified keyring slots with deduplication.
- Includes Linux and macOS cross-platform conditional compilation fixes.

---

## v1.3.0 (2026-12-12)

### 中文

**安全底座：凭据不再进入渲染层**

- 新增 `TokenView` / `AccountView` 脱敏 DTO：`access_token`、`refresh_token`、`id_token` 只保留在 Rust 侧，GUI 与前端只能看到 `has_refresh_token` 等布尔信号；导出依旧由后端直接生成备份内容。
- `files_patch` 增加 `size + mtime + sha256` 指纹 CAS：预检后到写入前若文件被编辑器等外部进程改动即拒绝写入，避免远程补丁覆盖本地新内容。
- 批量写入改为 `staging → 全量 CAS → 快照替换` 三阶段提交，任一文件失败逆序回滚并清理临时文件；同一路径在单次请求中重复出现直接报错，不再基于旧原文生成结果。
- 存储防损：删除账号实体文件失败时不再继续修改索引；`save_account` 索引写入失败时恢复旧实体或清除新建孤儿文件；`find_account` 多命中一律报 `Ambiguous`，不再静默切到错误账号。
- `config.json` 损坏时自动备份为 `config.json.corrupt.<时间戳>`；`AppConfig` 新增 `extra` 兼容层，保存设置不再丢失未知扩展字段。
- OAuth 授权码改为「先校验 client、redirect_uri 与 PKCE，最后在事务中原子标记已用」：提交错误 verifier 不再烧掉合法客户端的授权码；`/oauth/register` 与 `/oauth/authorize` 增加时间窗口限流、字段长度与客户端总数上限，回环回调前缀严格校验，封堵 `http://localhost.evil.com` 这类绕过。

**状态协调：切号全过程串行可观测**

- 新增 `SwitchCoordinator`：进程内互斥 + 跨进程文件锁（含失效回收），GUI 手动切号、后台自动切号与 CLI 不再交错写 Keyring / SQLite / 凭据文件。
- 切号对外抛出分阶段进度事件 `switch://progress`（刷新凭据、写入客户端、重启客户端、保存状态），前端可展示具体卡在哪一步。
- 切号成功后的持久化失败不再被忽略，改为结构化上报，便于提示「客户端已切换但状态保存失败」。
- 自动切号遇候选刷新失败直接淘汰并继续尝试下一候选，不再把不可用账号送进切换流程；Token 刷新按账号串行，避免并发刷新互相覆盖。
- 新增 `BridgeRuntimeCoordinator`：`start` / `stop` / `update_config` 统一走操作锁与配置版本号，落盘失败会同时回滚运行态与内存配置。
- 统一 `normalize_tags`：所有新增、导入、编辑路径共用 8 个标签、15 字符的限制。

**配额真实性：未知就说未知**

- 统计默认只扫描 Classic App 目录，已裁剪的 IDE / CLI 历史需显式设置 `AM_INCLUDE_LEGACY_HOST_STATS=1` 才参与统计。
- 识别不出活跃账号时，用量归到 `unattributed`，不再回退到账号池首个账号，避免把用量错误归给真实账号。
- 删除全部伪造配额（硬编码 `88%` / `45m` / `60%` / `3d` 与默认 `80`/`100`）：5h / 7d 改为从真实 `quota_groups` 提取，缺失时一律为空。
- 仪表盘、账号卡片、Mini 悬浮窗的未知配额统一显示「待刷新」/`--`，池均余量只按已知值求均；粒子电池槽在未知时不点亮。
- 切号失败不再伪造本地成功状态，改为展示真实错误；`Accounts` 与 `Settings` 的原生 `alert` / `confirm` / `prompt` 全部替换为自定义弹窗与提示条，并修掉「清理日志失败也提示已保存」的假成功。
- 重生成设备指纹失败时不再伪造随机 ID；仪表盘过小字号统一提升，改善可读性。

**代理、CI 与文档**

- `am-proxy` 中继重写：循环读取完整 HTTP 头（上限 64 KiB）、严格解析状态行、剩余字节正确转发；新增 256 并发上限与握手 / 建连 / 空闲超时。
- 实现上游 HTTP Basic 与 SOCKS5 RFC 1929 用户名密码认证，代理节点的认证字段不再是摆设。
- CI 与 Release 改用 `npm ci` 保证可复现安装，`tauri-action` 固定到具体 commit；新增 Linux / macOS 跨平台 `cargo check` 与测试 job。
- `docs/GUI_DESIGN.md` 顶部标注为「仅 Classic App 精简分叉」的历史设计稿。

### English

**Security foundation: credentials never reach the renderer**

- New `TokenView` / `AccountView` DTOs: `access_token`, `refresh_token` and `id_token` stay in Rust; the GUI only sees booleans such as `has_refresh_token`. Backups are still produced by the backend.
- `files_patch` now performs a `size + mtime + sha256` fingerprint CAS: if the file changes between pre-check and commit (for example saved in an editor), the write is rejected instead of silently overwriting local work.
- Batch writes use a `staging → full CAS → snapshot replace` commit with reverse rollback and temp-file cleanup; the same path twice in one request is rejected.
- Storage hardening: failure to delete an account file no longer leaves the index updated; a failed index write restores the previous entity file or removes the new orphan; `find_account` reports `Ambiguous` instead of silently choosing the first match.
- A corrupt `config.json` is backed up as `config.json.corrupt.<ts>`, and `AppConfig` gained an `extra` compatibility layer so unknown fields survive settings saves.
- OAuth authorization codes are now validated (client, redirect URI, PKCE) before being atomically consumed, so a wrong verifier cannot burn a legitimate client's code. `/oauth/register` and `/oauth/authorize` gained window-based rate limits, field-size and client-count caps, and strict loopback prefix checks that reject `http://localhost.evil.com`.

**State coordination: serialized, observable switching**

- New `SwitchCoordinator`: an in-process mutex plus a cross-process file lock (with stale reclaim), so manual GUI switches, background auto-switching and the CLI never interleave Keyring / SQLite / credential writes.
- Switching emits staged progress events (`switch://progress`: refreshing token, writing credentials, restarting client, persisting state) for precise UI feedback.
- Persistence failures after a successful switch are reported instead of ignored.
- Auto-switching drops candidates whose token refresh fails and tries the next one; token refresh is serialized per account.
- New `BridgeRuntimeCoordinator`: `start` / `stop` / `update_config` share an operation lock and config version, and a failed persist rolls back both runtime and in-memory config.
- Unified `normalize_tags` (8 tags, 15 chars) across add, import and edit paths.

**Honest quotas instead of fabricated numbers**

- Stats scan only the Classic App directory by default; trimmed IDE / CLI history requires `AM_INCLUDE_LEGACY_HOST_STATS=1`.
- Unresolvable active accounts are attributed to `unattributed` instead of falling back to the first account in the pool.
- Removed every fabricated quota value (hard-coded `88%` / `45m` / `60%` / `3d` and the `80`/`100` defaults); 5h / 7d now come from real `quota_groups` and stay empty when absent.
- Dashboard, account cards and the mini popover show "pending refresh" / `--` for unknown quotas, pool averages use only known values, and battery slots stay dark when unknown.
- Failed switches no longer fake a local success; native `alert` / `confirm` / `prompt` in Accounts and Settings are replaced with in-app dialogs and toasts, and "prune logs" no longer reports success on failure.
- Fingerprint regeneration no longer invents a random ID, and dashboard micro-typography was raised for readability.

**Proxy, CI and docs**

- `am-proxy` relay rewritten: full looped HTTP head reads (64 KiB cap), strict status-line parsing, correct remainder forwarding, 256-connection semaphore, and handshake / connect / idle timeouts.
- Upstream HTTP Basic and SOCKS5 RFC 1929 username/password auth are implemented, so node credentials actually work.
- CI and Release use `npm ci` for reproducible installs, `tauri-action` is pinned to a commit, and a Linux / macOS cross-platform check + test job was added.
- `docs/GUI_DESIGN.md` is marked as a Classic-App-only historical design document.

## v1.2.0 (2026-12-12)

### 中文

**新增：保样式原地修改 Word 文档（`files_patch_docx`）**

- 直接在 `.docx` / `.docm` 上改正文与表格文字，保留原模板样式、页眉页脚、图片与表格边框，不再需要「重新导出干净版本」整篇替换。
- 支持跨 run / XML fragment 的自动拼接替换（Word 常把一句话拆成多个 `w:r`），以及在指定段落前后插入新段落（自动克隆锚点段落样式与首个 run 的字符格式）、删除段落（遇到分节符或表格单元格唯一段落时改为清空正文以保住结构）。
- 写前纯内存预检并留存整份原文件快照，支持可读文本 Diff 与一键完整还原。
- 能力边界已在工具描述与文档中写明：覆盖正文与表格纯文字，不覆盖批注、修订轨迹、超链接目标与复杂域代码。
- 工具档位：只读 7 / 标准 12 / 全能 13。

**新增：顶栏一键「检查更新」与在线更新通道修复**

- 顶部导航栏右侧新增常驻「检查更新」圆钮，不必再翻到「设置 → 关于」底部；发现新版本时该位置自动变为绿色版本胶囊，下载中显示进度、可一键重启完成更新。
- 更新弹窗覆盖完整状态：检查中、已是最新、检查失败（带重试与 GitHub 入口）、发现新版（下载 / 进度 / 待重启 / 重启）。
- **修复更新源地址**：`am-core` 此前仍指向上游 `lbjlaq/Antigravity-Manager` 的独立 tag，导致本仓库发布的新版本永远检测不到；现统一指向本仓库 `haxsd/antigravity-manager` 的 `releases/latest` 通道，与 `tauri.conf.json` 的 updater endpoint 对齐，并新增单测守护不再回退。

**安全与稳定性加固（11 项代码审查修复）**

- 快照跨工作区隔离：快照元数据绑定所属工作区 canonical 路径，切换工作区后旧快照不可列举、不可 diff、不可回滚。
- I/O 限流真正生效：信号量从每次调用新建改为全进程共享，避免并发请求各自持有一份配额耗尽线程池。
- OAuth Refresh Token 单事务原子轮换：查询、吊销旧 token、家族状态检查、签发新 token 在同一 SQLite 事务内完成，杜绝并发刷新把已被吊销的家族重新签出新 token。
- 多文件补丁写盘失败自动回滚：任一文件写盘失败，逆序回滚本次已成功修改的文件，并回报回滚失败项。
- DOCX 解压防护：限制压缩条目数与 `document.xml` 解压上限（16 MiB），防御高压缩比 ZIP 炸弹。
- 文档分页偏移修正：按脱敏前的原始字符数推进 `next_offset_chars`，密钥被替换为更短的 `[REDACTED]` 不再导致跨页重复。
- 429 自动切号落地：配额查询遇 429 / `RESOURCE_EXHAUSTED` 记为限流信号，按 `trigger_on_rate_limit` 开关触发切号，并区分普通网络抖动。
- 配额字段缺失不再误判耗尽：`None` 视为未知而非 0%，仅对明确有效的百分比触发自动切号。
- 移除前端残留的多宿主状态与写入不存在字段的 `auto_switch.targets`，消除静默丢配置与架构漂移。
- 收紧「无损改 Word」「原子批量提交」等超出实现的表述，README 与桥接教程同步更新。

### English

**New: style-preserving in-place Word editing (`files_patch_docx`)**

- Edits body and table text directly inside `.docx` / `.docm` while keeping template styles, headers/footers, images and table borders — no more "re-export a clean copy" workaround.
- Handles replacements spanning multiple runs / XML fragments (Word often splits one sentence across several `w:r`), plus `insert_after` / `insert_before` (cloning the anchor paragraph's style and first run's character formatting) and `delete_paragraph` (blanking content when a section break or a cell's sole paragraph must survive).
- Full in-memory pre-check with a whole-file snapshot before writing, readable text diff and one-click restore.
- Boundaries are documented in the tool description and guides: body and table text only — comments, tracked changes, hyperlink targets and complex fields are not covered.
- Profiles: read-only 7 / standard 12 / full 13 tools.

**New: one-click update check in the navbar, plus a real update channel fix**

- A persistent "check for updates" button now sits in the top-right navbar instead of hiding at the bottom of Settings → About. When an update exists it becomes a green version pill showing download progress and an one-click restart.
- The update popover covers every state: checking, up to date, check failed (retry + GitHub), and update available (download / progress / ready / restart).
- **Fixed the update source**: `am-core` still pointed at the upstream `lbjlaq/Antigravity-Manager` tag, so releases from this repository were never detected. It now targets this repo's `releases/latest` channel, matching the updater endpoint in `tauri.conf.json`, with a unit test guarding against regression.

**Security and stability hardening (11 review findings)**

- Checkpoint workspace isolation: metadata is bound to the owning workspace's canonical path; after switching workspaces old snapshots cannot be listed, diffed or restored.
- Global I/O semaphore: shared process-wide instead of recreated per call, so concurrent requests can no longer each hold their own quota.
- Atomic refresh-token rotation in a single SQLite transaction, preventing concurrent refreshes from minting new tokens for an already-revoked family.
- Automatic rollback for batch patches: if any file fails to write, previously written files in the same call are restored in reverse order.
- DOCX decompression guards: entry-count and 16 MiB `document.xml` limits block zip bombs.
- Pagination offset now advances by the pre-redaction character count, so shorter `[REDACTED]` replacements no longer duplicate content across pages.
- 429 auto-switch implemented: rate-limit signals from quota polling trigger switching per `trigger_on_rate_limit`, distinguished from plain network errors.
- Missing quota fields are treated as unknown instead of 0%, so auto-switch no longer fires on incomplete data.
- Removed the leftover multi-host frontend state and the non-existent `auto_switch.targets` field.
- Tightened "lossless Word editing" / "atomic batch commit" wording across README and guides.

## v1.1.0 (2026-12-11)

### 中文

**新增：内置远程 MCP 桥接（`crates/am-bridge`）**

让 Gemini / Claude 网页端通过 Google 官方 MCP 通道，安全读写你本机指定的一个文件夹。

- **全新独立 crate `crates/am-bridge`**：axum HTTP 服务、OAuth 2.1 + PKCE 授权端、MCP JSON-RPC、三档权限门、目录沙箱、变更快照与审计、Tailscale Funnel 探测。纯 Rust 从零实现，未引入任何第三方桥接项目代码。
- **顶部第 4 个独立「桥接」页签**：三步向导式布局——① 选文件夹 + 选权限档位 → ② 一键启动并复制 HTTPS MCP 地址 → ③ 一键生成并复制一次性配对码；高级选项（端口、自启、自动 Funnel、公网覆盖）默认折叠；管理区合并为「已授权客户端 / 操作记录 / 文件快照与回滚」三个 Tab，工具名已中文化；快照 Diff 按增删行彩色高亮。
- **安全模型**：默认关闭、只监听 `127.0.0.1`、一次性 2 分钟配对码、严格目录 jail、`.env`/私钥/`.git`/`node_modules` 强制隔离、写前自动快照、「暂停写入」紧急开关、每次调用完整审计。
- **三档权限**：只读审计 7 个工具 / 标准读写 11 个 / 全能开发 12 个。
- **文档能力**：原生解析 `.docx` 与文本型 `.pdf`（支持整页切片、表格开关），`files_read_image` 直接把 png/jpg/webp/gif 作为 MCP 原生 image content block 交给模型识图。
- **批量改写**：`files_patch` 支持 `files: [{path, edits}]` 多文件（≤10）一次提交，采用「阶段一纯内存预检 → 阶段二原子落盘」，失败不残留无效快照。
- **一键公网通道**：复用 Tailscale Funnel，自动探测本机域名与映射端口；也可在高级设置里填自定义 HTTPS 域名（Cloudflare Tunnel / Nginx 等）。
- **17 个 Tauri 命令** + **27 个单元测试 / 17 个端到端集成测试**，覆盖 OAuth 流程、工具越权拒绝、快照回滚与目录穿越防御。

**关于页与文档**

- **关于页升级**：副标题改为「桌面客户端账号调度与远程 MCP 桥接中心」；卡片区新增「使用教程」入口（按界面语言跳转中/英文桥接教程）；技术栈徽章补 `Rust am-bridge (MCP)`；底部新增许可与署名说明。
- **全新操作教程**：`docs/BRIDGE_GUIDE_ZH.md` 与 `docs/BRIDGE_GUIDE.md`，涵盖公网方案选择（Tailscale Funnel / 自定义反代 / 本机调试）、桌面端 3 步配置、网页端授权、三档工具完整对照表、日常安全管理、快速自测提示词与常见问题排查。
- **README 中英文重写**：能力表新增「远程 MCP 桥接（v1.1.0 新增）」独立分区，快速上手拆为「账号与配额」+「接入网页端 AI」两部分；架构表加入 `am-bridge`；隐私小节补充桥接隔离机制。
- **`AGENTS.md` / `UPSTREAM.md` 同步**：宿主裁剪阶段标记为完成，补入桥接安全边界纪律与「内置远程 MCP 桥接」差异条。

**工程修正**

- `scripts/bump-version.mjs` 纳入 `crates/am-bridge/Cargo.toml`；`cargo metadata` 改走 `execFileSync`，修复 Windows 下因 `/dev/null` 导致 `Cargo.lock` 不同步的问题；结尾提示改为推送本仓库 `mine`。
- CI 与本地测试命令补 `-p am-bridge`。
- 修正桥接浏览器开发态 mock 的 `download_url`（仍指向上游仓库）与 `tool_count`（7/11/12）。

### English

**New: built-in remote MCP bridge (`crates/am-bridge`)**

Let Gemini / Claude on the web safely read and write one folder on your machine over Google's official MCP channel.

- **New standalone crate `crates/am-bridge`**: axum HTTP server, OAuth 2.1 + PKCE authorization, MCP JSON-RPC, profile gates, directory sandbox, checkpoints and audit, Tailscale Funnel detection. Written from scratch in Rust with no third-party bridge code.
- **4th top-level "Bridge" tab**: three-step guided layout — ① pick folder + permission profile → ② start and copy the HTTPS MCP address → ③ generate and copy a one-time pairing code. Advanced options (port, autostart, auto-Funnel, public override) are collapsed by default; management is merged into **Authorized clients / Activity log / Snapshots & rollback** tabs with localized tool names and a coloured snapshot diff.
- **Security model**: off by default, loopback-only, one-time 120-second pairing codes, strict directory jail, `.env` / private keys / `.git` / `node_modules` blocked, snapshot before every write, emergency write pause, full per-call audit.
- **Three profiles**: read-only 7 tools / standard 11 / full 12.
- **Documents**: native `.docx` and text-layer `.pdf` extraction (page slicing, table toggle); `files_read_image` returns png/jpg/webp/gif as native MCP image content blocks.
- **Batch edits**: `files_patch` accepts `files: [{path, edits}]` (up to 10 files) with an in-memory pre-check followed by atomic writes, so failures leave no stray snapshots.
- **One-click public tunnel** via Tailscale Funnel with automatic domain/mapping detection; a custom HTTPS hostname (Cloudflare Tunnel / Nginx) can be set in Advanced settings.
- **17 Tauri commands** with **27 unit tests / 17 end-to-end integration tests** covering the OAuth flow, privilege rejections, rollback and traversal defences.

**About page & docs**

- **About page**: tagline updated to "Desktop Client Account Manager & Remote MCP Bridge"; new **User Guide** card linking to the localized bridge guide; `Rust am-bridge (MCP)` badge; license/attribution line added at the bottom.
- **New guides**: `docs/BRIDGE_GUIDE_ZH.md` and `docs/BRIDGE_GUIDE.md` covering tunnel options, three-step desktop setup, web authorization, the full tool table, daily safety controls, self-test prompts and troubleshooting.
- **READMEs rewritten** (zh + en) with a dedicated remote-bridge section, split onboarding, the `am-bridge` architecture entry and privacy notes.
- **`AGENTS.md` / `UPSTREAM.md`** synced: host-trimming stage marked complete, bridge security invariants documented, bridge listed as a fork difference.

**Engineering**

- `scripts/bump-version.mjs` now covers `crates/am-bridge/Cargo.toml`; `cargo metadata` uses `execFileSync` so `Cargo.lock` syncs on Windows; release hints point at the `mine` remote.
- CI and local test commands include `-p am-bridge`.
- Fixed the browser-dev bridge mock's `download_url` (still pointed upstream) and `tool_count` (7/11/12).

## v1.0.3 (2026-12-09)

### 中文

- **移除**：`api` 层残留的 IDE 时代本地化接口（`localizeListLocales` / `localizeGetStatus` / `localizeSetIdeLocale` / `localizeSetAppLocale`）与 `LocaleOption`、`LocalizeStatus` 两个类型。
- 这些接口对应的 Tauri 命令在裁剪 IDE 宿主时已删除，前端调用必然报「命令不存在」，属于不可用的死代码；无界面调用方。

### English

- **Removed**: the IDE-era localization helpers left in the API layer (`localizeListLocales` / `localizeGetStatus` / `localizeSetIdeLocale` / `localizeSetAppLocale`) plus the `LocaleOption` and `LocalizeStatus` types.
- Their Tauri commands were already deleted with the IDE host, so any call was bound to fail with "command not found"; nothing in the UI used them.
## v1.0.2 (2026-12-09)

### 中文

- **移除**：工具箱整页（导航由 5 个页签减为 4 个）。其中「免 TUN 代理」与「文件工具与危险操作」两块功能在 GUI 中下线，替代方式分别是系统/Clash TUN 代理与 `am proxy`、`am toolbox` 命令。
- **移除**：仅为该页服务的 10 个 Tauri 命令、代理 API 封装与 12 个语言包中 81 条工具箱文案。
- **变更**：切号时不再有「自动免 TUN 启动」隐式分支，切号只走一条路径。
- **保留**：`am proxy detect/relay/launch` 与 `am-proxy` crate，命令行仍可让客户端单独走代理。

### English

- **Removed**: the whole Toolbox page (nav tabs go from 5 to 4). Its "no-TUN proxy" and "file tools" blocks are gone from the GUI; use a system/Clash TUN proxy, or `am proxy` / `am toolbox` from the terminal instead.
- **Removed**: the 10 Tauri commands, proxy API wrappers and 81 toolbox strings across 12 locale packs that only served that page.
- **Changed**: account switching no longer has an implicit "auto no-TUN launch" branch — a single switch path remains.
- **Kept**: `am proxy detect/relay/launch` and the `am-proxy` crate, so the client can still be launched through a proxy from the CLI.
## v1.0.1 (2026-12-09)

### 中文

- **文档**：`README.md` / `README_ZH.md` 全面重写，只描述桌面客户端分叉的真实能力、Windows 安装、自建更新通道、源码构建与许可；移除上游的下载徽章、Telegram、赞助与 Showcase 链接。
- **关于页**：改为指向本仓库（源码 / 问题反馈），删除上游作者赞赏码、Telegram 频道与 GitHub Sponsors 入口。
- **CLI**：修正 `am --help` 中残留的「4 hosts / target host / hook」措辞。

### English

- **Docs**: rewrote `README.md` / `README_ZH.md` to describe only this desktop-client-only fork — real features, Windows install, the fork's own update channel, source build and licensing; removed upstream download badges, Telegram, sponsor and showcase links.
- **About page**: now points at this repository (source / issues); removed the upstream donation QR codes, Telegram channel and GitHub Sponsors entry.
- **CLI**: fixed leftover "4 hosts / target host / hook" wording in `am --help`.

## v1.0.0 (未发布 · 精简分叉)

### 中文

**本版本从上游 [`antigravity-manager` 分支 v0.0.14](https://github.com/lbjlaq/Antigravity-Manager) 分叉，只保留 Antigravity 桌面客户端支持**（见 [UPSTREAM.md](UPSTREAM.md)）。

- **移除**：IDE、ACP 插件、CLI（`agy`）三类宿主的切换链路、进程探测与插件注入；随之移除 `am statusline` / `am plugin` 子命令。
- **变更**：更新检查指向本仓库发布通道；签名密钥为本仓库自有。
- **修复**：单实例锁端口落入 Windows 保留端口段时无法启动（`bind` 返回 WSAEACCES）。
- **保留**：多账号切号、配额轮询、自动切号、设备指纹与 device-reset、Toolbox 代理、本地用量统计、托盘小窗、`am` CLI。

### English

**Forked from upstream [`antigravity-manager` v0.0.14](https://github.com/lbjlaq/Antigravity-Manager); this fork supports the Antigravity desktop client only** (see [UPSTREAM.md](UPSTREAM.md)).

- **Removed**: IDE / ACP plugin / CLI (`agy`) host switching, process probing and plugin injection, along with the `am statusline` / `am plugin` subcommands.
- **Changed**: update checks now point at this repository's release channel, signed with this fork's own key.
- **Fixed**: startup failure when the single-instance lock port falls inside a Windows reserved port range (`bind` returns WSAEACCES).
- **Kept**: multi-account switching, quota polling, auto-switch, device fingerprint & device-reset, Toolbox proxy, local usage stats, tray popover, `am` CLI.

---

## am-v0.0.14 (2026-12-08)

### English

- **Persist Custom Proxy Nodes in Toolbox** ([Issue #4098](https://github.com/lbjlaq/Antigravity-Manager/issues/4098)): Persist manually added custom proxy nodes (e.g. `socks5://192.168.2.1:XXXX`) and the selected proxy node in `localStorage`, merging them with auto-detected nodes on page switch or refresh so they are no longer lost.
- **Single-Instance Port Squatting Startup Fix** ([PR #4237](https://github.com/lbjlaq/Antigravity-Manager/pull/4237), [Issue #4236](https://github.com/lbjlaq/Antigravity-Manager/issues/4236), thanks to `@koeria`): Distinguish `ConnectionRefused` (no listener on the port, occupied by another process's outbound TCP connection) from an unresponsive existing instance so the app launches normally instead of exiting silently.
- **Remove Active Model Generation Probe** (Ref #4189, Ref #4213): Remove `probe_account_generation` (`generateContent` probe) from `am-core`, `am-gui` Tauri commands, and the Accounts UI to strictly adhere to the zero-proxy / no-active-inference-request principle.
- **CLI Switcher Credential Isolation** (Ref #4240): Avoid overwriting `jetski-standalone-oauth-token` when switching `agy` CLI (`sync_agy_cli = true`), keeping desktop/classic fallback credentials isolated.
- **Account Tag Modal Sync Fix**: Sync `activeModal.account.tags` immediately after adding or removing tags in `Accounts.tsx` so the modal reflects changes without reopening.

### 中文

- **工具箱自定义代理节点持久化**（[Issue #4098](https://github.com/lbjlaq/Antigravity-Manager/issues/4098)）：将手动添加的自定义代理节点（如 `socks5://192.168.2.1:XXXX`）及当前选中的代理节点持久化到 `localStorage`，在切换页面或重新探测节点时与自动探测结果合并去重，不再丢失。
- **单实例端口被其他连接占用时正常启动**（[PR #4237](https://github.com/lbjlaq/Antigravity-Manager/pull/4237)，[Issue #4236](https://github.com/lbjlaq/Antigravity-Manager/issues/4236)，感谢 `@koeria`）：区分 `ConnectionRefused`（端口无监听者，仅被其他程序的出站 TCP 连接占用）与已有实例无响应，避免 macOS 等环境下因临时端口冲突导致 App 静默退出。
- **移除主动模型探测请求**（Ref #4189，Ref #4213）：从 `am-core`、`am-gui` 后端命令及账号列表 UI 中移除 `probe_account_generation`（`generateContent` 探测），严格保持 0 反代、不主动发起模型推理请求的设计定位。
- **切换 `agy` CLI 反向凭据隔离**（Ref #4240）：切换 `agy` CLI（`sync_agy_cli = true`）时不再覆写 `jetski-standalone-oauth-token`，避免影响桌面端/经典版登录账号。
- **修复账号标签弹窗实时同步**：在 `Accounts.tsx` 中增删标签后同步更新弹窗内的 `activeModal.account.tags`，解决点击删除后弹窗内视图未即时刷新的问题。

## am-v0.0.13 (2026-12-05)

### English

- **Locally recorded token usage** ([PR #4210](https://github.com/lbjlaq/Antigravity-Manager/pull/4210), thanks to `cubelikeplayDaniel`): Open **Statistics → Recorded usage** or run `am stats --source local --range 7d --json` to see Antigravity desktop/IDE, `agy`, and Gemini CLI history. The collector reads local records without changing them or contacting an upstream service. Existing account analytics remain unchanged.
- **Gemini CLI history compatibility**: Count valid records that omit the message type and derive missing totals from input and output when optional thinking and tool counts are absent. Missing breakdowns are still shown as unknown, not zero.
- **Snapshot privacy**: Restrict temporary SQLite history copies to owner-only permissions on Unix and use the current user's LocalAppData on Windows.

### 中文

- **本地 Token 用量**（[PR #4210](https://github.com/lbjlaq/Antigravity-Manager/pull/4210)，感谢 `cubelikeplayDaniel`）：在 **统计 → 本地用量** 中查看 Antigravity 桌面端 / IDE、`agy` 和 Gemini CLI 的历史记录，也可使用 `am stats --source local --range 7d --json`。采集器只读本地记录，不修改历史、不访问上游，原有账号统计保持不变。
- **兼容 Gemini CLI 旧记录**：计入未标记消息类型的有效用量记录；缺少可选的思考、工具计数时，仍可根据已有计数推导总量，缺失分项继续显示为未知而非零。
- **快照隐私**：Unix 上的临时 SQLite 历史副本仅所有者可访问；Windows 上改用当前用户的 LocalAppData。

## v0.0.11 (2026-12-05)

### English

- **CLI Usability & Error Display Polish**:
  - Summarized multi-line / raw Google RPC JSON error reasons (`banned_reason`, `forbidden_reason`, `disabled_reason`) into concise single-line text in `am list` so terminal tables stay aligned.
  - Added `--email` alias to `am switch` (alongside positional `ACCOUNT`), fixed the CLI cheatsheet in `Settings.tsx` (`am switch --target ide/app <email>`), and normalized `-help` / `-hlep` / `--hlep` to `--help`.
- **CLI Statusline Session Email Matching (PR #4205, thanks to @Cans518)**:
  - Matched `agy` statusline account and quota display against the `email` field from the CLI session payload instead of the global active manager account, avoiding stale or mismatched quota after switching accounts.
  - Prioritized the active `agy` account when multiple local accounts share the same email, hid account/quota when `email` is omitted or invalid, and added unit tests in `crates/am-core/src/cli_statusline.rs`.
- **Toolbox High-Impact Operations & Recovery Reference (PR #4204, thanks to @Cans518)**:
  - Added a dedicated "File tools and high-impact operations" tab in the GUI Toolbox (`crates/am-gui/ui/src/pages/Toolbox.tsx`) with expandable bilingual explanations and one-click copy buttons for 10 CLI commands.
  - Updated `docs/TOOLBOX_OPERATIONS.md` and `docs/TOOLBOX_OPERATIONS_ZH.md` with byte-for-byte staging verification and `.old` rollback recovery details.
- **Initial Main Window Centering (PR #4203, thanks to @Cans518)**:
  - Enabled `"center": true` for the main window in `tauri.conf.json` and `tauri.windows.conf.json` so fresh launches open centered without overriding user-positioned or multi-monitor window placement on restore.

### 中文

- **CLI 易用性与报错展示优化**：
  - 优化 `am list` 状态列对多行 / 原始 Google RPC JSON 报错（`banned_reason`、`forbidden_reason`、`disabled_reason`）的解析与单行截断，防止撑破终端表格排版。
  - 为 `am switch` 补充 `--email` 兼容参数并同步修正设置页 CLI 速查表（`am switch --target ide/app <email>`），同时支持 `-help` / `-hlep` / `--hlep` 快捷触发帮助输出。
- **按 `agy` 会话邮箱匹配 CLI 状态栏账号与额度（PR #4205, thanks to @Cans518）**：
  - 状态栏改为读取 `agy` 会话输入中的 `email` 并精确匹配本地账号额度，避免在管理器切号后已打开的 CLI 会话显示错账号与额度。
  - 同邮箱多账号场景下优先命中当前 `agy` 活跃账号；宿主省略或传入非法邮箱时自动隐藏，并在 `crates/am-core/src/cli_statusline.rs` 补充单元测试。
- **工具箱新增高影响操作与恢复说明页签（PR #4204, thanks to @Cans518）**：
  - 在桌面端工具箱（`crates/am-gui/ui/src/pages/Toolbox.tsx`）新增独立的「文件工具与危险操作」Tab，提供 10 项高影响 CLI 命令的中英文展开说明与一键复制按钮。
  - 同步更新 `docs/TOOLBOX_OPERATIONS.md` 与 `docs/TOOLBOX_OPERATIONS_ZH.md` 中的逐字节校验与 `.old` 回滚失败找回说明。
- **主窗口首次启动默认居中（PR #4203, thanks to @Cans518）**：
  - 在 `tauri.conf.json` 与 `tauri.windows.conf.json` 中为 `main` 窗口启用 `"center": true`，保证首次启动居中显示，同时保留多屏及用户自定义窗口位置。

## v0.0.10 (2026-12-04)

### English

- **AM Context Monitor (`am-monitor`) Local Calendar Day & Per-Turn Analytics Alignment (PR #4194, thanks to @cszo)**:
  - Aligned `Today` / `7 Days` / `30 Days` range cutoffs in `plugins/am-monitor/telemetry.mjs` (`buildUsageAnalytics`) with local calendar day boundaries (`00:00:00`, `today - 6`, `today - 29`) instead of rolling 24h windows.
  - Filtered and bucketed cross-day sessions per turn using each turn's `created_at` timestamp (falling back to `s.updated_at_ms`), counting only sessions with at least one matched turn.
  - Switched the 26-week activity heatmap and `dayMap` keys from UTC (`toISOString().slice(0, 10)`) to DST-safe local `YYYY-MM-DD` via `localDateKey()`.
- **Guarded Rust Project Toolbox (`am toolbox`) (PR #4191, thanks to @Cans518)**:
  - Added `am toolbox inspect|backup|restore` in `crates/am-cli/src/main.rs` scoped strictly to regular files inside the current working directory (rejecting directories, symlinks, and out-of-workspace paths).
  - Implemented non-overwriting timestamped backups (`create_new`, Unix `0600`, `sync_all`) and explicit `--confirm <target>` restores with staging, chunked comparison, and rollback on failure.
  - Added CLI integration tests (`crates/am-cli/tests/toolbox.rs`), bilingual operation guides (`docs/TOOLBOX_OPERATIONS.md`, `docs/TOOLBOX_OPERATIONS_ZH.md`), `docs/OPERATION_WARNINGS.md`, and README command table updates.
- **AGY Usage Stats, Account Probe, Desktop Window & Background Polling Optimization (PR #4189)**:
  - Scanned CLI session directories with cross-host deduplication and transcript fallback when DB usage is missing.
  - Added PLUS tier display, selection-based export, batch error feedback, and manual Gemini generation probe (distinguishing verification, appeal, and rate-limit states) on the Accounts page.
  - Integrated Windows main window controls, remembered last selected host in the tray popover, and reduced redundant work in `am-monitor` caching, Rust stats parsing, and background polling.

### 中文

- **对齐 AM Context Monitor（`am-monitor`）本地日历天范围与按轮次统计（PR #4194, thanks to @cszo）**：
  - 将 `plugins/am-monitor/telemetry.mjs`（`buildUsageAnalytics`）中的 `Today` / `7 Days` / `30 Days` 时间边界从滚动 24 小时对齐为本地日历天（`00:00:00`、`today - 6`、`today - 29`）。
  - 对跨天会话改为按每条 turn 的 `created_at` 时间戳（缺失时回退到 `s.updated_at_ms`）单独过滤与分桶，`session_count` 仅统计包含匹配轮次的会话。
  - 将 26 周活动热力图与 `dayMap` 的日期键从 UTC（`toISOString().slice(0, 10)`）改为基于 `localDateKey()` 的本地 `YYYY-MM-DD`。
- **新增受限 Rust 项目工具箱（`am toolbox`）（PR #4191, thanks to @Cans518）**：
  - 在 `crates/am-cli/src/main.rs` 新增 `am toolbox inspect|backup|restore`，仅允许操作当前工作目录内的普通文件，拒绝目录、符号链接与工作区外路径。
  - 备份使用 `create_new`、Unix `0600` 权限与 `sync_all`；恢复需显式传入 `--confirm <target>`，先暂存并逐块比较再替换，失败时尝试回滚旧目标。
  - 补充 CLI 集成测试（`crates/am-cli/tests/toolbox.rs`）、中英文操作手册（`docs/TOOLBOX_OPERATIONS.md`、`docs/TOOLBOX_OPERATIONS_ZH.md`）、`docs/OPERATION_WARNINGS.md` 及 README 命令速查表。
- **修复 `agy` 用量统计与账号检查，优化桌面窗口与后台轮询（PR #4189）**：
  - 支持扫描 CLI 会话目录并跨宿主去重，在数据库缺少用量时回退到会话日志。
  - 账号页新增 PLUS 等级显示、按选择导出、批量操作错误反馈及手动 Gemini 生成检查（区分验证、申诉与限流状态）。
  - 整合 Windows 主窗口控制键、托盘小窗记住上次选择的宿主，并复用会话汇总与解析结果以减少后台轮询重复工作。

## v0.0.9 (2026-12-03)

### English

- **AM Context Monitor (`am-monitor`) Session Turns Count Fix (Fixes #4180, PR #4181, thanks to @cszo)**:
  - Fixed session turn counts being capped at **80** in long sessions (`> 80` turns) across the Session KPI card (`#k-turns`), Share Report Card (`Current Session`), status bar pill, and hover tooltip.
  - Added `total_turns: scopedTurns.length` (with `total_turns: 0` fallback) to `analyzeTranscript()` in `plugins/am-monitor/telemetry.mjs` while keeping `turns: scopedTurns.slice(-80)` for the dual-curve sparkline.

### 中文

- **修复 AM Context Monitor（`am-monitor`）长会话轮数上限卡在 80 的问题（Fixes #4180, PR #4181, thanks to @cszo）**：
  - 修复在超过 80 轮的长会话中，Session KPI 卡片（`#k-turns`）、Share Report Card（`Current Session`）、状态栏胶囊与悬停提示中的轮数始终卡在 **80** 的问题。
  - 在 `plugins/am-monitor/telemetry.mjs` 的 `analyzeTranscript()` 返回值中新增 `total_turns: scopedTurns.length`（空数据兜底为 `0`），同时保留 `turns: scopedTurns.slice(-80)` 用于双曲线走势图渲染。

## v0.0.8 (2026-12-03)

### English

- **Hide Claude & GPT Quota Toggle & Unsupported Slot Sanitization (Fixes #4166)**:
  - Added a global **Hide Claude & GPT Quota** toggle synced across Dashboard, Accounts (table & card views), Settings, and Mini Popover using the unified `accounts_hide_claude_gpt_quota` storage key (aligned with the `beta` branch), plus a quick toolbar toggle button in Accounts.
  - Sanitized unsupported Claude/3P quota slots in both frontend (`quota.ts`) and backend (`am-core/src/quota/mod.rs`): when authoritative `quota_groups` omits the Claude group, accounts no longer fall back to `-disabled` placeholder models or stale `claude_percentage` values.
  - Upgraded `QuotaMatrixBar` with `ResizeObserver`-driven dynamic column calculation (`5px × 5px` tiles with `2px` spacing) so single-pool Gemini bars fill the full width while keeping identical tile dimensions across single- and dual-column layouts.
- **Windows Tray Popover, Lightweight Wake & Desktop Compatibility Fixes (PR #4162)**:
  - Fixed Windows tray popover empty border rendering, lightweight mode window wake-up, and desktop compatibility issues.

### 中文

- **新增隐藏 Claude & GPT 配额开关并修复不支持账号的误显（Fixes #4166）**：
  - 新增全局「隐藏 Claude & GPT 配额显示」开关，与 `beta` 分支对齐使用统一持久化键 `accounts_hide_claude_gpt_quota`，在账号管理页工具栏与设置页双向实时同步，覆盖仪表盘、账号列表/卡片与状态栏迷你悬浮窗。
  - 修复不支持 Claude 配额的账号误显 `100%` 的问题：前后端（`quota.ts`、`am-core/src/quota/mod.rs`）在权威 `quota_groups` 未包含 Claude/3P 组时不再回退至 `-disabled` 占位模型或残留的 `claude_percentage`，自动隐藏无效 Claude 槽位。
  - 优化 `QuotaMatrixBar` 晶格渲染：通过 `ResizeObserver` 按实际容器宽度动态计算列数（固定 `5px × 5px` 晶格与 `2px` 间距），单列显示 Gemini 时自动拉长占满整行且保持晶格大小与双列严格一致。
- **Windows 托盘悬窗、轻量模式唤起与桌面兼容性修复（PR #4162）**：
  - 修复 Windows 平台托盘悬窗空边框、轻量模式唤起及桌面兼容问题。

## v0.0.7 (2026-12-01)

### English

- **Fixed Double-Click Icon Failing to Wake Hidden Main Window (Fixes #4155, PR #4156, thanks to @mkbk13067)**:
  - Upgraded the `127.0.0.1:49271` single-instance lock into a **lock + activation channel** (`single_instance.rs`): secondary launches now send `AM-ACTIVATE-V1` to the running primary instance, which brings the main window to the foreground on the UI thread (rebuilding it if reclaimed by lightweight mode) and replies with `AM-OK-V1` / `AM-FAIL-V1`.
  - Eliminated silent failure modes when the port is occupied by an unresponsive peer or when main window reconstruction fails: Windows now displays a native `MessageBoxW` error dialog with recovery instructions, and `tray::show_main_window` logs reconstruction errors while `tray::activate_main_window` reports final window visibility.

### 中文

- **修复双击图标无法唤起已隐藏主窗口的问题（Fixes #4155，PR #4156，感谢 @mkbk13067）**：
  - 将 `127.0.0.1:49271` 单实例锁升级为**锁 + 激活通道**（`single_instance.rs`）：第二次启动应用时向首实例发送 `AM-ACTIVATE-V1` 激活请求，由首实例在 UI 线程唤起主窗口（必要时重建被轻量模式回收的窗口）并返回 `AM-OK-V1` / `AM-FAIL-V1` 回执。
  - 消除端口被无响应实例/其他程序占用以及窗口重建失败时的静默退出：Windows 下新增原生 `MessageBoxW` 错误提示弹窗说明处置办法，`tray::show_main_window` 记录重建失败日志，并新增 `tray::activate_main_window` 返回窗口最终可见状态。

## v0.0.6 (2026-11-28)

### English

- **Aligned 3-Tab Account Addition Flow & Dual-Client OAuth (PR #4123)**:
  - Reused the 3-tab `AddAccountDialog` flow (OAuth login, Refresh Token batch import, and local/custom Antigravity IDE `state.vscdb` database import) in `am-gui` alongside dedicated `oauth_flow.rs` background loopback callbacks and browser-open capability permissions.
  - Extended `am-core` with dual OAuth client support (`desktop` / `cli`), email-based account upsert, and local/custom SQLite DB credential extraction.
- **Proportional UI Zoom Control & Keyboard Shortcuts**:
  - Added proportional UI zoom scaling (`ZoomManager.tsx`, `zoom.ts`, `uiState.ts`) persisted in `am-core::config` (`ui_zoom`) with `Cmd/Ctrl + =`, `Cmd/Ctrl + -`, and `Cmd/Ctrl + 0` shortcuts, dedicated Settings zoom controls, and localized English/Chinese labels.
- **Aligned Account Tier Badges, Abnormal Status & Responsive Quota Bars**:
  - Aligned subscription tier badge classification (`FREE` / `PRO` / `ULTRA`), abnormal account status (`accountStatus.ts`) across Accounts, Dashboard, and MiniPopover, and responsive quota bar rendering so tight layouts keep status pills and quota bars cleanly aligned.

### 中文

- **对齐三标签页添加账号流程与双 OAuth 客户端支持（PR #4123）**：
  - 在 `am-gui` 中复用三标签页 `AddAccountDialog`（OAuth 授权登录、Refresh Token 批量导入、本机/自定义 Antigravity IDE `state.vscdb` 数据库导入），并补齐 `oauth_flow.rs` 本地回环监听与外部浏览器打开权限。
  - 在 `am-core` 中新增双 OAuth 客户端（`desktop` / `cli`）兼容、基于邮箱的账号幂等写入以及本机/自定义 SQLite 数据库凭据提取。
- **新增等比界面缩放控制、持久化与快捷键**：
  - 新增等比 UI 缩放控制（`ZoomManager.tsx`、`zoom.ts`、`uiState.ts`）与 `am-core::config`（`ui_zoom`）配置持久化，支持 `Cmd/Ctrl + =`、`Cmd/Ctrl + -`、`Cmd/Ctrl + 0` 快捷键及设置页缩放调节，并补齐中英双语文案。
- **对齐订阅等级徽章、异常状态判定与响应式配额条布局**：
  - 统一 Accounts、Dashboard 与 MiniPopover 三端的订阅等级徽章（`FREE` / `PRO` / `ULTRA`）与异常状态判定（`accountStatus.ts`），优化窄屏/紧凑布局下的响应式配额条展示。

## v0.0.5 (2026-11-28)

### English

- **Fixed Infinite Console Window Popups on Windows Toolbox Tab (Fixes #4118)**:
  - Replaced the 5-second Windows PowerShell `Get-Process` polling in `am-proxy::get_app_runtime_status()` with native two-phase `sysinfo` process-table inspection (`NtQuerySystemInformation` name scan + targeted `cmd`/`environ` lookup), eliminating repeated `conhost.exe` / `WindowsTerminal.exe` flashes, cutting polling overhead to sub-millisecond latency, and enabling live Windows `proxy_active` / `proxy_url` detection.
  - Enforced `CREATE_NO_WINDOW` (`0x0800_0000`) across all remaining Windows auxiliary subprocesses (`reg query`, graceful-exit `powershell`, `cmd /C` batch shims, and `am-core::runtime::spawn_and_reap` toast notifications), plus `windowsHide: true` on `am-monitor` plugin `execFile` calls.
  - Added an in-flight guard and `document.hidden` pause/resume (`visibilitychange`) to the Toolbox status poll, and moved `proxy_runtime_status`, `proxy_launch_app`, and desktop shortcut creation off Tokio worker threads via `spawn_blocking`.
- **Full Windows & Linux Toolbox Parity (`No-TUN Proxy`, Desktop Shortcuts & Custom Install Paths)**:
  - Implemented cross-platform desktop shortcuts (`create_desktop_shortcut` / `remove_desktop_shortcut` / `is_desktop_shortcut_installed`): silent zero-console Windows `.lnk` + `wscript.exe` `.vbs` launchers with native EXE icons (supporting OneDrive-redirected Desktop via `dirs::desktop_dir()`) and executable Linux `.desktop` entries alongside macOS `.app` wrappers.
  - Added Windows listening proxy process auto-detection (`netstat -ano -p tcp` with `CREATE_NO_WINDOW` + `sysinfo` PID lookup) for custom-port Clash / Mihomo / v2rayN / FlClash / sing-box clients, and hardened `reg query` parsing for `ProxyEnable` (`0x`/`0X`) and `ProxyServer` values containing spaces or prefix collisions.
  - Expanded Windows binary discovery (`%ProgramFiles%`, `%ProgramFiles(x86)%`, `PATH`, plus live running-process `exe()` fallback for custom drives such as `D:\`), excluded `antigravity-ide` / `antigravity-manager` / `am-gui` from Linux classic-app matching, prioritized `USERPROFILE` for Windows plugin directories, and added Windows `.exe` discovery + case-insensitive matching to `cli_statusline`.
- **AM Monitor Plugin Efficiency & Cross-Platform Wake**:
  - Deduplicated double `am` CLI polling in the Antigravity IDE extension with a 15-second TTL cache (invalidated immediately on account switch), expanded cross-platform `am` binary lookup paths, and added Windows/Linux support for waking the Antigravity Manager desktop app.

### 中文

- **彻底修复 Windows 工具箱标签页无限弹出命令行窗口（Fixes #4118）**：
  - 将 `am-proxy::get_app_runtime_status()` 在 Windows 下每 5 秒拉起 `powershell` `Get-Process` 的探测实现替换为原生两阶段 `sysinfo` 进程表扫描（`NtQuerySystemInformation` 轻量名匹配 + 按需读取命中进程的 `cmd`/`environ`），彻底消除 `conhost.exe` / `WindowsTerminal.exe` 反复闪烁弹窗，同时将探测耗时降至毫秒级并补齐 Windows 免 TUN 代理注入态识别。
  - 为 Windows 下其余所有后台辅助子进程统一补齐 `CREATE_NO_WINDOW (0x0800_0000)`（涵盖 `reg query`、优雅退出 `powershell`、`cmd /C` 启动器及 `am-core::runtime::spawn_and_reap` 桌面通知），并为 `am-monitor` 插件的所有 `execFile` 调用加上 `windowsHide: true`。
  - 为工具箱前端 5 秒状态轮询增加防重入锁与后台静默（`document.hidden` 暂停、切回前景 `visibilitychange` 立即刷新），并将 `proxy_runtime_status` / `proxy_launch_app` / 桌面快捷方式创建迁入 `tokio::task::spawn_blocking` 避免阻塞异步工作线程。
- **补齐 Windows / Linux 工具箱全能力对等（免 TUN 代理探测、无黑窗桌面图标与自定义盘符查找）**：
  - 新增跨平台桌面快捷启动器（`create_desktop_shortcut` / `remove_desktop_shortcut` / `is_desktop_shortcut_installed`）：在 macOS `.app` 基础上补齐 Windows 无黑窗 `.lnk` + `wscript.exe` `.vbs` 快捷方式（自动复用原版 EXE 图标，支持 OneDrive 重定向桌面路径）以及 Linux 可执行 `.desktop` 入口，修复点击「桌面图标」直接报错的问题。
  - 补齐 Windows 代理进程监听端口自动扫描（`netstat -ano -p tcp` + `CREATE_NO_WINDOW` + `sysinfo` 进程名映射），自动发现非默认端口的 Clash / Mihomo / v2rayN / FlClash / sing-box 客户端；重构 `reg query` 3 列严格解析器，修复含空格 `ProxyServer` 截断与相似键名误匹配问题。
  - 增强 Windows 目标程序定位（覆盖 `%ProgramFiles%`、`%ProgramFiles(x86)%`、`PATH` 及自定义盘符运行态进程反查），修复 Linux 下经典版进程名误匹配 IDE/管理器、Windows `USERPROFILE` 插件目录优先级以及 `cli_statusline` 的 `.exe` 路径与大小写兼容。
- **AM Monitor 插件减负与跨平台唤醒主程序**：
  - 合并 Antigravity IDE 扩展每次状态栏刷新重复调用 `am` CLI 的问题并增加 15 秒 TTL 缓存（切号即刻失效），扩展三端 `am` 可执行路径查找，并补齐 Windows / Linux 一键唤醒 Antigravity Manager 主程序支持。

---

## v0.0.4 (2026-11-28)

### English

- **No-TUN Transparent Proxy Acceleration (`am-proxy` Crate + Update-Proof Client Launchers)**:
  - Added a dedicated `am-proxy` crate that auto-detects local & system proxy endpoints with live TCP latency probing (reusing existing local proxy clients without TUN mode or patching original `.app` bundles), supports custom proxy URLs, and includes a fixed-port hot-switchable local relay (`RelayServer`, default `17890`).
  - Added one-click No-TUN launch and desktop shortcut wrappers for **Antigravity Desktop App** and **Antigravity IDE** (automatically syncing user proxy & loopback bypass settings so native Dock launches also work, with one-click restore), plus a managed Shell Hook for **`agy` CLI** with instant rollback.
  - Enabled automatic OS system proxy inheritance in `am-core`'s `shared_http_client()` (with `localhost` / `127.0.0.1` / `::1` bypass) so quota sync and update checks work seamlessly without TUN mode.
- **Native Zero-Patch Context Monitor Plugins Across All 3 Hosts (`AM Monitor`)**:
  - **Antigravity Desktop (`Sidecar UI`)**: Built a native right-hand Aux Pane plugin (`~/.gemini/config/plugins/am-monitor`, powered by `sidecar_sdk`) featuring live context window watermarks (`Current Window` post-`/compact` vs. `Full Session`), dual-ring cache hit & context gauge, TPS speed, 10-cell tool call matrix, model breakdown, denoised Top 4 heaviest steps & error diagnostics, 26-week heatmap, HD share report PNG export, in-panel account hot-switching, and smart auto-follow language & dark/light theme.
  - **Antigravity IDE Extension (`~/.antigravity-ide/extensions/am-monitor`)**: Added a native bottom status bar pill with customizable live metrics (context %, cache hit %, TPS, cost, turns, active account, G/C quota), rich hover summary, and one-click full Bento monitor panel.
  - **Antigravity CLI (`agy` Dual-Line Statusline)**: Added a zero-network, millisecond-fast dual-line ANSI statusline (`am statusline`) hooked into `~/.gemini/antigravity-cli/settings.json` displaying live context usage, active account quota, and proxy status — automatically backing up and losslessly restoring any pre-existing `statusLine` config on uninstall.
- **Apple HIG Toolbox Console & Full 12-Language Support**:
  - Added a new **Toolbox** tab (`NavMenu` + `Toolbox.tsx`) styled to match Dashboard, Stats, and Settings: top Apple segmented filter (`All Tools` / `No-TUN Proxy` / `Monitor Plugins`), 4-card status KPI strip, asymmetric `7 + 5` Bento grid, live running/proxy badges, and a post-install quick-entry guide.
  - Added full translations (69 keys) across all 12 locale packs (`zh`, `en`, `zh-TW`, `ja`, `ko`, `es`, `pt`, `ru`, `tr`, `vi`, `ar`, `my`).
- **Expanded `am` CLI Subcommands for Full Headless Parity**:
  - Added `am proxy` (`detect`, `relay`, `launch`, `hook`), `am session-context [--session] [--json]`, `am statusline`, and `am plugin` (`install`, `uninstall`, `status`).

### 中文

- **免 TUN 透明代理加速引擎（新增 `am-proxy` Crate + 零侵入抗更新启动器）**：
  - 新增独立 `am-proxy` 模块，自动探测本机与系统代理出口及实时 TCP 延迟（直接复用 Shadowrocket / Clash / Surge / v2ray 等本机代理软件，无需开启 TUN 模式，也绝不修改原版 `.app` 包），支持自定义代理地址与固定端口热切换本地中继（`RelayServer`，默认 `17890`）。
  - 支持对 **Antigravity 桌面版** 与 **Antigravity IDE** 一键免 TUN 启动及创建带原版图标的桌面快捷启动器（IDE 自动同步用户级代理与本地回环保护，直接点 Dock 原版图标同样生效，支持一键恢复默认），并为 **`agy` CLI** 提供托管式 Shell Hook 无感代理与一键还原。
  - 在 `am-core` 全局 `shared_http_client()` 中自动继承操作系统代理设置（内置 `localhost` / `127.0.0.1` / `::1` 回环直连保护），不开 TUN 即可稳定刷新配额与检查更新。
- **三宿主原生零侵入上下文监控插件（`AM Monitor` · 抗官方更新）**：
  - **Antigravity 桌面端（`Sidecar UI`）**：基于官方 `sidecar_sdk` 构建右侧原生辅助面板插件（安装至 `~/.gemini/config/plugins/am-monitor`），支持实时上下文水位与 `/compact` 压缩窗口识别（当前窗口 / 全会话切换）、双环缓存命中率与 ROI 回本倍率、TPS 生成速率、10 格工具调用矩阵、模型排行、降噪后的 Top 4 最重步骤与异常排查、近 26 周活跃热力图、高清 PNG 战报海报导出、面板内多账号热切换以及中英文与深浅色智能跟随。
  - **Antigravity IDE 扩展（`~/.antigravity-ide/extensions/am-monitor`）**：提供底部状态栏实时胶囊（可自定义勾选上下文 %、缓存命中 %、吐字速度、会话费用、轮次、当前账号与 G/C 额度）、富文本悬浮摘要与单击直达完整监控面板。
  - **Antigravity CLI（`agy` 双行实时状态栏）**：新增零网络请求、毫秒级响应的双行 ANSI 终端状态栏（`am statusline`），写入 `~/.gemini/antigravity-cli/settings.json` 实时展示 CTX 水位、当前账号额度与代理端口，安装前自动备份原有配置、卸载时无损还原。
- **全新 Apple HIG「工具箱」控制台与 12 国语言全量适配**：
  - 顶栏新增 **工具箱**（`Toolbox`）独立模块，与仪表盘 / 统计 / 设置保持 1:1 视觉统一：顶部 Apple 分段控制器（`全部工具 / 免 TUN 代理 / 监控插件`）、4 列状态 KPI 矩阵、`7 + 5` 非对称 Bento 双栏布局、运行态实时徽章及「安装后入口速览」引导卡。
  - 全部 12 份多语言包（`zh` / `en` / `zh-TW` / `ja` / `ko` / `es` / `pt` / `ru` / `tr` / `vi` / `ar` / `my`）同步补齐 69 条工具箱与导航词条。
- **`am` CLI 命令行能力全面对等扩展**：
  - 新增 `am proxy`（`detect` / `relay` / `launch` / `hook`）、`am session-context [--session] [--json]`、`am statusline` 与 `am plugin`（`install` / `uninstall` / `status`）子命令，完整覆盖终端与无头工作流。

---

## v0.0.3 (2026-11-26)

### English

- **Proactive Auto-Update & Two-Phase In-App Hot Update (`Rust UpdateController` + Apple HIG UX)**:
  - Added a background update scheduler in Rust (quietly checks 3s after launch and periodically every 24h while resident in tray, configurable via `config.json` `update.auto_check`, Settings toggle, or `am update --auto-check on|off`) with system proxy pass-through (`HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY`) and persistent version skipping (`skipped_version`).
  - Replaced single-shot destructive updates with a two-phase verified flow (`download()` with signature check → `Ready` → `install()` + safe tray-aware restart) hosted in a process-level Rust state machine (`updater://state`), surviving lightweight-mode WebView destruction and keeping the top Navbar update pill, translucent `UpdatePopover`, and Settings About panel synchronized.
  - Added install-channel routing for macOS **Homebrew Cask** (`brew upgrade --cask antigravity-manager` with native fallback), **Linux non-AppImage** (DEB/RPM graceful manual download to avoid `ENOEXEC`), and updated `Casks/antigravity-manager.rb` + `scripts/bump-version.mjs` to track explicit SemVer versions (`0.0.3`) instead of `:latest`.
  - Upgraded `am update` CLI with `--json`, `--install`, and `--auto-check on|off` for full headless/terminal parity.
- **Structured Bilingual Release Notes Renderer (`ReleaseNotesView`)**: Replaced raw Markdown `<pre>` dumps in both `UpdatePopover` and Settings About with a zero-dependency native renderer that auto-strips GitHub Release edition banners, matches the active UI language (`中文` / `English`) with a one-click `中文 | EN` segmented toggle, and formats nested bullets, bold titles, inline code pills, and external links cleanly.
- **1:1 HD Share Poster PNG Export Parity (`Polar` · `Radial` · `Hex Core` · `Matrix`)**: Rebuilt the `1280×720` Canvas PNG exporter so copied and downloaded posters match their live modal previews without losing data. Restored top time-slot / session-slice column headers (`00:00`, `01:15`, … / `00h`, `04h`, …) and the 2-column layout in **Matrix**, 6-axis radial spokes and labels (`TOK` / `HIT` / `CTX` / `TPS` / `OUT` / `REQ`) in **Polar**, `CACHE HIT` KPI + inner ring + colored model bars in **Radial**, 2-column honeycomb lattice strokes + token progress bars in **Hex Core**, template-specific gradient backgrounds/badges/footers, and cross-WebView `roundRect` fallback.
- **Smart Model Label Formatting & Variant Disambiguation**: Rewrote matrix axis shortening (`G4 Hydro·H`, `G4 Neon·XH`, `G4 Argon·H`) to eliminate broken parentheses and inconsistent casing, and preserved effort/variant suffixes (`(High)` / `(Med)` / `(XHigh)`) when truncating long model names in narrow telemetry lists and exported posters.
- **Unified Apple HIG Controls, Equal-Height Cards & Dark Mode Polish**:
  - Unified segmented active pills (`Dashboard` Reserve Accounts, `Token Stats` Ledger / Models / Projects Perf) and primary brand-blue actions with crisp dark-mode ring elevation (`dark:ring-white/[0.08]`), widened the Ledger search field (`w-56`) to prevent placeholder clipping, and fixed Hex Core orphan line-wrapping.
  - Balanced single-window (`5h` or `7d`) vs. dual-window (`5h` + `7d`) cards in the Accounts Grid via symmetrical equal-height quota containers, and fixed the host-switching spinner contrast on blue active buttons.
  - Added right-edge fade masks (`.fade-mask-right`) for horizontally scrollable model pill strips, soft bottom fade masks (`.fade-mask-bottom-soft`) for Mini Popover lists, sleek custom scrollbars (`.app-scroll` / `.mini-scroll`) across main views and modals, and informative hover tooltips on Dashboard Equalizer bars.

### 中文

- **主动更新发现与两阶段应用内热更新（Rust 统一状态机 + Apple HIG 交互）**：
  - 在 Rust 后端新增静默更新调度器（启动延迟 3 秒检查、托盘常驻期间按 24 小时冷却周期复检，支持 `config.json`、设置页开关及 `am update --auto-check on|off` 控制），并自动透传系统代理（`HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY`）与支持持久化「跳过此版本」。
  - 将应用内更新升级为进程级两阶段状态机（`download()` 先下载并校验签名 → 就绪后由用户决定「立即重启 / 稍后」再 `install()` 落盘替换并安全重启），支持轻量模式关窗重建 WebView 不丢进度，并打通顶栏克制小胶囊、右上角毛玻璃 `UpdatePopover` 卡片与「设置 → 数据存储与关于」的实时同步，同时修正 12 国语言按钮文案并透出真实错误详情。
  - 补齐跨平台安装渠道分流：macOS **Homebrew Cask** 优先走 `brew upgrade --cask antigravity-manager`（支持切回原生更新），**Linux 非 AppImage（DEB/RPM）** 自动降级手动下载避免 `ENOEXEC`；将 `Casks/antigravity-manager.rb` 从 `:latest` 修正为显式版本号（`0.0.3`）并纳入 `scripts/bump-version.mjs` 原子同步。
  - 增强终端 `am update` 子命令，支持 `--json`、`--install` 与 `--auto-check on|off`，实现 CLI / 无头环境与 GUI 能力对等。
- **结构化双语更新日志视图（`ReleaseNotesView`）**：告别原始 Markdown `<pre>` 裸文本与中英混排刷屏——自动剥离 GitHub Release 降级头部的安装指引、按当前界面语言默认展示中文或英文并提供 `中文 | EN` 一键胶囊切换，零依赖原生渲染分层小标题、多级列表、等宽代码胶囊与外部链接。
- **分享海报 1:1 高清 PNG 导出保真修复（`极坐标` · `放射光谱` · `蜂巢热核` · `暗夜矩阵`）**：重构 `1280×720` Canvas 导出渲染器，彻底解决复制图片 / 下载 PNG 时与弹窗预览脱节、丢失数据的问题——补齐 **暗夜矩阵** 顶部时间段列头（`00:00` / `01:15` … 或 `00h` / `04h` …）与双栏布局、**极坐标** 6 维径向轴线与标签（`TOK` / `HIT` / `CTX` / `TPS` / `OUT` / `REQ`）、**放射光谱** 缓存命中率主指标 / 内环辅助圆 / 彩色模型进度条、**蜂巢热核** 双栏晶格描边与 Token 进度条，统一深空渐变底板、模板专属徽标与跨 WebView `roundRect` 兜底。
- **模型名智能缩写与规格后缀保真**：重写热力矩阵纵轴模型缩写（`G4 Hydro·H`、`G4 Neon·XH`、`G4 Argon·H`），消除断括号与大小写不统一问题；窄列表及导出海报截断长模型名时自动保留尾部规格后缀（`(High)` / `(Med)` / `(XHigh)`），避免同系列模型撞名。
- **全站 Apple HIG 视觉统一、等高卡片与暗黑模式细节精修**：
  - 统一 `Dashboard` 备用账号、`Token Stats` 流水 / 模型 / 工程页的分段胶囊选中态与品牌蓝主操作色，补齐暗黑模式微描边层级（`dark:ring-white/[0.08]`）；扩宽流水页搜索框避免占位符截断，修复蜂巢海报副标题孤行换行。
  - 优化账号网格视图单窗口（仅 `5h` 或 `7d`）与双窗口卡片并排时的等高对称节奏，并修复切号加载中蓝底蓝字导致旋转图标不可见的细节问题。
  - 为横向模型筛选条增加右侧渐隐遮罩（`.fade-mask-right`），为 Mini 悬浮窗列表增加柔和底部渐隐（`.fade-mask-bottom-soft`），全站主画布与弹窗切换轻盈细滚动条（`.app-scroll` / `.mini-scroll`），并为仪表盘脉冲等化器补齐悬停语义提示。

---

## v0.0.2 (2026-11-26)

### English

- **Cross-Platform Active Host Account Detection (`macOS` · `Windows` · `Linux`)**: Fixed an issue where **Antigravity Desktop App (≥ 2.0.0)** showed as unbound (`not_configured` / `Not Linked`) after switching **Antigravity IDE** or signing in natively. Now combines OS Keyring (`macOS Keychain` / `Windows Credential Manager` / `Linux Secret Service`), `~/.gemini/jetski-standalone-oauth-token`, host-exclusive `app_storage.json`, SQLite `state.vscdb` (`authStateWithContextSentinelKey` + `id_token` JWT email fallback), and custom Settings paths while keeping App / IDE / ACP / CLI isolated.
- **ACP Plugin & Native `agy` CLI Credential Parity**: Unified cross-platform Keyring fallback (`gemini:antigravity-acp`) for ACP Plugin and Keyring / `oauth_creds.json` detection for native `agy` CLI installs without an exclusive `antigravity-oauth-token` file.
- **Windows & Linux Host Discovery Hardening**: Added Windows `ProgramFiles` / `ProgramFiles(x86)` install discovery, `%APPDATA%` / `%LOCALAPPDATA%` fallbacks, Linux case-sensitive folder variants (`antigravity-ide` / `antigravity_ide` / `antigravity`), and fixed Linux static version resolution when target roots are directories.
- **CLI & Dashboard Status Polish**: Added an `Active Account` column to `am current` for CLI/headless parity, and replaced the raw `'not_configured'` fallback string on the Dashboard switcher card with localized unbound labels.
- **Single-Row Multilingual Accounts Toolbar (Apple HIG Redesign)**: Eliminated toolbar line-wrapping across all 12 UI languages and narrow (`900px`) windows by unifying controls to a `28px` baseline, adding a focus-expanding search field with inline clear, converting tag/sort/refresh controls into borderless icon buttons with tooltips and hairline dividers, consolidating `Import` / `Export` into a `⋯` overflow menu, and keeping `+ Add Account` as the sole filled primary CTA (also fixing icon-text spacing).

### 中文

- **三端跨平台当前账号检测修复（`macOS` · `Windows` · `Linux`）**：修复切换 **Antigravity IDE** 或原生登录后 **Antigravity 桌面端（≥ 2.0.0）** 显示 `not_configured` / `未绑定账号` 的问题；统一整合三端系统凭据库（macOS Keychain / Windows 凭据管理器 / Linux Secret Service）、`~/.gemini/jetski-standalone-oauth-token`、宿主专属 `app_storage.json`、`state.vscdb`（含 `authStateWithContextSentinelKey` 与 `id_token` JWT 邮箱回退）以及设置页自定义路径，同时保持 App / IDE / ACP / CLI 四端隔离不串号。
- **ACP 插件与原生 `agy` CLI 凭据读取补齐**：为 ACP 插件补充跨平台系统凭据库（`gemini:antigravity-acp`）回退，支持原生未生成独立 `antigravity-oauth-token` 文件的 `agy` CLI 自动读取系统凭据库与 `oauth_creds.json` / `google_accounts.json`。
- **Windows / Linux 宿主路径与版本探测加固**：补齐 Windows `ProgramFiles` / `ProgramFiles(x86)` 全局安装目录与 `%APPDATA%` / `%LOCALAPPDATA%` 探测、Linux 大小写目录变体（`antigravity-ide` / `antigravity_ide` / `antigravity`），并修复 Linux 下目录型安装路径无法静态读取版本号的问题。
- **CLI 与仪表盘展示优化**：`am current` 新增 `Active Account` 列实现终端诊断对齐，仪表盘切号卡片未绑定时改为国际化文案显示。
- **账号页多语言单行工具栏重构（Apple HIG 风格）**：彻底解决 12 种语言及 `900px` 窄窗下的子工具栏换行问题；统一所有控件为 `28px` 基线高度，搜索框支持聚焦微扩与一键清空，标签 / 排序 / 刷新改为无边框图标按钮配悬停提示与细分割线，将导入 / 导出收纳进 `⋯` 更多菜单，仅保留蓝底 `+ 授权登录` 作为唯一主 CTA 并修复图标与文字间距。

---

## v0.0.1 (2026-11-25)

### English

- **Modular Rust Workspace (`am-core` + `am-cli` + `am-gui`)**: Decoupled core domain engine from desktop GUI (Tauri v2 + React 18) and standalone cross-platform CLI (`am` / `am.exe`) sharing one SQLite store.
- **Zero-Proxy 4-Host Account Switching**: Direct SQLite & system Keyring (macOS Keychain / Windows Credential Manager / Linux Secret Service) credential injection for **Antigravity Desktop App**, **Antigravity IDE**, **ACP Plugin (VS Code / Cursor)**, and **Antigravity CLI (`agy`)**, with per-account hardware fingerprint isolation.
- **Dual-Pool `5h` / `7d` Quota Monitor & Smart-Pick Engine**: Real-time Gemini & Claude quota tracking with `Max Quota`, `Expiring Soon`, `Tier First`, and `Balanced LRU` smart-pick strategies.
- **Zero-MITM Local Telemetry Studio & Share Posters**: Purely local read-only SQLite analytics for token throughput, cache hit rate, TTFT/TPS, workspace leaderboards, and one-click `1280×720` (`16:9`) HD shareable posters in 4 themes.
- **Menu Bar / System Tray Mini Popover & Lightweight Mode**: Dual-mode tray popover (`Quick Switch` / `Today Stats`), quiet login autostart, and WebView renderer release in background lightweight mode.
- **Cross-Platform CLI Packaging & Setup (`macOS` · `Windows` · `Linux`)**: Bundled `am` / `am.exe` sidecar inside desktop installers via Tauri `externalBin`, with OS-aware global `am` registration commands in Settings.
- **12-Language UI Localization**: On-demand i18n packs (`zh`, `zh-TW`, `en`, `ja`, `ko`, `ru`, `es`, `pt`, `tr`, `vi`, `ar`, `my`).

### 中文

- **模块化 Rust 工作空间（`am-core` + `am-cli` + `am-gui`）**：核心领域引擎与 Tauri v2 + React 18 桌面端、独立跨平台命令行（`am` / `am.exe`）彻底解耦，共享同一本地 SQLite 凭据库。
- **零反代四宿主无感热切**：原生直写 SQLite 与三端系统凭据库（macOS Keychain / Windows 凭据管理器 / Linux Secret Service），覆盖 **Antigravity 原生桌面端**、**Antigravity IDE**、**ACP 插件（VS Code / Cursor）** 与 **Antigravity CLI（`agy`）**，单号独立硬件指纹隔离。
- **双池 `5h` / `7d` 配额监控与智能选号**：实时监控 Gemini / Claude 双模型池余量与重置窗口，内置「余量优先 / 临近重置 / 等级优先 / 均衡轮换」四种智能选号策略。
- **零劫持本地遥测大盘与战报海报**：纯本地只读解析 SQLite 流水，呈现 Token 吞吐、缓存命中率、TTFT / TPS 速率与工程排行，支持 4 套暗黑主题一键生成 `1280×720`（`16:9`）高清战报海报。
- **菜单栏 / 系统托盘双模 Mini 弹窗与轻量模式**：支持「账号切号 / 今日数据」双模秒切、免打扰开机自启以及后台释放 WebView 渲染进程的轻量模式。
- **全平台 CLI Sidecar 内嵌打包（`macOS` · `Windows` · `Linux`）**：通过 Tauri `externalBin` 将 `am` / `am.exe` 随各端安装包一并分发，设置页按当前系统动态展示对应注册命令。
- **12 国语言按需国际化**：内置 `zh`、`zh-TW`、`en`、`ja`、`ko`、`ru`、`es`、`pt`、`tr`、`vi`、`ar`、`my` 按需加载语言包。
