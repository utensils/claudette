---
name: claudette-debug
description: Debug the running Claudette Tauri app by executing JavaScript in the webview and reading results back. Inspect Zustand store state, trace state changes, monitor sessions long-term, run end-to-end UAT, and diagnose UI bugs in real-time. Only works in dev builds.
when_to_use: Use when the user asks to inspect UI state, debug the webview, check what's on screen, monitor agent activity, take a screenshot of the app, or diagnose rendering/layout issues. Also use proactively after UI changes to verify they render correctly in the running app.
argument-hint: "[action] [args...]"
allowed-tools: Bash Read Grep Glob
---

# Claudette Debug

Execute JavaScript inside the running Claudette Tauri webview via a TCP debug server on `127.0.0.1`. Dev builds only (`#[cfg(debug_assertions)]` in `src-tauri/src/commands/debug.rs`).

The server listens on port **19432 by default**. `make dev` (`scripts/dev.sh`) picks a free port per instance and writes a discovery file, so several dev instances can run side by side. `debug-eval.sh` finds the right instance automatically; see [reference/troubleshooting.md](reference/troubleshooting.md) for how.

## Quick Start

```bash
/claudette-debug status                   # One-shot status of the active chat session
/claudette-debug discover actions         # List all store functions with parameter names
/claudette-debug discover state           # List all state slices with types and values
/claudette-debug send "read README.md"    # Send a chat message to the active session
/claudette-debug wait                     # Block until agent goes idle (run_in_background)
/claudette-debug screenshot               # Capture screen, return image path for Read tool
/claudette-debug state                    # Contextual store overview
/claudette-debug eval 'return 1+1'        # Execute arbitrary JS
/claudette-debug monitor start            # Start background session monitor
```

## Prerequisites

- The dev build is running via `make dev` (`scripts/dev.sh`; on Windows `scripts\dev.ps1`). The debug TCP server starts automatically.
- `python3` in PATH (used by the eval helper).

**Never launch the installed app** (`open -a Claudette`, `osascript ... activate`, `/Applications/Claudette.app`, or the MSI/NSIS install on Windows). Release builds have no debug server, so eval calls fail or hit the wrong process. If the dev build isn't running, ask the user to start `make dev`; don't start it yourself.

## Scripts

All scripts live in `${CLAUDE_SKILL_DIR}/scripts/`. Always reference them by that path.

| Script | Purpose |
|--------|---------|
| `scripts/debug-eval.sh` | Single-shot JS eval via TCP (arg or stdin) |
| `scripts/debug-monitor.sh` | Long-running session monitor, logs changes only |
| `scripts/debug-wait.sh` | Poll until the agent is idle, print summary JSON |
| `scripts/debug-screenshot.sh` | Cross-platform full-screen capture (`.ps1` on Windows) |

## How to Execute JS

Eval'd JS runs in an async IIFE (10 s timeout, 1 MB input cap) and must `return` a value:

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh 'return document.title'   # expect "Claudette"
```

For multiline JS, use a heredoc:

```bash
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh <<'JS'
const s = window.__CLAUDETTE_STORE__.getState();
return s.workspaces.map(w => w.name);
JS
```

## Available Globals (dev mode only)

| Global | Type | Description |
|--------|------|-------------|
| `window.__CLAUDETTE_STORE__` | Zustand store | `.getState()` to read, `.subscribe()` to watch |
| `window.__CLAUDETTE_INVOKE__` | Tauri `invoke` | Call any registered Tauri command (snake_case name, camelCase args) |
| `window.__CLAUDETTE_CHAT_DEBUG__` | `boolean` | Set `false` to silence `[chat-debug]` console logging (on by default) |

`window.__TAURI__` is **not** available (`withGlobalTauri` is off).

## Chat state is keyed by session, not workspace

A workspace has one or more chat sessions (tabs). All chat and toolbar maps are keyed by **chat session id**: `chatMessages`, `streamingContent`, `streamingThinking`, `toolActivities`, `completedTurns`, `showThinkingBlocks`, `agentQuestions`, `planApprovals`, `agentApprovals`, `queuedMessages`, `checkpoints`, `planMode`, `fastMode`, `thinkingEnabled`, `effortLevel`, `selectedModel`, `permissionLevel`. Workspace-keyed maps include `workspaces`, `terminalTabs`, `unreadCompletions`, `promptStartTime` and the diff/file-tree `*ByWorkspace` maps.

Start every chat-related eval with this **resolveSession** preamble (the same one the actions, recipes and scripts use):

```js
const s = window.__CLAUDETTE_STORE__.getState();
const wsId = s.selectedWorkspaceId;
const sid = wsId
  ? (s.selectedSessionIdByWorkspaceId?.[wsId] ?? s.sessionsByWorkspace?.[wsId]?.[0]?.id)
  : null;
