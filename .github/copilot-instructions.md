# Claudette Repository Instructions

Claudette is a cross-platform desktop orchestrator for parallel Claude Code agents. It uses a Tauri 2 Rust backend, a React/TypeScript frontend, SQLite via rusqlite, Tokio process management, git worktrees, xterm.js terminals, Lua plugins, and a local CLI that talks to the running GUI over IPC.

Follow the existing architecture. Core behavior belongs in the `claudette` crate under `src/`. `src-tauri/src/commands/` should stay thin Tauri wrappers. Shared data types belong in `src/model/` and must derive `Serialize`. Frontend state lives in Zustand slices under `src/ui/src/stores/slices/`, not ad hoc globals.

Treat regressions as the main risk. Before changing behavior, identify the current contract: persisted DB fields, Tauri command payloads, CLI output, plugin manifests, settings keys, localized strings, terminal/session semantics, worktree behavior, and visible UI workflows. Do not remove, rename, or silently reinterpret any of these unless the task explicitly asks for that change.

If a behavior change is intentional, call it out plainly in the PR summary or review response and add/update tests that pin the new behavior. If the change was incidental, preserve compatibility instead.

Do not fix type, lint, or test failures by deleting tests, removing UI controls, dropping state fields, weakening assertions, or broadening types. Fix the underlying mismatch and keep existing user-visible capabilities intact.

Control god files. Do not make already-large files the default destination for new behavior. Prefer a focused module, helper, slice, hook, or component near the owning feature, then wire it through the existing entry point. Be especially cautious with `src/agent/codex_app_server.rs`, `src/db/checkpoint.rs`, `src/diff.rs`, `src/git.rs`, `src/env.rs`, `src/plugin.rs`, `src/mcp.rs`, `src/mcp_supervisor.rs`, `src-tauri/src/main.rs`, `src-tauri/src/commands/agent_backends/mod.rs` and its largest siblings (`gateway_translate.rs`, `runtime_dispatch.rs`, `discovery.rs`, `config.rs`), `src-tauri/src/commands/chat/send.rs`, `src-tauri/src/commands/*`, `src-tauri/src/voice.rs`, `src-tauri/src/ipc.rs`, `src/ui/src/components/sidebar/Sidebar.tsx`, `src/ui/src/components/chat/ChatPanel.tsx`, `src/ui/src/components/chat/ChatInputArea.tsx`, `src/ui/src/components/terminal/TerminalPanel.tsx`, `src/ui/src/hooks/useAgentStream.ts`, and large CSS modules.

When touching a god file, keep the diff surgical or extract cohesive behavior first. New code should reduce or isolate complexity, not add another unrelated responsibility.

For subprocess spawns (agent, MCP, setup scripts), use `crate::env::enriched_env().apply(&mut cmd)` to forward the user's captured shell environment. The capture happens at app launch via `prewarm_shell_env` in `src/env.rs` and merges into the env-provider dispatcher at precedence 0 (direnv / mise / dotenv / nix-devshell layer on top). `enriched_path()` is kept as a backwards-compat accessor returning just PATH — new code should prefer `enriched_env()` to inherit the full set.

Use the repo's tools. The `Makefile` mirrors CI: `make check` runs fmt-check, clippy, CSS tokens, ESLint, `tsc -b` and tests, `make check-tauri` covers `claudette-tauri`, and `make` lists every target. Rust CI expects `cargo fmt --all --check`, `cargo clippy -p claudette -p claudette-server -p claudette-cli --all-targets --all-features` with `RUSTFLAGS=-Dwarnings`, and `cargo test -p claudette -p claudette-server -p claudette-cli --all-features`. Only `Format` and `Test` are required checks, but treat every red check as blocking. CI does not lint `claudette-tauri` or run its tests, does not run ESLint, and does not build Windows on PRs; ask for local evidence when a PR depends on those. CI's `Migration guard` rejects edits to released migrations. PRs that change only `site/**` skip the app CI jobs (gated by the `Detect changes` job); a new app CI job must carry the same `needs: changes` and `if:` gate. Frontend CI expects `cd src/ui && bun install --frozen-lockfile`, `bunx tsc --noEmit`, `bun run lint:css`, `bun run build`, and `bun run test`.

Always run `make typecheck` (`cd src/ui && bunx tsc -b`) after TypeScript changes. Vitest uses esbuild and does not type-check the project.

Never edit, rename, or delete released SQL migrations under `src/migrations/*.sql`. Add a new forward migration and register it in `src/migrations/mod.rs`.

Use `bun`, not npm. Keep TypeScript strict and avoid `any`. Keep Rust cross-platform with explicit `#[cfg(...)]` gates for OS-specific code.

When spawning subprocesses, never use a raw `std::process::Command::new` / `tokio::process::Command::new`. On Windows a GUI process spawns a child with no `CREATE_NO_WINDOW` flag and a blank `cmd.exe` window flashes on screen — a bug invisible in dev builds and only seen in release. Use the `claudette::process` command helper, or `CommandWindowExt::no_console_window()`. Flag any raw `Command::new` in review as a Windows console-flash regression unless it is a deliberate user-facing terminal launch using `.new_console_window()`.

Always update user-facing docs in the same PR as the feature change. New or changed user-visible behavior — settings, commands, CLI flags, keyboard shortcuts, environment variables, file locations, plugin manifests, notification triggers — needs a matching update under `site/src/content/docs/`. Per-feature deep-dives go in `site/src/content/docs/features/<topic>.mdx` (register new pages in `site/astro.config.mjs`); every Settings panel control belongs in the matching `## <Section>` table in `site/src/content/docs/features/settings.mdx`. If a change is intentionally undocumented, say so in the PR description.
