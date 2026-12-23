# claudette-egui (the desktop app)

`claudette-egui` is Claudette's desktop app, built with `eframe`/`egui`. It ships as `Claudette.app` / `claudette-app` with the bundle id `com.claudette.app`, and it updates older installs in place: same data dir and SQLite database, same updater and signing key.

## Commands

```bash
make dev                                   # scripts/dev.sh: app + CLI + voice worker (see scripts/AGENTS.md)
make dev-egui ARGS='--data-dir /tmp/scratch'  # plain cargo run; use a scratch data dir, not your real one
make lint-egui test-egui                   # what CI's Desktop egui job checks
make build                                 # shipping build: target/release-egui/claudette-egui
make package                               # macOS: target/release-egui/Claudette.app + .dmg + updater archive
```

- Zig 0.15.2 is required: `libghostty-vt-sys` builds Ghostty's VT core from source. The Nix devshell provides it (and on a macOS 27 SDK points Zig's `DEVELOPER_DIR` at a 15.x SDK; see `flake.nix`'s `zigForGhostty`). Without Nix, use `mise.toml`'s pin.
- The devshell's `cargo`/`rustc` are its own (fenix), whatever `RUSTUP_TOOLCHAIN` says. An editor's rust-analyzer running a rustup toolchain into the same `target/debug` can leave rmeta from the other compiler behind (`E0514 ... compiled by an incompatible version of rustc`). Use one compiler for `target/debug`: put the rustup toolchain first on `PATH` inside the devshell, or rebuild with `cargo clean -p <crate>`.
- CLI flags (`args.rs`): `--data-dir <PATH>` (same as `CLAUDETTE_DATA_DIR`), `--debug-port <PORT>`, `--no-ipc`, `--no-background` (same as `CLAUDETTE_EGUI_NO_BACKGROUND=1`), `--help`, `--version`.

## One instance per data dir (`os/data_lock.rs`, `os/background.rs`)

- Before the backend starts, `main` takes `<data_dir>/.claudette-desktop.lock` non-blocking for the life of the process (`flock(LOCK_EX | LOCK_NB)` on Unix, `File::try_lock` / `LockFileEx` on Windows; close-on-exec, released by the OS on exit or crash).
- Background automation runs only in the instance that holds it: the scheduler loop, the factory supervisor, SCM polling, remote auto-connect, OS notifications, and the startup sweeps (`backend/startup.rs`: orphaned child runs, orphaned workflow activities, worktree trash; `install_date` is stamped regardless). Child runs are also reconciled before each list, only in that instance.
- A second instance on the same data dir still launches, with automation off and a bottom banner (`views/background_banner.rs`). Older releases take no lock file, so on the default data dir a live owner of the shared `app.json` counts as a peer too.
- `--no-background` turns the same automation off with no banner.

## Binary size tracking

The shipping binary is built with `cargo build --profile release-egui -p claudette-egui` (default features; fat LTO, stripped, `opt-level = 2` for the app crate, `opt-level = 3` for frame/rendering/text/terminal hot crates, and `opt-level = "s"` / `"z"` for off-frame cold crates; plain `--release` omits LTO for faster local compiles and is not the shipping build). CI's `Desktop egui (macOS)` job builds `target/release-egui/claudette-egui` and reports its size in the job summary (informational, no hard failure gate). To keep the binary lean:

- Prefer crates the core already links at the same version and features (no new compile units). Speed comes before size on interactive paths: don't lower a hot crate's `opt-level` to save bytes without measuring the workload.
- The automation driver (`debug_server.rs`) is compiled out of release builds unless `--features debug-server` is on. Never enable that feature by default.
- Find growth with an ld64 link map: `CLAUDETTE_EGUI_LINK_MAP=<path> cargo build --profile release-egui -p claudette-egui`.

## Architecture

