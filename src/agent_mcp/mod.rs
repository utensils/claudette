//! In-process MCP server that exposes Claudette-provided tools to the Claude
//! CLI. Lives as a stdio child of the CLI subprocess (spawned by the Tauri
//! parent via the `--agent-mcp` flag on its own binary) and forwards tool
//! invocations back to the parent over a token-authenticated socket.
//!
//! Layout:
//! - [`tools`] — individual tool implementations (one Rust module per tool).
//! - `protocol` (slice 4) — wire types for IPC + MCP JSON-RPC envelope.
//! - `bridge` (slice 5) — parent-side listener with RAII cleanup.
//! - `server` (slice 6) — stdio MCP server loop run by `--agent-mcp`.

pub mod bridge;
pub mod hook;
pub mod protocol;
pub mod server;
pub mod tools;

use serde::Serialize;

/// A built-in Claudette plugin — a Rust-implemented agent-callable surface
/// exposed via the in-process MCP bridge. Registered statically (no dynamic
/// discovery) so the settings UI has a stable, hand-curated list.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct BuiltinPlugin {
    /// Stable id, used as the setting-key suffix, the settings-UI key, and the
    /// MCP tool name (each builtin plugin maps to one always-available tool).
    pub name: &'static str,
    /// One-line title for the settings UI.
    pub title: &'static str,
    /// Longer description shown alongside the toggle.
    pub description: &'static str,
}

/// `app_settings` key for the experimental "Claudette MCP" feature, which gates
/// the agent-initiated interaction tools (`ask_user`, `request_review`,
/// `present_conclusion`) plus the system-prompt steering toward them. **Off by
/// default** — only the literal string `"true"` enables it — so the feature can
/// ship without changing behavior for anyone who hasn't opted in. Lives in the
/// Experimental settings section (not Plugins).
pub const CLAUDETTE_MCP_SETTING: &str = "claudette_mcp_enabled";

/// All built-in plugins shipped with Claudette. Add new ones here as the
/// agent-tool surface grows.
pub const BUILTIN_PLUGINS: &[BuiltinPlugin] = &[BuiltinPlugin {
    name: "send_to_user",
    title: "Agent Attachments",
    description: "Lets the agent deliver images, screenshots, PDFs, and text/data \
                  artifacts (plain text, CSV, JSON, Markdown) inline in chat. The agent \
                  reaches for this whenever you ask it to send, share, or show you a \
                  file — including artifacts produced by other tools (e.g. a Playwright \
                  screenshot, a generated CSV). Each type renders with a type-aware \
                  preview. Disable to remove the tool and stop the system prompt from \
                  nudging the agent to use it.",
}];

/// Whether the experimental "Claudette MCP" feature is enabled. **Off by
/// default**: absent or any value other than `"true"` reads as disabled, so the
/// agent-interaction tools and their prompt steering stay dark until the user
/// opts in via Settings → Experimental.
pub fn claudette_mcp_enabled(db: &crate::db::Database) -> bool {
    matches!(db.get_app_setting(CLAUDETTE_MCP_SETTING), Ok(Some(v)) if v == "true")
}

/// Settings key pattern: `builtin_plugin:{name}:enabled`. Absent key = enabled
/// (the default), the literal string `"false"` = disabled. Mirrors the
/// pattern used for Lua plugins.
pub fn builtin_plugin_setting_key(name: &str) -> String {
    format!("builtin_plugin:{name}:enabled")
}

/// Read whether a built-in plugin is currently enabled. Treats any read
/// error as "enabled" so a transient DB failure doesn't silently disable
/// a feature the user explicitly turned on.
pub fn is_builtin_plugin_enabled(db: &crate::db::Database, name: &str) -> bool {
    match db.get_app_setting(&builtin_plugin_setting_key(name)) {
        Ok(Some(v)) => v != "false",
        _ => true,
    }
}

