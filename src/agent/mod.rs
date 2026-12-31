pub mod acp;
pub mod antigravity_acp;
mod args;
pub mod background;
mod binary;
mod claude_subagents;
pub mod codex_app_server;
mod codex_usage;
pub mod cyber_access;
pub mod detached_turn;
pub(crate) mod environment;
pub mod harness;
pub mod history_seeder;
pub mod live_tasks;
pub mod model_aliases;
pub mod model_switch;
mod naming;
mod process;
mod provider_subagents;
pub mod review_gate;
mod session;
pub mod subagent_model;
pub mod subagent_tracking;
mod types;
pub mod workflow_progress;

use serde::{Deserialize, Serialize};

use crate::agent_backend::AgentBackendRuntime;

pub use crate::model::SubagentRunUpdate;
pub use acp::{
    AcpAnswer, AcpDialect, AcpPermissionLevel, AcpSession, AcpSessionOptions, AcpSlashCommand,
    acp_allow_once_id, acp_answer, acp_approval_response_allows, acp_option_grants,
    build_acp_approval_response_payload, build_acp_user_input_response_payload, check_acp_approval,
    is_acp_control_input,
};
pub use antigravity_acp::{
    AntigravityAcpOptions, AntigravityAcpSession, AntigravityPermissionLevel,
    apply_antigravity_acp_env, build_antigravity_approval_response_payload,
    build_antigravity_approval_response_payload_with_option,
    build_antigravity_user_input_response_payload, is_antigravity_acp_control_input,
    normalize_antigravity_reasoning_effort, parse_agy_model_listing,
};
pub use args::{build_claude_args, build_stdin_message};
pub use binary::{
    resolve_agy_path, resolve_agy_path_blocking, resolve_claude_path, resolve_claude_path_blocking,
    resolve_codex_path, resolve_codex_path_blocking,
};
pub use claude_subagents::is_interactive_control_tool;
pub use codex_app_server::{
    CodexAppServerOptions, CodexAppServerSession, CodexCreditsSnapshot, CodexPermissionLevel,
    CodexRateLimitSnapshot, CodexRateLimitWindow, build_codex_approval_response_payload,
    build_codex_user_input_response_payload, is_codex_approval_tool_name,
    normalize_codex_reasoning_effort,
};
pub use harness::{
    AgentHarnessCapabilities, AgentHarnessKind, AgentSession, ClaudeCodeHarness,
    PersistentSessionStart,
};
pub use naming::{
    DEFAULT_CLAUDE_NAMING_MODEL, NamingTarget, WORKSPACE_NAMING_MODEL_SETTING_PREFIX,
    default_auto_naming_model, generate_branch_name, generate_branch_name_with_target,
    generate_session_name, generate_session_name_with_target, persist_claude_custom_title,
    resolve_naming_model, sanitize_branch_name, workspace_naming_model_setting_key,
};
pub use process::{AgentEvent, TurnHandle, is_running, run_turn, stop_agent, stop_agent_graceful};
pub use provider_subagents::{
    ChildControlReplay, strip_subagent_run_id, strip_subagent_run_id_in_place,
};
pub use session::{ExternalTurnMonitorGuard, PersistentSession};
pub use types::{
    AdvisorResultContent, AssistantMessage, CompactMetadata, ContentBlock, ControlRequestInner,
    ControlResponsePayload, Delta, FileAttachment, InnerStreamEvent, StartContentBlock,
    StreamEvent, TokenUsage, TokenUsageIteration, UserContentBlock, UserEventMessage,
    UserMessageContent, WorkflowAgentProgress, WorkflowProgressEntry, parse_stream_line,
};

