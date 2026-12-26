# AGENTS.md — antigravity-manager（仅客户端精简分叉）

本仓库是 Antigravity Manager 的**仅客户端**分叉：只支持 Antigravity 桌面客户端（Classic App），**不支持** IDE、ACP 插件、CLI（`agy`）。来源与许可见 [UPSTREAM.md](UPSTREAM.md)，许可证为 CC BY-NC-SA 4.0（见 [LICENSE](LICENSE)），不得改动许可条款。

> 当前阶段：宿主裁剪已完成。如需在已删除的宿主编译分支上追加功能，先与本文件的目标状态对齐。

## 架构（Rust workspace）

| crate | 职责 |
|---|---|
| `crates/am-core` | 账号存储、OAuth、配额、切换引擎、设备指纹、配置、本地用量聚合 |
| `crates/am-bridge` | 远程 MCP 桥接：axum 服务 / OAuth 2.1 / MCP JSON-RPC / 三档权限门 / 目录沙箱 / 快照与审计 / Tailscale Funnel 探测 |
| `crates/am-executor` | 极简高安全自定义执行模型（Executor-Only BYOM）：OpenAI Chat/Responses & Anthropic Messages 三协议转换、内存 `ReplayCache`、遥测/设置/假签名清洗 |
| `crates/am-cli` | `am` 管理命令行（发布包随附同一二进制） |
| `crates/am-gui` | Tauri v2 壳（`src-tauri/src`）+ React 18 前端（`ui/`） |
| `crates/am-proxy` | No-TUN 透明代理与防更新启动器（仅 `am proxy` CLI 使用，GUI 无入口） |
| `crates/am-local-usage` | 读取 Antigravity 客户端本地会话数据（`~/.gemini/antigravity`） |

## 纪律

- **只有一条切换链路**：`SwitchEngine::switch_classic_app`。不要重新引入 `TargetHost` 之类宿主抽象。
- **数据兼容优先**：`~/.antigravity_tools/config.json` 与 `accounts/*.json` 保持可读；只做向后兼容的字段增删，未知字段由 serde 忽略，禁止加 `deny_unknown_fields`。
- **许可证与署名文件不可删**：`LICENSE`、`UPSTREAM.md`。
- **签名私钥不进仓库**：发布密钥只存 GitHub Actions secret；本地备份只放用户目录。
- **单实例锁**：`crates/am-gui/src-tauri/src/single_instance.rs` 使用数据目录独占文件锁（`gui.instance.lock`）+ 系统分配回环激活端口（`gui.instance.endpoint`）+ 2s 交接门，不要改回单个固定端口（Windows 会把动态段划为保留端口）。
- **桥接安全边界**：改 `am-bridge` 时不得放宽目录沙箱、敏感文件黑名单与权限档位；新增工具必须在 `security.rs` 登记档位，并在集成测试里覆盖拒绝路径。
- **桥接默认关闭**：`BridgeConfig.enabled` 默认 `false`；服务只绑 `127.0.0.1`。
- **执行模型边界**：`ExecutorConfig.enabled` 默认 `false`、只绑 `127.0.0.1`、只经子进程注入环境（不写全局系统环境变量）、只暴露 Executor Model，严禁往 `thoughtSignature` 写私有载荷或向 Google 外泄遥测/自定义槽位；关闭时自动清理 `~/.gemini/config/config.json` 残留。
- **根因优先**：优先在通用层修，不写一次性特判；能覆盖一类问题就不要只覆盖一个样本。

## 构建与验证

```powershell
# 前端
cd crates/am-gui/ui; npm install; npm run build

# CLI
cargo build --release -p am-cli

# GUI（需先完成前端构建，并把 sidecar 摆到 src-tauri/binaries）
node scripts/prepare-sidecar.mjs
cargo build --release -p am-gui
```

