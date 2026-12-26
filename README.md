<div align="center">

<img src="./crates/am-gui/ui/public/icon.png" width="72" alt="Antigravity Manager" />

<h1>Antigravity Manager</h1>

专为 **Antigravity 桌面客户端**打造的多账号调度器、远程 MCP 桥接与自定义执行模型工具

<p>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20x64-1e293b?style=flat-square" />
  <img alt="Core" src="https://img.shields.io/badge/core-Rust%20%2B%20Tauri%20v2-ea580c?style=flat-square" />
  <a href="https://github.com/haxsd/antigravity-manager/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/haxsd/antigravity-manager?style=flat-square" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-CC--BY--NC--SA--4.0-lightgrey?style=flat-square" /></a>
</p>

**简体中文** · [English](./README_EN.md) · [远程桥接教程](./docs/BRIDGE_GUIDE_ZH.md) · [下载最新版](https://github.com/haxsd/antigravity-manager/releases/latest)

</div>

---

## 核心功能

### 桌面客户端账号调度

- **多账号秒切**：一键切换 Google 账号并重启桌面客户端。
- **双池配额看板**：实时查看每个账号的 Gemini 与 Claude 额度池消耗与重置倒计时。
- **自动切号**：额度耗尽或触发限流时按策略（剩余额度优先 / 轮询 / 固定顺序）自动切换。
- **本地用量统计**：直接读取客户端本地会话文件聚合 Token 用量，零 MITM、零网络拦截。

### 内置远程 MCP 桥接

- **网页端直连本机目录**：界面内嵌唯一主路径引导（默认标准读写、切全能开发风险确认、首次推荐免注册 Cloudflare 临时隧道或固定域名 Tailscale Funnel 自动等待批准），让 Gemini / Claude 网页端安全读写你电脑上的指定文件夹。
- **原生文档与识图**：内置 `.docx` / `.pdf` 正文提取（支持分页）及图片直传（png / jpg / webp / gif），无需额外插件。
- **三档权限与保样式改 Word**：只读审计（8 工具）/ 标准读写（13 工具，推荐）/ 全能开发（14 工具），支持纯文本多文件全量预检 + 写盘失败自动回滚，以及 `.docx` 保样式原地修改正文与表格文字（保留原排版、样式、页眉页脚与图片；不覆盖批注/修订/复杂域代码，改前留存整份原文件快照可完整还原）。
- **写前快照与一键回滚**：每次修改自动留存快照，支持彩色 Diff 对比与一键还原，随时可吊销授权。

### 自定义执行模型（仅 Executor）

- **只接执行器槽位**：仅向 Antigravity 设置页「Executor Model」注入一条自有模型（默认关闭），主对话选择器与 Orchestrator 编排器槽位零污染。
- **三协议与模型发现**：支持 OpenAI Chat Completions（含 DeepSeek 思考链 `reasoning_content`）、OpenAI Responses 与 Anthropic Messages，支持一键拉取上游 `/models` 列表与自定义上下文/输出上限。
- **5 道安全隔离边界**：标准占位 `thoughtSignature` + 进程内存 `ReplayCache`、静默吞掉遥测、清洗 `setUserSettings` 与合成签名、子进程环境变量注入（不改系统环境）、关闭或退出自动清理残留配置。

## 下载与安装

1. 打开 [Releases](https://github.com/haxsd/antigravity-manager/releases/latest)，下载 Windows x64 安装包：
   - `Antigravity.Manager_<version>_x64-setup.exe`（NSIS，推荐）
   - `Antigravity.Manager_<version>_x64_en-US.msi`（MSI）
2. 完全退出正在运行的旧版本，再运行安装包。
3. 从开始菜单启动 **Antigravity Manager**。

账号数据与配置均保存在 `~/.antigravity_tools`，升级不会丢失；客户端内置签名热更新，可在 **设置 → 数据存储与关于 → 检查更新** 手动触发。

## 快速上手

### 账号切换

1. **账号 → 添加账号**：完成 Google OAuth 登录（或粘贴 Refresh Token）。
2. 先运行一次 Antigravity 桌面客户端，生成本地配置目录。
3. 在 **账号** 页点 **切换**，客户端将以新账号重启；需要自动轮换可在 **仪表盘** 打开自动切号。

### 远程桥接（3 步连上网页端 AI）

1. **桥接 → ① 选择文件夹**：选定允许 AI 访问的项目或文档目录，权限默认保持 **标准读写**（切到「全能开发」会弹窗确认终端命令无白名单风险）。
2. **② 启动并复制地址**：点 **一键启动桥接服务**。界面只展示一条推荐主路径：首次推荐一键开启 **Cloudflare 零配置临时隧道**（免注册，重启或重连后域名会变化）；需要固定域名可展开切换 **Tailscale Funnel**（首次会自动打开浏览器批准页，批准后自动继续，无需刷新），或展开高级设置填自有 HTTPS 域名。成功后复制唯一地址 `https://<域名>/mcp`。
3. **③ 按内嵌指引完成授权并验证**：在同一卡片内按 Gemini / Claude 对应入口粘贴地址，点 **生成并复制配对码** 并在网页端批准；桌面端自动检测并切换为 **已连接**，随后可一键复制只读验证提示词确认连通。

👉 **[完整桥接操作教程（含公网方案成本对比、工具对照表、自测提示词与常见问题）](./docs/BRIDGE_GUIDE_ZH.md)**

## 安全与隐私

- **纯本地、零遥测**：除主动访问 Google 官方接口或检查 GitHub 更新外不上传任何数据，账号凭据仅存于 `~/.antigravity_tools`。
- **桥接默认关闭**：不点击启动便不监听任何端口；运行后仅绑定 `127.0.0.1`，公网访问仅通过你显式开启的 HTTPS 隧道或自定义域名。
- **OAuth 2.1 + 一次性配对码**：基于 PKCE 与 120 秒单次配对码完成授权，可在桌面端随时单个或全部吊销。
- **目录沙箱与紧急暂停**：所有路径强制限制在所选目录内，`.env`、私钥、`.ssh`、`.git` 与 `node_modules` 禁止访问，支持一键 **暂停写入**。

## 进阶与开发

<details>
<summary>am 命令行速查</summary>

安装包会在应用同目录附带 `am.exe`（完整命令见 `am --help`）：

```text
am list                        # 账号与配额池（别名 ls）
am current                     # 当前生效的客户端账号（别名 whoami）
am switch <query>              # 切换账号（别名 use）
am refresh [query]             # 刷新配额（别名 sync）
am login                       # 通过 Google OAuth 添加账号
am stats                       # 本地 token 用量统计
am watch                       # 实时遥测
am export / am import          # 全量账号的可移植备份
am doctor                      # 系统诊断
am update                      # 检查更新
am proxy detect/relay/launch   # No-TUN 透明代理启动器
```

</details>

<details>
<summary>从源码构建与测试</summary>

前置依赖：Rust stable、Node.js 20+、Windows Tauri v2 构建环境（WebView2 运行时 + MSVC 工具链）。

```powershell
# 1. 构建前端
cd crates/am-gui/ui
npm install --legacy-peer-deps
npm run build

# 2. 准备 am sidecar 并编译主程序
cd ../../..
node scripts/prepare-sidecar.mjs
cargo build --release -p am-gui

# 可选：产出安装包
npx @tauri-apps/cli@2 build --bundles nsis
```

格式、Lint 与全仓测试：

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-executor -p am-cli -p am-proxy -p am-local-usage
```

</details>

<details>
<summary>项目架构与上游分叉说明</summary>

| crate | 职责 |
|---|---|
| `crates/am-core` | 账号存储、OAuth、配额、切换引擎、配置、本地用量聚合 |
| `crates/am-bridge` | 远程 MCP 桥接：axum HTTP 服务、OAuth 2.1 授权端、MCP JSON-RPC、三档权限门、目录沙箱、快照与审计、`cloudflared` 临时隧道与 Tailscale Funnel 探测 |
| `crates/am-executor` | 高安全自定义执行模型（Executor-Only BYOM）本地回环网关：三协议适配、`/models` 发现、内存 `ReplayCache` 与 5 道隔离边界 |
| `crates/am-cli` | `am` 管理命令行（作为 sidecar 随包发布） |
| `crates/am-gui` | Tauri v2 壳（`src-tauri/`）+ React 18 前端（`ui/`） |
| `crates/am-proxy` | No-TUN 透明代理与防更新启动器（仅 `am proxy` 命令行使用） |
| `crates/am-local-usage` | 只读采集客户端本地会话数据（`~/.gemini/antigravity`） |

本仓库基于 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 精简分叉，**仅面向 Antigravity 桌面客户端**：已移除 IDE、ACP 插件、`agy` CLI 宿主链路、CLI 状态栏与 GUI 工具箱页面，全仓仅保留单一桌面切换路径。详细说明与纪律见 [AGENTS.md](./AGENTS.md) 与 [UPSTREAM.md](./UPSTREAM.md)。

</details>

## 许可与致谢

- 采用 **CC BY-NC-SA 4.0** 许可（见 [LICENSE](./LICENSE)）：仅限非商业用途，衍生作品须沿用相同许可。
- 上游项目、原作者与分叉差异说明见 [UPSTREAM.md](./UPSTREAM.md)。
- 原始作品版权归 Antigravity Manager 作者所有，本桌面精简分叉由 [@haxsd](https://github.com/haxsd) 维护。