- **Core first.** Business logic stays in the `claudette` crate; the app calls it directly. What only the app needs lives in `src/backend/`; move logic into the core when the CLI, the server or mobile needs it too.
- **Threads.** `app.rs` runs the egui frame loop. `backend/` owns a Tokio runtime and answers `Command`s with `Event`s, drained each frame. SQLite runs through `backend::with_db` on one shared blocking task (`rusqlite::Connection` is not `Send`).
- **State.** UI state is `AppState` (`state.rs`) plus focused `*_state.rs` modules. `state.rs`, `app.rs` and `views/chat/` are large: add new behaviour in its own module and wire it in. `workspace_cache.rs` evicts a removed workspace's state and trims rich-block loads on the way back to the Dashboard.
- **Frozen contracts.** Older installs, CLIs, paired servers and phones rely on the settings keys, the `window:main` / `view:state` JSON, DB rows, the CLI IPC method list, factory IPC methods, remote host methods and forwarded events (`src/contract_fixtures/`, never regenerated from this app) and the updater's boot-probation files. A method in a fixture that the app does not serve fails its tests.
- **Shared pieces.** Menus go through `ui/menu.rs` (`show`, `context`, `item`), pane toolbars through `ui/pane_toolbar.rs`, Markdown through `ui/markdown/` with code colours from `ui/syntax/shiki.rs`. In the transcript, `transcript/calls.rs` places a turn's tool calls between its messages, `transcript/typing.rs` reveals streamed text, and `interactions/` draws the question, plan and approval cards as the last row. `unread.rs` decides when a finished turn marks its workspace.
- **Renderer.** Metal through `wgpu` on macOS, `glow` (OpenGL) on Linux and Windows, or the CPU on Linux without a GPU. `repaint/` compares each frame's shapes with the last and paints only what differs, so a change on screen has to show in the shapes: a paint callback or anything drawn beside egui is not seen. Check painting changes with `CLAUDETTE_REPAINT=check` (`repaint/mod.rs`), which compares every frame, shown or not, with egui's own output painted in full; add `,scene` for random shapes on top. `vendor/eframe/CLAUDETTE.md` lists what eframe was patched for. Trackpad input goes through `scroll_input.rs`, frame pacing through `frame_pacing.rs`.
- **Web view (`webview/`, macOS only).** Agent-written documents, their library pictures and Mermaid diagrams are the only things drawn by WebKit: a sandboxed frame under the core's document policy, hardened before it is built (no WebRTC, no pings) and falling back to the static preview when that fails. Created on first use, never at launch. It is a real view above the egui surface, so `webview::pump` places it after layout and shows a picture instead while a menu or dialog covers it. Linux keeps the static preview; Documents is not enabled on Windows in this release.
- **Language servers.** The core's `src/lsp/` finds, starts, bounds and stops them (none in an untrusted workspace); `backend/language.rs` sends it the open documents once a frame, and `editor/intel/` turns its answers into completions, problems, hovers, jumps, renames and fixes. A new server is one entry in `src/lsp/servers.rs`; no server is ever downloaded.
- **Subprocesses.** Never a raw `Command::new`: use `claudette::process` (Windows console-flash rule in the root `AGENTS.md`).
- **Turns.** Every turn the backend starts (composer, CLI, scheduler, factory) emits `Event::TurnStarted`, which makes it a `LiveTurn` in `AppState`; the Quit / archive / delete guards, Stop, the tray count and rollback all read that. An agent shell's CLI send or stop carries `from_agent` explicitly (`UiCall`, queued prompts, `Command::SendMessage` / `StopTurn`) so it never counts as the owner's.
- **Window close (macOS).** The red close button hides the window; ⌘W closes the active tab. The dock icon (`os/reopen.rs`) or the tray brings a hidden window back. Only an explicit Quit (⌘Q, menu, tray, or Dock Quit) runs the running-agent / unsaved-buffer guard and exits cleanly. On Linux and Windows the close button closes the window.
- **Share this machine.** `backend/remote/forward.rs` mirrors local events to paired clients in the frozen wire shape; its test reads `contract_fixtures/forwarded_events.txt`, so every listed event must be forwarded or named in `NOT_YET`. `select_workspace` / `open_settings` are local-CLI only. Test instances set `CLAUDETTE_LOOPBACK_SHARE=<port>` to share on 127.0.0.1 only, with no mDNS.
- **Paired workspaces.** Ids are tagged with their machine (`backend/remote/ids.rs`) and `backend/remote/route.rs` answers their commands. `AppState::selected` finds them; use `selected_local` for anything that reads this machine's database, files or environment.

## Visual rules

For every new or touched screen. Tokens come from `assets/ui/theme.css` (parsed by `theme/css.rs` into `ThemeTokens`); shared widgets are in `ui/`.

- **Colors** are theme tokens, never literals, and must work in every built-in and user theme. A new token goes in `theme.css` and `theme/tokens.rs`.
- **Strings** are keys in `assets/ui/locales/<lang>/` for every supported language (`i18n.rs`). Don't drop existing keys; the mobile app and kit share these files.
- **Primitives.** Use `ui/primitives.rs` (buttons, switch, segmented control, stat tile, surfaces, loading label) and `ui/menu.rs` rather than hand-rolling them. Agent or session state is `ui/agent_status.rs`, never a spinner or circle icon; other loading is `loading_label`.
- **Icons** are glyphs from `assets/ui/glyphs.json` (`ui/icons.rs`): 16px in toolbars and menus, 14px in rows and the file tree, 12px only for CI marks, never coral. The mascot (`ui/mascot.rs`, art in `assets/mascot/`) is never drawn below 32px.
- **Coral** (`--accent-primary`) marks only a running agent, the one primary action on screen, and one highlighted data mark.
- **Type** uses the theme's type scale (11px floor), mono tabular figures for numbers, and sentence-case labels.
- **Preserve workflows.** A removed button or menu action, changed keyboard behavior, lost selection, broken scrolling or terminal sizing, reordered tabs or sessions, or a missing loading or error state is a regression unless the task asks for it.

