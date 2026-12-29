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
pub mod documents;
pub mod hook;
pub mod launch;
pub mod protocol;
pub mod resources;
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

/// App setting that gates rich blocks in chat: the transcript drawing the
/// block fences (```` ```metrics ````, ```` ```choice ````, ...) as UI,
/// [`RICH_BLOCKS_NUDGE`] telling agents they may write them, and the
/// [`resources::RICH_BLOCKS_URI`] resource. Absent = on; only the literal
/// `"false"` turns it off.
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

/// System-prompt section telling agents they may answer with rich blocks:
/// plain Markdown fences the chat renderer draws, so it works in any harness.
/// The four data blocks and the four most-used decision blocks have one-line
/// schemas inline; the full schemas for all eleven are the MCP resource
/// [`resources::RICH_BLOCKS_URI`], which the inline schemas do not depend on
/// (not every harness reads MCP resources). Paid for on every turn, so keep it
/// tight; `rich_blocks_nudge_text_is_pinned` fails on any edit. Gated on
/// [`rich_blocks_enabled`], like the resource.
pub const RICH_BLOCKS_NUDGE: &str = r#"Rich blocks: you MAY draw part of an answer as a fenced block tagged with a block name below, holding JSON; chat draws it. Prose stays the answer: put a sentence before each block saying what it shows (a decision answer may open with its callout). One block per answer is the default; a decision answer may carry a callout, a choice and one supporting block; four is the ceiling, reports included. Apart from a callout, never use a block for what one sentence says. `series` and `values` hold JSON numbers, not formatted strings.
When the user has a decision to make in their own time, use these instead of the question tool: open with one ```callout (kind ask), then a ```choice with the options on the same criteria, and say which you recommend in prose; their pick arrives as a quoted reply. Cite code with ```code and a commit instead of pasting it. Schema: claudette://rich-blocks
- metrics: array of 1-4 {"label","value","delta"?,"tone"?:"better"|"worse"|"neutral","series"?:[numbers]}, or {"tiles":[...],"source"?:"label, never a URL","as_of"?}
- chart: {"type":"bar"|"line","title"?,"x":[...],"series":[{"name","values":[numbers],"unit"?}] (max 3),"highlight"?:{"x","label"?},"source"?:"label"}; the title states the finding.
- table: {"caption"?,"columns":[{"key","label","unit"?,"mono"?,"tone"?:"higher-is-better"|"lower-is-better" (delta cols only)}],"rows":[{...}] or "source":"workspace .csv/.json path to load rows from","sort"?:{"key","dir":"asc"|"desc"},"limit"?}; prefer a path past ~30 rows; with inline rows cite as "source":{"label"}.
- status: {"items":[{"name","state":"done"|"failed"|"running"|"queued","meta"?}]}
- callout: {"kind":"ask"|"risk"|"note"|"caveat","text" (max 400 chars),"by"? (max 40)}
- choice: {"caption","criteria":[1-8],"options":[2-4 {"id" (max 8 chars),"name","cells":[one non-blank per criterion, "-" if none],"recommended"?:true}]}; at most one recommended.
- code: {"path","commit"?:"7-40 hex","lines":[from,to] (max 200 lines),"highlight"?:[from,to]}
- plan: {"caption","unit":"day"|"week","steps":[1-12 {"name","start":offset from today (0) or "Mon".."Sun" (unit day),"days":1-14 or "weeks":1-12 (per unit),"visible"?:true}]}; at most one visible.
- decision, compare, annotate: see claudette://rich-blocks."#;

/// System-prompt nudge for Claudette documents: what they are for, how they
/// differ from a rich block and from `send_to_user`, and the search, guide and
/// revise habits. The guide itself is a tool (`doc_guide`), not prompt text.
/// Tool names are the bare ones; present only when
/// [`crate::documents::settings::documents_enabled`].
pub const DOCS_NUDGE: &str = "\
Documents: you can publish a document, self-contained HTML the user can reopen, \
search and ask you to revise. Use one for a report, explainer, plan or dashboard \
worth keeping. For a few numbers in your reply use a data block; to hand over a \
file that already exists use `send_to_user`. Search with `doc_search` before \
creating, call `doc_guide` once for the theme and rules, and revise with \
`doc_edit` and a one-line `change_summary`.";

/// Appended after [`DOCS_NUDGE`] for Claude Code sessions when the artifacts
/// mode is "prefer documents".
pub const DOCS_PREFER_NUDGE: &str = "\
When you could publish either a Claudette document or a Claude artifact, publish \
the document.";

/// How [`compose_mcp_nudge`] treats documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DocumentsNudge {
    /// Documents are disabled or unavailable: nothing is added.
    #[default]
    Off,
    /// [`DOCS_NUDGE`] only.
    On,
    /// [`DOCS_NUDGE`] plus [`DOCS_PREFER_NUDGE`] (Claude Code, "prefer
    /// documents").
    OnPreferOverClaudeArtifacts,
}

impl DocumentsNudge {
    /// Read the documents settings. `claude_code` is true for sessions run by
    /// the Claude Code harness, the only one with its own artifacts.
    #[must_use]
    pub fn from_settings(db: &crate::db::Database, claude_code: bool) -> Self {
        use crate::documents::settings as docs;
        if !docs::documents_enabled(db) {
            return Self::Off;
        }
        if claude_code
            && docs::claude_artifacts_mode(db) == crate::model::ClaudeArtifactsMode::PreferDocuments
        {
            Self::OnPreferOverClaudeArtifacts
        } else {
            Self::On
        }
    }

    /// [`Self::from_settings`] for one chat session: `Off` in a review
    /// session, whose document writes are refused (and when that can't be
    /// read, which refuses them too).
    #[must_use]
    pub fn for_session(db: &crate::db::Database, chat_session_id: &str, claude_code: bool) -> Self {
        match crate::factory::orchestration::document_write_refusal(db, chat_session_id) {
            Ok(None) => Self::from_settings(db, claude_code),
            Ok(Some(_)) | Err(_) => Self::Off,
        }
    }
}

/// Which optional sections [`compose_mcp_nudge`] adds. [`MCP_SCHEDULING_NUDGE`]
/// is always included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct McpNudgeOptions {
    /// The `send_to_user` builtin toggle.
    pub send_to_user: bool,
    /// The experimental `claudette_mcp_enabled` flag.
    pub interaction: bool,
    /// [`rich_blocks_enabled`].
    pub rich_blocks: bool,
    /// Documents settings, via [`DocumentsNudge::from_settings`].
    pub documents: DocumentsNudge,
}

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
    let rich_blocks = rich_blocks_nudge_for_subagent();
    let mut parts: Vec<&str> = vec![
        MCP_SCHEDULING_NUDGE,
        tools::progress::GUIDANCE,
        FACTORY_SUBAGENT_INTERACTION_NOTE,
    ];
    if send_to_user_enabled {
        parts.push(SEND_TO_USER_NUDGE);
    }
    if rich_blocks_enabled {
        parts.push(&rich_blocks);
    }
    parts.join("\n\n")
}

/// The sentence in [`RICH_BLOCKS_NUDGE`] that steers a decision at the user.
/// Factory subagents are told not to address the human owner, so their copy
/// of the nudge leaves it out ([`rich_blocks_nudge_for_subagent`]).
const RICH_BLOCKS_DECIDE_SENTENCE: &str = "When the user has a decision to make in their own time, use these instead of the question tool: open with one ```callout (kind ask), then a ```choice with the options on the same criteria, and say which you recommend in prose; their pick arrives as a quoted reply. ";

/// [`RICH_BLOCKS_NUDGE`] without [`RICH_BLOCKS_DECIDE_SENTENCE`]: the block
/// limit, the code-citation sentence, the resource pointer and every schema
/// stay.
fn rich_blocks_nudge_for_subagent() -> String {
    RICH_BLOCKS_NUDGE.replacen(RICH_BLOCKS_DECIDE_SENTENCE, "", 1)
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
/// so each is steered only when actually available. [`RICH_BLOCKS_NUDGE`] is
/// plain Markdown in the reply, not an MCP tool, but rides along here so every
/// harness that receives the composed nudge gets it; it is gated on
/// [`rich_blocks_enabled`], as is the MCP resource it points at. [`DOCS_NUDGE`] follows it when documents are
/// enabled and available.
#[must_use]
pub fn compose_mcp_nudge(opts: McpNudgeOptions) -> String {
    let mut parts: Vec<&str> = vec![MCP_SCHEDULING_NUDGE, tools::progress::GUIDANCE];
    if opts.send_to_user {
        parts.push(SEND_TO_USER_NUDGE);
    }
    let interaction_with_blocks;
    if opts.interaction {
        if opts.rich_blocks {
            interaction_with_blocks = interaction_nudge_with_blocks();
            parts.push(&interaction_with_blocks);
        } else {
            parts.push(INTERACTION_PROMPT_NUDGE);
        }
    }
    if opts.rich_blocks {
        parts.push(RICH_BLOCKS_NUDGE);
    }
    match opts.documents {
        DocumentsNudge::Off => {}
        DocumentsNudge::On => parts.push(DOCS_NUDGE),
        DocumentsNudge::OnPreferOverClaudeArtifacts => {
            parts.push(DOCS_NUDGE);
            parts.push(DOCS_PREFER_NUDGE);
        }
    }
    parts.join("\n\n")
}

/// Build the combined system-prompt nudge for a specific agent harness.
/// Antigravity registers MCP tools with single underscores (`mcp_claudette_*`)
/// rather than Claude's double underscores (`mcp__claudette__*`).
#[must_use]
pub fn compose_mcp_nudge_for_harness(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
    opts: McpNudgeOptions,
) -> String {
    let base = compose_mcp_nudge(opts);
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
    harness_mcp_rules_with_blocks(harness, agent_interaction_enabled, false)
}

/// [`harness_mcp_rules`] for a session whose system prompt carries
/// [`RICH_BLOCKS_NUDGE`] when `rich_blocks_enabled`: the question mandate then
/// carves out a decision the user can make in their own time
/// ([`RICH_BLOCKS_DECISION_RULE`]). With rich blocks off the rules are byte
/// for byte those of [`harness_mcp_rules`]. Codex and generic ACP get no
/// rules either way; the nudge's own decision sentence steers them.
#[must_use]
pub fn harness_mcp_rules_with_blocks(
    harness: crate::agent_backend::AgentBackendRuntimeHarness,
    agent_interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> Option<String> {
    match harness {
        crate::agent_backend::AgentBackendRuntimeHarness::ClaudeCode => Some(
            claude_code_mcp_rules_with_blocks(agent_interaction_enabled, rich_blocks_enabled),
        ),
        crate::agent_backend::AgentBackendRuntimeHarness::AntigravityAcp => Some(
            antigravity_mcp_rules_with_blocks(agent_interaction_enabled, rich_blocks_enabled),
        ),
        crate::agent_backend::AgentBackendRuntimeHarness::CodexAppServer
        | crate::agent_backend::AgentBackendRuntimeHarness::Acp => None,
    }
}

/// [`INTERACTION_PROMPT_NUDGE`] followed by the same carve-out as the rules
/// ([`RICH_BLOCKS_DECISION_RULE`], naming `mcp__claudette__ask_user`), for a
/// session that has both the interaction tools and rich blocks. With rich
/// blocks off the interaction nudge is used unchanged.
fn interaction_nudge_with_blocks() -> String {
    let rule = RICH_BLOCKS_DECISION_RULE.replace("{tool}", "`mcp__claudette__ask_user`");
    let sentence = rule.strip_prefix("- ").unwrap_or(&rule);
    format!("{INTERACTION_PROMPT_NUDGE} {sentence}")
}

/// The rule added after the question mandate when rich blocks are on, with
/// `{tool}` the harness's question tool. It points at the wording of
/// [`RICH_BLOCKS_DECIDE_SENTENCE`]; the question tool stays the only blocking
/// prompt, for when the agent cannot continue without an answer.
const RICH_BLOCKS_DECISION_RULE: &str = "- Exception: a decision the user can make in their own time, where options need comparing or evidence showing, is not a question for {tool}. Present it in chat with rich blocks as the Rich blocks section says: a ```callout of kind ask, then a ```choice (each holding valid JSON matching the schema below), and your recommendation in prose. The user's pick arrives as a quoted reply. Use {tool} for such a decision only when you cannot continue without the answer; every other question, approval or confirmation still goes through {tool}.";

/// `rules` (a `## Rules` block) with [`RICH_BLOCKS_DECISION_RULE`] inserted
/// right after its first rule, the question mandate.
fn with_decision_rule(rules: &str, question_tool: &str) -> String {
    let rule = RICH_BLOCKS_DECISION_RULE.replace("{tool}", question_tool);
    let header = "## Rules\n\n";
    let body = rules.strip_prefix(header).unwrap_or(rules);
    match body.find("\n- ") {
        Some(end) => format!("{header}{}\n{rule}{}", &body[..end], &body[end..]),
        None => format!("{header}{body}\n{rule}"),
    }
}

