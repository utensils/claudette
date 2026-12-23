# Claudette

Cross-platform desktop orchestrator for parallel Claude Code agents: a native Rust (`eframe`/`egui`) app, SQLite, git worktrees, PTYs, a Lua plugin runtime, a local CLI over IPC, and a WSS remote server. Ships to macOS, Linux, and Windows; users upgrade in place with their existing data.

## About these instruction files

`AGENTS.md` files are the source of truth for agent instructions. This root file holds what applies everywhere; nested files hold what applies to one area and load when you work there:

- `src-egui/AGENTS.md` — the desktop app (build, size cap, visual rules, notifications, voice, sidecars, packaging, privacy)
- `kit/AGENTS.md` — the document block kit (the desktop's only web code)
- `src/migrations/AGENTS.md` — schema migrations
- `src/plugin_runtime/AGENTS.md` — Lua plugin system
- `scripts/AGENTS.md` — dev launcher and platform tooling

Each has a sibling `CLAUDE.md` containing only `@AGENTS.md`, so Claude Code loads the same text. Edit the `AGENTS.md` files, never the `CLAUDE.md` stubs. Keep this root file under 32 KiB (Codex's default `project_doc_max_bytes`); move area-specific detail into a nested file instead.

Workflows (open a PR, review, implement an issue, lead a multi-agent effort, drive or debug the app) live as skills in `.claude/skills/<name>/SKILL.md`, in the open Agent Skills format. Claude Code loads them as `/name`; other agents can read the same file as a playbook. Keep procedures there, not here.

Copilot reads `.github/copilot-instructions.md` and `.github/instructions/*.instructions.md`. When you change a rule, command, or god-file list here, update the matching statement there too, or Copilot's PR reviews will enforce stale rules.

## Commands

The `Makefile` is the entry point and mirrors CI; `make` lists every target. In the Nix devshell commands run as-is; otherwise they run through `mise exec` when mise is installed. On Windows without `make`, run the commands the `Makefile` shows. Building the app needs Zig 0.15.2 (for `libghostty-vt`).

```bash
make setup                  # toolchain (mise) + Rust and block kit deps
make dev                    # run the app via scripts/dev.sh (ARGS=--new|--clone|--clean); Windows: scripts\dev.ps1
make check                  # fmt-check + lint + typecheck + test: CI's PR checks minus platform jobs
make fmt                    # cargo fmt
make lint                   # lint-rust (core crates) + lint-egui (app and voice worker), clippy -D warnings
make typecheck              # the block kit (tsc); vitest does not type-check
make test                   # test-rust (core crates, CI's Test job) + test-egui + test-kit
make test-rust T=<filter>   # e.g. T=migrations, or T='diff::tests::test_validate_file_path_rejects_traversal -- --exact'
make test-egui T=<filter>   # the app and its voice worker
make test-kit T=<path>      # one block kit test file or pattern
make check-egui             # clippy + tests for claudette-egui alone
make build                  # shipping build of the app (--profile release-egui)
make package                # macOS: Claudette.app + .dmg; package-linux (.deb), package-windows (setup.exe)
```

One integration test file: `cargo test -p claudette --test grants_enforcement`. CI sets `RUSTFLAGS=-Dwarnings`; the make targets pass `-D warnings` to clippy instead, so local builds keep their cache.

## Before you commit

Run what applies to what you touched:

- **Rust (core, server, CLI):** `make fmt lint-rust`, then `make test-rust T=<filter>` for what you changed.
- **`src-egui/`:** `make fmt lint-egui`, then `make test-egui` (`src-egui/AGENTS.md`).
- **`kit/`:** `make typecheck test-kit kit`.
- **Everything CI checks on a PR, minus the platform jobs:** `make check`.
- **User-visible change:** a docs update in the same PR (see Documentation discipline).
- **Lockfiles:** CI runs `bun install --frozen-lockfile`; don't change a `bun.lock` unless you meant to.

## Never do

- Edit, rename, or delete a released migration (`src/migrations/AGENTS.md`).
- Spawn a subprocess with a raw `Command::new` (Windows specifics).
- Trigger a macOS permission prompt at app launch (macOS privacy-prompt contract).
- Fix a failing check by deleting tests, weakening assertions, broadening types, or removing UI controls, settings, or translation keys (Regression discipline).
- Put logic the CLI or a remote client also needs in the app's views or backend (Architecture).
- Regenerate `src-egui/src/contract_fixtures/` from the app's current output.
- Use npm, or hard-code colors instead of theme tokens (`assets/ui/theme.css`).
- Read or write `PRAGMA user_version`.

## Architecture

Five crates in one Cargo workspace:

| Crate | Path | Role |
|---|---|---|
| `claudette` | `src/` | Core library: models, db, git, diff, agents, transport. No UI deps. |
| `claudette-egui` | `src-egui/` | The desktop app, shipped as Claudette (`claudette-app`). Native `eframe`/`egui`; calls the core directly. |
| `claudette-server` | `src-server/` | WSS remote server (TLS, pairing). Runs standalone or in-process for "Share this machine". |
| `claudette-cli` | `src-cli/` | `claudette` CLI; drives the running GUI over a local IPC socket. |
| `claudette-mobile` | `src-mobile/` | iOS/Android remote-control client (Tauri 2, React UI in `src/ui-mobile/`); pairs with a desktop or server. |

Outside Cargo: `kit/` is the block kit for agent documents, `assets/ui/` holds the locales, theme and glyphs, and `site/` is the docs site.

- **Logic lives in the `claudette` crate.** The app's views draw state and send commands; its `backend/` calls the core. Data types go in `src/model/`, stay IO-free, and derive `Serialize`.
- **Three entry points, one core.** Most operations are reachable from the GUI (`src-egui/src/views/` and `backend/`), the CLI (`src-egui/src/os/ipc*.rs`), and paired remote clients (`src-egui/src/backend/remote/`, `src-server/`). When you change one, check the others still do the same things around the core call (events, tray rebuilds, notifications). Move shared side effects into the core rather than copying them.
- **Shared ops:** `src/ops/` holds operations that more than one entry point calls (workspace lifecycle and sleep so far), shaped `(db, hooks, params) -> Result<_, OpsError>`. UI side effects go through the `OpsHooks` trait (the app's impl is in `src-egui/src/backend/lifecycle.rs`). Extend this pattern when an operation needs to reach another entry point, rather than duplicating it in the backend, the IPC server, and `src-server/`.
- **State:** UI state is `AppState` (`src-egui/src/state.rs`) plus focused `*_state.rs` modules. Work runs on the backend's Tokio runtime, which takes `Command`s and answers with `Event`s. Persisted layout is the `view:state` and `window:main` settings; don't persist other transient UI state.
- **SQLite:** `rusqlite::Connection` is not `Send`. Open a fresh connection per operation with `Database::open(&db_path)`, off the UI thread.
- **Agent backends** dispatch on `AgentBackendConfig::effective_harness` in `src/agent_backend.rs`, not on `AgentBackendKind`. `kind` only declares which harness is valid.
- **The CLI** is `src-cli/` (clap) talking to `src-egui/src/os/ipc.rs`. It needs the GUI running. Prefer it over poking the SQLite DB directly. (`src-egui/src/backend/settings/system/cli.rs` only installs the bundled binary onto `PATH`.)
- **Shell environment:** `src/env.rs` captures the user's interactive shell env at launch. Every spawn site applies `crate::env::enriched_env().apply(&mut cmd)` (`apply_std` for a `std` command); env-provider plugins (direnv, mise, dotenv, nix-devshell) layer on top. The captured env is full of secrets, so never log it whole.

## Regression discipline

Regressions are the main risk, ahead of style. Before changing behavior, identify the current contract and don't remove, rename, or silently reinterpret any of these unless the task explicitly asks for it:

- persisted DB fields
- CLI IPC, factory and remote RPC methods, and forwarded events (`src-egui/src/contract_fixtures/`)
- CLI output
- plugin manifests
- settings keys
- localized strings
- terminal and session semantics
- worktree behavior
- visible UI workflows

Users upgrade in place, so new code must read data written by the previous release (`#[serde(default)]` / `#[serde(alias)]` on changed fields). The CLI, a paired server, and the mobile app may each be a version apart from the desktop. The in-place updater, bundle id (`com.claudette.app`), data dir, and packaged file names are contracts with every existing install.

An intentional behavior change is called out in the PR summary and pinned by tests. An incidental one is reverted to keep compatibility. Never fix a type, lint, or test failure by deleting tests, removing controls, dropping state fields, weakening assertions, or broadening types; fix the mismatch.

For a bug, confirm it first: read the code path, reproduce it, or check `git log` / `git blame` for why the code is that way. Then prove it with the narrowest test that fails before the fix. If a test is impractical, the PR carries a concrete UAT checklist.

## God files — keep diffs surgical

These files are already too large. Don't make them the default home for new behavior. Extract a focused module or child view near the owning feature and wire it in. If the right home doesn't exist yet, create it in its own commit first.

- **`src/`:** `agent/codex_app_server.rs`, `agent/acp/mod.rs`, `factory/review_rounds.rs`, `factory/review_loop.rs`, `db/checkpoint.rs`, `db/factory/ops.rs`, `plugin.rs`
- **`src-egui/src/`:** `state.rs`, `views/chat/transcript.rs`, `views/factory/drawer.rs`, `views/factory/overview.rs`, `editor/view.rs`, `backend/agent_runtime.rs`, `backend/factory/live/orchestrator.rs`, `debug_server.rs`
- **`src-server/src/`:** `handler.rs`
- **`src-cli/src/`:** `commands/factory.rs`
- **Anything else** past roughly 1,500 lines of non-test code counts too, listed or not.

## Windows specifics

- **No raw `Command::new`.** A Windows GUI process has no console, so a child spawned without `CREATE_NO_WINDOW` flashes a blank `cmd.exe` window. It only shows in release builds, never in dev.
  - Build commands with the `claudette::process` helpers, or call `.no_console_window()` (`CommandWindowExt`) before `.spawn()` / `.output()` / `.status()`.
  - Use `.new_console_window()` only for a terminal the user deliberately opens (cmd, pwsh, wt).
  - `clippy.toml` bans raw `Command::new` in the crates CI lints; `claudette-mobile` and `cfg` branches CI never compiles (Windows) need a look by hand.
- Gate OS-specific code with `#[cfg(windows)]` / `#[cfg(not(windows))]` and friends. Don't assume Unix paths or shells.
- There is no Windows build on PRs (only nightly and release), so `cfg(windows)` code goes unchecked until after merge. Say in the PR how you verified it. For cross-compiling and Windows VMs, see `scripts/AGENTS.md`.

## macOS privacy-prompt contract

macOS attributes a permission (TCC) prompt to whatever triggered it, so an unprompted one at launch looks like spyware. Never touch CoreAudio, Speech.framework, or the microphone at app launch.

- **Voice status** uses the prompt-safe `SpeechEngine::availability()`. The prompting `prepare()` runs only when the user clicks the mic (`engine::begin`, `src-egui/src/backend/voice/`) or **Set up permissions** in Settings > Plugins (`engine::set_up`).
- **No prewarm:** there is no startup prewarm and no cpal device enumeration at launch.
- **mDNS exception:** mDNS discovery starts at launch on purpose, to keep the Nearby list populated. Changing that changes when the Local Network prompt appears, so it needs a deliberate replacement UX.

## Documentation discipline

Update the user-facing docs in the same PR as the feature change. That covers any user-visible change: settings, commands, CLI flags, keyboard shortcuts, environment variables, file locations, plugin manifests, and notification triggers. The docs site is `site/src/content/docs/` (Astro Starlight).

- **Feature pages:** `features/<topic>.mdx` covers one feature. A new feature gets a new page, registered in the sidebar in `site/astro.config.mjs`. A new setting on an existing feature updates its page.
- **Settings table:** `features/settings.mdx` has a row for every Settings panel control, under its `## <Section>` table.

If a change is intentionally undocumented (a debug-only flag, an internal env var), say so in the PR description. CI does not check this.

## Testing patterns

- **Rust:** tests build throwaway git repos with `tempfile::tempdir()` instead of using fixtures or test databases. Async tests use `#[tokio::test]`. Test modules go at the bottom of the file in `#[cfg(test)] mod tests`.
- **App tests** use `egui::Context::default()`, need no display, and touch no TCC-gated API (`src-egui/AGENTS.md`).
- **Block kit:** vitest (`kit/AGENTS.md`).

## Commits and pull requests

- **Conventional commits:** types are listed in `.commitlintrc.yml`; the header is at most 100 characters.
- **Pick the type by who notices the change.** `feat`, `fix` and `perf` reach the user-facing changelog via release-please. Contributor-facing work is `chore`, `refactor`, `test`, `ci`, or `docs`.
- **Merging:** `main` allows squash or rebase merges. With squash, the PR title (checked by `PR title`) becomes the commit. With rebase, every branch commit lands and feeds the changelog.
- **Opening a PR:** a maintainer-approved issue comes first. Follow `.github/PULL_REQUEST_TEMPLATE.md`: `Closes #N`, Summary, Screenshots for UI changes, UAT Plan, Checklist.
- **Review:** one approving review is needed, including a code owner. Approvals are dismissed on push, so batch fixes into one push. Copilot reviews every push, drafts included.

## CI

`.github/workflows/ci.yml` runs on PRs and on pushes to `main`:

- **Rust:** `Format`, `Lint` (core crates), `Test` (core crates, `cargo llvm-cov`, coverage informational), `Desktop egui` (macOS + Linux: clippy and tests for the app and voice worker; macOS builds the release binary and reports its size in the job summary; Linux builds the `.deb`), `Mobile (macOS)`
- **Web:** `Block Kit` (typecheck, build, tests)
- **Repo guards:** `Migration guard`, `Cargo Version Sync`, `Updater Manifest`

Only `Format` and `Test` are required, and the check is not strict (a PR need not be up to date with `main`). Treat every red check as blocking anyway.

A PR that changes only `site/**` skips every job above except `Migration guard`; the docs site is built by `deploy-site.yml` instead. The `Detect changes` job decides this, and the app jobs are gated with job-level `if:` (not workflow `paths`) so skipped required checks still report as passing. If you add a CI job that exercises the app, give it the same `needs: changes` and `if:` as the others. Pushes to `main` always run everything.

**Not covered by CI** — run these yourself, or say in the PR why you couldn't:

- Windows builds (and so all `cfg(windows)` code)
- the macOS packaging script tests (`make test-scripts`)
- iOS and Android targets, and the mobile web UI in `src/ui-mobile/`
- docs updates

Nightly builds every platform from each push to `main` and stamps every crate's version. Releases go through release-please (`.github/workflows/release-please.yml`).

## Working in parallel worktrees

- Each worktree has its own `target/` and `kit/node_modules`, both gitignored. `make setup` installs them in a fresh one; its first Cargo build is slow and CPU-heavy.
- `git stash` is shared across worktrees. Never use bare `git stash` or `git stash pop`; commit work in progress instead.
- Launch the app only via `make dev` (`./scripts/dev.sh`), which probes for free ports. Stop only processes you started, by PID, since other worktrees run processes with the same names.

## Dependencies

- Add dependencies conservatively. Keep the shipping binary lean (sizes are reported in CI) and cold start to interactive UI under 2 s. Prefer well-maintained crates with few transitive dependencies.
- Use `bun` for web code (`kit/`, `site/`, `src/ui-mobile/`), never npm.

## Code style

- Rust edition 2024, default `rustfmt`, default `clippy` plus `clippy.toml`.
- TypeScript (kit, mobile, site) is strict mode, with no `any`.
