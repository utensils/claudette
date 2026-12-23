# Contributing to Claudette

Thank you for your interest in contributing to Claudette! This guide will help you get started.

## Code of Conduct

This project adheres to the [Contributor Covenant 3.0 Code of Conduct](CODE_OF_CONDUCT.md). By participating, you are expected to uphold this code. Please report unacceptable behavior to seancallan@gmail.com.

## How to Contribute

### Reporting Bugs

Before filing a bug report, please check [existing issues](https://github.com/utensils/Claudette/issues) to avoid duplicates.

When filing a bug report, include:

- A clear, descriptive title
- Steps to reproduce the issue
- Expected behavior vs. actual behavior
- Your OS and version (macOS, Linux, or Windows)
- Relevant logs or screenshots

### Suggesting Features

Feature suggestions are welcome! Please open an issue describing:

- The problem your feature would solve
- Your proposed solution
- Any alternatives you've considered

### Submitting Changes

1. **Fork the repository** and create a feature branch from `main`.
2. **Set up the development environment** — see the [README](README.md#prerequisites) for prerequisites.
3. **Make your changes** following the guidelines below.
4. **Test your changes** — run the same checks CI runs before submitting:
   ```sh
   make check          # fmt, clippy (core + app), block kit typecheck, all tests
   ```
   Run `make` to list every target. On Windows without `make`, run the commands the `Makefile` shows directly.
5. **Commit your changes** using [conventional commit](#commit-conventions) format.
6. **Open a pull request** against `main` with a clear description of your changes.

## Development Setup

```sh
# Clone your fork
git clone https://github.com/<your-username>/claudette.git
cd claudette

# Install the toolchain (mise users) and fetch Rust + block kit dependencies
make setup

# Run in development mode (macOS / Linux); wraps ./scripts/dev.sh
make dev
```

```powershell
# Windows equivalent, PowerShell launcher
.\scripts\dev.ps1
.\scripts\dev.ps1 --help
```

Building needs Rust, Zig 0.15.2 (for the terminal library), Bun (for the block kit), and the platform libraries listed in the [README prerequisites](README.md#prerequisites).

`--new` runs as a fresh, throwaway user and `--clean` deletes every dev sandbox. `dev.sh` also has `--clone`, which runs on a copy of your real setup.

> **Verifying Linux behavior from macOS / Windows:** Claudette ships
> an Arch Linux + XFCE + noVNC test container at
> `packaging/aur/test/Dockerfile`. One command builds the image,
> installs `claudette-bin` from the in-repo PKGBUILD, and serves the
> desktop on `http://localhost:6080/`:
>
> ```sh
> scripts/aur/test-in-docker.sh claudette-bin    # or: nix develop -c aur-test claudette-bin
> ```
>
> Use it to check packaging assumptions or any "works on macOS, breaks
> on Linux" report. Full reference in
> [`packaging/aur/README.md`](packaging/aur/README.md#linux-dev--test-environment-for-macos--windows-contributors).

## Commit Conventions

This project uses **conventional commits**. Every commit message and PR title must follow this format:

```
<type>: <description>
```

Common types: `feat`, `fix`, `docs`, `refactor`, `test`, `ci`, `chore`

- Keep the header under 100 characters
- Use the imperative mood ("add feature" not "added feature")
- PR titles are validated by CI

## Code Style

### Rust

- Edition 2024 — use modern idioms
- Run `make fmt` before committing (CI checks formatting with `make fmt-check`)
- Run `make lint` with zero warnings (CI sets `RUSTFLAGS="-Dwarnings"`)

### TypeScript

TypeScript is used only in the block kit (`kit/`), the mobile app, and the docs site.

- Strict mode, no `any` types
- Use `bun` as the package manager (not npm)

## Architecture Overview

Claudette is a Rust workspace with a native [egui](https://github.com/emilk/egui) desktop app. See `AGENTS.md` for the architecture guide.

| Path | What it is |
|---|---|
| `src/` | Core library (`claudette`): models, database, git, diff, agents. No UI dependencies. |
| `src-egui/` | The desktop app |
| `src-server/` | Remote access server |
| `src-cli/` | The `claudette` command-line client |
| `src-mobile/`, `src/ui-mobile/` | iOS / Android client (Tauri 2 and React) |
| `kit/` | Block kit for agent-written documents (Bun project) |
| `assets/ui/` | Shared strings, theme tokens, and glyphs |
| `site/` | Documentation site |

Key principles:

- **Data types** go in `src/model/`; keep them free of UI and IO dependencies
- **Logic** lives in the core crate; the desktop app, CLI, and server call it

## Translating Claudette

Claudette ships seven languages: English (`en`, the baseline), Spanish (`es`), Brazilian Portuguese (`pt-BR`), Japanese (`ja`), Simplified Chinese (`zh-CN`), German (`de`), and French (`fr`). Coverage varies: French is nearly complete, while the others still have large gaps in chat, settings, and dialogs. Missing keys fall back to English at runtime, so partial translations are safe to ship.

Translating is mostly editing JSON. Registering a new language takes a few lines of Rust.

### Where translation files live

- **App strings:** `assets/ui/locales/<lang>/*.json`, one file per area. `src-egui/build.rs` packs every language folder into the app, and `src-egui/src/i18n.rs` looks strings up and falls back to English.
- **Tray, notification, and quit-dialog strings:** `src/locales/<lang>/tray.json`.

Both use `{{var}}` placeholders.

### Adding a new language

1. **Pick a locale code:** a 2-letter [ISO 639-1](https://en.wikipedia.org/wiki/List_of_ISO_639_language_codes) code (`it`), or BCP-47 style for a regional variant (`zh-TW`).
2. **Copy the English files** from `assets/ui/locales/en/` and `src/locales/en/` to your new locale folders. Translate the **values**; leave the **keys** identical.
3. **Register it in the app.** In `src-egui/src/i18n.rs`, add the code to `SUPPORTED` (and update the array lengths next to it). If the language's plural rule differs from English, extend `plural_suffix`.
4. **Register it for the tray and notifications.** In `src/i18n/mod.rs`, add a `Locale` variant, its `include_str!` line and `*_store()` function, update `from_db_value` and `store`, and add it to the `locales_have_identical_key_sets` test.
5. **Add it to the selector.** Add an entry to `LANGUAGE_OPTIONS` in `src-egui/src/views/settings/sections/system/general.rs`, with a `general_language_<code>` string in `settings.json`.
6. **Non-Latin scripts:** check that `src-egui/src/theme/fonts.rs` loads a font that has the glyphs.

### Updating an existing translation

Edit the file under `assets/ui/locales/<lang>/` or `src/locales/<lang>/tray.json` and open a PR. No registration step is needed.

### Conventions

- **Keep `{{placeholder}}` tokens verbatim.** They're substituted at runtime.
- **Honor `_one` / `_other` plural keys.** If English has both, provide both.
- **Match casing and punctuation** to your language's UI conventions; some strings, such as button labels, have little space.

### What CI checks

The `Test` job (`make test-rust`) checks that `tray.json` has the same keys in every language (`src/i18n/mod.rs`), that the `factory*.json` files are complete, and that no translation uses a placeholder English doesn't have (`tests/locale_parity.rs`).

If you're not sure where to start, [open an issue](https://github.com/utensils/Claudette/issues/new) to claim a language so two contributors don't translate in parallel.

## Pull Request Guidelines

- Keep PRs focused — one feature or fix per PR
- Include tests for new functionality where applicable
- Update documentation if your change affects public behavior
- Ensure CI passes before requesting review
- Link related issues in the PR description

## License

By contributing to Claudette, you agree that your contributions will be licensed under the [MIT License](LICENSE).
