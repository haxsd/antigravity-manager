# AGENTS.md — antigravity-manager（仅客户端精简分叉）

本仓库是 Antigravity Manager 的**仅客户端**分叉：只支持 Antigravity 桌面客户端（Classic App），**不支持** IDE、ACP 插件、CLI（`agy`）。来源与许可见 [UPSTREAM.md](UPSTREAM.md)，许可证为 CC BY-NC-SA 4.0（见 [LICENSE](LICENSE)），不得改动许可条款。

> 当前阶段：正在按记录仓计划执行宿主裁剪（T2–T8）。代码里尚未删净的宿主编译分支属于待删项，以本文件的**目标状态**为准，不要在其上继续加功能。

## 架构（Rust workspace）

| crate | 职责 |
|---|---|
| `crates/am-core` | 账号存储、OAuth、配额、切换引擎、设备指纹、配置、本地用量聚合 |
| `crates/am-cli` | `am` 管理命令行（发布包随附同一二进制） |
| `crates/am-gui` | Tauri v2 壳（`src-tauri/src`）+ React 18 前端（`ui/`） |
| `crates/am-proxy` | No-TUN 透明代理与防更新启动器（仅 `am proxy` CLI 使用，GUI 无入口） |
| `crates/am-local-usage` | 读取 Antigravity 客户端本地会话数据（`~/.gemini/antigravity`） |

## 纪律

- **只有一条切换链路**：`SwitchEngine::switch_classic_app`。不要重新引入 `TargetHost` 之类宿主抽象。
- **数据兼容优先**：`~/.antigravity_tools/config.json` 与 `accounts/*.json` 保持可读；只做向后兼容的字段增删，未知字段由 serde 忽略，禁止加 `deny_unknown_fields`。
- **许可证与署名文件不可删**：`LICENSE`、`UPSTREAM.md`。
- **签名私钥不进仓库**：发布密钥只存 GitHub Actions secret；本地备份只放用户目录。
- **单实例锁**：`crates/am-gui/src-tauri/src/single_instance.rs` 使用候选端口链，不要改回单个固定端口（Windows 会把动态段划为保留端口）。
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

- 测试：`cargo test --release -p am-core`（按需加 `-p am-gui` / `-p am-local-usage` / `-p am-proxy`）。日常只跑改动相关模块，不跑全量。
- 发布前预检（仅发布时）：`cargo fmt -- --check`、`cargo clippy --all-targets --all-features`、`npm run build`。

## 提交

- 中文提交信息，说明动机与影响；引用相关 issue 号。
- 一个提交只做一件事；调试期的零碎提交在开 PR 前合并成最终形态。

## 发布

- 稳定版本打在 `main`；tag 形如 `v1.2.3`，与 `CHANGELOG.md` 标题逐字符一致。
- 更新清单 `latest.json` 由 release workflow 产出，供客户端检查更新使用。
