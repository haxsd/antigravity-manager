# Antigravity Manager（桌面客户端版）

> 基于 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 的**仅桌面客户端**精简分叉。
> 面向 **Antigravity 桌面客户端**：多 Google 账号秒切、配额看板、自动切号、本地用量统计，外加**内置远程 MCP 桥接**——让 Gemini / Claude 网页端安全读写你本机的工作区。
> IDE、ACP 插件与 CLI（`agy`）支持已整体移除。维护者 [@haxsd](https://github.com/haxsd)。

<p>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20x64-1e293b?style=flat-square" />
  <img alt="Core" src="https://img.shields.io/badge/core-Rust%20%2B%20Tauri%20v2-ea580c?style=flat-square" />
  <a href="https://github.com/haxsd/antigravity-manager/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/haxsd/antigravity-manager?style=flat-square" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-CC--BY--NC--SA--4.0-lightgrey?style=flat-square" /></a>
</p>

[English](./README.md) · [桥接操作教程](./docs/BRIDGE_GUIDE_ZH.md)

---

## 这个分叉能做什么

### 账号与配额

| 能力 | 状态 |
|---|---|
| 桌面客户端多 Google 账号切换 | ✅ |
| 配额看板（每账号 Gemini / Claude 双池） | ✅ |
| 额度耗尽 / 限流自动切号，可选策略与池偏好 | ✅ |
| 每账号独立设备指纹 | ✅ |
| 本地用量统计（只读客户端数据，零 MITM） | ✅ |
| `am` 命令行工具 | ✅ |
| 内置更新（指向本仓库的发布通道） | ✅ |

### 远程 MCP 桥接（v1.1.0 新增）

| 能力 | 状态 |
|---|---|
| 让 Gemini / Claude 网页端读写本机指定文件夹 | ✅ |
| 三步向导式配置（选文件夹 → 启动并复制地址 → 生成配对码） | ✅ |
| OAuth 2.1 + PKCE + 一次性 2 分钟配对码 | ✅ |
| 一键配置 Tailscale Funnel，或填自定义 HTTPS 域名 | ✅ |
| 三档权限：只读 7 / 标准 11 / 全能 12 个工具 | ✅ |
| 原生解析 `.docx` / `.pdf`，直接识图（png/jpg/webp/gif） | ✅ |
| 多文件批量原子补丁，写前自动快照 + 一键回滚 | ✅ |
| 紧急暂停写入、完整操作审计、客户端授权吊销 | ✅ |
| 严格目录沙箱，`.env` / 私钥 / `.git` 强制隔离 | ✅ |

### 已移除

| 项 | 状态 |
|---|---|
| Antigravity IDE / ACP 插件 / `agy` CLI 支持 | ❌ 已移除 |
| CLI 状态栏、IDE 代理同步、shell hook | ❌ 已移除 |
| GUI 工具箱页（免 TUN 代理） | ❌ 已移除，保留 `am proxy` 命令行 |

只管 Antigravity **桌面客户端**。全仓只有一条切换链路
（`SwitchEngine::switch_classic_app`），不再有宿主抽象 —— 详见 [AGENTS.md](AGENTS.md)。

## 安装

1. 打开 [Releases](https://github.com/haxsd/antigravity-manager/releases/latest)。
2. 下载其一：
   - `Antigravity.Manager_<version>_x64-setup.exe`（NSIS，推荐）
   - `Antigravity.Manager_<version>_x64_en-US.msi`（MSI）
3. 完全退出正在运行的 Antigravity Manager，再运行安装包。
4. 从开始菜单启动 **Antigravity Manager**。

账号、配置与用量历史都在 `~/.antigravity_tools`，升级不会丢。

### 更新

应用会检查 `https://github.com/haxsd/antigravity-manager/releases/latest/download/latest.json`，
校验签名后原地安装。手动检查：**设置 → 数据存储与关于 → 检查更新**。

## 操作教程

### 一、账号管理与配额调度（约 2 分钟）

1. **账号 → 添加账号**：走 Google OAuth 登录（或粘贴 Refresh Token）。
2. 先运行一次 Antigravity 客户端，让它生成本地配置。
3. **账号**：选一个账号按**切换**，客户端会用新身份重启。
4. **仪表盘**：查看双池配额，需要的话打开自动切号（可选策略：剩余额度优先 / 轮询 / 固定顺序）。
5. **统计**：从客户端本地会话数据聚合 token 用量。

### 二、接入网页端 AI（远程桥接，约 3 分钟）

完整图文步骤见 **[桥接操作教程](./docs/BRIDGE_GUIDE_ZH.md)**，核心就三步：

1. **桥接页 → ① 选文件夹**：挑一个项目或文档目录，权限保持「标准读写（推荐）」。
   AI 只能看到该目录内部，`.env`、私钥与 `.git` 自动隐藏。
2. **② 一键启动并复制地址**：点「一键启动桥接服务」→ 若提示需要公网，点「一键开启公网通道」→ 点「复制地址」，得到 `https://<域名>/mcp`。
3. **③ 生成并复制配对码**：点「生成并复制配对码」，到 Gemini / Claude 网页端添加该 MCP 地址，在授权页粘贴配对码并批准。

接入完成后：

- **操作记录**：AI 的每次调用都留痕（工具名已中文化）
- **文件快照与回滚**：AI 改文件前自动存快照，可看彩色 Diff、一键还原
- **暂停写入**：一行开关让 AI 立刻变成只读
- **高级设置**：随软件自启、自动开 Funnel、端口、自定义公网域名

> 公网通道推荐免费 Tailscale Funnel；已有反代（Cloudflare Tunnel / Nginx）也可在高级设置里直接填自己的 HTTPS 域名。

## `am` 命令行

安装包会把 `am.exe` 放在应用同目录。

```text
am list                 # 账号与配额池（别名 ls）
am current              # 当前生效的客户端账号（别名 whoami）
am switch <query>       # 切换账号（别名 use）
am refresh [query]      # 刷新配额（别名 sync）
am login                # 通过 Google OAuth 添加账号
am stats                # 本地 token 用量统计
am watch                # 实时遥测
am export / am import   # 全量账号的可移植备份
am doctor               # 系统诊断
am update               # 检查更新
am proxy detect/relay/launch   # No-TUN 代理（GUI 已移除该页）
```

完整列表见 `am --help`。

## 从源码构建

依赖：Rust stable、Node.js 20+、Windows 上的 Tauri v2 前置条件（WebView2 运行时、MSVC 工具链）。

```powershell
# 前端
cd crates/am-gui/ui
npm install --legacy-peer-deps
npm run build

# 把 am CLI 摆成 Tauri sidecar，再构建应用
cd ../../..
node scripts/prepare-sidecar.mjs
cargo build --release -p am-gui

# 或直接产出安装包
npx @tauri-apps/cli@2 build --bundles nsis
```

测试与检查：

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-cli -p am-proxy -p am-local-usage
```

## 架构

| crate | 职责 |
|---|---|
| `crates/am-core` | 账号存储、OAuth、配额、切换引擎、设备指纹、配置、本地用量聚合 |
| `crates/am-bridge` | 远程 MCP 桥接：axum HTTP 服务、OAuth 2.1 授权端、MCP JSON-RPC、三档权限门、目录沙箱、快照与审计、Tailscale Funnel 探测 |
| `crates/am-cli` | `am` 命令行（作为 sidecar 随包发布） |
| `crates/am-gui` | Tauri v2 壳（`src-tauri/`）+ React 18 前端（`ui/`） |
| `crates/am-proxy` | 工具箱：No-TUN 透明代理与防更新启动器（仅 `am proxy` 使用） |
| `crates/am-local-usage` | 读取客户端本地会话数据（`~/.gemini/antigravity`） |

## 数据与隐私

- 全部在本机运行，不上传任何遥测。
- 账号凭据存于 `~/.antigravity_tools`，只用于访问 Google 端点。
- 用量统计来自客户端本地文件，不拦截网络流量。
- **远程桥接默认关闭**：不启动就不监听端口。启动后只绑 `127.0.0.1`，公网访问必须经过你显式开启的 HTTPS 隧道；所有文件操作被 jail 在所选目录内，敏感文件（`.env`、私钥、`.git`）一律拒绝，写操作前自动快照，全流程留痕可审计。详见 [桥接操作教程](./docs/BRIDGE_GUIDE_ZH.md)。

## 许可与署名

- 采用 **CC BY-NC-SA 4.0** 许可 —— 见 [LICENSE](LICENSE)。仅限非商业用途，衍生作品须沿用同一许可。
- 上游项目、原作者与分叉说明：[UPSTREAM.md](UPSTREAM.md)。
- 原始作品版权归 Antigravity Manager 作者所有；精简分叉由 haxsd 维护。