const session = wsId ? (s.sessionsByWorkspace?.[wsId] || []).find(x => x.id === sid) : null;
const ws = s.workspaces.find(w => w.id === wsId);
```

Both `ws.agent_status` and `session.agent_status` exist. Treat the session as running when `session.agent_status === 'Running'`, or streaming/thinking text or live tool activities are present for `sid`.

## Actions

`/claudette-debug [action] [args...]`. The full JS for each action is in [reference/actions.md](reference/actions.md).

| Action | What it does |
|--------|--------------|
| `discover actions` | List every store function with its parameter names (live, always current) |
| `discover state` | List every non-function store key with type, size and a preview |
| `discover commands` | See [reference/tauri-commands.md](reference/tauri-commands.md) |
| `status` | One-shot JSON for the active session: status, counts, scroll gap, pending prompts, toolbar flags |
| `send "msg"` | Mark the turn as starting in the store, then `invoke('send_chat_message', …)` |
| `wait` | `scripts/debug-wait.sh` (**run_in_background**) |
| `screenshot` | `scripts/debug-screenshot.sh [--output PATH]`, then Read the printed path |
| `state` / `state <key>` | Text overview, or dump one store key |
| `eval <js>` | Arbitrary JS |
| `monitor start` / `monitor read` | `scripts/debug-monitor.sh` (**run_in_background**) / `tail -50 /tmp/claudette-debug/monitor.log` |
| `watch <key>` / `unwatch` | Log changes to one store key in the webview console |
| `trace <action>` / `untrace` | Monkey-patch a store action to log its calls |
| `hotkeys on` / `hotkeys off` | Lock hotkey badges visible for layout inspection |
| `snapshot` | Dump all non-function store state |
| `maximize`, `resize-info` | Window inspection; see [reference/window.md](reference/window.md) |

### `wait`

```bash
# MUST use run_in_background: true
${CLAUDE_SKILL_DIR}/scripts/debug-wait.sh [--timeout 600] [--interval 2] [--workspace WORKSPACE_ID]
```

Waits on the selected (or first) chat session of the workspace. Exit 0 when idle, 1 on timeout or error. Prints `{ running: false, agentStatus, messageCount, completedTurns, lastTurnTools, lastToolSummary, durationSeconds }`.

### `monitor start`

```bash
# MUST use run_in_background: true
${CLAUDE_SKILL_DIR}/scripts/debug-monitor.sh [--expr 'JS'] [--interval 1] [--max 3600] [--logfile PATH]
```

Default output keys: `toolCount`, `completedTurns`, `agentStatus`, `scrollGap`, `messageCount`, `lastToolSummary`, `inputJsonValid`, `streaming`, `thinking`, `thinkingEnabled`, `showThinking`, `effortLevel`. Default log: `/tmp/claudette-debug/monitor.log`.

### `screenshot`

macOS uses `screencapture -x`. Linux uses `grim` on Wayland, or `import -window root` / `scrot` on X11. Windows (Git Bash) runs `debug-screenshot.ps1` with System.Drawing. The script prints the image path; open it with the Read tool.

## Seeding factories for UI checks (no model calls)

Creating a factory from the UI or CLI sends the lead its brief, which runs a real model. To look at
the factory surfaces instead, seed the dev instance's database with the debug-only example:

```bash
make dev ARGS=--new        # prints CLAUDETTE_DATA_DIR; leave it running
SB=${TMPDIR:-/tmp}/claudette-dev/new-<pid>
git init -q -b main "$SB/seed-shop" && git -C "$SB/seed-shop" -c user.name=seed \
  -c user.email=seed@example.invalid commit -q --no-gpg-sign --allow-empty -m init
cargo run -p claudette --example factory_seed -- seed  "$SB/data/claudette.db" "$SB/seed-shop"
${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh 'setTimeout(()=>location.reload(),50); return 1'
```

- It writes an active factory (lead, six workers, 14 tasks in every stage, runs in every status on
  three backends, a review group with a merge and a fallback, an approval waiting and a change
  request, usage rows) plus a completed and an archived factory, through the core functions.
- Every seeded workspace has no worktree, so any send into it (including the lead wake that
  Approve and Request changes trigger) fails with "Workspace has no worktree" before anything
  starts. Check for that log line rather than trusting it. This covers seeded workspaces only:
  `factory run spawn` on a seeded task, or creating a factory in the seed repository, makes a real
  worktree and sends a brief to a real model.
- The reload matters: the running app learns about factories another process wrote when the UI
  lists factories (on load and reload), on any send into one of their sessions, or within about
  2 minutes from the supervisor's refresh. Until then its hooks skip those sessions.
- The supervisor fails the running and needs-attention runs within 30 s (no live session) and the
  queued one after 5 minutes. `cargo run -p claudette --example factory_seed -- rearm <db>` puts
  them back; look straight after. `-- hold <db>` holds the lead's wakes, as an owner Stop in the
  lead tab does.
- It refuses any database outside `${TMPDIR:-/tmp}/claudette-dev/`, and does not exist in a
  release build (`#[cfg(debug_assertions)]` on `claudette::factory::dev_seed`).
- Editing files under `src/` (the UI included) while `make dev` runs rebuilds and restarts the app.
- `debug-screenshot.sh` captures the **whole screen**, other apps included. For the app alone, get
  its window id (CoreGraphics `CGWindowListCopyWindowInfo` filtered by the app's PID) and run
  `screencapture -o -x -l <window id> out.png`; keep the images out of git.

## Reference files

- **[reference/actions.md](reference/actions.md)**: read when you run any action above. It has the full JS for each one.
- **[reference/recipes.md](reference/recipes.md)**: read when verifying a turn in UAT (tool summaries, doubled content, scroll position, post-turn checks).
- **[reference/tauri-commands.md](reference/tauri-commands.md)**: read before calling `__CLAUDETTE_INVOKE__`. It has command names, camelCase params and return shapes.
- **[reference/store-actions.md](reference/store-actions.md)**: read when calling store actions directly. It covers keying and multi-parameter signatures that `discover actions` doesn't explain.
- **[reference/window.md](reference/window.md)**: read for window size, maximize or resize-flash debugging.
- **[reference/troubleshooting.md](reference/troubleshooting.md)**: read when eval fails, hits the wrong instance, or you're on Windows. It covers port discovery, multiple instances, stale discovery files and `Command not found`.
