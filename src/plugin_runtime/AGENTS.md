# Plugin system

One sandboxed Lua runtime (mlua) serves the Lua plugin kinds. The kind comes from the `kind` field in `plugin.json` (`scm` | `env-provider` | `language-grammar` | `decision`, defaulting to `scm`; see `PluginKind` in `manifest.rs`). Each Lua kind has a domain consumer that dispatches operations on top of this runtime: `src/scm/` and `src/env_provider/`. `language-grammar` plugins are declarative: they ship TextMate grammars and language metadata (consumed by `src/grammar_provider/`), need no `init.lua`, and never start a Lua VM.

`decision` plugins answer a question and can do nothing else (`decision.rs`, example in `plugins/review-router/`). They never use the VM or host in `host_api.rs`: `call_operation` refuses them, and `decide_agents` runs them in a VM built from allowlists. Its caller is `src/workflow/routing.rs`, which reads the change for the plugin and checks the bots it names.

## Where plugins come from

- **Bundled** plugins live in `plugins/*/`. They're compiled in with `include_str!` and seeded into the user's plugin dir on first run (`seed.rs`).
- **User** plugins live in `~/.claudette/plugins/<name>/` (`plugin.json` + `init.lua`) and are discovered at startup.

## Contracts

- **Manifest fields and `host.*` functions are public API.** User plugins you can't see depend on them. Add to them; don't rename or reinterpret them.
- **Widening the sandbox** (new `host.*` functions in `host_api.rs`, new capabilities, filesystem, process or network access) must go through the granted-capabilities flow. Add a case to `tests/grants_enforcement.rs`.
- **Decision plugins stay powerless.** Their `host` is `json_decode`, `json_encode`, `config` and `log`. Don't add anything that acts, reads the machine, or can differ between two runs (clock, random numbers, memory addresses). A library function that can loop in C without reaching the interrupt needs a bound in `decision_prelude.luau`, and plugins must never hold a C function, returned iterators included: as a comparator or metamethod it runs without the interrupt. The size limits in `decision.rs` bound how long one instruction or library call can take; measure again before raising one. Every failure is a `DecisionError`; never turn one into a default answer.
- **A missing line count is not zero.** `lines_added` and `lines_removed` are `nil` when there are no lines to count (binary content, a line of over 4,096 bytes as in minified and many generated files, lone carriage returns, a submodule, a file git stores in another form), and the reviewed branch can bring that about. A plugin must treat such a file as one of unknown size; `review-router` calls the change risky. A count is a hint about size, not proof that a change is harmless.
- **Plugin settings** (`manifest.settings: Vec<PluginSettingField>`; boolean, text or select):
  - User values persist in `app_settings` as `plugin:{name}:setting:{key}`.
  - Lua reads them through `host.config("<key>")`.
  - Manifest defaults apply when the user hasn't set a value.
- **On/off state** persists as `plugin:{name}:enabled = "false"`. An absent key means enabled.

## Settings UI

Two separate concepts, both always shown in the Settings nav:

- **Plugins** (`src/ui/src/components/settings/sections/PluginsSettings.tsx`) are these Lua plugins: status, the on/off toggle, and the settings form.
- **Claude Code Plugins** (`ClaudeCodePluginsSettings.tsx`, route `claude-code-plugins`) are the Claude CLI marketplace integration in `src/plugin.rs`.
