---
applyTo: "**/*.rs"
---

Rust code uses edition 2024, default rustfmt, and clippy with warnings denied in CI. Prefer clear ownership, explicit error handling, and small focused modules over large multi-purpose functions.

Keep crate boundaries intact. Business logic belongs in the `claudette` crate under `src/`. The desktop app (`src-egui/`) calls core services from `backend/`; its views draw state and send commands. Do not put logic in the app that the CLI, the server or mobile also needs.

Model types belong in `src/model/`, should be IO-free, and should derive `Serialize`. Database code should open fresh rusqlite connections per command because `Connection` is not `Send`.

For migrations, create a new timestamped SQL file and add a `Migration` entry. Do not modify released migration SQL. Prefer additive, forward-only migrations and include `IF NOT EXISTS` where appropriate.

For process, git, terminal, MCP, plugin, workspace, and agent changes, preserve current lifecycle semantics unless the task explicitly changes them: cancellation, cleanup, event ordering, worktree branch state, persisted session state, and streaming message chronology are regression-sensitive.

When adding backend behavior, add focused tests close to the changed module. Use `tempfile::tempdir()` for git repos and transient DBs. Use `#[tokio::test]` for async behavior.

Avoid expanding god files. If adding a separate concern to `src/agent/codex_app_server.rs`, `src/agent/acp/mod.rs`, `src/factory/review_rounds.rs`, `src/factory/review_loop.rs`, `src/db/checkpoint.rs`, `src/db/factory/ops.rs`, `src/plugin.rs`, `src-egui/src/state.rs`, `src-egui/src/views/chat/transcript.rs`, `src-egui/src/views/factory/drawer.rs`, `src-egui/src/views/factory/overview.rs`, `src-egui/src/editor/view.rs`, `src-egui/src/backend/agent_runtime.rs`, `src-egui/src/backend/factory/live/orchestrator.rs`, `src-egui/src/debug_server.rs`, `src-server/src/handler.rs`, `src-cli/src/commands/factory.rs`, extract a helper module or domain file and keep the entry point as orchestration.

Gate OS-specific code with `#[cfg(windows)]`, `#[cfg(unix)]`, `#[cfg(target_os = "macos")]`, or matching negative cfgs. Do not assume Unix paths or shells in cross-platform code. Never spawn a subprocess with a raw `std::process::Command::new` / `tokio::process::Command::new` — on Windows that flashes a blank `cmd.exe` console window in release builds. Use the `claudette::process` helper or `CommandWindowExt::no_console_window()`; use `.new_console_window()` only for a terminal the user intentionally opens. CI's clippy `disallowed-methods` check never compiles `cfg(windows)` code on PRs, so flag raw spawns there in review.

Most operations are reachable from three entry points: the GUI (`src-egui/src/backend/`), the CLI's IPC dispatch (`src-egui/src/os/ipc*.rs`), and the remote host (`src-egui/src/backend/remote/`, `src-server/`). When one changes, check the others still produce the same side effects (events, tray rebuilds, notifications); shared side effects belong in the `claudette` crate. Operations shared across entry points live in `src/ops/` (`(db, hooks, params) -> Result<_, OpsError>`, UI side effects behind the `OpsHooks` trait); extend that pattern instead of duplicating logic in the backend, the IPC server and `src-server/`. Changed serialized types must keep reading data written by the previous release (`#[serde(default)]` / `#[serde(alias)]`).