/// App setting that gates rich data blocks in chat: the transcript drawing
/// ```` ```metrics ````, ```` ```chart ````, ```` ```table ```` and
/// ```` ```status ```` fences as data UI, and [`RICH_BLOCKS_NUDGE`] telling
/// agents they may write them. Absent = on; only the literal `"false"` turns
/// it off.
pub const RICH_BLOCKS_SETTING: &str = "rich_blocks_enabled";

/// Whether rich data blocks are enabled. **On by default**: absent, any value
/// other than `"false"`, or a read error all read as enabled, matching
/// [`is_builtin_plugin_enabled`].
pub fn rich_blocks_enabled(db: &crate::db::Database) -> bool {
    match db.get_app_setting(RICH_BLOCKS_SETTING) {
        Ok(Some(v)) => v != "false",
        _ => true,
    }
}

/// `send_to_user` nudge appended only when the Agent Attachments plugin is
/// enabled. The bare `tools/list` description isn't enough on its own — a
/// model can see the tool listed and still default to "save to disk" when
/// the user says "send me a screenshot". Worded as a positive instruction
/// with the supported-type allow-list and the failure-mode escape hatch
/// both spelled out, so the model doesn't reach for `send_to_user` on types
/// it can't deliver.
pub const SEND_TO_USER_NUDGE: &str = "\
Inline file delivery: this Claudette workspace exposes the MCP tool \
`mcp__claudette__send_to_user` (server `claudette`, tool `send_to_user`). \
When the user asks you to send / share / show them a file, call this tool \
with the absolute file path AFTER the file exists on disk. Saving a file \
to disk alone does NOT surface it to the user — the file only appears \
inline in chat once you invoke this tool. If you produced the file via \
another tool (e.g. a screenshot tool that wrote to a path), follow up \
with `send_to_user` to deliver it. \
Supported types: images (PNG/JPEG/GIF/WebP/SVG), PDF, plain text, CSV, \
JSON, Markdown — each with its own size cap. For any other type \
(binaries, archives, oversized files), do NOT call this tool; the call \
will be rejected. Instead, tell the user the absolute path on disk so \
they can open it manually.";

/// Scheduling + Monitor nudge for MCP-served harnesses (Claude / Codex).
/// Always appended, regardless of the Agent Attachments toggle — the MCP
/// server is now injected unconditionally, so scheduling discoverability
/// must not regress when the user disables `send_to_user`.
pub const MCP_SCHEDULING_NUDGE: &str = "\
Native scheduling: this server exposes `ScheduleWakeup`, `CronCreate`, \
`CronList`, `CronDelete`, and `Monitor`. Use `ScheduleWakeup` when you need \
Claudette to wake this chat later with a prompt. Use the cron tools for \
recurring routines. Use `Monitor` to subscribe to future output from a \
background Bash task instead of polling.";

/// System-prompt nudge for the interactive-prompt tools. Kept separate from
/// [`SEND_TO_USER_NUDGE`] so each feature's toggle gates only its own
/// guidance — disabling Agent Attachments must not strip the interaction
/// guidance, and vice versa.
///
/// Deliberately reiterates the mandate that [`claude_code_mcp_rules`] also
/// states: the model strongly defaults to its native `AskUserQuestion`, so the
/// steering toward our look-alike `mcp__claudette__ask_user` has to be repeated
/// and explicit to win.
pub const INTERACTION_PROMPT_NUDGE: &str = "\
Interactive user prompts (REQUIRED tools): this Claudette workspace exposes \
the MCP tools `mcp__claudette__ask_user`, `mcp__claudette__request_review`, \
and `mcp__claudette__present_conclusion` (server `claudette`). These are the \
required way to interact with the user in Claudette — use them in preference \
to plain chat text and in preference to any similarly-named built-in tool. \
- When you need the user to answer a question or choose between options, you \
MUST call `mcp__claudette__ask_user` (NOT the native `AskUserQuestion`) and \
wait for the answer; it renders interactive options and blocks until they \
respond. \
- Before acting on a plan or a consequential, hard-to-reverse decision, you \
MUST call `mcp__claudette__request_review` and wait for the user's verdict \
(approve / deny / suggest). \
- When you finish a unit of work, call `mcp__claudette__present_conclusion` \
with a concise summary of what you did — it is recorded in the transcript and \
shown to the user as a conclusion card. \
`ask_user` and `request_review` block on the user, so only call them when you \
genuinely need input — do not call them to narrate progress.";

