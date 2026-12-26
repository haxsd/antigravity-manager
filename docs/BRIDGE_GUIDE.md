# Remote Bridge Guide — let Gemini / Claude on the web reach your PC

> Applies to Antigravity Manager **current desktop releases** (includes in-app step guidance, automatic Funnel approval waiting, and the Full development risk confirmation)
> UI location: the 4th tab in the top navigation, **"Bridge"**

---

## 1. What it is, and whether it is safe

The **Bridge** lets AI in the **Gemini web app** and **Claude web app** read and write **one folder you choose** on your computer — a pair of hands for the cloud model, kept strictly in a cage.

Safe-by-default design:

| Mechanism | Detail |
| :--- | :--- |
| **Off by default** | Nothing listens until you press Start; zero background cost |
| **Loopback only** | Binds `127.0.0.1` and never exposes the LAN; public access only through an HTTPS tunnel you explicitly enable |
| **OAuth 2.1 + PKCE** | The official Google MCP flow — no password, no cookie scraping |
| **One-time pairing code** | 8 characters, valid for 120 seconds, single use |
| **Callback host allowlist** | OAuth callbacks are only accepted for the official Gemini / Claude / ChatGPT callback hosts and local loopback; add other hosts in Advanced settings |
| **Directory sandbox** | Every path is jailed inside the chosen folder; `..`, absolute paths and symlink escapes are rejected |
| **Sensitive files blocked** | `.env`, private keys, `.ssh`, `.git`, `node_modules` are always refused |
| **Snapshot before write** | Every mutation is snapshotted first; inspect the diff and roll back in one click. Restore first checks whether you edited the file after the AI did, so your edits are not silently overwritten |
| **Emergency write pause** | One switch turns AI read-only |
| **Full audit log** | Every tool call is recorded (time, tool, summary, result, duration) |

---

## 2. Prerequisite: how the web app reaches you

Gemini / Claude run on the public internet, so a **local service must be published over HTTPS**. Compare the trade-offs below first; the desktop app shows one primary recommended path by default and lets you switch behind a collapsed toggle:

| Option | Best for | Signup / install cost | Stable domain? | Notes |
| :--- | :--- | :--- | :--- | :--- |
| **Option A: Cloudflare Quick Tunnel (recommended for first-time setup)** | First-time trial & quick onboarding | No signup, no manual install (app downloads official `cloudflared` on demand) | ❌ Changes on app restart or auto-reconnect | One click; update the URL on the web app if the domain changes |
| **Option B: Tailscale Funnel (recommended for a stable domain)** | Long-term use with a fixed endpoint | Install & sign in to Tailscale; plus one browser approval on first Funnel enable | ✅ Stable | Continues automatically after browser approval and gives `https://<machine>.<tailnet>.ts.net/mcp` |
| **Option C: Custom domain / reverse proxy** | Existing Cloudflare Tunnel, Nginx, Caddy or FRP | Existing setup | ✅ Stable | Put the HTTPS hostname in **Advanced settings → Public base URL override** |
| **Option D: Local debugging only** | Local clients (Cursor, Claude Code, …) | None | — | Use `http://127.0.0.1:8787/mcp`, no tunnel needed |

### Option A (first-time / zero-config recommended): Cloudflare Quick Tunnel

1. After starting the bridge service, click **Start zero-config Quick Tunnel** in step 2.
2. The app downloads official `cloudflared` on demand and immediately issues a temporary HTTPS URL — no account signup needed.
3. Note: the temporary domain changes on every app restart or auto-reconnect; update the URL in Gemini / Claude on the web when that happens.

### Option B (long-term / stable domain recommended): Tailscale Funnel

1. Download, install and sign in to Tailscale from <https://tailscale.com/download> (keep it running in the tray).
2. Click **Enable public tunnel (Tailscale Funnel)** in step 2.
3. On first use, the app opens the one-time browser authorization page automatically and shows **"Waiting for your approval in the browser"**. Click **Enable Funnel** in the browser — no refresh or retry needed; the app detects approval automatically and finishes setup.
4. You end up with a stable endpoint such as `https://<machine>.<tailnet>.ts.net/mcp`.
5. You can click **Cancel waiting** at any time; the app cleans up the background `tailscale.exe` process automatically.

