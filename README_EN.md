<div align="center">

<img src="./crates/am-gui/ui/public/icon.png" width="72" alt="Antigravity Manager" />

<h1>Antigravity Manager</h1>

A multi-account switcher, remote MCP bridge & custom executor model tool for the **Antigravity desktop client**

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

### Desktop Client Account Switching

- **Instant Switching**: Switch Google accounts and restart the desktop client in one click.
- **Dual-Pool Quota Dashboard**: Track both Gemini and Claude quota pools with live reset countdowns.
- **Auto-Switch**: Rotate automatically on exhaustion or rate limits by remaining quota, round-robin, or fixed priority.
- **Local Usage Analytics**: Aggregate token usage straight from the client's local session files — zero MITM, zero traffic interception.

### Built-in Remote MCP Bridge

- **Connect Web AI to a Local Folder**: guided in-app setup (single primary path: zero-config Cloudflare Quick Tunnel by default, or Tailscale Funnel with automatic browser approval wait; Standard read-write default with risk confirmation before Full development) lets Gemini / Claude on the web safely access one folder you choose.
- **Native Documents & Images**: Built-in `.docx` / `.pdf` text extraction (paginated) and direct image viewing (`png` / `jpg` / `webp` / `gif`).
- **Three Profiles & Style-Preserving Word Edits**: Read-only (8 tools) / Standard read-write (13 tools, recommended) / Full dev (14 tools), with multi-file text patches (full pre-check + automatic rollback on write failure) and style-preserving in-place `.docx` edits for body/table text (preserves styles, headers/footers, and images; excludes comments/track-changes/complex fields, with full original-file checkpoints for one-click restore).
- **Snapshot & One-Click Rollback**: Every write is snapshotted first with coloured diffs, one-click restore, and instant client revocation.

### Custom Executor Model (Executor-Only BYOM)

- **Executor Slot Only**: injects a single BYOM model exclusively into Antigravity's Settings → Executor Model slot (disabled by default), leaving the main chat picker and Orchestrator slot untouched.
- **Three Protocols & Model Discovery**: supports OpenAI Chat Completions (including DeepSeek `reasoning_content`), OpenAI Responses, and Anthropic Messages, with one-click `/models` discovery and configurable context/max-output limits.
- **Five Security Isolation Boundaries**: standard placeholder `thoughtSignature` + in-memory LRU `ReplayCache`, local telemetry swallowing, `setUserSettings` and synthetic signature scrubbing, child-process-only env injection, and automatic residue cleanup on disable or exit.

## Download & Install