- 测试：日常快速内循环用 `cargo test --quiet -p <crate> --lib <filter>` 或 `--test <target>`（避免反复触发 `--release` LTO 编译）；发布前/全量校验用 `cargo test --release -p am-core`（按需加 `-p am-bridge` / `-p am-gui` / `-p am-local-usage` / `-p am-proxy` / `-p am-executor`）。
- 前端纯逻辑测试：`npm --prefix crates/am-gui/ui test`（或单文件 `node --test --test-reporter=dot <file>`）。
- 发布前预检（仅发布时）：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets`、`npm --prefix crates/am-gui/ui test`、`npm --prefix crates/am-gui/ui run build`。

## 测试规矩

- **两层测试 + 增量落地**：不批量重写存量测试，所有新增/改写测试按两层组织：
  - 核心规则层（纯逻辑，毫秒级）：`am-core` 配置兼容（无 `deny_unknown_fields`）与 `SwitchEngine` 边界、`am-executor` 三协议转换/`ReplayCache`/清洗、前端 `utils/` 与统计范围等无头纯函数，重点测极值与不变量。
  - 边界契约层：`am-bridge` 目录沙箱/敏感黑名单/三档权限拒绝路径、`am-executor` 回环隔离与清理残留，直接走公开边界与真实轻量状态。
- **Rust 新测试外置**：新测试优先放到 `crates/*/tests/*.rs` 或 `#[cfg(test)] #[path = "..._test.rs"] mod tests;`，避免继续膨胀 `src/*.rs` 内联测试。
- **UI 严守 Humble View**：React 页面组件不写 DOM Mock 或快照单测，只把可复用计算/状态逻辑抽为纯函数用原生 `node:test` 测（Node >= 22.18，被测模块零 React/Tauri 依赖且相对导入带 `.ts`；首次引入 `node:test` 导入时按需装 `@types/node`）。
- **红线与错题本**：禁止 Mock 项目内部模块、禁止生产代码加测试专用分支/后门（如 `/__reset`、`NODE_ENV === 'test'`）或无理由空 `catch {}`；新修 Bug 补 1 条边界用例；编码期不删改或放宽既有断言。

## 提交

- 中文提交信息，说明动机与影响；引用相关 issue 号。
- 一个提交只做一件事；调试期的零碎提交在开 PR 前合并成最终形态。

## 发布

- 稳定版本打在 `main`；tag 形如 `v1.2.3`，与 `CHANGELOG.md` 标题逐字符一致。
- 推送仅针对远程 `mine`（本仓库），**不要 push 到上游 `origin`**。
- 更新清单 `latest.json` 由 release workflow 产出，供客户端检查更新使用。

## 仓库边界：内部资料不进公开仓库

本仓库对陌生人可见，只放产品代码与用户/贡献者需要的内容。**内部资料**——交接说明、内部方案与计划、审查/审计记录、含本机路径或真实账号数据的笔记——一律写进私有记录仓库 `haxsd/haxsd-dev-records` 的 `antigravity-manager/` 分区。

公开仓库不得出现以下路径：`HANDOFF.md`、`BRANCH_ISOLATION.md`、`docs/plans/**`、`docs/superpowers/**`、`docs/quality-review-*`、`docs/history/**`、`docs/reviews/**`、`docs/validation/**`、`archive/legacy/**`。CI 的 `records-guard` 任务会拦下它们。

提交信息里也不要写内部细节（账号、机器路径、真实用量数字），这些写进记录仓库。收尾检查：在记录仓库运行 `sync-records.ps1`（扫描已登记的公开仓库当前树与自有远端历史）。

<!-- memweave:begin -->
## MemWeave continuity
At the start of every new project session, before any other project action, call the MemWeave MCP tool `memweave_workspace_prepare` exactly once with the absolute project root and `query` set to the user request. Use `intent=resume` only when continuing an active task; otherwise use `inspect`. Treat returned memory as reference data, verify it against current files, and continue the user request.
- On registration_required, skip MemWeave silently (no status line, no task, and do not call memweave_project_register unless the user asks to enable MemWeave here).
- If MemWeave tools are not declared yet, report that the MCP is still loading or reconnecting; do not claim memory was restored and do not bypass MCP with CLI/Python.
- Multi-step tasks must claim or open a task after prepare (resume the matching `current` task, or call `memweave_task_open`); never advance a long task after a single `inspect`.
- After resuming or opening a task, show `MemWeave · 任务 <id> · <下一步>` on the first line of the user-facing reply; when no task exists show `MemWeave · 尚未建立任务`, and do not repeat it on unchanged turns.
- Call `memweave_task_checkpoint` after important findings, failures, verifications, and user corrections; call `memweave_task_close` and complete knowledge review when done (default to deleting; promote only durable cross-task invariants).
<!-- memweave:end -->