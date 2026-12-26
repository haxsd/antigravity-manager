# Remote Bridge Guide — let Gemini / Claude on the web reach your PC

> Applies to Antigravity Manager **v1.1.0** and later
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

Gemini / Claude run on the public internet, so a **local service must be published over HTTPS**. Pick one:

### Option A (recommended, free): Tailscale Funnel

1. Download and install Tailscale from <https://tailscale.com/download>.
2. Sign in (a Google account works) and leave it running in the tray.
3. The first time you enable Funnel, Tailscale opens a one-time activation link in your browser — click **Enable Funnel**. The Bridge page also offers an "Open Funnel activation link" button.
4. You end up with a stable domain such as `https://<machine>.<tailnet>.ts.net`.

> The free Tailscale plan is enough: Funnel allows one public port, which is exactly what the bridge needs.

### Option B: your own domain / reverse proxy

If you already run Cloudflare Tunnel, Nginx, Caddy or FRP, reverse-proxy an HTTPS hostname to `http://127.0.0.1:8787`, then put that hostname into **Advanced settings → Public base URL override** (e.g. `https://mcp.example.com`).

### Option C: local debugging only

For a client on the same machine (Cursor, Claude Code, …) use `http://127.0.0.1:8787/mcp`; no tunnel needed.

---

## 3. Three steps in the desktop app

Open Antigravity Manager → 4th tab **"Bridge"**.

### Step 1 — choose the folder AI may access

1. Click **Choose folder** and pick a project or document folder.
   - Prefer a dedicated working folder — not a whole drive and not your home directory.
2. Pick a permission profile:

| Profile | Who it is for | Capability |
| :--- | :--- | :--- |
| **Read-only audit** (8 tools) | Let AI read and explain a codebase | View files, read Word/PDF, view images only |
| **Standard read-write** (13 tools, recommended) | Day-to-day coding and editing | Read/write text & edit `.docx` in place with snapshots and rollback; no terminal |
| **Full development** (14 tools) | AI needs to build or run tests | Adds terminal commands (working directory confined to the workspace, **no command allowlist** — see the note below) |

> When unsure, use **Standard** — it covers ~95% of real work.

### Step 2 — start the service and get the endpoint

1. Click **Start bridge service**.
2. If it asks for a public tunnel:
   - Tailscale installed → **Enable public tunnel (Tailscale Funnel)**;
   - Not installed → **Download Tailscale**, then come back and try again.
3. When ready, a green address box appears. Click **Copy address** to get something like:
   ```
   https://<your-domain>.ts.net/mcp
   ```
4. Optional: **Test speed** confirms public reachability and shows latency.

### Step 3 — generate a one-time pairing code

1. Click **Generate & copy pairing code** (it lands in your clipboard).
2. An 8-character code such as `7K3M-9QXA` appears with a 120-second countdown bar.
3. Authorize the web client immediately; regenerate if it expires.

---

## 4. Authorize the web client

### Gemini web

1. Open <https://gemini.google.com> → **Settings → Connected apps / Custom MCP** (search for "MCP").
2. Add an MCP server, give it a name, and paste the HTTPS address from step 2.
3. An authorization page opens — paste the pairing code and click **Approve**.
4. Back in the desktop app, "Authorized clients" shows the new entry.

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

**Q: The web client cannot reach the address.**
1. Use **Test speed** to check public reachability;
2. Confirm Tailscale is signed in and Funnel is Enabled;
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