1. Open [Releases](https://github.com/haxsd/antigravity-manager/releases/latest) and download a Windows x64 installer:
   - `Antigravity.Manager_<version>_x64-setup.exe` (NSIS, recommended)
   - `Antigravity.Manager_<version>_x64_en-US.msi` (MSI)
2. Quit any running Antigravity Manager instance, then run the installer.
3. Launch **Antigravity Manager** from the Start menu.

Accounts and settings live in `~/.antigravity_tools` and survive upgrades. Signed in-app updates can be triggered under **Settings → Storage & About → Check for updates**.

## Quick Start

### Switch Accounts

1. **Accounts → Add account**: sign in with Google OAuth (or paste a refresh token).
2. Run the Antigravity desktop client once so it initializes its local profile directory.
3. Press **Switch** on an account to relaunch the client with that identity, or enable auto-switch on the **Dashboard**.

### Remote Bridge (3 Steps to Connect Web AI)

1. **Bridge → ① Choose Folder**: pick a project or document directory; keep **Standard read-write** (default). Switching to **Full development** opens a risk confirmation dialog for un-allowlisted terminal commands.
2. **② Start & Copy Endpoint**: click **Start bridge service**. The UI shows one primary recommended path: **Cloudflare Quick Tunnel** for first-time zero-config setup (no signup; domain changes on restart/reconnect), switchable via a collapsed toggle to **Tailscale Funnel** for a stable domain (auto-opens browser approval on first use and continues automatically without refresh), or a custom HTTPS domain under Advanced settings. Copy the single `https://<domain>/mcp` endpoint once ready.
3. **③ Authorize & Verify via Embedded Guide**: use the in-card Gemini / Claude switch to open the right settings page, click **Generate & copy pairing code**, and approve on the web; the desktop app detects this automatically and switches to **Connected**, then offers a copyable read-only verification prompt.

👉 **[Full Bridge Guide (tunnel cost comparison, tool reference, self-test prompts & FAQ)](./docs/BRIDGE_GUIDE.md)**

## Security & Privacy

- **Local-First, Zero Telemetry**: No data leaves your machine except Google account API requests and GitHub update checks; credentials stay in `~/.antigravity_tools`.
- **Bridge Off by Default**: Nothing listens until started; when running it binds `127.0.0.1` only, and public access requires an explicit HTTPS tunnel or custom domain.
- **OAuth 2.1 + One-Time Pairing Codes**: PKCE flow paired with 120-second single-use codes; revoke individual or all clients at any time.
- **Directory Sandbox & Write Pause**: Paths are jailed inside the chosen folder; `.env`, private keys, `.ssh`, `.git`, and `node_modules` are blocked, with a one-click **Pause writes** toggle.

## Advanced & Development

<details>
<summary>am CLI Reference</summary>

The installer ships `am.exe` alongside the app (run `am --help` for full usage):

```text
am list                        # accounts and quota pools (alias: ls)
am current                     # active desktop client account (alias: whoami)
am switch <query>              # switch account (alias: use)
am refresh [query]             # refresh quota (alias: sync)
am login                       # add account via Google OAuth
am stats                       # local token usage statistics
am watch                       # live telemetry
am export / am import          # portable backup of all accounts
am doctor                      # diagnostics
am update                      # check for updates
am proxy detect/relay/launch   # no-TUN transparent proxy launcher
```

</details>

<details>
<summary>Build & Test from Source</summary>

Requirements: Rust stable, Node.js 20+, and Tauri v2 Windows prerequisites (WebView2 runtime + MSVC toolchain).

```powershell
# 1. Build frontend
cd crates/am-gui/ui
npm install --legacy-peer-deps
npm run build

# 2. Stage am CLI sidecar and build GUI
cd ../../..
node scripts/prepare-sidecar.mjs
cargo build --release -p am-gui

# Optional: build NSIS installer
npx @tauri-apps/cli@2 build --bundles nsis
```

Checks and tests:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-executor -p am-cli -p am-proxy -p am-local-usage
```

</details>

<details>
<summary>Architecture & Fork Notes</summary>

| Crate | Responsibility |
|---|---|
| `crates/am-core` | account storage, OAuth, quota, switch engine, config, local usage aggregation |
| `crates/am-bridge` | remote MCP bridge: axum HTTP server, OAuth 2.1 endpoints, MCP JSON-RPC, profile gates, sandbox, checkpoints & audit, managed `cloudflared` quick tunnel & Tailscale Funnel detection |
| `crates/am-executor` | high-security Executor-Only BYOM loopback gateway: three-protocol adapter, `/models` discovery, in-memory `ReplayCache`, and five isolation boundaries |
| `crates/am-cli` | `am` CLI (bundled as a Tauri sidecar) |
| `crates/am-gui` | Tauri v2 shell (`src-tauri/`) + React 18 frontend (`ui/`) |
| `crates/am-proxy` | no-TUN transparent proxy & update-proof launcher (CLI `am proxy` only) |
| `crates/am-local-usage` | read-only local session data reader (`~/.gemini/antigravity`) |

This repository is a slim fork of [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager) dedicated **solely to the Antigravity desktop client**: IDE, ACP plugin, and `agy` CLI host support, CLI statuslines, and the GUI Toolbox page have been removed. See [AGENTS.md](./AGENTS.md) and [UPSTREAM.md](./UPSTREAM.md).

</details>

## License & Attribution

- Licensed under **CC BY-NC-SA 4.0** (see [LICENSE](./LICENSE)): non-commercial use only; derivative works must retain the same license.
- Upstream project, original authors, and fork differences: [UPSTREAM.md](./UPSTREAM.md).
- Original work © the Antigravity Manager authors; slim desktop fork maintained by [@haxsd](https://github.com/haxsd).