/// System-prompt line telling agents they may draw numeric answers as rich
/// data blocks. Plain Markdown the chat renderer understands, so unlike the
/// sections above it does **not** depend on the Claudette MCP server and has no
/// resource to fetch: the schemas are inline. Gated on [`rich_blocks_enabled`].
pub const RICH_BLOCKS_NUDGE: &str = r#"Data blocks: when an answer centres on numbers you MAY draw them in a fenced block tagged `metrics`, `chart`, `table` or `status` holding JSON; chat renders it as UI. Prose stays the answer: put a sentence before each block saying what it shows. At most one block unless the user asked for a report; never for non-data content. `series` and `values` hold JSON numbers, not formatted strings.
- metrics: array of 1-4 {"label","value","delta"?,"tone"?:"better"|"worse"|"neutral","series"?:[numbers]}
- chart: {"type":"bar"|"line","title"?,"x":[...],"series":[{"name","values":[numbers],"unit"?}] (max 3),"highlight"?:{"x","label"?}}; the title states the finding.
- table: {"caption"?,"columns":[{"key","label","unit"?,"mono"?,"tone"?:"higher-is-better"|"lower-is-better" (delta cols only)}],"rows":[{...}] or "source":"workspace-relative .csv/.json path (never a URL)","sort"?:{"key","dir":"asc"|"desc"},"limit"?}; prefer "source" past ~30 rows.
- status: {"items":[{"name","state":"done"|"failed"|"running"|"queued","meta"?}]}"#;

/// System-prompt note used for factory subagent runs (`Implement`, `Fix`,
/// `Review`, `MergeReview`) in place of [`INTERACTION_PROMPT_NUDGE`].
/// Subagents work autonomously and report to the factory lead, never directly
/// to the human owner.
pub const FACTORY_SUBAGENT_INTERACTION_NOTE: &str = "\
Factory subagent communication: you are running as a subagent in a software \
factory managed by a lead agent, not an interactive chat with the human owner. \
Do not address the human owner directly. Make sensible defaults when the spec \
is unambiguous and complete your task independently. If you genuinely must ask \
a question or request approval via a prompt tool, it is routed to the factory \
lead to decide, not the human owner.";

/// Build the combined system-prompt nudge for a factory subagent session.
/// Omits [`INTERACTION_PROMPT_NUDGE`] (which tells ordinary chats to block on
/// "the user") and includes [`FACTORY_SUBAGENT_INTERACTION_NOTE`] instead.
#[must_use]
pub fn compose_factory_subagent_mcp_nudge(
    send_to_user_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let mut parts: Vec<&str> = vec![
        MCP_SCHEDULING_NUDGE,
        tools::progress::GUIDANCE,
        FACTORY_SUBAGENT_INTERACTION_NOTE,
    ];
    if send_to_user_enabled {
        parts.push(SEND_TO_USER_NUDGE);
    }
    if rich_blocks_enabled {
        parts.push(RICH_BLOCKS_NUDGE);
    }
    parts.join("\n\n")
}

/// Harness-aware [`compose_factory_subagent_mcp_nudge`]. Antigravity registers
/// MCP tools with single underscores (`mcp_claudette_*`), mirroring
/// [`compose_mcp_nudge_for_harness`]; every other harness is unchanged.
#[must_use]
pub fn compose_factory_subagent_mcp_nudge_for_harness(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
    send_to_user_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let base = compose_factory_subagent_mcp_nudge(send_to_user_enabled, rich_blocks_enabled);
    if harness == crate::agent_backend::AgentBackendRuntimeHarness::AntigravityAcp {
        base.replace("mcp__claudette__", "mcp_claudette_")
    } else {
        base
    }
}

