<p align="center">
  <img src="assets/logo.png" alt="Claudette" width="128" />
</p>

<h1 align="center">Claudette</h1>

<p align="center">Claude's missing better half — a companion tool for Claude Code usage.</p>

<p align="center">
  <a href="https://utensils.github.io/claudette/"><img src="https://img.shields.io/badge/docs-utensils.github.io%2Fclaudette-7c3aed" alt="Documentation"/></a>
  <a href="https://codecov.io/gh/utensils/claudette"><img src="https://codecov.io/gh/utensils/claudette/graph/badge.svg" alt="codecov"/></a>
  <a href="https://discord.gg/JQdfT3Z67F"><img src="https://img.shields.io/discord/1491165880820699398?logo=discord&label=Discord" alt="Discord"/></a>
  <a href="https://www.reddit.com/r/ClaudetteApp"><img src="https://img.shields.io/reddit/subreddit-subscribers/ClaudetteApp?style=social" alt="Reddit"/></a>
</p>

## Highlights

- **[Parallel agents in isolated git worktrees](https://utensils.github.io/claudette/features/parallel-agents/)** — run multiple Claude Code agents simultaneously, each on its own branch with no merge conflicts.
- **[Plan mode and AskUserQuestion handling](https://utensils.github.io/claudette/features/plan-mode/)** — let the agent draft a plan or pause for input, then approve, deny with feedback, or answer from the GUI or the CLI.
- **[Checkpoints and workspace forking](https://utensils.github.io/claudette/features/checkpoints-and-forking/)** — roll any session back to an earlier turn, or fork a workspace from a checkpoint to explore alternates without losing the original.
- **[CLI client + Claude Code skill](https://utensils.github.io/claudette/features/cli-client/)** — script every workspace operation from the terminal; install the bundled skill and a "main" agent can drive Claudette to fan out work across N workspaces.
- **[Remote workspaces over encrypted WebSocket](https://utensils.github.io/claudette/features/remote-workspaces/)** — connect to another machine and work with its repos, agents, and terminals as if they were local. Auto-discovers on LAN via mDNS.
- **[SCM providers (GitHub, GitLab, extensible)](https://utensils.github.io/claudette/features/scm-providers/)** — pull request status, CI checks, and one-click merge without leaving the app, powered by sandboxed Lua plugins.
- **[MCP supervision and env-providers](https://utensils.github.io/claudette/features/mcp-servers/)** — per-repo MCP server config with health monitoring, plus a pluggable env stack ([direnv, mise, dotenv, nix-devshell](https://utensils.github.io/claudette/features/scm-providers/#environment-provider-plugins)).
- **[Voice input](https://utensils.github.io/claudette/features/voice-input/)** — push-to-talk dictation with Apple Speech (macOS) or bundled Whisper, all on-device.
- **[Agent providers](https://utensils.github.io/claudette/features/providers/)** — choose Claude Code, Ollama (local), the OpenAI API, or Codex as first-class agent backends. Gateway and app-server paths adapt chat controls to whichever provider is active.

Full documentation lives at **[utensils.github.io/claudette](https://utensils.github.io/claudette/)**.

## About

Claudette is a cross-platform desktop application written in Rust, with a native [egui](https://github.com/emilk/egui) interface. It provides a lightweight interface for managing and orchestrating Claude Code sessions, similar in spirit to [Conductor.build](https://conductor.build) but with a focused feature set. Unlike most similar tools, Claudette runs natively on **macOS** (Apple Silicon + Intel), **Linux** (x86_64 + aarch64, Wayland + X11), and **Windows** (x86_64 + ARM64).

## Prerequisites

- [Rust](https://rustup.rs/) (edition 2024; CI builds with 1.99.1, pinned in `mise.toml`)
- [Zig](https://ziglang.org/) 0.15.2, which builds the terminal library (libghostty-vt)
- [Bun](https://bun.sh/), which builds the block kit for agent documents
- Platform dependencies:
  - **macOS**: Xcode Command Line Tools (`xcode-select --install`). Zig 0.15.2 cannot link against the macOS 27 SDK; on macOS 27, point `DEVELOPER_DIR` at a macOS 15 SDK (the Nix devshell does this for you).
  - **Linux**: X11, Wayland, GL, and ALSA development libraries. On Debian/Ubuntu:

    ```sh
    sudo apt install build-essential git pkg-config libxkbcommon-dev libwayland-dev \
      libx11-dev libxcursor-dev libxrandr-dev libxi-dev libgl1-mesa-dev libasound2-dev
    ```

    ALSA (`libasound2-dev`) is only needed for the voice worker. Nix users get all of this from `flake.nix`.
  - **Windows**: [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the **Desktop development with C++** workload (or full Visual Studio 2022). ARM64 also needs Clang/LLVM on PATH (`scoop install llvm`).

The mobile app is built separately and needs the Tauri CLI; see [`src-mobile/README.md`](src-mobile/README.md).

## Getting started

Common tasks are `make` targets that mirror CI; run `make` to list them. They work inside the Nix devshell (`nix develop`), and with [mise](https://mise.jdx.dev/), where they run through `mise exec` so `mise.toml`'s pinned toolchain applies. On Windows without `make`, run the commands the `Makefile` shows directly.

```sh
make setup                       # install the mise toolchain (if you use mise) and fetch Rust + block kit deps
make dev                         # run the app (see below)
make check                       # what CI checks on a PR: fmt, clippy, block kit typecheck, tests
```

### Run in development mode

`--new`, `--clean`, and `-h`/`--help` work on both launchers. `--clone` (an rsync copy of your real setup in a stable sandbox directory) is macOS/Linux only.

```sh
# macOS / Linux
make dev                         # scripts/dev.sh
make dev ARGS=--new              # fresh-user sandbox under TMPDIR
make dev ARGS=--clone            # copy of your real setup; incremental on re-run
make dev ARGS=--clean            # delete dev sandboxes and exit
```

```powershell
# Windows
.\scripts\dev.ps1
.\scripts\dev.ps1 --new          # fresh-user sandbox under $env:TEMP
.\scripts\dev.ps1 --clean        # delete dev sandboxes and exit
```

To get a bare `dev` command, add this to your PowerShell profile (`$PROFILE`):

```powershell
function dev {
    $repo = "<absolute path to your claudette clone>"
    & "$repo\scripts\dev.ps1" @args
}
```

Both launchers build the app, the CLI, and the voice worker in debug, start the app's automation server on a free localhost port, and write a discovery file under `claudette-dev/` in the temp directory for the `/claudette-debug` skill. On macOS, `dev.sh` runs the app from a signed `Claudette Dev.app` bundle, which macOS requires before it grants Microphone or Speech Recognition permission.

### Build, test, lint

```sh
make build                       # optimized build: target/release-egui/claudette-egui
make package                     # macOS .app and .dmg (also: package-linux, package-windows)
make check                       # fmt-check, lint, typecheck, test
make fmt                         # cargo fmt
make lint                        # clippy on the core crates and the app (warnings denied)
make test                        # Rust core tests, app tests, block kit tests
make test-rust T=migrations      # filter core tests by name
make test-egui                   # app tests only
make kit                         # rebuild the block kit
make coverage                    # Rust coverage report like CI (lcov.info + HTML)
```

## Project structure

```
Cargo.toml              # Workspace root + claudette core library crate
src/                    # Core: database, git, diff, agents, plugins, models
src-egui/               # The desktop app (egui)
src-server/             # Remote access server (library + standalone binary)
src-cli/                # Command-line client (`claudette` binary)
src-mobile/             # iOS / Android remote-control client (Tauri 2)
src/ui-mobile/          # Mobile client's React frontend
kit/                    # Block kit for agent-written documents
assets/ui/              # Shared strings, theme tokens, glyphs
plugins/                # Bundled Lua plugins
site/                   # Documentation site
```

## Command-line client

The `claudette` CLI drives the running desktop app over a local IPC socket. Use it to script workspace creation, send prompts to chat sessions, or fan out a phase-of-work plan across many workspaces at once.

```bash
# Discover what's available
claudette capabilities

# List repos and workspaces
claudette repo list
claudette workspace list

# Create a workspace and dispatch a prompt
claudette workspace create <repo-id> my-task
claudette chat send <session-id> @./prompts/task.md

# Inspect and orchestrate active chat sessions
claudette chat list <workspace-id>
claudette chat show <session-id> --limit 50
claudette chat turns <session-id>
claudette chat send <other-session-id> "Can you review this approach?"
claudette chat stop <session-id>

# Fan out N workspaces from a YAML manifest
claudette batch validate plan.yaml
claudette batch run plan.yaml

# Pull-request shortcuts (resolves the active SCM provider per workspace)
claudette pr list --workspace <workspace-id>
claudette pr show <number> --workspace <workspace-id>

# Generic plugin invocation (escape hatch when no first-class subcommand exists)
claudette plugin list
claudette plugin invoke github list_pull_requests --workspace <workspace-id> '{}'

# Install shell completion
claudette completion zsh > ~/.zsh/completions/_claudette
```

A batch manifest declares one repository, optional defaults, and a list of workspaces with prompts:

```yaml
repository: my-repo
defaults:
  model: sonnet
workspaces:
  - name: builtins-tsx
    prompt_file: ./prompts/43-builtins.md
  - name: shell-rs
    prompt: |
      Implement issue #42 ...
    model: opus
```

Most CLI operations require the desktop app to be running — IPC-backed commands flow through the app's own command core, so tray icons, notifications, and the workspace list update live as the CLI works. Two exceptions: `claudette completion <shell>` is purely local (clap_complete output, no IPC) and `claudette version` prints the CLI version unconditionally and only notes if the GUI isn't reachable. Run `claudette --help` for the full subcommand list. The full reference (with every flag) lives at [docs/features/cli-client](https://utensils.github.io/claudette/features/cli-client/).

Main-agent orchestration uses the same IPC surface: `claudette chat show` returns session metadata, recent transcript messages, completed tool activity, attachment metadata, and pending AskUserQuestion / ExitPlanMode controls. Use `claudette chat answer <session-id> <tool-use-id> --answers-json '{"Question?":"Answer"}'`, `claudette chat approve-plan`, or `claudette chat deny-plan` to resolve pending controls from a terminal or another agent.

### Drive from a Claude Code agent

The repo ships a Claude Code skill at [`.claude/skills/claudette/SKILL.md`](.claude/skills/claudette/SKILL.md) that pre-grants an agent permission to invoke `claudette` and provides a curated playbook of common workflows. Use it from a Claudette checkout (auto-loaded as a project skill), or symlink it into `~/.claude/skills/claudette/` to use it from any project. See [docs/features/cli-client](https://utensils.github.io/claudette/features/cli-client/#driving-claudette-from-a-claude-code-agent) for setup details.

## Remote access

Claudette can connect to workspaces on another machine over an encrypted WebSocket connection. The local app discovers or connects to a remote server and displays remote repos, agents, and terminals alongside local ones.

### Sharing from the desktop app

Click **Share this machine** in the sidebar. The app starts its built-in server and displays a connection string to share. No separate installation required.

On startup the server prints a connection string:

```
claudette-server v0.24.0 listening on wss://0.0.0.0:7683
Name: Work Laptop

Connection string (paste into Claudette):
  claudette://work-laptop.local:7683/aBcDeFgH1234...
```

### Headless server (standalone)

For headless machines without a GUI, the standalone server binary is still available:

```sh
# Build and install the standalone server binary
cargo install --path src-server

# Start it (generates a TLS certificate and pairing token on first run)
claudette-server
```

### Connecting from the local app

**Automatic (LAN):** If both machines are on the same network, the server appears automatically in the sidebar under **Nearby**. Click **Connect** and enter the pairing token when prompted.

**Manual:** Click **+ Add remote** in the sidebar footer and paste the full connection string. Claudette authenticates, stores a session token, and reconnects automatically on future launches.

### Server management

```sh
# Regenerate the pairing token (revokes all existing sessions)
claudette-server regenerate-token

# Print the current connection string
claudette-server show-connection-string

# Bind to a specific interface or port
claudette-server --bind 192.168.1.50 --port 9000

# Disable mDNS advertisement
claudette-server --no-mdns
```

All traffic is encrypted with TLS. The local app pins the server's certificate fingerprint on first connection (trust-on-first-use), similar to SSH's `known_hosts`.

## Community

Join us on [Discord](https://discord.gg/JQdfT3Z67F) to ask questions, share feedback, and connect with other Claudette users.

## Contributing

Contributions are welcome! Please read our [Contributing Guide](CONTRIBUTING.md) to get started. All participants are expected to follow our [Code of Conduct](CODE_OF_CONDUCT.md).

### Translations

Claudette ships in English, Spanish, Brazilian Portuguese, Japanese, Simplified Chinese, German, and French, and most of these still need help. Translations are JSON files under `assets/ui/locales/<lang>/` (app) and `src/locales/<lang>/` (tray menu, notifications, and quit dialog). See [Translating Claudette](CONTRIBUTING.md#translating-claudette).

## Development notes

- The project uses Rust edition 2024; Bun is used for the block kit, mobile frontend, and docs site.
- The core (`src/`) is a library crate used by the desktop app, CLI, and server.
- See `AGENTS.md` (and the nested `AGENTS.md` files it lists) for architecture and contribution guidelines.

## Relationship to Anthropic

Claudette is an independent, community-built tool. **It is not affiliated with, endorsed by, or sponsored by Anthropic, PBC.** "Claude" and "Claude Code" are trademarks of Anthropic, PBC; their use here is descriptive — Claudette orchestrates the official Claude Code CLI — and does not imply any partnership.

### How Claudette uses your Claude account

Claudette does **not** authenticate to Anthropic on your behalf. It spawns the official `claude` CLI you have installed locally as a subprocess; the CLI authenticates itself using the credentials you have configured for it. Claudette never reads, copies, or forwards your Claude OAuth tokens, and explicitly strips any inherited subscription tokens from spawned subprocesses so they are never passed through.

### Pro/Max plan usage and parallel agents

Per the [Claude Code legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance):

> Advertised usage limits for Pro and Max plans assume ordinary, individual usage of Claude Code and the Agent SDK.

Claudette can run multiple agents in parallel git worktrees. **We recommend keeping default parallelism low (1–3 simultaneous agents)** and treating heavier use as something you explicitly opt into. Whether running N parallel agents counts as "ordinary, individual usage" under your plan is a judgment Anthropic reserves for itself; Claudette is the affordance, but the responsibility for staying within your plan's terms is yours.

If you need higher throughput, the supported path is API-key authentication via [Claude Console](https://platform.claude.com/), which is governed by Anthropic's [Commercial Terms](https://www.anthropic.com/legal/commercial-terms).

### Plugin secrets storage

Claude Code plugins may require their own secrets (API keys, tokens). Claudette stores these in the same secure-storage object Claude Code itself uses — the macOS Keychain entry `Claude Code-credentials`, or `~/.claude/.credentials.json` on Linux — but only under its own `pluginSecrets` namespace. Your Claude OAuth tokens (`claudeAiOauth.*`) are never read or written by Claudette's plugin code.

## License

This project is licensed under the [MIT License](LICENSE).