/// Per-turn settings that control CLI flags for the agent subprocess.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSettings {
    /// Model alias (e.g. "opus", "sonnet") or full model ID. Session-level: only
    /// applied on the first turn.
    pub model: Option<String>,
    /// Enable fast mode via `--settings`.
    pub fast_mode: bool,
    /// Enable extended thinking via `--settings`.
    pub thinking_enabled: bool,
    /// Start session in plan permission mode. Applied on every turn (each
    /// `claude` invocation is an independent process).
    pub plan_mode: bool,
    /// Effort level for adaptive reasoning (`low`, `medium`, `high`, `xhigh`,
    /// `max`). `max` is Opus 4.6 only. Applied on every turn via `--effort`.
    pub effort: Option<String>,
    /// Enable Chrome browser mode via `--chrome`. Session-level: only applied
    /// on the first turn.
    pub chrome_enabled: bool,
    /// MCP config JSON string for `--mcp-config`. Per-turn: applied on every
    /// turn since each `claude` process is independent and doesn't inherit
    /// MCP connections from previous turns.
    pub mcp_config: Option<String>,
    /// When true, set `CLAUDE_CODE_DISABLE_1M_CONTEXT=1` on the spawned CLI
    /// process so the Max-plan auto-upgrade to 1M is suppressed and the
    /// selected model runs at its 200k window. Derived frontend-side from
    /// the model registry's `contextWindowTokens`.
    pub disable_1m_context: bool,
    /// When true, redirect Claude Code agent-team teammates into Claudette
    /// session tabs. Defaults to true for new users; settings can opt out.
    pub team_agent_session_tabs_enabled: bool,
    /// Provider-specific env for alternate Claude Code backends.
    /// Empty means the normal Claude Code account/API environment is used.
    pub backend_runtime: AgentBackendRuntime,
    /// Optional bridge used by Claude Code hooks. When present, args inject
    /// command hooks and process env points those hook children back at the
    /// parent-side bridge.
    pub hook_bridge: Option<AgentHookBridge>,
    /// User-toggled extra `claude` CLI flags discovered from `claude --help`
    /// and resolved via `claude_flags_store`. Each entry is `(flag_name,
    /// optional_value)`; boolean flags carry `None`. Appended to argv on
    /// every turn after Claudette's own args.
    pub extra_claude_flags: Vec<(String, Option<String>)>,
    /// True when the session runs at the `review` permission level. Set from
    /// the level by every caller (not inferred from the tool list), so the
    /// review protections in the argv builders survive a changed tool list:
    /// an explicit `--permission-mode default` and no user extra flags.
    pub review_session: bool,
    /// Extra directories added to this session via `/add-dir` or `@add-dir`.
    /// Passed as `--add-dir <dir>` on every Claude Code spawn (fresh or resumed)
    /// and forwarded to other harnesses via their native mechanisms.
    #[serde(default)]
    pub additional_dirs: Vec<String>,
    /// When false, Claudette does not set `CLAUDE_CODE_ARTIFACT=1` (Settings →
    /// Agents → Documents → "Turn Claude artifacts off"). True keeps the
    /// pre-documents behavior.
    #[serde(default = "default_claude_artifact_opt_in")]
    pub claude_artifact_opt_in: bool,
    /// Instructions the session must never run without, whatever started the
    /// process: added after the custom instructions, and sent again on resume.
    /// See [`AgentSettings::instructions`].
    #[serde(default)]
    pub session_rules: Option<String>,
}

impl AgentSettings {
    /// What to pass as the session's instructions: `custom`, then the
    /// session's rules. A resumed Claude Code session gets only the rules.
    /// Claude Code 2.1.355 restores the instructions a session started with
    /// and ignores new ones, but nothing says every version does. For Codex
    /// pass `is_resume: false`: it is sent everything on resume as well.
    pub fn instructions(&self, custom: Option<&str>, is_resume: bool) -> Option<String> {
        let parts: Vec<&str> = [custom.filter(|_| !is_resume), self.session_rules.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.trim().is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }
}

fn default_claude_artifact_opt_in() -> bool {
    true
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            model: None,
            fast_mode: false,
            thinking_enabled: false,
            plan_mode: false,
            effort: None,
            chrome_enabled: false,
            mcp_config: None,
            disable_1m_context: false,
            team_agent_session_tabs_enabled: true,
            backend_runtime: AgentBackendRuntime::default(),
            hook_bridge: None,
            extra_claude_flags: Vec::new(),
            review_session: false,
            additional_dirs: Vec::new(),
            claude_artifact_opt_in: true,
            session_rules: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AgentHookBridge {
    pub command: String,
    pub socket_addr: String,
    /// Hook-only credential. This is what goes on the agent process env.
    #[serde(default)]
    pub hook_token: String,
    /// The bridge's full token, used only to recognise Claudette's own entry
    /// in `--mcp-config`. Never put it in a process env.
    #[serde(alias = "token")]
    pub mcp_server_token: String,
}

impl std::fmt::Debug for AgentHookBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentHookBridge")
            .field("command", &self.command)
            .field("socket_addr", &self.socket_addr)
            .finish_non_exhaustive()
    }
}

impl AgentHookBridge {
    /// Build the hook wiring for one live bridge. `command` is the shell
    /// command Claude Code runs for each hook.
    pub fn new(command: String, handle: &crate::agent_mcp::bridge::BridgeHandle) -> Self {
        Self {
            command,
            socket_addr: handle.socket_addr.clone(),
            hook_token: handle.hook_token.clone(),
            mcp_server_token: handle.token.clone(),
        }
    }
}
