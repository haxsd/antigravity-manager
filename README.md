# Antigravity Manager (Desktop Client Edition)

> A slim, **desktop-client-only** fork of [lbjlaq/Antigravity-Manager](https://github.com/lbjlaq/Antigravity-Manager).
> Multi-account switching, quota dashboard, auto-switch and local usage analytics for the **Antigravity desktop client**, plus a **built-in remote MCP bridge** that lets Gemini / Claude on the web safely read and write a folder on your PC.
> IDE, ACP plugin and CLI (`agy`) support are intentionally removed. Maintained by [@haxsd](https://github.com/haxsd).

<p>
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%20x64-1e293b?style=flat-square" />
  <img alt="Core" src="https://img.shields.io/badge/core-Rust%20%2B%20Tauri%20v2-ea580c?style=flat-square" />
  <a href="https://github.com/haxsd/antigravity-manager/releases/latest"><img alt="Release" src="https://img.shields.io/github/v/release/haxsd/antigravity-manager?style=flat-square" /></a>
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/license-CC--BY--NC--SA--4.0-lightgrey?style=flat-square" /></a>
</p>

[简体中文](./README_ZH.md) · [Bridge guide](./docs/BRIDGE_GUIDE.md)

---

## What this fork does

### Accounts & quota

| Capability | Status |
|---|---|
| Multi Google account switching for the desktop client | ✅ |
| Quota dashboard (Gemini / Claude pools per account) | ✅ |
| Auto-switch on exhaustion / rate limit, strategy + pool preferences | ✅ |
| Per-account device fingerprint isolation | ✅ |
| Local usage analytics (reads client data, zero MITM) | ✅ |
| `am` command line tool | ✅ |
| Built-in updater (our own release channel) | ✅ |

### Remote MCP bridge (new in v1.1.0)

| Capability | Status |
|---|---|
| Let Gemini / Claude web apps read & write a chosen local folder | ✅ |
| Three-step guided setup (pick folder → start & copy URL → pairing code) | ✅ |
| OAuth 2.1 + PKCE + one-time 120-second pairing code | ✅ |
| One-click Tailscale Funnel, or bring your own HTTPS domain | ✅ |
| Three profiles: read-only 7 / standard 11 / full 12 tools | ✅ |
| Native `.docx` / `.pdf` extraction and direct image viewing (png/jpg/webp/gif) | ✅ |
| Batch atomic multi-file patches, snapshot-before-write, one-click rollback | ✅ |
| Emergency write pause, full audit log, per-client revocation | ✅ |
| Strict directory sandbox; `.env`, private keys and `.git` blocked | ✅ |

### Removed

| Item | Status |
|---|---|
| Antigravity IDE / ACP plugin / `agy` CLI support | ❌ removed |
| CLI statusline, IDE proxy sync, shell hooks | ❌ removed |
| GUI Toolbox page (no-TUN proxy) | ❌ removed; `am proxy` CLI remains |

Only the Antigravity **desktop client** is managed. There is a single switch path
(`SwitchEngine::switch_classic_app`) and no host abstraction — see [AGENTS.md](AGENTS.md).

## Install

1. Open [Releases](https://github.com/haxsd/antigravity-manager/releases/latest).
2. Download one of:
   - `Antigravity.Manager_<version>_x64-setup.exe` (NSIS, recommended)
   - `Antigravity.Manager_<version>_x64_en-US.msi` (MSI)
3. Quit any running Antigravity Manager, then run the installer.
4. Launch **Antigravity Manager** from the Start menu.

Accounts, settings and usage history live in `~/.antigravity_tools` and survive upgrades.

### Updates

The app checks `https://github.com/haxsd/antigravity-manager/releases/latest/download/latest.json`
and installs signed updates in place. Manual check: **Settings → Storage & About → Check for updates**.

## Guides

### 1. Accounts & quota scheduling (~2 minutes)

1. **Accounts → Add account**: sign in with Google OAuth (or paste a refresh token).
2. Run the Antigravity client once so it creates its local profile.
3. **Accounts**: pick an account, press **Switch** — the client restarts with the new identity.
4. **Dashboard**: watch both quota pools and enable auto-switch if you want hands-off rotation.
5. **Stats**: token usage aggregated from the client's local session data.

### 2. Connect a web AI (remote bridge, ~3 minutes)

Full walkthrough: **[Bridge guide](./docs/BRIDGE_GUIDE.md)**. The short version:

1. **Bridge tab → ① Pick a folder**: choose a project or document folder, keep the **Standard read-write** profile (recommended). AI only sees inside that folder; `.env`, private keys and `.git` stay hidden.
2. **② Start and copy the address**: press **Start bridge service** → if it asks for a public tunnel, press **Enable public tunnel** → press **Copy address** to get `https://<domain>/mcp`.
3. **③ Generate a pairing code**: press **Generate & copy pairing code**, add the MCP address in Gemini / Claude on the web, then paste the code on the authorization page.

After connecting:

- **Activity log** — every AI tool call is recorded (localized tool names)
- **Snapshots & rollback** — files are snapshotted before changes; view a coloured diff and restore in one click
- **Pause writes** — one toggle makes AI read-only instantly
- **Advanced settings** — launch with app, auto-enable Funnel, port, custom public domain

> A free Tailscale Funnel is the easiest public tunnel; if you already run Cloudflare Tunnel / Nginx, put your HTTPS hostname in Advanced settings instead.

## `am` CLI

The installer ships `am.exe` next to the app.

```text
am list                 # accounts and quota pools (alias: ls)
am current              # active account of the desktop client (alias: whoami)
am switch <query>       # switch account (alias: use)
am refresh [query]      # refresh quota (alias: sync)
am login                # add account via Google OAuth
am stats                # local token usage statistics
am watch                # live telemetry
am export / am import   # portable backup of all accounts
am doctor               # diagnostics
am update               # check for updates
am proxy detect/relay/launch   # no-TUN proxy (GUI page removed)
```

Run `am --help` for the full list.

## Build from source

Requirements: Rust stable, Node.js 20+, and the Tauri v2 prerequisites for Windows
(WebView2 runtime, MSVC toolchain).

```powershell
# frontend
cd crates/am-gui/ui
npm install --legacy-peer-deps
npm run build

# stage the am CLI as a Tauri sidecar, then build the app
cd ../../..
node scripts/prepare-sidecar.mjs
cargo build --release -p am-gui

# or produce an installer
npx @tauri-apps/cli@2 build --bundles nsis
```

Tests and checks:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --release -p am-core -p am-bridge -p am-cli -p am-proxy -p am-local-usage
```

## Architecture

| Crate | Responsibility |
|---|---|
| `crates/am-core` | account storage, OAuth, quota, switch engine, device fingerprint, config, local usage aggregation |
| `crates/am-bridge` | remote MCP bridge: axum HTTP server, OAuth 2.1 authorization endpoints, MCP JSON-RPC, profile gates, directory sandbox, checkpoints & audit, Tailscale Funnel detection |
| `crates/am-cli` | the `am` command line tool (shipped as a sidecar) |
| `crates/am-gui` | Tauri v2 shell (`src-tauri/`) + React 18 UI (`ui/`) |
| `crates/am-proxy` | toolbox: No-TUN transparent proxy and update-proof launcher (used by `am proxy` only) |
| `crates/am-local-usage` | reads local client session data (`~/.gemini/antigravity`) |

## Data & privacy

- Everything runs locally; no telemetry is uploaded.
- Account credentials are stored in `~/.antigravity_tools` and used only to talk to Google endpoints.
- Usage statistics are computed from the client's own local files — no traffic interception.
- **The remote bridge is off by default**: nothing listens until you start it. It binds `127.0.0.1` only, and public access requires an HTTPS tunnel you enable explicitly. All file operations are jailed to the chosen folder, sensitive files (`.env`, private keys, `.git`) are refused, writes are snapshotted first, and every call is audited. See the [bridge guide](./docs/BRIDGE_GUIDE.md).

## License & attribution

- Licensed under **CC BY-NC-SA 4.0** — see [LICENSE](LICENSE). Non-commercial use only; derivative works must keep the same license.
- Upstream project, original author and fork rationale: [UPSTREAM.md](UPSTREAM.md).
- Original work © the Antigravity Manager authors; slim fork maintained by haxsd.
