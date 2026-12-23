---
name: claudette-debug
description: Drive and inspect a running dev build of the Claudette desktop app (claudette-egui) through its localhost automation server. Read UI state, navigate views, type and click, read terminals, take screenshots and run end-to-end UAT.
when_to_use: Use when the user asks to inspect UI state, check what's on screen, take a screenshot of the app, or diagnose rendering/layout issues. Also use proactively after UI changes to verify them in the running app.
argument-hint: "[cmd] [params-json]"
allowed-tools: Bash Read Grep Glob
---

# Claudette Debug

The app has an opt-in automation server on `127.0.0.1` (`--debug-port <PORT>` or
`CLAUDETTE_EGUI_DEBUG_PORT`). It takes JSON lines with a fixed set of verbs; it
does not execute code. `make dev` (`scripts/dev.sh`) turns it on at a free port
and writes a discovery file that `debug.sh` reads.

## Quick start

```bash
${CLAUDE_SKILL_DIR}/scripts/debug.sh ping
${CLAUDE_SKILL_DIR}/scripts/debug.sh state
${CLAUDE_SKILL_DIR}/scripts/debug.sh list_workspaces
${CLAUDE_SKILL_DIR}/scripts/debug.sh select_workspace '{"workspace_id":"..."}'
${CLAUDE_SKILL_DIR}/scripts/debug.sh inject '{"key":"K","mods":["cmd"]}'
${CLAUDE_SKILL_DIR}/scripts/debug-screenshot.sh --output /path/out.png
```

Every verb and its parameters: [reference/commands.md](reference/commands.md).

## Rules

- The dev build must be running (`make dev`; on Windows `scripts\dev.ps1`). Do not
  launch the installed app: the server is off there, and it holds real data. If no
  dev instance is running, ask the user, or start one with `make dev ARGS=--new`.
- Without `--new` or `--clone`, `make dev` uses the real `~/.claudette` and
  database. Don't send chats, archive or restore there.
- Mutating commands reply after the change has been painted, so a screenshot taken
  after the reply is accurate. A fully covered window does not paint: send
  `window` first.
- `state.transcript_loaded` and `state.center_pane_ready` say when async content
  has arrived. Poll them instead of sleeping.
- There is no "agent idle" verb. To send prompts and wait on agents, use the
  `claudette` CLI (the `claudette` skill) against the same instance.

## Screenshots

`debug-screenshot.sh` captures the **whole screen**, other apps included
(`screencapture -x`; `grim`, `import` or `scrot` on Linux; PowerShell on
Windows). For the app alone on macOS, get its window id (CoreGraphics
`CGWindowListCopyWindowInfo` filtered by the app's PID) and run
`screencapture -o -x -l <window id> out.png`. Keep images out of git.

## Logs

The app logs to `CLAUDETTE_LOG_DIR` (set per sandbox by `--new` / `--clone`) and
to the `make dev` terminal.

## Seeding factories for UI checks (no model calls)

Creating a factory from the UI or CLI sends the lead its brief, which runs a real model. To look at
the factory surfaces instead, seed the dev instance with the debug-only example:

```bash
make dev ARGS=--new        # leave it running
git init -q -b main /tmp/seed-shop && git -C /tmp/seed-shop -c user.name=seed \
  -c user.email=seed@example.invalid commit -q --no-gpg-sign --allow-empty -m init
${CLAUDE_SKILL_DIR}/scripts/debug.sh seed_factories '{"repo_path":"/tmp/seed-shop"}'
${CLAUDE_SKILL_DIR}/scripts/debug.sh open_portfolio
```

- It writes an active factory with tasks in every stage and runs in every status, plus a completed
  and an archived one, through the core functions.
- Seeded workspaces have no worktree, so a send into one fails with "Workspace has no worktree"
  before anything starts. Check for that log line rather than trusting it. `factory run spawn` on a
  seeded task, or a new factory in the seed repository, does make a worktree and run a real model.
- The supervisor fails the running and needs-attention runs within 30 s (no live session) and the
  queued one after 5 minutes. `cargo run -p claudette --example factory_seed -- rearm <db>` puts
  them back; `-- hold <db>` holds the lead's wakes.