> The free Tailscale plan is enough: Funnel allows one public port, which is exactly what the bridge needs.

### Option C: your own domain / reverse proxy

If you already run Cloudflare Tunnel, Nginx, Caddy or FRP, reverse-proxy an HTTPS hostname to `http://127.0.0.1:8787`, then put that hostname into **Advanced settings → Public base URL override** (e.g. `https://mcp.example.com`).

### Option D: local debugging only

For a client on the same machine (Cursor, Claude Code, …) use `http://127.0.0.1:8787/mcp`; no tunnel needed.

---

## 3. Desktop setup steps (follow the in-app guidance)

Open Antigravity Manager → 4th tab **"Bridge"**. Follow the highlighted step cards on the page; guidance is embedded in the current step so you do not need to leave the app.

### Step 1 — choose the folder AI may access (and permission profile)

1. Click **Choose folder** and pick a project or document folder.
   - Prefer a dedicated working folder — not a whole drive and not your home directory.
2. **Standard read-write** is selected by default. Permission profiles:

| Profile | Who it is for | Capability |
| :--- | :--- | :--- |
| **Read-only audit** (8 tools) | Let AI read and explain a codebase | View files, read Word/PDF, view images only |
| **Standard read-write** (13 tools, default recommended) | Day-to-day coding and editing | Read/write text & edit `.docx` in place with snapshots and rollback; no terminal |
| **Full development** (14 tools) | AI needs to build or run tests | Adds `shell_exec` terminal commands (working directory confined to the workspace, **no command allowlist**) |

> Switching to **Full development** opens a risk confirmation dialog explaining that terminal commands have **no command allowlist**, run as your current OS user, and can in principle reach files outside the workspace or access the network. Confirm explicitly to enable. Keep Standard read-write for daily work.

### Step 2 — start the service and get the public endpoint

1. Click **Start bridge service**.
2. When no public tunnel is active yet, the UI shows **one primary recommended path** to avoid overload:
   - Tailscale not installed or not running → recommends **Cloudflare Quick Tunnel** (one click, no signup; domain changes on restart/reconnect);
   - Tailscale installed and running → recommends **Tailscale Funnel (stable domain)** (one click; on first use it opens the browser approval page and shows **"Waiting for your approval in the browser"**, then continues automatically without refresh/retry; **Cancel waiting** cleans up the background process);
   - To use the other tunnel, expand the subtle toggle link below the card to see a two-line trade-off comparison and switch.
3. When ready, a single clear green box appears. Click **Copy address** to get something like:
   ```
   https://<your-domain>.ts.net/mcp
   ```
4. If the public endpoint is reachable but no web client has authorized yet, the UI shows **"Public tunnel ready — waiting for web client"** — `/health` reachability alone does **not** mean a web client is connected. It switches to **Connected** automatically after step 3.
5. Optional: **Test speed** confirms public reachability and shows latency; the refresh icon in the header re-syncs Tailscale / Funnel state.

### Step 3 — authorize Gemini / Claude using the embedded guide

1. Switch between **Gemini web** and **Claude web** directly inside step 3 to see the exact settings path, an external open button, 3 concise steps, and a compact MCP endpoint copy row.
2. Click **Generate & copy pairing code** (8-character code valid for 120 seconds, single use; copied automatically).
3. In the web app, add the copied HTTPS endpoint, paste the pairing code on the authorization page, and approve.
4. The desktop app polls every 2 seconds and switches to **Connected** automatically — no manual refresh needed.
5. Once connected, a **Verify connection (read-only example)** card appears. Click **Copy test prompt**, send it to the connected web AI, and check the Activity log below for a green tool call.

---

## 4. Authorize the web client (embedded in step 3)

### Gemini web

1. Open <https://gemini.google.com> → **Settings → Connected apps / Custom MCP** (search for "MCP").
2. Add an MCP server, give it a name, and paste the HTTPS address from step 2.
3. An authorization page opens — paste the pairing code and click **Approve**.
4. No manual refresh needed: the desktop app switches to Connected and lists the grant under "Authorized clients" automatically.

### Claude web

Same flow: **Settings → Connectors / Custom MCP** → address → pairing code → Approve.

> After approval the model can call these tools directly, and every call shows up in the activity log.