## Notifications (`os/notifications.rs`)

- Attention (question, plan approval), finished, error and session-start events are planned by a pure `plan` and run by `execute` on a short-lived thread. They fire from Rust state, so a hidden window still notifies, and only in the instance that runs background automation.
- The user's `notification_command` goes through `build_notification_command` (`backend/settings/workspace/sounds.rs`, also used by the Settings Test button): `sh -c`, or `cmd.exe /S /C` on Windows, with the workspace variables.
- Banners: the packaged macOS app posts through `UNUserNotificationCenter` (`os/toast.rs`; a click opens the workspace), otherwise `osascript`; `notify-send` on Linux; a PowerShell toast on Windows. They show only when the window is not focused.
- Sounds: `afplay` on macOS; `canberra-gtk-play` or `paplay` on Linux; `claudette::audio` (`src/audio.rs`) on Windows. New Windows audio code goes in `audio.rs`, so the `unsafe` FFI stays in one place. Sound packs go through `claudette::cesp`.

## Voice (`backend/voice/`) and sidecar binaries

- Respect the privacy-prompt contract below: only two user clicks may reach `prepare()`, the composer mic (`engine::begin`) and **Set up permissions** in Settings › Plugins (`engine::set_up`). Opening that page only reads the status, and a shortcut never raises the first permission prompt.
- Each start logs one event on `claudette::voice` (`latency.rs`). Input levels reach the composer's meter as `EngineEvent::Level`, from the Swift tap or the worker's `{"level":..}` lines (`meter.rs` has the noise gate and scale).
- Audio and model libraries never link into the GUI. `claudette-voice` (`src/bin/claudette-voice/`, feature `voice-worker`) does local transcription, and on Linux and Windows records too. macOS captures in the Swift bridge.
- Two binaries ship beside the app: the `claudette` CLI (found by Settings › Command line, `backend/settings/system/cli.rs`) and `claudette-voice`.

## Privacy-prompt contract (macOS)

The root `AGENTS.md` rule applies here too. The shell must not trigger a TCC prompt at launch:

- Voice (`backend/voice/`, `native/LiveSpeech.swift`): status uses the prompt-safe `availability()`. The tests pin zero engine calls at startup and exactly two clicks that can prompt.
- mDNS (Bonjour `_claudette._tcp`) starts at launch on purpose, the documented exception; it drives the Local Network prompt.
- The usage strings live in `native/Info.plist`: it is embedded in the bare binary as `__TEXT,__info_plist`, and `scripts/package-egui-macos.sh` copies its strings into the bundle's `Info.plist`.

## Packaging (`scripts/package-egui-*`)

- Release file names are a contract: in-place updates and the Homebrew cask depend on them. See `scripts/AGENTS.md`.
- `package-egui-macos.sh` builds the app, voice worker, and CLI with `--profile release-egui` (optional `--target`; output in `target/[<triple>/]release-egui/`), reports their sizes, and assembles `Claudette.app`: `Contents/MacOS/{claudette-app,claudette,claudette-voice}`, `Contents/Resources/icon.icns`, `Contents/Resources/mermaid.min.js.gz` (from `kit/node_modules`; diagrams show as source without it), and `Info.plist` with the bundle id `com.claudette.app`.
- The block kit (`kit/dist/blocks.js`) is embedded by `build.rs` at compile time, so packaging builds it first; `CLAUDETTE_EGUI_REQUIRE_KIT=1` makes a missing kit a build error. `build.rs` treats the `release-egui` profile as release.
- Signing: ad-hoc by default. With `APPLE_SIGNING_IDENTITY`: hardened runtime, timestamp and `native/Entitlements.plist`, then notarization when credentials are set. The script header lists every variable.
- `package-egui-linux.sh` writes the `.deb`; `package-egui-windows/build.sh` the NSIS setup. Updater archives are signed with the minisign key.

## Testing

- `make test-egui`. Tests use `tempfile` and `egui::Context::default()`; they need no display and touch no TCC-gated API. The live Bonjour round trip is `#[ignore]`d (`--include-ignored` to run it).