/// Harness-appropriate factory subagent rules, deciding which harnesses get
/// rules exactly as [`harness_mcp_rules`] does: Claude Code gets
/// [`claude_code_factory_subagent_rules`]; Antigravity gets the factory-lead
/// routing rule without Claude's `ExitPlanMode` plan-mode reminder (it has no
/// such tool); Codex and generic ACP get `None`.
#[must_use]
pub fn factory_subagent_rules(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
) -> Option<String> {
    match harness {
        crate::agent_backend::AgentBackendRuntimeHarness::ClaudeCode => {
            Some(claude_code_factory_subagent_rules())
        }
        crate::agent_backend::AgentBackendRuntimeHarness::AntigravityAcp => {
            Some(format!("## Rules\n\n{FACTORY_SUBAGENT_ROUTING_RULE}"))
        }
        crate::agent_backend::AgentBackendRuntimeHarness::CodexAppServer
        | crate::agent_backend::AgentBackendRuntimeHarness::Acp => None,
    }
}

const FACTORY_SUBAGENT_ROUTING_RULE: &str = "- You are a factory subagent. Do not address the human owner directly; make sensible defaults when unambiguous, and know that any question or approval prompt goes to the factory lead, not the human owner.";

/// Claude-CLI-only prompt rules for a factory subagent session. Replaces the
/// ordinary-chat "ask the user" mandate with factory-lead routing guidance
/// while keeping the plan-mode reminder.
pub fn claude_code_factory_subagent_rules() -> String {
    "## Rules\n\n\
- You are a factory subagent. Do not address the human owner directly; make sensible defaults when unambiguous, and know that any question or approval prompt goes to the factory lead, not the human owner.\n\
- Before complaining about a permissions error or denied tool call, check whether you are in plan mode. If you are in plan mode, you must exit plan mode (via `ExitPlanMode`) before retrying — many tools are intentionally blocked while planning."
        .to_string()
}

/// Build the combined system-prompt nudge for the Claudette MCP tools.
/// [`MCP_SCHEDULING_NUDGE`] is always included — the server is injected
/// unconditionally so scheduling stays discoverable regardless of toggles.
/// The attachment section is gated on the `send_to_user` builtin toggle and
/// the interaction section on the experimental `claudette_mcp_enabled` flag,
/// so each is steered only when actually available. [`RICH_BLOCKS_NUDGE`] is not
/// an MCP feature (it is plain Markdown in the reply) but rides along here so
/// every harness that receives the composed nudge gets it; it is gated on
/// [`rich_blocks_enabled`].
#[must_use]
pub fn compose_mcp_nudge(
    send_to_user_enabled: bool,
    agent_interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let mut parts: Vec<&str> = vec![MCP_SCHEDULING_NUDGE, tools::progress::GUIDANCE];
    if send_to_user_enabled {
        parts.push(SEND_TO_USER_NUDGE);
    }
    if agent_interaction_enabled {
        parts.push(INTERACTION_PROMPT_NUDGE);
    }
    if rich_blocks_enabled {
        parts.push(RICH_BLOCKS_NUDGE);
    }
    parts.join("\n\n")
}

/// Build the combined system-prompt nudge for a specific agent harness.
/// Antigravity registers MCP tools with single underscores (`mcp_claudette_*`)
/// rather than Claude's double underscores (`mcp__claudette__*`).
#[must_use]
pub fn compose_mcp_nudge_for_harness(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
    send_to_user_enabled: bool,
    agent_interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let base = compose_mcp_nudge(
        send_to_user_enabled,
        agent_interaction_enabled,
        rich_blocks_enabled,
    );
    if harness == crate::agent_backend::AgentBackendRuntimeHarness::AntigravityAcp {
        base.replace("mcp__claudette__", "mcp_claudette_")
    } else {
        base
    }
}