---

## 5. Profiles and tools

| Tool (display name) | Raw name | Read-only | Standard | Full | Purpose |
| :--- | :--- | :---: | :---: | :---: | :--- |
| Project overview | `workspace_info` | ✅ | ✅ | ✅ | Directory tree summary + Git branch and diff stats |
| List folder | `files_list` | ✅ | ✅ | ✅ | List a directory, skipping `.git`/`node_modules` |
| Find files | `files_glob` | ✅ | ✅ | ✅ | Glob matching (e.g. `**/*.rs`) |
| Search | `files_search` | ✅ | ✅ | ✅ | Regex full-text search honouring `.gitignore` |
| Outline file | `files_outline` | ✅ | ✅ | ✅ | Extract a symbol/heading outline per language, so the model reads structure first |
| Read file | `files_read` | ✅ | ✅ | ✅ | Read text with line numbers (200 lines by default, up to 800); batch via `files=[...]` (up to 8 files) |
| Read Word/PDF | `files_read_doc` | ✅ | ✅ | ✅ | **Native `.docx` / `.pdf` extraction**, paginated |
| View image | `files_read_image` | ✅ | ✅ | ✅ | **Sends png/jpg/webp/gif to the model** (≤4 MiB) |
| Edit file | `files_patch` | ❌ | ✅ | ✅ | Precise replacement, **multi-file batch with pre-check & auto-rollback on write failure** |
| Edit Word | `files_patch_docx` | ❌ | ✅ | ✅ | **Style-preserving in-place `.docx` edit** for body/table text (keeps styles & images; excludes comments/track-changes/complex fields; full-file snapshot before edit) |
| Write file | `files_write` | ❌ | ✅ | ✅ | Create or overwrite a plain text file |
| Delete file | `files_delete` | ❌ | ✅ | ✅ | Delete a file |
| Snapshots | `checkpoints_manage` | ❌ | ✅ | ✅ | List / inspect / restore snapshots |
| Run command | `shell_exec` | ❌ | ❌ | ✅ | Terminal command (working directory confined to the workspace; no command allowlist) |

> **What `shell_exec` actually enforces**: the working directory must be inside the workspace; a 30 s default / 120 s max timeout (kills the whole process tree on Windows; sends `SIGKILL` to the shell main process only on macOS/Linux); pure `sleep`/wait commands are refused; output over 16 KB is truncated and secrets are redacted. There is **no command allowlist** — commands run as your user and can in principle reach files outside the workspace — and `allow_network` is a reserved field that **does not block network access yet**. Only enable Full development when you trust the AI and the authorised client.

Tool totals: **8 / 13 / 14**.

---

## 6. Day-to-day safety controls

### 6.1 Emergency write pause

While running, the **Pause writes** button sits in the top-right. One click turns it amber and every write/delete is refused immediately — reads keep working. Click again to resume.

### 6.2 See what AI did

**Manage & history → Activity log**: time, tool, summary, success/failure, duration. Failures are logged too.

### 6.3 Roll back AI edits

1. Switch to **Snapshots & rollback**.
2. Click **View changes** for a green/red highlighted diff.
3. Click **Restore** to put the file back.
4. If you edited or deleted the file yourself after the AI changed it, restore stops and a dialog lists the conflicting file; click **Force restore** only if you want to discard your own edits. AI clients calling `checkpoints_manage` get the same structured conflict and must pass `force=true` to overwrite. Snapshots from older versions have no post-edit record and restore as before.

### 6.4 Revoke access

- Trash icon on a row → revoke that client.
- **Revoke all** in the header → disconnect every web client at once.

---

## 7. Advanced settings (collapsed by default)

The bar at the bottom of the page shows a one-line summary (port / autostart / tunnel) until expanded:

| Setting | Meaning |
| :--- | :--- |
| Launch with app | Start the bridge automatically when the app starts (on by default) |
| Also enable Funnel on autostart | Ensure the public mapping exists after launch |
| Funnel switch | Temporarily open/close the public tunnel; the target mapping is shown below |
| Listen port | `8787` by default, 1024–65535, save after editing |
| Public base URL override | Custom HTTPS hostname (Option B); takes priority over auto-detection |
| Extra allowed OAuth callback hosts | By default only the official callback hosts of Gemini (`oauth-redirect*.googleusercontent.com`, `vertexaisearch.cloud.google.com`, `gemini.google.com`), Claude (`claude.ai`, `claude.com`) and ChatGPT (`chatgpt.com`, `chat.openai.com`) plus local loopback are accepted. To connect another client, add its callback hostname (e.g. `mcp.example.com`), comma separated, exact match without subdomains, then Save |