/// [`antigravity_mcp_rules`] with the rich blocks carve-out when
/// `rich_blocks_enabled`.
#[must_use]
pub fn antigravity_mcp_rules_with_blocks(
    agent_interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let rules = antigravity_mcp_rules(agent_interaction_enabled);
    if !rich_blocks_enabled {
        return rules;
    }
    let tool = if agent_interaction_enabled {
        "`mcp_claudette_ask_user`"
    } else {
        "`ask_question`"
    };
    with_decision_rule(&rules, tool)
}

/// [`claude_code_mcp_rules`] with the rich blocks carve-out when
/// `rich_blocks_enabled`.
#[must_use]
pub fn claude_code_mcp_rules_with_blocks(
    agent_interaction_enabled: bool,
    rich_blocks_enabled: bool,
) -> String {
    let rules = claude_code_mcp_rules(agent_interaction_enabled);
    if !rich_blocks_enabled {
        return rules;
    }
    let tool = if agent_interaction_enabled {
        "`mcp__claudette__ask_user`"
    } else {
        "`AskUserQuestion`"
    };
    with_decision_rule(&rules, tool)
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
        let composed = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: true,
            interaction: false,
            rich_blocks: false,
            ..Default::default()
        });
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
        let composed = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: false,
            interaction: false,
            rich_blocks: false,
            ..Default::default()
        });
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
        let both = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: true,
            interaction: true,
            rich_blocks: false,
            ..Default::default()
        });
        assert!(both.contains("send_to_user"));
        assert!(both.contains("ask_user"));

        // Only interaction → no attachment nudge.
        let only_interaction = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: false,
            interaction: true,
            rich_blocks: false,
            ..Default::default()
        });
        assert!(only_interaction.contains("ask_user"));
        assert!(!only_interaction.contains("Inline file delivery"));

        // Only attachments → no interaction nudge.
        let only_attach = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: true,
            interaction: false,
            rich_blocks: false,
            ..Default::default()
        });
        assert!(only_attach.contains("send_to_user"));
        assert!(!only_attach.contains("Interactive user prompts"));

        // Neither → scheduling guidance only (the server is always injected).
        let neither = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: false,
            interaction: false,
            rich_blocks: false,
            ..Default::default()
        });
        assert!(neither.contains("ScheduleWakeup"));
        assert!(neither.contains(tools::progress::NAME));
        assert!(!neither.contains("Inline file delivery"));
        assert!(!neither.contains("Interactive user prompts"));
        assert!(!neither.contains(RICH_BLOCKS_NUDGE));

        // Rich blocks only → its section, independent of the MCP toggles.
        let only_rich = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: false,
            interaction: false,
            rich_blocks: true,
            ..Default::default()
        });
        assert!(only_rich.contains(RICH_BLOCKS_NUDGE));
        assert!(!only_rich.contains("Inline file delivery"));
        assert!(!only_rich.contains("Interactive user prompts"));

        // Everything on → all three gated sections present.
        let all = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: true,
            interaction: true,
            rich_blocks: true,
            ..Default::default()
        });
        assert!(all.contains("Inline file delivery"));
        assert!(all.contains("Interactive user prompts"));
        assert!(all.contains(RICH_BLOCKS_NUDGE));

        // MCP sections on, rich blocks off → no data-block guidance.
        let no_rich = compose_mcp_nudge(McpNudgeOptions {
            send_to_user: true,
            interaction: true,
            rich_blocks: false,
            ..Default::default()
        });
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
            Some(&compose_mcp_nudge(McpNudgeOptions {
                send_to_user: false,
                interaction: false,
                rich_blocks: true,
                ..Default::default()
            })),
            None,
        )
        .unwrap();
        assert!(on.contains(RICH_BLOCKS_NUDGE));
        assert!(on.contains("repo rules"));

        let off = crate::global_prompt::compose_system_prompt(
            Some("repo rules"),
            Some(&compose_mcp_nudge(McpNudgeOptions {
                send_to_user: false,
                interaction: false,
                rich_blocks: false,
                ..Default::default()
            })),
            None,
        )
        .unwrap();
        assert!(!off.contains(RICH_BLOCKS_NUDGE));
        assert!(!off.contains("Rich blocks:"));
        assert!(!off.contains("claudette://rich-blocks"));
    }

    #[test]
    fn rich_blocks_nudge_names_every_kind_and_stays_compact() {
        // One-line inline schemas: the four data blocks and the four
        // decision blocks agents use most.
        for kind in [
            "metrics", "chart", "table", "status", "callout", "choice", "code", "plan",
        ] {
            assert!(
                RICH_BLOCKS_NUDGE.contains(&format!("\n- {kind}: ")),
                "missing schema line for {kind}"
            );
        }
        // The rest are named with a pointer to the resource.
        assert!(
            RICH_BLOCKS_NUDGE
                .contains("\n- decision, compare, annotate: see claudette://rich-blocks.")
        );
        // Every block kind is named, so none is only discoverable by resource.
        for kind in crate::documents::blocks::BlockKind::ALL {
            assert!(RICH_BLOCKS_NUDGE.contains(kind.name()), "{}", kind.name());
        }
        // Plain Markdown: must not point the agent at any MCP tool, so the
        // Antigravity rewrite leaves it alone.
        assert!(!RICH_BLOCKS_NUDGE.contains("mcp__"));
        // Paid for on every turn. Rough budget (~4 chars per token): 2,256
        // bytes, about 565 tokens; ~250 before the decision blocks, and +100
        // bytes (~25 tokens) for "instead of the question tool" and the
        // quoted reply. Claude Code and Antigravity also get the rules'
        // decision exception (`RICH_BLOCKS_DECISION_RULE`, ~100 tokens).
        assert!(
            RICH_BLOCKS_NUDGE.len() < 2300,
            "nudge grew to {} chars",
            RICH_BLOCKS_NUDGE.len()
        );
    }

    /// The exact text every agent receives. An edit to [`RICH_BLOCKS_NUDGE`]
    /// must be deliberate: update this copy in the same change.
    #[test]
    fn rich_blocks_nudge_text_is_pinned() {
        const PINNED: &str = concat!(
            "Rich blocks: you MAY draw part of an answer as a fenced block tagged with a block name below, holding JSON; chat draws it. ",
            "Prose stays the answer: put a sentence before each block saying what it shows (a decision answer may open with its callout). ",
            "One block per answer is the default; a decision answer may carry a callout, a choice and one supporting block; four is the ceiling, reports included. ",
            "Apart from a callout, never use a block for what one sentence says. ",
            "`series` and `values` hold JSON numbers, not formatted strings.\n",
            "When the user has a decision to make in their own time, use these instead of the question tool: open with one ```callout (kind ask), then a ```choice with the options on the same criteria, and say which you recommend in prose; their pick arrives as a quoted reply. Cite code with ```code and a commit instead of pasting it. Schema: claudette://rich-blocks\n",
            "- metrics: array of 1-4 {\"label\",\"value\",\"delta\"?,\"tone\"?:\"better\"|\"worse\"|\"neutral\",\"series\"?:[numbers]}, or {\"tiles\":[...],\"source\"?:\"label, never a URL\",\"as_of\"?}\n",
            "- chart: {\"type\":\"bar\"|\"line\",\"title\"?,\"x\":[...],\"series\":[{\"name\",\"values\":[numbers],\"unit\"?}] (max 3),\"highlight\"?:{\"x\",\"label\"?},\"source\"?:\"label\"}; the title states the finding.\n",
            "- table: {\"caption\"?,\"columns\":[{\"key\",\"label\",\"unit\"?,\"mono\"?,\"tone\"?:\"higher-is-better\"|\"lower-is-better\" (delta cols only)}],\"rows\":[{...}] or \"source\":\"workspace .csv/.json path to load rows from\",\"sort\"?:{\"key\",\"dir\":\"asc\"|\"desc\"},\"limit\"?}; prefer a path past ~30 rows; with inline rows cite as \"source\":{\"label\"}.\n",
            "- status: {\"items\":[{\"name\",\"state\":\"done\"|\"failed\"|\"running\"|\"queued\",\"meta\"?}]}\n",
            "- callout: {\"kind\":\"ask\"|\"risk\"|\"note\"|\"caveat\",\"text\" (max 400 chars),\"by\"? (max 40)}\n",
            "- choice: {\"caption\",\"criteria\":[1-8],\"options\":[2-4 {\"id\" (max 8 chars),\"name\",\"cells\":[one non-blank per criterion, \"-\" if none],\"recommended\"?:true}]}; at most one recommended.\n",
            "- code: {\"path\",\"commit\"?:\"7-40 hex\",\"lines\":[from,to] (max 200 lines),\"highlight\"?:[from,to]}\n",
            "- plan: {\"caption\",\"unit\":\"day\"|\"week\",\"steps\":[1-12 {\"name\",\"start\":offset from today (0) or \"Mon\"..\"Sun\" (unit day),\"days\":1-14 or \"weeks\":1-12 (per unit),\"visible\"?:true}]}; at most one visible.\n",
            "- decision, compare, annotate: see claudette://rich-blocks.",
        );
        assert_eq!(RICH_BLOCKS_NUDGE, PINNED);
    }

    #[test]
    fn rich_blocks_nudge_carries_the_decision_sentence_and_limit_verbatim() {
        assert!(RICH_BLOCKS_NUDGE.contains(
            "When the user has a decision to make in their own time, use these instead of the question \
             tool: open with one ```callout (kind ask), then a ```choice with the options on the same \
             criteria, and say which you recommend in prose; their pick arrives as a quoted reply. \
             Cite code with ```code and a commit instead of pasting it. Schema: claudette://rich-blocks"
        ));
        assert!(RICH_BLOCKS_NUDGE.contains(
            "One block per answer is the default; a decision answer may carry a callout, a choice \
             and one supporting block; four is the ceiling"
        ));
        // The old "at most one block unless the user asked for a report" rule
        // is replaced, not left to contradict the ceiling.
        assert!(!RICH_BLOCKS_NUDGE.contains("At most one block"));
        // metrics, chart and table each mention `source`.
        for kind in ["metrics", "chart", "table"] {
            let line = RICH_BLOCKS_NUDGE
                .lines()
                .find(|l| l.starts_with(&format!("- {kind}:")))
                .unwrap();
            assert!(line.contains("\"source\""), "{kind} line has no source");
        }
    }

    /// Every harness that receives the composed nudge (Claude Code's system
    /// prompt, Codex `developerInstructions`, Antigravity and generic ACP)
    /// gets the rich blocks section byte for byte when on, and none of it
    /// when off; factory subagents likewise.
    #[test]
    fn rich_blocks_nudge_reaches_every_harness_only_when_enabled() {
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        for harness in [H::ClaudeCode, H::CodexAppServer, H::AntigravityAcp, H::Acp] {
            for on in [true, false] {
                let nudge = compose_mcp_nudge_for_harness(
                    harness,
                    McpNudgeOptions {
                        send_to_user: true,
                        interaction: true,
                        rich_blocks: on,
                        documents: DocumentsNudge::On,
                    },
                );
                let factory = compose_factory_subagent_mcp_nudge_for_harness(harness, true, on);
                assert_eq!(nudge.contains(RICH_BLOCKS_NUDGE), on, "{harness:?} on={on}");
                assert_eq!(
                    factory.contains(&rich_blocks_nudge_for_subagent()),
                    on,
                    "{harness:?} on={on}"
                );
                for text in [&nudge, &factory] {
                    assert_eq!(
                        text.contains("claudette://rich-blocks"),
                        on,
                        "{harness:?} on={on}"
                    );
                }
                // Subagents never get the steer to put a decision to the user.
                assert!(!factory.contains("When you need the user to decide"));
            }
        }
    }

    /// Factory subagents do not address the human owner: their rich blocks
    /// section drops only the decide sentence and keeps the limit, the code
    /// citation, the resource pointer and every schema line.
    #[test]
    fn subagent_rich_blocks_nudge_drops_only_the_decide_sentence() {
        assert!(RICH_BLOCKS_NUDGE.contains(RICH_BLOCKS_DECIDE_SENTENCE));
        let sub = rich_blocks_nudge_for_subagent();
        assert_eq!(
            sub.len(),
            RICH_BLOCKS_NUDGE.len() - RICH_BLOCKS_DECIDE_SENTENCE.len()
        );
        assert!(!sub.contains("When you need the user to decide"));
        assert!(sub.contains("four is the ceiling"));
        assert!(sub.contains(
            "\nCite code with ```code and a commit instead of pasting it. Schema: claudette://rich-blocks\n"
        ));
        for line in RICH_BLOCKS_NUDGE.lines().filter(|l| l.starts_with("- ")) {
            assert!(sub.contains(line), "{line}");
        }
        let factory = compose_factory_subagent_mcp_nudge(false, true);
        assert!(factory.contains(&sub));
        assert!(!factory.contains("When you need the user to decide"));
    }

    /// Codex receives the composed system prompt as `developerInstructions`
    /// on thread start.
    #[test]
    fn codex_developer_instructions_carry_the_rich_blocks_nudge() {
        use crate::agent::codex_app_server::{
            CodexPermissionLevel, CodexThreadRequestParams, build_thread_start_request,
        };
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        let nudge = compose_mcp_nudge_for_harness(
            H::CodexAppServer,
            McpNudgeOptions {
                rich_blocks: true,
                ..Default::default()
            },
        );
        let prompt = crate::global_prompt::compose_system_prompt(None, Some(&nudge), None).unwrap();
        let request = build_thread_start_request(
            1,
            CodexThreadRequestParams {
                model: None,
                cwd: std::path::Path::new("/tmp/work"),
                permission_level: CodexPermissionLevel::Readonly,
                fast_mode: false,
                reasoning_effort: None,
                custom_instructions: Some(&prompt),
                mcp_config: None,
                agent_identity: None,
            },
        );
        let value = serde_json::to_value(request).unwrap();
        assert!(
            value["params"]["developerInstructions"]
                .as_str()
                .unwrap()
                .contains(RICH_BLOCKS_NUDGE)
        );
    }

    fn with_docs(documents: DocumentsNudge) -> String {
        compose_mcp_nudge(McpNudgeOptions {
            documents,
            ..Default::default()
        })
    }

    #[test]
    fn docs_nudge_is_present_only_when_documents_are_on() {
        assert!(!with_docs(DocumentsNudge::Off).contains(DOCS_NUDGE));
        assert!(!with_docs(DocumentsNudge::Off).contains("doc_guide"));
        let on = with_docs(DocumentsNudge::On);
        assert!(on.contains(DOCS_NUDGE));
        assert!(!on.contains(DOCS_PREFER_NUDGE));
        // Documents are independent of the other toggles.
        let all_off_but_docs = compose_mcp_nudge(McpNudgeOptions {
            documents: DocumentsNudge::On,
            ..Default::default()
        });
        assert!(!all_off_but_docs.contains(RICH_BLOCKS_NUDGE));
        assert!(!all_off_but_docs.contains("Inline file delivery"));
    }

    /// A project-page review is refused document writes, so it isn't told to
    /// publish one; other sessions still are.
    #[cfg(not(windows))]
    #[test]
    fn docs_nudge_is_off_in_a_project_review() {
        let db = crate::db::test_support::setup_db_with_workspace();
        let ws = crate::db::test_support::make_workspace("rw", "r1", "review-7");
        let link = crate::db::NewReviewLink {
            number: 7,
            url: "https://github.com/o/r/pull/7",
            title: "t",
            head_sha: "a",
        };
        assert_eq!(db.insert_review_workspace(&ws, link).unwrap(), None);
        let review = db.default_session_id_for_workspace("rw").unwrap().unwrap();
        assert_eq!(
            DocumentsNudge::for_session(&db, &review, true),
            DocumentsNudge::Off
        );
        assert_ne!(
            DocumentsNudge::for_session(&db, "plain", true),
            DocumentsNudge::Off
        );
    }

    #[test]
    fn docs_nudge_prefer_sentence_is_added_only_for_prefer_mode() {
        assert!(with_docs(DocumentsNudge::OnPreferOverClaudeArtifacts).contains(DOCS_PREFER_NUDGE));
        assert!(with_docs(DocumentsNudge::OnPreferOverClaudeArtifacts).contains(DOCS_NUDGE));
        assert!(!with_docs(DocumentsNudge::On).contains(DOCS_PREFER_NUDGE));
        assert!(!with_docs(DocumentsNudge::Off).contains(DOCS_PREFER_NUDGE));
    }

    #[test]
    fn docs_nudge_teaches_the_habits_with_bare_tool_names_and_stays_short() {
        for needle in [
            "doc_search",
            "doc_guide",
            "doc_edit",
            "change_summary",
            "send_to_user",
            "data block",
        ] {
            assert!(DOCS_NUDGE.contains(needle), "missing {needle}");
        }
        assert!(!DOCS_NUDGE.contains("mcp__"));
        assert!(
            DOCS_NUDGE.len() < 700,
            "nudge grew to {} chars",
            DOCS_NUDGE.len()
        );
        assert!(DOCS_PREFER_NUDGE.len() < 200);
    }

    #[cfg(not(windows))]
    #[test]
    fn documents_nudge_follows_settings_mode_and_harness() {
        use crate::documents::settings as docs;
        use crate::model::ClaudeArtifactsMode as Mode;
        let db = crate::db::Database::open_in_memory().unwrap();
        for (mode, claude_code, expected) in [
            (
                Mode::PreferDocuments,
                true,
                DocumentsNudge::OnPreferOverClaudeArtifacts,
            ),
            (Mode::PreferDocuments, false, DocumentsNudge::On),
            (Mode::AgentChooses, true, DocumentsNudge::On),
            (Mode::ArtifactsOff, true, DocumentsNudge::On),
        ] {
            docs::set_claude_artifacts_mode(&db, mode).unwrap();
            assert_eq!(
                DocumentsNudge::from_settings(&db, claude_code),
                expected,
                "{mode:?} {claude_code}"
            );
        }
        // Disabled: nothing, whatever the stored mode.
        docs::set_claude_artifacts_mode(&db, Mode::PreferDocuments).unwrap();
        docs::set_documents_enabled(&db, false).unwrap();
        assert_eq!(
            DocumentsNudge::from_settings(&db, true),
            DocumentsNudge::Off
        );
        // Unavailable: nothing, even though the toggle is on.
        docs::set_documents_enabled(&db, true).unwrap();
        docs::mark_unavailable(crate::model::DocumentsUnavailableReason::Platform);
        assert_eq!(
            DocumentsNudge::from_settings(&db, true),
            DocumentsNudge::Off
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
            McpNudgeOptions {
                send_to_user: true,
                interaction: true,
                rich_blocks: true,
                ..Default::default()
            },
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

    /// The rules exactly as they were before the rich blocks carve-out. With
    /// rich blocks off (and for factory subagents, whose nudge drops the
    /// decision sentence) every harness must still get these bytes.
    const NATIVE_QUESTION_RULE: &str = "- Whenever you have a question for the user — no matter how minor — you MUST use the `AskUserQuestion` tool. No exceptions: do not ask questions in plain text output.";
    const PLAN_MODE_RULE: &str = "- Before complaining about a permissions error or denied tool call, check whether you are in plan mode. If you are in plan mode, you must exit plan mode (via `ExitPlanMode`) before retrying — many tools are intentionally blocked while planning.";

    #[test]
    fn rules_without_rich_blocks_are_byte_for_byte_unchanged() {
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        assert_eq!(
            claude_code_mcp_rules_with_blocks(false, false),
            format!("## Rules\n\n{NATIVE_QUESTION_RULE}\n{PLAN_MODE_RULE}")
        );
        for interaction in [true, false] {
            assert_eq!(
                claude_code_mcp_rules_with_blocks(interaction, false),
                claude_code_mcp_rules(interaction)
            );
            assert_eq!(
                antigravity_mcp_rules_with_blocks(interaction, false),
                antigravity_mcp_rules(interaction)
            );
            for harness in [H::ClaudeCode, H::AntigravityAcp, H::CodexAppServer, H::Acp] {
                assert_eq!(
                    harness_mcp_rules_with_blocks(harness, interaction, false),
                    harness_mcp_rules(harness, interaction),
                    "{harness:?}"
                );
            }
        }
        // Factory subagents have their own rules, untouched by the setting.
        assert!(!claude_code_factory_subagent_rules().contains("Exception"));
    }

    #[test]
    fn rules_with_rich_blocks_carve_out_decisions_and_change_nothing_else() {
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        let on = claude_code_mcp_rules_with_blocks(false, true);
        let carve_out = RICH_BLOCKS_DECISION_RULE.replace("{tool}", "`AskUserQuestion`");
        // The mandate and the plan-mode rule stay word for word, the plain
        // text ban included; only the exception is added between them.
        assert_eq!(
            on,
            format!("## Rules\n\n{NATIVE_QUESTION_RULE}\n{carve_out}\n{PLAN_MODE_RULE}")
        );
        assert!(on.contains("do not ask questions in plain text output"));
        // The carve-out is limited to decisions: everything else still goes
        // through the tool.
        assert!(on.contains(
            "every other question, approval or confirmation still goes through `AskUserQuestion`."
        ));
        // It names the nudge's wording: a callout of kind ask, then a choice,
        // the recommendation in prose, the pick as a quoted reply.
        for phrase in [
            "decision the user can make in their own time",
            "```callout of kind ask, then a ```choice",
            "valid JSON matching the schema below",
            "recommendation in prose",
            "quoted reply",
            "for such a decision only when you cannot continue without the answer",
        ] {
            assert!(on.contains(phrase), "{phrase}");
        }
        assert!(RICH_BLOCKS_NUDGE.contains("in their own time"));
        assert!(RICH_BLOCKS_NUDGE.contains("instead of the question tool"));
        assert!(RICH_BLOCKS_NUDGE.contains("quoted reply"));

        // Each harness names its own question tool, and nothing else.
        let interaction = claude_code_mcp_rules_with_blocks(true, true);
        assert!(interaction.contains("not a question for `mcp__claudette__ask_user`"));
        assert!(!interaction.contains("AskUserQuestion` only"));
        let agy = antigravity_mcp_rules_with_blocks(false, true);
        assert!(agy.contains("not a question for `ask_question`"));
        assert!(!agy.contains("mcp__") && !agy.contains("AskUserQuestion"));
        let agy_mcp = antigravity_mcp_rules_with_blocks(true, true);
        assert!(agy_mcp.contains("not a question for `mcp_claudette_ask_user`"));
        for interaction in [true, false] {
            // Removing the one added line gives back the old rules.
            for (with, without) in [
                (
                    claude_code_mcp_rules_with_blocks(interaction, true),
                    claude_code_mcp_rules(interaction),
                ),
                (
                    antigravity_mcp_rules_with_blocks(interaction, true),
                    antigravity_mcp_rules(interaction),
                ),
            ] {
                let kept: Vec<&str> = with
                    .lines()
                    .filter(|l| !l.starts_with("- Exception:"))
                    .collect();
                assert_eq!(kept.join("\n"), without);
                assert_eq!(with.matches("- Exception:").count(), 1);
            }
            assert!(harness_mcp_rules_with_blocks(H::CodexAppServer, interaction, true).is_none());
            assert!(harness_mcp_rules_with_blocks(H::Acp, interaction, true).is_none());
        }
    }

    /// Literal copies of the other rule sets as they were before the rich
    /// blocks carve-out: with rich blocks off they must not change.
    #[test]
    fn interaction_and_antigravity_rules_without_rich_blocks_are_pinned() {
        assert_eq!(
            claude_code_mcp_rules_with_blocks(true, false),
            concat!(
                "## Rules\n\n",
                "- Whenever you need the user to answer a question or choose between options — no matter how minor — you MUST call the `mcp__claudette__ask_user` tool and wait for the answer. Do NOT ask in plain text, and do NOT use the native `AskUserQuestion` tool — `mcp__claudette__ask_user` is the required path.\n",
                "- Before acting on a plan or any consequential, hard-to-reverse decision, you MUST call `mcp__claudette__request_review` and wait for the user's verdict (approve / deny / suggest).\n",
                "- When you finish a unit of work, call `mcp__claudette__present_conclusion` with a concise summary so it is recorded for the user.\n",
                "- Before complaining about a permissions error or denied tool call, check whether you are in plan mode. If you are in plan mode, you must exit plan mode (via `ExitPlanMode`) before retrying — many tools are intentionally blocked while planning.",
            )
        );
        assert_eq!(
            antigravity_mcp_rules_with_blocks(false, false),
            concat!(
                "## Rules\n\n",
                "- Whenever you have a clarifying question for the user, use the `ask_question` tool rather than asking in plain text.\n",
                "- For multi-step tasks, keep your progress visible using `update_steps` and share brief, one-sentence updates between major phases so the user can follow along in chat.",
            )
        );
        assert_eq!(
            antigravity_mcp_rules_with_blocks(true, false),
            concat!(
                "## Rules\n\n",
                "- Whenever you need the user to answer a question or choose between options — no matter how minor — call `mcp_claudette_ask_user` and wait for the answer rather than asking in plain text.\n",
                "- Before acting on a plan or any consequential, hard-to-reverse decision, call `mcp_claudette_request_review` and wait for the user's verdict (approve / deny / suggest).\n",
                "- When you finish a unit of work, call `mcp_claudette_present_conclusion` with a concise summary so it is recorded for the user.\n",
                "- For multi-step tasks, keep your progress visible using `update_steps` and share brief, one-sentence updates between major phases so the user can follow along in chat.",
            )
        );
    }

    #[test]
    fn interaction_nudge_carries_the_carve_out_only_with_rich_blocks() {
        use crate::agent_backend::AgentBackendRuntimeHarness as H;
        let opts = |rich_blocks| McpNudgeOptions {
            send_to_user: false,
            interaction: true,
            rich_blocks,
            ..Default::default()
        };
        // Off: the interaction nudge byte for byte, followed by nothing of it.
        let off = compose_mcp_nudge(opts(false));
        assert!(off.contains(INTERACTION_PROMPT_NUDGE));
        assert!(!off.contains("Exception:") && !off.contains("in their own time"));
        // On: the same exception sentence as the rules, naming ask_user.
        let on = compose_mcp_nudge(opts(true));
        let rule = claude_code_mcp_rules_with_blocks(true, true);
        let exception = rule
            .lines()
            .find(|l| l.starts_with("- Exception:"))
            .unwrap()
            .trim_start_matches("- ");
        assert!(on.contains(&format!("{INTERACTION_PROMPT_NUDGE} {exception}")));
        assert!(exception.contains("not a question for `mcp__claudette__ask_user`"));
        assert!(exception.contains("every other question, approval or confirmation still goes through `mcp__claudette__ask_user`."));
        // Antigravity gets its own tool names through the usual rewrite.
        let agy = compose_mcp_nudge_for_harness(H::AntigravityAcp, opts(true));
        assert!(agy.contains("not a question for `mcp_claudette_ask_user`"));
        assert!(!agy.contains("mcp__claudette__"));
    }

    /// The resource and the nudge describe the same carve-out.
    #[test]
    fn resource_and_nudge_share_the_decision_wording() {
        let resource = resources::RICH_BLOCKS_RESOURCE;
        for phrase in [
            "in their own time",
            "instead of the question tool",
            "quoted reply",
        ] {
            assert!(RICH_BLOCKS_NUDGE.contains(phrase), "nudge: {phrase}");
            assert!(resource.contains(phrase), "resource: {phrase}");
        }
        assert!(resource.contains("for such a decision only when you cannot continue"));
    }

    #[test]
    fn factory_subagent_nudge_still_drops_the_decide_sentence() {
        let nudge = rich_blocks_nudge_for_subagent();
        assert!(RICH_BLOCKS_NUDGE.contains(RICH_BLOCKS_DECIDE_SENTENCE));
        assert!(!nudge.contains("in their own time"));
        assert!(!nudge.contains("question tool"));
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
