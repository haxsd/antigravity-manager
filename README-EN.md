<div align="center">

<img src="./crates/am-gui/ui/public/icon.png" width="72" alt="Antigravity Manager" />

<h1>Antigravity Manager</h1>

A multi-account switcher, remote MCP bridge, and custom executor model tool for the **Antigravity desktop client**

<p>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20x64-1e293b?style=flat-square" />
  <img alt="Core" src="https://img.shields.io/badge/core-Rust%20%2B%20Tauri%20v2-ea580c?style=flat-square" />
  <a href="https://github.com/haxsd/antigravity-manager/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/haxsd/antigravity-manager?style=flat-square" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-CC--BY--NC--SA--4.0-lightgrey?style=flat-square" /></a>
</p>

[简体中文](./README.md) · **English** · [Bridge Guide](./docs/BRIDGE_GUIDE.md) · [Download](https://github.com/haxsd/antigravity-manager/releases/latest)

</div>

---

## Key Features

- **Desktop Client Account Switching**: one-click Google account switching with client restart; live Gemini / Claude dual-pool quota dashboard and reset countdowns; auto-switch by remaining quota, round-robin, or fixed order; local session token analytics with zero MITM.
- **Built-in Remote MCP Bridge**: lets Gemini / Claude on the web safely read and write one local folder you choose; native `.docx` / `.pdf` text extraction (paginated) and image viewing; three permission profiles (Read-only / Standard read-write / Full dev), style-preserving `.docx` edits, pre-write snapshots, diffs, and one-click rollback. Full details in the [Bridge Guide](./docs/BRIDGE_GUIDE.md).
- **Custom Executor Model (Executor-Only)**: injects a single BYOM model exclusively into Antigravity's Settings → Executor Model slot (off by default), leaving the main chat picker and Orchestrator untouched; supports OpenAI Chat Completions / Responses, Anthropic Messages, and `/models` discovery with child-process-only isolation and automatic cleanup on disable or exit.

## Download & Install

1. Download a Windows x64 installer from [Releases](https://github.com/haxsd/antigravity-manager/releases/latest): `Antigravity.Manager_<version>_x64-setup.exe` (NSIS, recommended) or `Antigravity.Manager_<version>_x64_en-US.msi` (MSI).
2. Quit any running instance, run the installer, and launch from the Start menu.

Accounts and settings persist in `~/.antigravity_tools`. Signed in-app updates live under **Settings → Storage & About → Check for updates**.

## Quick Start

### Switch Accounts

1. **Accounts → Add account**: sign in with Google OAuth (or paste a refresh token).
2. Launch the Antigravity desktop client once to initialize its profile directory.
3. Click **Switch** on an account, or enable auto-switch from the **Dashboard**.

### Remote Bridge (3 Steps)

1. **Choose Folder**: pick the directory web AI may access and keep **Standard read-write** (default; **Full dev** prompts a risk confirmation).
2. **Start & Copy Endpoint**: click **Start bridge service**. First-time setup recommends the zero-config **Cloudflare Quick Tunnel** (no signup; URL changes on restart); switch to **Tailscale Funnel** for a stable URL (auto-opens browser approval) or enter a custom HTTPS domain, then copy `https://<domain>/mcp`.
3. **Authorize & Verify**: follow the in-card Gemini / Claude guide to paste the URL, generate a pairing code, and approve on the web; once **Connected**, run the copyable read-only verification prompt.

Tunnel cost comparison, tool list, and FAQ: [Bridge Guide](./docs/BRIDGE_GUIDE.md).

## Security & Privacy

- **Local-First, Zero Telemetry**: only Google API requests and GitHub update checks leave your machine; credentials stay in `~/.antigravity_tools`.
- **Bridge Off by Default**: nothing listens until started; binds `127.0.0.1` only, with public access strictly through your explicit tunnel or HTTPS domain.
- **OAuth 2.1 + One-Time Pairing Codes**: PKCE plus 120-second single-use codes; revoke any or all clients at any time.
- **Directory Sandbox & Write Pause**: paths are jailed inside the selected folder; `.env`, private keys, `.ssh`, `.git`, and `node_modules` are blocked, with a one-click **Pause writes** toggle.

## Advanced & Development

<details>
<summary>am CLI Reference</summary>

`am.exe` ships next to the app (run `am --help` for full usage):

```text
am list / current / switch <query> / refresh [query]   # accounts & quotas
am login / stats / watch                                # OAuth, local usage & telemetry
am export / import / doctor / update                    # backup, diagnostics & updates
am proxy detect|relay|launch                            # no-TUN proxy launcher
```

</details>

<details>
<summary>Build, Test & Fork Notes</summary>

Requirements: Rust stable, Node.js 20+, and Windows Tauri v2 prerequisites (WebView2 + MSVC).

```powershell
cd crates/am-gui/ui; npm install --legacy-peer-deps; npm run build
cd ../../..; node scripts/prepare-sidecar.mjs; cargo build --release -p am-gui
# Optional installer: npx @tauri-apps/cli@2 build --bundles nsis
```

Checks and tests:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-executor -p am-cli -p am-proxy -p am-local-usage
```

Workspace layout: `am-core` (accounts/quota/switch/usage), `am-bridge` (remote MCP bridge), `am-executor` (Executor-Only loopback gateway), `am-cli` (`am` CLI), `am-gui` (Tauri v2 + React UI), `am-proxy` (no-TUN proxy), `am-local-usage` (read-only local session reader).

This is a slim fork of [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) dedicated **solely to the Antigravity desktop client** (IDE, ACP plugin, `agy` CLI host, and GUI Toolbox removed). See [AGENTS.md](./AGENTS.md) and [UPSTREAM.md](./UPSTREAM.md).

</details>

## License & Attribution

- Licensed under **CC BY-NC-SA 4.0** (see [LICENSE](./LICENSE)): non-commercial use only; derivatives must retain the same license.
- Upstream credits and fork differences: [UPSTREAM.md](./UPSTREAM.md); slim desktop fork maintained by [@haxsd](https://github.com/haxsd).