/// Harness-appropriate system-prompt rules:
/// - Claude Code gets `claude_code_mcp_rules` (`AskUserQuestion` / `ExitPlanMode`
///   or `mcp__claudette__*`).
/// - Antigravity ACP gets `antigravity_mcp_rules` (`ask_question` / `update_steps`
///   or `mcp_claudette_*`), without referencing non-existent Claude tools.
/// - Other harnesses (Codex, generic ACP) get `None`.
#[must_use]
pub fn harness_mcp_rules(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
    agent_interaction_enabled: bool,
) -> Option<String> {
    match harness {
        crate::agent_backend::AgentBackendRuntimeHarness::ClaudeCode => {
            Some(claude_code_mcp_rules(agent_interaction_enabled))
        }
        crate::agent_backend::AgentBackendRuntimeHarness::AntigravityAcp => {
            Some(antigravity_mcp_rules(agent_interaction_enabled))
        }
        crate::agent_backend::AgentBackendRuntimeHarness::CodexAppServer
        | crate::agent_backend::AgentBackendRuntimeHarness::Acp => None,
    }
}

/// Antigravity-specific prompt rules aligned with `agy`'s actual tool surface
/// (`ask_question`, `update_steps`, and `mcp_claudette_*`).
pub fn antigravity_mcp_rules(agent_interaction_enabled: bool) -> String {
    let interaction_rules = if agent_interaction_enabled {
        "- Whenever you need the user to answer a question or choose between options — no matter how minor — call `mcp_claudette_ask_user` and wait for the answer rather than asking in plain text.\n\
- Before acting on a plan or any consequential, hard-to-reverse decision, call `mcp_claudette_request_review` and wait for the user's verdict (approve / deny / suggest).\n\
- When you finish a unit of work, call `mcp_claudette_present_conclusion` with a concise summary so it is recorded for the user."
    } else {
        "- Whenever you have a clarifying question for the user, use the `ask_question` tool rather than asking in plain text."
    };
    format!(
        "## Rules\n\n{interaction_rules}\n- For multi-step tasks, keep your progress visible using `update_steps` and share brief, one-sentence updates between major phases so the user can follow along in chat."
    )
}

/// Claude-CLI-only prompt rules, appended for Claude Code sessions only (Codex
/// passes `None` — they don't expose these tools, and pointing a qwen / GPT
/// model at tools that aren't registered confuses its capability self-model).
///
/// The question / decision mandate is gated on `agent_interaction_enabled`
/// (sourced from the experimental [`CLAUDETTE_MCP_SETTING`], **off by default**):
/// - **enabled** (opt-in): the model is told to use *our* tools
///   (`mcp__claudette__ask_user` / `request_review` / `present_conclusion`) and
///   explicitly NOT the look-alike native `AskUserQuestion`. The model defaults
///   hard to its native tool, so we both amend the old native mandate and state
///   the new one imperatively here (and again in [`INTERACTION_PROMPT_NUDGE`]).
/// - **disabled** (default): falls back to the native `AskUserQuestion` mandate
///   so the model still asks via a tool rather than plain text — i.e. exactly
///   the pre-feature behavior.
///
/// The plan-mode rule is always present: `ExitPlanMode` is the real mechanism
/// for leaving the CLI's `--permission-mode plan`, independent of (and not
/// replaced by) our `request_review` tool.
pub fn claude_code_mcp_rules(agent_interaction_enabled: bool) -> String {
    let interaction_rules = if agent_interaction_enabled {
        "- Whenever you need the user to answer a question or choose between options — no matter how minor — you MUST call the `mcp__claudette__ask_user` tool and wait for the answer. Do NOT ask in plain text, and do NOT use the native `AskUserQuestion` tool — `mcp__claudette__ask_user` is the required path.\n\
- Before acting on a plan or any consequential, hard-to-reverse decision, you MUST call `mcp__claudette__request_review` and wait for the user's verdict (approve / deny / suggest).\n\
- When you finish a unit of work, call `mcp__claudette__present_conclusion` with a concise summary so it is recorded for the user."
    } else {
        "- Whenever you have a question for the user — no matter how minor — you MUST use the `AskUserQuestion` tool. No exceptions: do not ask questions in plain text output."
    };
    format!(
        "## Rules\n\n{interaction_rules}\n- Before complaining about a permissions error or denied tool call, check whether you are in plan mode. If you are in plan mode, you must exit plan mode (via `ExitPlanMode`) before retrying — many tools are intentionally blocked while planning."
    )
}