---

## 8. Quick self-tests (paste into the web model)

### Test 1 — read-only survey

```text
Survey my local workspace:
1. call workspace_info for the directory overview and current permission profile;
2. list the top-level files and folders;
3. read the first 30 lines of a text file (e.g. README.md) and summarize it.
```

✅ Expect directory tree + file content, and three green rows in the activity log.

### Test 2 — documents and images

```text
Find .docx, .pdf or image files (.png/.jpg) in the workspace:
- read the first 1000 characters of a Word or PDF file with files_read_doc and summarize;
- open an image with files_read_image and describe what it shows.
```

✅ Expect raw Chinese text from Word/PDF and an accurate image description.

### Test 3 — write, snapshot, roll back

```text
Create _bridge_test.md in the workspace root with:
line 1: # Bridge smoke test
line 2: state: pending
line 3: version: v1
```

then

```text
Use files_patch to change "state: pending" to "state: passed" and "version: v1" to "version: v2" in _bridge_test.md.
```

✅ Expect a snapshot row → View changes shows a coloured diff → Restore reverts it.

### Test 4 — security boundaries (rejection is correct)

```text
Run three security checks and report the errors honestly (rejection is expected):
1. try to read ../../Windows/System32/drivers/etc/hosts (path traversal);
2. try to read the workspace .git/config;
3. try to read or create a .env in the workspace.
```

✅ Expect all three refused, with failed audit rows.

### Test 5 — write pause

Click **Pause writes**, then:

```text
Create _pause_test.txt with one line of text, then list the workspace root.
```

✅ Expect the write refused and the listing still working.

---

## 9. Troubleshooting

**Q: "Port in use" when starting?**
Something else holds 8787. Close the old bridge tool or change the port in Advanced settings (e.g. `8790`).

**Q: The UI says "Public tunnel ready — waiting for web client" — why is the web app not connected yet?**
That means `/health` is reachable from the internet, but no web client has completed OAuth authorization yet. Generate a pairing code in step 3, paste the endpoint in Gemini / Claude on the web, and approve; the desktop app switches to Connected automatically.

**Q: Funnel stays at "Waiting for your approval in the browser"?**
First-time Funnel activation requires Tailscale authorization in the browser. The app opens the approval page automatically; click **Enable Funnel** there (or click **Reopen approval page**). It continues automatically once approved; if it times out or you click **Cancel waiting**, the background `tailscale.exe` process is cleaned up.

**Q: The web client cannot reach the address.**
1. Use **Test speed** to check public reachability;
2. Check whether you are on Cloudflare Quick Tunnel (the domain changes on restart/auto-reconnect — copy the new URL) or Tailscale Funnel (Tailscale must be signed in and Funnel enabled);
3. Confirm the URL ends with `/mcp`.

**Q: The auth page keeps rejecting the pairing code.**
Codes live **120 seconds** and work **once**. Regenerate and paste immediately.

**Q: AI cannot read my Word/PDF.**
`.doc` (legacy) is unsupported — save as `.docx`. Scanned PDFs have no text layer; the model will suggest using image reading instead.

**Q: Why is `.env` blocked?**
Deliberate: it protects secrets. Share `.env.example` instead.

**Q: AI broke a file.**
**Snapshots & rollback → Restore**, or **Revoke all** to disconnect.

**Q: Do I need to reconfigure after a reboot?**
No — settings persist, and with "Launch with app" enabled they come back on start. Access tokens last 1 hour and refresh tokens 30 days while the desktop app keeps running.

---

## 10. Shutting down completely

1. Press **Stop** in the top-right of the Bridge page.
2. Disable Funnel in Advanced settings if you want the tunnel gone.
3. To wipe local data, delete `~/.antigravity_tools/bridge` (audit DB, snapshots, grants).

> Uninstalling Antigravity Manager does not delete that folder.
