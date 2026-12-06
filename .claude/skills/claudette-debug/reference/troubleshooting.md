# Troubleshooting, port discovery and Windows

## Architecture

```
Terminal ──TCP:<port>──> debug server ──eval()──> webview JS context
                                                       |
Terminal <──TCP─────── debug server <──invoke── webview (debug_eval_result)
```

- Server: `src-tauri/src/commands/debug.rs`. It wraps the JS in an async IIFE, evals it in the `main` webview, and waits up to 10 s for the result.
- Port: `19432` by default, or `$CLAUDETTE_DEBUG_PORT`. Binds only to `127.0.0.1`.
- Input cap: 1 MB per request.
- The webview sets `window.__CLAUDETTE_INVOKE__` (`src/ui/src/services/tauri/debug.ts`) and `window.__CLAUDETTE_STORE__` (`src/ui/src/stores/useAppStore.ts`) only when `import.meta.env.DEV`.

## Port discovery

`make dev` (`scripts/dev.sh`) probes for a free Vite port (from 14253) and a free debug port (from 19432). It exports `CLAUDETTE_DEBUG_PORT` and writes `${TMPDIR:-/tmp}/claudette-dev/<pid>.json` with `{pid, debug_port, vite_port, cwd, branch, started_at, claudette_data_dir}`. The file is removed on exit (`trap cleanup EXIT INT TERM`). On macOS `$TMPDIR` is under `/var/folders/...`, not `/tmp`.

`debug-eval.sh` resolves the port in this order:

1. `$CLAUDETTE_DEBUG_PORT` (explicit override)
2. A live discovery file whose `cwd` is an ancestor of `$PWD` (the worktree you run from)
3. The single live instance, if exactly one is running
4. The default `19432`

If several instances are running and none matches `$PWD`, the script lists `{pid, port, branch, cwd}` and exits 2. Files whose pid is dead are deleted when read.

To force an instance: `CLAUDETTE_DEBUG_PORT=19433 ${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh '...'`.

## Symptoms and likely causes

- **`Command <name> not found`**: the running binary predates the command. Webview reload (Cmd+R) doesn't rebuild Rust. Stop `make dev` (Ctrl+C) and start it again.
- **`__CLAUDETTE_INVOKE__` / `__CLAUDETTE_STORE__` is undefined, or eval times out after 10 s**: you're probably hitting the wrong process, or the webview hasn't loaded yet. The eval wrapper needs `__CLAUDETTE_INVOKE__` to report back, so without it every eval times out.
- **`document.title` isn't "Claudette"**: you connected to another app's server on the same port range. Check which process owns the port, then set `CLAUDETTE_DEBUG_PORT`:
  ```bash
  lsof -nP -iTCP -sTCP:LISTEN | awk '$9 ~ /:194[0-9][0-9]/'
  CLAUDETTE_DEBUG_PORT=<port> ${CLAUDE_SKILL_DIR}/scripts/debug-eval.sh 'return document.title'
  ```
- **The discovery file points at the wrong instance, or none appears**: only `make dev` / `scripts/dev.sh` (or `dev.ps1`) writes discovery files. A plain `cargo tauri dev` doesn't, so the script falls back to 19432. To clear stale state, run `rm -f "${TMPDIR:-/tmp}"/claudette-dev/*.json`, or `make dev ARGS=--clean` (this wipes all dev state under that directory, including sandboxes).
- **A bundled plugin is missing on disk after a code change**: `BUNDLED_PLUGINS` (`src/plugin_runtime/seed.rs`) is embedded at compile time and seeded into `~/.claudette/plugins/` at startup. Restart `make dev`.
- **Store reads come back empty for an active chat**: you indexed a session-keyed map by workspace id. Use the resolveSession preamble in SKILL.md.

## Windows

The scripts run under Git Bash (MSYS/MINGW64). `debug-screenshot.sh` detects MSYS via `uname -s` and delegates to `debug-screenshot.ps1` (System.Drawing, captures all monitors).

The dev entry point is `scripts\dev.ps1` (it documents an optional `dev` PowerShell profile function). It writes the discovery file to `$env:TEMP\claudette-dev\<pid>.json`. Git Bash usually maps that to `/tmp/claudette-dev/`, so auto-discovery works; if it doesn't, set `CLAUDETTE_DEBUG_PORT`. `dev.ps1` runs `cargo run -p claudette-tauri --no-default-features --features $features`, where the default is `devtools,server,voice,alternative-backends` (override with `$env:CARGO_TAURI_FEATURES`; no `tauri/custom-protocol`). It forces Vite onto `127.0.0.1` instead of `::1`, which WebView2 needs to load the page. If you change that, the webview stays blank and evals time out.