#[cfg(test)]
mod builtin_tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn defaults_to_enabled_when_setting_absent() {
        let db = Database::open_in_memory().unwrap();
        assert!(is_builtin_plugin_enabled(&db, "send_to_user"));
    }

    #[test]
    fn disabled_when_setting_false() {
        let db = Database::open_in_memory().unwrap();
        db.set_app_setting(&builtin_plugin_setting_key("send_to_user"), "false")
            .unwrap();
        assert!(!is_builtin_plugin_enabled(&db, "send_to_user"));
    }

    #[test]
    fn enabled_when_setting_true_or_anything_else() {
        let db = Database::open_in_memory().unwrap();
        db.set_app_setting(&builtin_plugin_setting_key("send_to_user"), "true")
            .unwrap();
        assert!(is_builtin_plugin_enabled(&db, "send_to_user"));
    }

    #[test]
    fn nudge_with_send_to_user_enabled_contains_both_blocks() {
        // Toggle on → scheduling + send_to_user, joined with a blank
        // line. Splitting the two strings (rather than emitting one
        // bundled `SYSTEM_PROMPT_NUDGE`) is what keeps scheduling
        // discoverable when a user disables Agent Attachments.
        let composed = compose_mcp_nudge(true, false, false);
        assert!(composed.contains("ScheduleWakeup"));
        assert!(composed.contains("Monitor"));
        assert!(composed.contains("send_to_user"));
        assert!(composed.contains("\n\n"));
    }

    #[test]
    fn nudge_with_send_to_user_disabled_keeps_scheduling_block() {
        // Toggle off → scheduling/Monitor guidance is still injected
        // (the MCP server is unconditional), but the file-delivery
        // paragraph is stripped. Pins the decoupling fix Copilot
        // flagged on #980.
        let composed = compose_mcp_nudge(false, false, false);
        assert!(composed.contains("ScheduleWakeup"));
        assert!(composed.contains("Monitor"));
        assert!(!composed.contains("send_to_user"));
        assert!(!composed.contains("Inline file delivery"));
    }

    #[test]
    fn key_format_is_stable() {
        assert_eq!(
            builtin_plugin_setting_key("send_to_user"),
            "builtin_plugin:send_to_user:enabled"
        );
    }

    #[test]
    fn registered_plugin_has_user_facing_name() {
        // The settings UI shows `title`, not `name`. Make sure every entry's
        // title is human-readable (no underscores, capitalized).
        for p in BUILTIN_PLUGINS {
            assert!(
                !p.title.contains('_'),
                "title should be human-readable: {}",
                p.title
            );
            assert!(p.title.starts_with(|c: char| c.is_uppercase()));
            assert!(!p.description.is_empty());
        }
        assert!(BUILTIN_PLUGINS.iter().any(|p| p.name == "send_to_user"));
    }

    #[test]
    fn claudette_mcp_experimental_flag_defaults_off() {
        let db = Database::open_in_memory().unwrap();
        // Absent setting → feature is OFF (the whole point of the experimental gate).
        assert!(!claudette_mcp_enabled(&db));
        // Only the literal "true" turns it on.
        db.set_app_setting(CLAUDETTE_MCP_SETTING, "false").unwrap();
        assert!(!claudette_mcp_enabled(&db));
        db.set_app_setting(CLAUDETTE_MCP_SETTING, "true").unwrap();
        assert!(claudette_mcp_enabled(&db));
    }

    #[test]
    fn compose_mcp_nudge_gates_each_section_independently() {
        // Both on → both sections present.
        let both = compose_mcp_nudge(true, true, false);
        assert!(both.contains("send_to_user"));
        assert!(both.contains("ask_user"));

        // Only interaction → no attachment nudge.
        let only_interaction = compose_mcp_nudge(false, true, false);
        assert!(only_interaction.contains("ask_user"));
        assert!(!only_interaction.contains("Inline file delivery"));

        // Only attachments → no interaction nudge.
        let only_attach = compose_mcp_nudge(true, false, false);
        assert!(only_attach.contains("send_to_user"));
        assert!(!only_attach.contains("Interactive user prompts"));

        // Neither → scheduling guidance only (the server is always injected).
        let neither = compose_mcp_nudge(false, false, false);
        assert!(neither.contains("ScheduleWakeup"));
        assert!(neither.contains(tools::progress::NAME));
        assert!(!neither.contains("Inline file delivery"));
        assert!(!neither.contains("Interactive user prompts"));
        assert!(!neither.contains(RICH_BLOCKS_NUDGE));

        // Rich blocks only → its section, independent of the MCP toggles.
        let only_rich = compose_mcp_nudge(false, false, true);
        assert!(only_rich.contains(RICH_BLOCKS_NUDGE));
        assert!(!only_rich.contains("Inline file delivery"));
        assert!(!only_rich.contains("Interactive user prompts"));

        // Everything on → all three gated sections present.
        let all = compose_mcp_nudge(true, true, true);
        assert!(all.contains("Inline file delivery"));
        assert!(all.contains("Interactive user prompts"));
        assert!(all.contains(RICH_BLOCKS_NUDGE));

        // MCP sections on, rich blocks off → no data-block guidance.
        let no_rich = compose_mcp_nudge(true, true, false);
        assert!(!no_rich.contains(RICH_BLOCKS_NUDGE));
        assert!(!no_rich.contains("- metrics:"));
    }

    #[test]
    fn rich_blocks_enabled_defaults_on_and_only_false_disables() {
        let db = Database::open_in_memory().unwrap();
        // Absent setting → on.
        assert!(rich_blocks_enabled(&db));
        db.set_app_setting(RICH_BLOCKS_SETTING, "false").unwrap();
        assert!(!rich_blocks_enabled(&db));
        db.set_app_setting(RICH_BLOCKS_SETTING, "true").unwrap();
        assert!(rich_blocks_enabled(&db));
        // Anything but the literal "false" reads as on.
        db.set_app_setting(RICH_BLOCKS_SETTING, "").unwrap();
        assert!(rich_blocks_enabled(&db));
    }

    #[test]
    fn rich_blocks_setting_key_is_stable() {
        // Persisted key shared with the frontend toggle; renaming it would
        // silently reset every user's choice.
        assert_eq!(RICH_BLOCKS_SETTING, "rich_blocks_enabled");
    }

    #[test]
    fn composed_system_prompt_includes_rich_blocks_only_when_enabled() {
        let on = crate::global_prompt::compose_system_prompt(
            Some("repo rules"),
            Some(&compose_mcp_nudge(false, false, true)),
            None,
        )
        .unwrap();
        assert!(on.contains(RICH_BLOCKS_NUDGE));
        assert!(on.contains("repo rules"));

        let off = crate::global_prompt::compose_system_prompt(
            Some("repo rules"),
            Some(&compose_mcp_nudge(false, false, false)),
            None,
        )
        .unwrap();
        assert!(!off.contains(RICH_BLOCKS_NUDGE));
        assert!(!off.contains("Data blocks:"));
    }

    #[test]
    fn rich_blocks_nudge_names_every_kind_and_stays_compact() {
        for kind in ["metrics", "chart", "table", "status"] {
            assert!(
                RICH_BLOCKS_NUDGE.contains(&format!("- {kind}:")),
                "missing schema line for {kind}"
            );
        }
        // Not an MCP feature: must not point the agent at any MCP tool.
        assert!(!RICH_BLOCKS_NUDGE.contains("mcp__"));
        // Rough budget (~4 chars per token): keep it well under ~300 tokens.
        assert!(
            RICH_BLOCKS_NUDGE.len() < 1200,
            "nudge grew to {} chars",
            RICH_BLOCKS_NUDGE.len()
        );
    }

    #[test]
    fn antigravity_rules_and_nudge_match_antigravity_tool_surface() {
        use crate::agent_backend::AgentBackendRuntimeHarness;

        let rules = harness_mcp_rules(AgentBackendRuntimeHarness::AntigravityAcp, false)
            .expect("antigravity gets harness rules");
        assert!(rules.contains("ask_question"));
        assert!(rules.contains("update_steps"));
        assert!(!rules.contains("AskUserQuestion"));
        assert!(!rules.contains("ExitPlanMode"));

        let nudge = compose_mcp_nudge_for_harness(
            AgentBackendRuntimeHarness::AntigravityAcp,
            true,
            true,
            true,
        );
        assert!(nudge.contains("mcp_claudette_send_to_user"));
        assert!(nudge.contains("mcp_claudette_ask_user"));
        assert!(!nudge.contains("mcp__claudette__"));
    }

    #[test]
    fn factory_subagent_nudge_and_rules_route_to_lead_not_human_owner() {
        let nudge = compose_factory_subagent_mcp_nudge(true, false);
        assert!(nudge.contains("factory lead"));
        assert!(!nudge.contains("Interactive user prompts"));
        assert!(!nudge.contains("mcp__claudette__ask_user"));
        assert!(!nudge.contains("mcp__claudette__request_review"));
        assert!(nudge.contains("send_to_user"));

        let rules = claude_code_factory_subagent_rules();
        assert!(rules.contains("factory lead"));
        assert!(!rules.contains("MUST use the `AskUserQuestion`"));
        assert!(!rules.contains("mcp__claudette__ask_user"));
        assert!(rules.contains("ExitPlanMode"));
    }

    #[test]
    fn factory_subagent_harness_variants_match_harness_policy() {
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        // Claude output is byte-identical to the harness-agnostic originals.
        assert_eq!(
            compose_factory_subagent_mcp_nudge_for_harness(H::ClaudeCode, true, true),
            compose_factory_subagent_mcp_nudge(true, true)
        );
        assert_eq!(
            factory_subagent_rules(H::ClaudeCode),
            Some(claude_code_factory_subagent_rules())
        );
        // Antigravity: single-underscore tools, no Claude-only plan mode.
        let nudge = compose_factory_subagent_mcp_nudge_for_harness(H::AntigravityAcp, true, true);
        assert!(nudge.contains("mcp_claudette_send_to_user"));
        assert!(!nudge.contains("mcp__claudette__"));
        assert!(!nudge.contains("ExitPlanMode"));
        // The Claude rules open with the shared routing rule, so the two
        // copies of that sentence cannot drift apart.
        assert!(
            claude_code_factory_subagent_rules()
                .starts_with(&format!("## Rules\n\n{FACTORY_SUBAGENT_ROUTING_RULE}\n"))
        );
        let rules = factory_subagent_rules(H::AntigravityAcp).expect("antigravity rules");
        assert!(rules.contains("factory lead"));
        assert!(!rules.contains("ExitPlanMode"));
        assert!(!rules.contains("mcp__claudette__"));
        // Same None policy as harness_mcp_rules.
        assert!(factory_subagent_rules(H::CodexAppServer).is_none());
        assert!(factory_subagent_rules(H::Acp).is_none());
    }
}
