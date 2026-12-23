# Scripts and platform tooling

## Dev launcher (`dev.sh`, `dev.ps1` on Windows)

Always launch the app this way: `make dev` (pass flags as `ARGS=--new`), or the script directly. `make run` is an alias of `make dev`. It builds the debug app, CLI and voice worker, and runs the app.

- **Automation server:** it probes a free port (base `19432`) and passes it as `CLAUDETTE_EGUI_DEBUG_PORT`.
- **Discovery file:** it writes `${TMPDIR:-/tmp}/claudette-dev/<pid>.json` so the `claudette-debug` skill finds the right instance.
- **Documents' block kit:** it builds `kit/dist/blocks.js` only if it is missing. After changing the kit, run `make kit` and reopen the document.
- **macOS signing:** `macos-dev-app-runner.sh` wraps the debug binary in a signed `.app` (`src-egui/native/Entitlements.plist`) so TCC grants mic and speech permission to Claudette, not your terminal.
- **Voice:** `CLAUDETTE_DEV_NO_VOICE=1` skips the voice worker.
- **State isolation:** by default it uses your real `~/.claudette/` and `claudette.db`.
  - `--new` runs as a fresh, throwaway user.
  - `--clone` runs on an rsync'd snapshot of your real state. Git operations in cloned workspaces still hit the real repositories.
  - Use one of the two on any branch that adds a migration.
  - `--clean` deletes every sandbox under `${TMPDIR:-/tmp}/claudette-dev/`, including those of running sessions.

## Packaging and releases

- `package-egui-{macos,linux}.sh` and `package-egui-windows/build.sh` build the packages under the released names (in-place updates depend on them). `build-desktop-assets.sh` is what CI runs: package, sign, collect.
- `sign-updater-artifact.sh` writes the minisign `.sig` the updater verifies; `build-updater-manifest.sh` writes `latest.json`.

## mise (non-Nix setup)

- `mise.toml` pins the Rust toolchain, `bun = "latest"` (the block kit), and `tauri-cli` from npm (mobile, and the updater signer).
- `make setup` runs `mise trust` + `mise install` (skipped inside the Nix devshell), `bun install` and `cargo fetch`. Other make targets run through `mise exec` automatically when mise is installed and you're not in the Nix devshell. Override with `make RUN= <target>`.
- The Nix devshell's `check`, `fmt`, `run-tests`, `coverage` and `docs-dev` commands delegate to make targets, so both paths run the same commands.
- On macOS, `mise.toml` forces `CC=/usr/bin/cc` and per-target Cargo linkers so `-liconv` / `-lSystem` links succeed under `nix-darwin`'s `ld`. Leave those entries alone unless you're fixing them.

## Windows

- **Cross-compile** (Nix devshell):
  - `build-win-arm64` / `build-win-x64` use `cargo xwin` and need `XWIN_ACCEPT_LICENSE=1`.
  - `deploy-win-arm64` / `deploy-win-x64` build and push to the test VM.
  - `zig-libc-windows.sh` points Zig at the SDK `cargo xwin` downloads; both build scripts call it.
- **Ephemeral EC2** (Nix devshell):
  - `aws-win-spinup`, `aws-win-rdp` and `aws-win-destroy` manage the instance.
  - State lives in `.claudette/aws-win/`.
  - Defaults are `AWS_PROFILE=dev.urandom.io` and `AWS_REGION=us-west-2`.
- **Releases** ship an NSIS setup (`setup.exe`) and a zip of the three `.exe` files. macOS ships `.dmg` and `.app.tar.gz`; Linux ships `.deb`.
