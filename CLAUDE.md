@AGENTS.md

## Claude Code

Project instructions live in `AGENTS.md` (imported above) and the nested `AGENTS.md` files it lists. Edit those, not this file, unless the instruction applies only to Claude Code.

Skills in `.claude/skills/`, each invocable as `/<name>`:

- **Workflows:**
  - `implement-issue`: implement GitHub issues (stops for plan approval)
  - `commit-changes`: run the checks that apply, then make a conventional commit
  - `pull-request`: open a PR that follows the PR template
  - `incorporate-feedback`: apply and answer review comments on your own PR
  - `rebase-on-main`: rebase on `origin/main` and re-run checks
- **Review and coordination:**
  - `pr-review`: review a PR
  - `lead-engineer`: lead a multi-issue effort with parallel worker agents
- **The running app:**
  - `claudette`: drive the running app through the CLI
  - `claudette-debug`: inspect and drive a dev build's webview (store state, screenshots, monitoring, UAT). Use it for UI debugging and post-change verification.

Personal, uncommitted instructions go in `CLAUDE.local.md` (gitignored).
