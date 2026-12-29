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

**简体中文** · [English](./README-EN.md) · [远程桥接教程](./docs/BRIDGE_GUIDE_ZH.md) · [下载最新版](https://github.com/haxsd/antigravity-manager/releases/latest)

</div>

---

## 核心功能

- **桌面客户端账号调度**：一键切换 Google 账号并重启客户端；实时查看 Gemini / Claude 双池配额与重置倒计时；支持按剩余额度、轮询或固定顺序自动切号；直接读取本地会话统计 Token 用量，零 MITM。
- **内置远程 MCP 桥接**：让 Gemini / Claude 网页端安全读写你电脑上的指定文件夹；原生提取 `.docx` / `.pdf` 正文（支持分页）与直传图片；提供只读审计 / 标准读写 / 全能开发三档权限、保样式原地改 Word，以及写前快照、Diff 对比与一键回滚。详解见 [远程桥接教程](./docs/BRIDGE_GUIDE_ZH.md)。
- **自定义执行模型（仅 Executor）**：仅向 Antigravity 设置页「Executor Model」槽位注入一条自有模型（默认关闭），主对话与编排器槽位零污染；支持 OpenAI Chat Completions / Responses 与 Anthropic Messages 及一键 `/models` 发现，子进程级隔离且关闭或退出自动清理配置。

## 下载与安装

1. 从 [Releases](https://github.com/haxsd/antigravity-manager/releases/latest) 下载 Windows x64 安装包：`Antigravity.Manager_<version>_x64-setup.exe`（NSIS，推荐）或 `Antigravity.Manager_<version>_x64_en-US.msi`（MSI）。
2. 完全退出旧版本后运行安装包，从开始菜单启动。

账号与配置保存在 `~/.antigravity_tools`，升级不丢失；支持应用内签名热更新（**设置 → 数据存储与关于 → 检查更新**）。

## 快速上手

### 账号切换

1. **账号 → 添加账号**：完成 Google OAuth 登录（或粘贴 Refresh Token）。
2. 先运行一次 Antigravity 桌面客户端，生成本地配置目录。
3. 在 **账号** 页点击 **切换**；需要自动轮换时在 **仪表盘** 开启自动切号。

### 远程桥接（3 步）

1. **选择文件夹**：指定允许网页端 AI 访问的目录，默认保持 **标准读写**（切换全能开发会弹出风险确认）。
2. **启动并复制地址**：点击 **一键启动桥接服务**。首次推荐免注册 **Cloudflare 临时隧道**（重启换域名），需要固定域名可切 **Tailscale Funnel**（自动打开浏览器等待批准）或填自有 HTTPS 域名，然后复制 `https://<域名>/mcp`。
3. **授权与验证**：按界面指引在 Gemini / Claude 填入地址，生成并复制配对码完成网页端批准；状态变为 **已连接** 后可用内置只读提示词验证连通。

完整公网方案对比、工具对照表与常见问题见 [远程桥接教程](./docs/BRIDGE_GUIDE_ZH.md)。

## 安全与隐私

- **纯本地、零遥测**：除主动调用 Google 接口与检查 GitHub 更新外不上传任何数据，凭据仅存 `~/.antigravity_tools`。
- **桥接默认关闭**：未启动时不监听端口；运行后仅绑定 `127.0.0.1`，公网入口仅限你显式开启的隧道或自定义域名。
- **OAuth 2.1 + 一次性配对码**：PKCE + 120 秒单次配对码授权，可随时吊销单个或全部客户端。
- **目录沙箱与紧急暂停**：访问严格限制在所选目录内，屏蔽 `.env`、私钥、`.ssh`、`.git` 与 `node_modules`，支持一键 **暂停写入**。

## 进阶与开发

<details>
<summary>am 命令行速查</summary>

安装包同目录附带 `am.exe`（完整参数见 `am --help`）：

```text
am list / current / switch <query> / refresh [query]   # 账号与配额管理
am login / stats / watch                                # 登录、本地用量与遥测
am export / import / doctor / update                    # 备份、诊断与更新
am proxy detect|relay|launch                            # No-TUN 透明代理启动器
```

</details>

<details>
<summary>从源码构建、测试与分叉说明</summary>

前置：Rust stable、Node.js 20+、Windows Tauri v2 环境（WebView2 + MSVC）。

```powershell
cd crates/am-gui/ui; npm install --legacy-peer-deps; npm run build
cd ../../..; node scripts/prepare-sidecar.mjs; cargo build --release -p am-gui
# 可选安装包：npx @tauri-apps/cli@2 build --bundles nsis
```

校验与测试：

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-executor -p am-cli -p am-proxy -p am-local-usage
```

仓库结构：`am-core`（账号/配额/切换/用量）、`am-bridge`（远程 MCP 桥接）、`am-executor`（Executor-Only 本地网关）、`am-cli`（`am` 命令行）、`am-gui`（Tauri v2 + React 前端）、`am-proxy`（No-TUN 代理）、`am-local-usage`（本地会话只读采集）。

本项目基于 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 精简分叉，**仅面向 Antigravity 桌面客户端**（已移除 IDE、ACP 插件、`agy` CLI 宿主与 GUI 工具箱）。详见 [AGENTS.md](./AGENTS.md) 与 [UPSTREAM.md](./UPSTREAM.md)。

</details>

## 许可与致谢

- 采用 **CC BY-NC-SA 4.0** 许可（见 [LICENSE](./LICENSE)）：仅限非商业用途，衍生作品须沿用相同许可。
- 上游来源与分叉差异见 [UPSTREAM.md](./UPSTREAM.md)；本桌面精简分叉由 [@haxsd](https://github.com/haxsd) 维护。
