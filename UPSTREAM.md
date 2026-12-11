# UPSTREAM — 来源、许可与改动范围

本仓库是 [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) 的**精简分叉**，由 [@haxsd](https://github.com/haxsd) 维护。

## 分叉基线

| 项 | 值 |
|---|---|
| 上游仓库 | https://github.com/lbjlaq/Antigravity-Manager |
| 上游分支 | `antigravity-manager`（Zero-Proxy 频道） |
| 基线提交 | `140f3e20`（2026-12-08） |
| 上游版本 | `0.0.14` |

## 许可

上游与本仓库同为 **CC BY-NC-SA 4.0**（Attribution-NonCommercial-ShareAlike 4.0 International），完整条款见 [LICENSE](LICENSE)，未做修改。

- **署名（BY）**：保留上游作者与项目归属，不暗示官方背书。
- **非商业（NC）**：不得用于商业销售或付费托管。
- **相同方式共享（SA）**：再分发本仓库或其衍生作品时，须采用相同许可证。

## 与上游的差异

1. **只保留 Antigravity 桌面客户端**：移除 IDE、ACP 插件、CLI（`agy`）三类宿主及其切换链路。
2. **更新通道自建**：更新检查指向本仓库发布产物，签名密钥为本仓库自有。
3. **单实例锁修复**：端口落入系统保留段时按候选端口链回退，不再误判为「既有实例僵死」。
4. **内置远程 MCP 桥接（全新）**：新增独立 crate `crates/am-bridge` 与顶部「桥接」页签，让 Gemini / Claude 网页端通过 OAuth 2.1 + MCP 安全读写本机指定目录。完全独立实现，未引入任何第三方桥接项目代码；默认关闭。

其余能力（切号、配额、自动切号、设备指纹、本地用量统计、`am` CLI、`am proxy`）来自上游。

## 不追随上游

本仓库不合并上游后续提交，也不保证与上游的数据格式之外保持兼容；升级路径以本仓库发布说明为准。

## 致谢

感谢上游作者 `lbjlaq` 与所有贡献者（上游 CC BY-NC-SA 4.0 项目）。本仓库的功能设计与大量实现源自上游。
