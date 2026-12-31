use serde::{Deserialize, Serialize};

/// Token accounting reported by the CLI on `message_delta` (per-message
/// cumulative) and `result` (turn total) events. Matches the shape of
/// Anthropic's `usage` block; cache fields are independently optional to
/// tolerate CLI responses that omit them.
///
/// On `result` events the top-level fields are AGGREGATED across internal
/// tool-use iterations. For the final iteration's per-call usage (what the
/// ContextMeter needs to reflect actual end-of-turn context size), use
/// `iterations[0]` — the CLI emits a single-entry array with the final
/// iteration's own usage block.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct TokenUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    pub cache_read_input_tokens: Option<u64>,
    /// Runtime context window reported by native providers. Codex app-server
    /// sends this on `thread/tokenUsage/updated`; when present it is more
    /// authoritative than the UI model registry's static/default capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_context_window: Option<u64>,
    // `skip_serializing_if` keeps absent iterations out of the re-emitted
    // Tauri payload entirely — important because `TokenUsage` rides every
    // `message_delta` event (many per turn) where `iterations` is never
    // present, and we don't want to emit `"iterations": null` on each one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iterations: Option<Vec<TokenUsageIteration>>,
}

/// Per-iteration usage snapshot, emitted by the CLI inside `result.usage`.
/// Same shape as `TokenUsage`'s aggregate fields — but values are scoped
/// to one internal API call instead of summed across all iterations.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct TokenUsageIteration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    pub cache_read_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_context_window: Option<u64>,
}

/// Payload the CLI emits on `subtype: "compact_boundary"` after context
/// compaction completes. Shape verified against captured stream-json
/// in a live session. `trigger` is a `String` (not enum) so unexpected
/// future values don't crash parsing.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CompactMetadata {
    pub trigger: String,
    pub pre_tokens: u64,
    pub post_tokens: u64,
    pub duration_ms: u64,
}

/// One `result.modelUsage` entry. The CLI reports the window per model,
/// including models only a subagent used.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ModelUsageEntry {
    #[serde(
        default,
        rename = "contextWindow",
        skip_serializing_if = "Option::is_none"
    )]
    pub context_window: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct TaskUsage {
    #[serde(default)]
    pub total_tokens: Option<u64>,
    #[serde(default)]
    pub tool_uses: Option<u64>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
}

/// One entry in the `workflow_progress` array carried by
/// `subtype: "task_progress"` events for Claude Code's `Workflow` tool.
///
/// The array is a *full replacement snapshot* of the run's progress tree,
/// not a delta — but the CLI only includes it on meaningful state
/// transitions (queued → progress → done/error). Pure "still working"
/// ticks are throttled and arrive with the field absent, which means
/// "unchanged", never "empty". Consumers must not clear on `None`.
///
/// Field names are camelCase inside these entries even though the
/// enclosing `system` event uses snake_case — that asymmetry is upstream's,
/// not ours.
///
/// Unrecognized `type` values deserialize to [`WorkflowProgressEntry::Unknown`]
/// rather than failing the whole line. Note this is lossy on re-serialize:
/// an unknown entry persists as `{"type":"Unknown"}`. That is deliberate —
/// an entry kind we can't name is one we can't render either, and keeping
/// the surrounding progress tree parseable matters more than round-tripping
/// a payload nothing reads. `workflow_log` entries are the known example:
/// the CLI strips them before they ever reach the SDK stream.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum WorkflowProgressEntry {
    /// Declares a phase heading. Emitted once per `phase()` call in the
    /// workflow script, ahead of the agents that belong to it.
    #[serde(rename = "workflow_phase")]
    Phase {
        #[serde(default)]
        index: i64,
        #[serde(default)]
        title: String,
    },
    /// One subagent's current state. Re-emitted on each transition, so the
    /// latest entry for a given `index` supersedes earlier ones.
    #[serde(rename = "workflow_agent")]
    Agent(Box<WorkflowAgentProgress>),
    #[serde(other)]
    Unknown,
}

/// Payload of [`WorkflowProgressEntry::Agent`]. Boxed at the variant because
/// — unlike [`StreamEvent`], which is built one at a time — these are held
/// by the hundred in a `Vec`, so an unboxed variant would size every entry
/// (including bare `Phase` headings) to this struct's footprint.
///
/// Every field is `#[serde(default)]` on purpose. A missing or renamed
/// field upstream would otherwise fail the entire enclosing `StreamEvent`,
/// costing us the whole progress tick rather than one attribute of one row.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkflowAgentProgress {
    /// Position in the run's global agent ordering. Stable across
    /// re-emissions, so the UI keys rows on it.
    pub index: i64,
    /// Display label — the script's `opts.label`, or a summary of the prompt.
    pub label: String,
    pub phase_index: Option<i64>,
    pub phase_title: Option<String>,
    pub agent_id: Option<String>,
    /// Custom subagent type (`opts.agentType`), when the script set one.
    pub agent_type: Option<String>,
    /// `"worktree"` or `"remote"` when the agent runs isolated.
    pub isolation: Option<String>,
    pub remote_session_id: Option<String>,
    pub model: Option<String>,
    pub fallback_model: Option<String>,
    /// Observed: `"queued"`, `"progress"`, `"done"`, `"error"`. Kept as a
    /// `String` rather than an enum so a future state can't break parsing —
    /// same rationale as [`CompactMetadata::trigger`].
    pub state: String,
    pub started_at: Option<i64>,
    pub queued_at: Option<i64>,
    pub last_progress_at: Option<i64>,
    /// Retry counter, 1-based. `> 1` means an earlier attempt failed.
    pub attempt: Option<i64>,
    pub last_attempt_reason: Option<String>,
    pub last_tool_name: Option<String>,
    pub last_tool_summary: Option<String>,
    pub prompt_preview: Option<String>,
    pub result_preview: Option<String>,
    pub tokens: Option<u64>,
    pub tool_calls: Option<u64>,
    pub duration_ms: Option<u64>,
    /// `true` when a resumed run served this agent from its prior result
    /// instead of re-running it.
    pub cached: Option<bool>,
    pub error: Option<String>,
}

/// Top-level JSON line from Claude CLI stdout.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
// Variants are constructed one at a time from streaming JSON; we never
// hold them in collections, so the size delta between variants doesn't
// matter in practice. Boxing the larger payloads would force a deref
// at every pattern-match callsite.
#[allow(clippy::large_enum_variant)]
pub enum StreamEvent {
    #[serde(rename = "system")]
    System {
        subtype: String,
        #[serde(default)]
        session_id: Option<String>,
        /// Present on `subtype: "bridge_state"` events emitted by Claude Code
        /// Remote Control.
        #[serde(default)]
        state: Option<String>,
        /// Optional detail text on `bridge_state` and related lifecycle
        /// events.
        #[serde(default)]
        detail: Option<String>,
        /// Present on `subtype: "task_notification"` events emitted when a
        /// background task completes or fails.
        #[serde(default)]
        task_id: Option<String>,
        /// Present on `subtype: "task_notification"` events when the
        /// notification can be tied back to the originating tool use.
        #[serde(default)]
        tool_use_id: Option<String>,
        /// Present on `subtype: "task_notification"` events.
        #[serde(default)]
        output_file: Option<String>,
        /// Present on `subtype: "task_notification"` events.
        #[serde(default)]
        summary: Option<String>,
        /// Present on `task_started` / `task_progress` events emitted by
        /// Claude Code for subagent progress.
        #[serde(default)]
        description: Option<String>,
        /// Present on `task_progress` with the most recent subagent tool name.
        #[serde(default)]
        last_tool_name: Option<String>,
        /// Present on `task_progress` / `task_notification`.
        #[serde(default)]
        usage: Option<TaskUsage>,
        /// Present on `task_progress` events for the `Workflow` tool: a full
        /// snapshot of the run's phase/agent tree. Absent on the throttled
        /// no-transition ticks, where it means "unchanged" — see
        /// [`WorkflowProgressEntry`]. `skip_serializing_if` keeps it off the
        /// re-emitted Tauri payload for the many system events that never
        /// carry it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow_progress: Option<Vec<WorkflowProgressEntry>>,
        /// Only present on `subtype: "status"` events. Values observed:
        /// `"requesting"` (normal API call), `"compacting"` (compaction in
        /// flight), or `null` (compaction complete).
        #[serde(default)]
        status: Option<String>,
        /// Only present on the end-of-compaction `status` event. Value
        /// observed: `"success"`.
        #[serde(default)]
        compact_result: Option<String>,
        /// Only present on `subtype: "compact_boundary"` events.
        #[serde(default)]
        compact_metadata: Option<CompactMetadata>,
        /// Present on `subtype: "command_line"` events emitted at session
        /// start by the agent runner. Contains the shell-quoted, redacted
        /// `claude ...` command line for display in the chat tab. See
        /// `crate::agent::args::format_redacted_invocation`.
        #[serde(default)]
        command_line: Option<String>,
        /// Present on `subtype: "model_refusal_fallback"` (Claude Code) and
        /// `"model_rerouted"` (Codex). See [`crate::agent::model_switch`].
        #[serde(flatten, default)]
        model_switch: Option<crate::agent::model_switch::ModelSwitch>,
    },

    #[serde(rename = "stream_event")]
    Stream { event: InnerStreamEvent },

    #[serde(rename = "assistant")]
    Assistant {
        message: AssistantMessage,
        /// Top-level `parent_tool_use_id` on Claude Code stream-json
        /// messages: the `Agent`/`Task` tool_use id when the message was
        /// produced inside a sub-agent, `null` for the main session. Other
        /// harnesses never set it. Skipped when `None` so the re-emitted
        /// Tauri payload is unchanged for main-session messages.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
    },

    #[serde(rename = "result")]
    Result {
        subtype: String,
        #[serde(default)]
        result: Option<String>,
        #[serde(default)]
        total_cost_usd: Option<f64>,
        #[serde(default)]
        duration_ms: Option<i64>,
        #[serde(default)]
        usage: Option<TokenUsage>,
        /// Per-model totals for the turn, keyed by model id. Only the
        /// context window is kept: it sizes a subagent's context meter.
        #[serde(
            default,
            rename = "modelUsage",
            skip_serializing_if = "Option::is_none"
        )]
        model_usage: Option<std::collections::BTreeMap<String, ModelUsageEntry>>,
        /// Claude Code's flag for a failed turn. A usage- or context-limit
        /// failure arrives as `subtype: "success"` with `is_error: true`, so
        /// the subtype alone cannot tell it apart from a real answer. Other
        /// harnesses report failure through `subtype` and leave this `None`.
        /// Skipped when `None` so their re-emitted payload is unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_error: Option<bool>,
    },

    #[serde(rename = "user")]
    User {
        message: UserEventMessage,
        /// Top-level SDK user-message UUID emitted by Claude Code. When the
        /// CLI is running with `--replay-user-messages`, Claudette uses this
        /// to distinguish local stdin echoes from remote-origin messages.
        #[serde(default)]
        uuid: Option<String>,
        /// Set by the CLI when this user event replays a prompt that entered
        /// through the stream-json queue instead of normal assistant output.
        #[serde(default, rename = "isReplay")]
        is_replay: bool,
        /// Set by the CLI when the message was autogenerated (e.g. the
        /// post-compaction continuation summary) rather than typed by the
        /// user. Note camelCase — the CLI is inconsistent about casing
        /// for this one field.
        #[serde(default, rename = "isSynthetic")]
        is_synthetic: bool,
        /// Same as on [`StreamEvent::Assistant`]: set when this user event
        /// (typically a tool result) belongs to a sub-agent's transcript.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
    },

    /// A permission-prompt control request sent by the CLI when
    /// `--permission-prompt-tool stdio` is active. Each `can_use_tool` request
    /// must be answered with a `control_response` keyed by `request_id` —
    /// see [`super::PersistentSession::send_control_response`].
    #[serde(rename = "control_request")]
    ControlRequest {
        request_id: String,
        request: ControlRequestInner,
    },

    /// Response to a host-originated `control_request` sent to the Claude CLI
    /// over stream-json stdin. Remote Control enable/disable returns its
    /// session URLs here.
    #[serde(rename = "control_response")]
    ControlResponse { response: ControlResponsePayload },

    #[serde(other)]
    Unknown,
}

impl StreamEvent {
    /// True when Claude Code produced this message inside a sub-agent
    /// (`Agent`/`Task` tool) rather than the main session, i.e. it carries
    /// a non-empty top-level `parent_tool_use_id`. Partial `stream_event`
    /// lines are main-session only, so they never count.
    pub fn is_subagent_message(&self) -> bool {
        let parent = match self {
            StreamEvent::Assistant {
                parent_tool_use_id, ..
            }
            | StreamEvent::User {
                parent_tool_use_id, ..
            } => parent_tool_use_id.as_deref(),
            _ => None,
        };
        parent.is_some_and(|id| !id.is_empty())
    }

    /// Construct a `command_line` System event carrying the redacted
    /// invocation string. Shared by the
    /// call sites in `process.rs` and `session.rs`.
    pub fn system_command_line(line: String) -> Self {
        let mut event = Self::system("command_line");
        if let Self::System { command_line, .. } = &mut event {
            *command_line = Some(line);
        }
        event
    }

    /// A System event with only its subtype set.
    pub(crate) fn system(subtype: &str) -> Self {
        Self::System {
            subtype: subtype.to_string(),
            session_id: None,
            state: None,
            detail: None,
            task_id: None,
            tool_use_id: None,
            output_file: None,
            summary: None,
            description: None,
            last_tool_name: None,
            usage: None,
            workflow_progress: None,
            status: None,
            compact_result: None,
            compact_metadata: None,
            command_line: None,
            model_switch: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponsePayload {
    pub subtype: String,
    pub request_id: String,
    #[serde(default)]
    pub response: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}

/// Inner payload of a `control_request`. We only care about `can_use_tool` for
/// permission-prompt routing; other subtypes are captured as [`ControlRequestInner::Unknown`]
/// and forwarded to the frontend for observability.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "subtype")]
pub enum ControlRequestInner {
    #[serde(rename = "can_use_tool")]
    CanUseTool {
        tool_name: String,
        tool_use_id: String,
        #[serde(default)]
        input: serde_json::Value,
        /// Present when Claude Code emits `can_use_tool` from inside a
        /// subagent context rather than the main session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
    },

    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum InnerStreamEvent {
    #[serde(rename = "message_start")]
    MessageStart {},

    #[serde(rename = "content_block_start")]
    ContentBlockStart {
        index: usize,
        #[serde(default)]
        content_block: Option<StartContentBlock>,
    },

    #[serde(rename = "content_block_delta")]
    ContentBlockDelta { index: usize, delta: Delta },

    #[serde(rename = "content_block_stop")]
    ContentBlockStop { index: usize },

    #[serde(rename = "message_delta")]
    MessageDelta {
        #[serde(default)]
        usage: Option<TokenUsage>,
    },

    #[serde(rename = "message_stop")]
    MessageStop {},

    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Delta {
    #[serde(rename = "text_delta")]
    Text { text: String },

    #[serde(rename = "tool_use_delta")]
    ToolUse {
        #[serde(default)]
        partial_json: Option<String>,
    },

    #[serde(rename = "input_json_delta")]
    InputJson {
        #[serde(default)]
        partial_json: Option<String>,
    },

    #[serde(rename = "thinking_delta")]
    Thinking { thinking: String },

    #[serde(other)]
    Unknown,
}

/// Content block info from `content_block_start` events.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum StartContentBlock {
    #[serde(rename = "tool_use")]
    ToolUse {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },

    #[serde(rename = "text")]
    Text {},

    #[serde(rename = "thinking")]
    Thinking {},

    /// A server-side tool call (run by the API, not the CLI), such as the
    /// `advisor`. Kept apart from [`StartContentBlock::ToolUse`] on purpose:
    /// its result arrives as an assistant content block, never as a `user`
    /// `tool_result`, so the trackers that key on `ToolUse` must not see it.
    #[serde(rename = "server_tool_use")]
    ServerToolUse {
        id: String,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<serde_json::Value>,
    },

    /// The advisor's answer to a [`StartContentBlock::ServerToolUse`]. It
    /// arrives whole in `content_block_start`, with no deltas.
    #[serde(rename = "advisor_tool_result")]
    AdvisorToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: AdvisorResultContent,
    },

    #[serde(other)]
    Unknown,
}

/// Payload of an `advisor_tool_result` block. What comes back depends on
/// the advisor model: plaintext advice, encrypted advice (current models),
/// or an error.
///
/// The encrypted payload is deliberately not captured: nothing can read
/// it, and dropping it keeps a large opaque blob off the Tauri event bus
/// and the remote transport.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum AdvisorResultContent {
    #[serde(rename = "advisor_result")]
    Result {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
    },

    #[serde(rename = "advisor_redacted_result")]
    Redacted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
    },

    #[serde(rename = "advisor_tool_result_error")]
    Error {
        #[serde(default)]
        error_code: String,
    },

    #[default]
    #[serde(other)]
    Unknown,
}

/// Message payload from `user` type events (tool results, local command
/// stdout, synthetic continuations after compaction). `content` can be
/// either a structured array of blocks (tool_result) or a plain string
/// (local-command-stdout, synthetic summary).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserEventMessage {
    #[serde(default)]
    pub content: UserMessageContent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserMessageContent {
    Blocks(Vec<UserContentBlock>),
    Text(String),
}

impl Default for UserMessageContent {
    fn default() -> Self {
        Self::Blocks(Vec::new())
    }
}

/// Content block within a `user` event message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum UserContentBlock {
    #[serde(rename = "text")]
    Text {
        #[serde(default)]
        text: String,
    },

    #[serde(rename = "tool_result")]
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: serde_json::Value,
        /// Set by the API when the tool call itself failed. Optional because
        /// a successful result omits it entirely — `None` and `Some(false)`
        /// both mean "no error", and neither may be read as one.
        #[serde(default)]
        is_error: Option<bool>,
    },

    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssistantMessage {
    pub content: Vec<ContentBlock>,
    /// The concrete model id that produced the message
    /// (`claude-haiku-5-5`). Kept so a subagent's chip can show the model it
    /// actually ran on; skipped when absent so other payloads are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentBlock {
    #[serde(rename = "text")]
    Text { text: String },

    #[serde(rename = "thinking")]
    Thinking { thinking: String },

    #[serde(rename = "tool_use")]
    ToolUse { id: String, name: String },

    /// See [`StartContentBlock::ServerToolUse`].
    #[serde(rename = "server_tool_use")]
    ServerToolUse { id: String, name: String },

    /// See [`StartContentBlock::AdvisorToolResult`].
    #[serde(rename = "advisor_tool_result")]
    AdvisorToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: AdvisorResultContent,
    },

    #[serde(other)]
    Unknown,
}

/// An attachment to send alongside the prompt via stream-json stdin.
///
/// Images use `"type": "image"` content blocks; PDFs use `"type": "document"`;
/// text files (when [`text_content`] is `Some`) use `"type": "text"`.
/// The block type is determined in [`super::build_stdin_message`].
#[derive(Debug, Clone)]
pub struct FileAttachment {
    pub media_type: String,
    pub data_base64: String,
    pub text_content: Option<String>,
    pub filename: Option<String>,
}

/// Parse a single JSON line from the Claude CLI stdout stream.
pub fn parse_stream_line(line: &str) -> Result<StreamEvent, serde_json::Error> {
    serde_json::from_str(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_message_model_and_result_context_windows_survive_a_round_trip() {
        let line = r#"{"type":"assistant","parent_tool_use_id":"toolu_1","message":{"model":"claude-haiku-5-5","content":[{"type":"text","text":"hi"}]}}"#;
        let event = parse_stream_line(line).unwrap();
        let StreamEvent::Assistant { message, .. } = &event else {
            panic!("expected assistant")
        };
        assert_eq!(message.model.as_deref(), Some("claude-haiku-5-5"));
        assert!(
            serde_json::to_string(&event)
                .unwrap()
                .contains("\"model\":\"claude-haiku-5-5\"")
        );

        let line = r#"{"type":"result","subtype":"success","modelUsage":{"claude-haiku-5-5":{"inputTokens":4,"contextWindow":200000}}}"#;
        let StreamEvent::Result { model_usage, .. } = parse_stream_line(line).unwrap() else {
            panic!("expected result")
        };
        assert_eq!(
            model_usage.unwrap()["claude-haiku-5-5"].context_window,
            Some(200_000)
        );

        // Main-session messages without a model serialize as before.
        let line = r#"{"type":"assistant","message":{"content":[]}}"#;
        let out = serde_json::to_string(&parse_stream_line(line).unwrap()).unwrap();
        assert!(!out.contains("model"));
    }

    #[test]
    fn test_parse_system_init() {
        let line = r#"{"type":"system","subtype":"init","session_id":"abc-123"}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::System {
                subtype,
                session_id,
                ..
            } => {
                assert_eq!(subtype, "init");
                assert_eq!(session_id.unwrap(), "abc-123");
            }
            _ => panic!("Expected System event"),
        }
    }

    #[test]
    fn test_parse_system_without_session_id() {
        let line = r#"{"type":"system","subtype":"init"}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::System {
                subtype,
                session_id,
                ..
            } => {
                assert_eq!(subtype, "init");
                assert!(session_id.is_none());
            }
            _ => panic!("Expected System event"),
        }
    }

    #[test]
    fn test_parse_message_start() {
        let line = r#"{"type":"stream_event","event":{"type":"message_start"}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => {
                assert!(matches!(event, InnerStreamEvent::MessageStart {}));
            }
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_message_stop() {
        let line = r#"{"type":"stream_event","event":{"type":"message_stop"}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => {
                assert!(matches!(event, InnerStreamEvent::MessageStop {}));
            }
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_message_delta() {
        let line = r#"{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":0,"output_tokens":0}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => {
                assert!(matches!(event, InnerStreamEvent::MessageDelta { .. }));
            }
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_start() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockStart { index, .. } => assert_eq!(index, 0),
                _ => panic!("Expected ContentBlockStart"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_stop() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockStop { index } => assert_eq!(index, 0),
                _ => panic!("Expected ContentBlockStop"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_delta_text() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello world"}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockDelta { index, delta } => {
                    assert_eq!(index, 0);
                    match delta {
                        Delta::Text { text } => assert_eq!(text, "Hello world"),
                        _ => panic!("Expected TextDelta"),
                    }
                }
                _ => panic!("Expected ContentBlockDelta"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_start_tool_use_input() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"/tmp/app.ts"}}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockStart {
                    index,
                    content_block: Some(StartContentBlock::ToolUse { id, name, input }),
                } => {
                    assert_eq!(index, 0);
                    assert_eq!(id, "toolu_1");
                    assert_eq!(name, "Read");
                    assert_eq!(
                        input
                            .as_ref()
                            .and_then(|value| value.get("file_path"))
                            .and_then(serde_json::Value::as_str),
                        Some("/tmp/app.ts")
                    );
                }
                _ => panic!("Expected ContentBlockStart tool_use"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_delta_tool_use() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"tool_use_delta","partial_json":"{\"path\":"}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockDelta { index, delta } => {
                    assert_eq!(index, 1);
                    match delta {
                        Delta::ToolUse { partial_json } => {
                            assert_eq!(partial_json.unwrap(), r#"{"path":"#);
                        }
                        _ => panic!("Expected ToolUseDelta"),
                    }
                }
                _ => panic!("Expected ContentBlockDelta"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_content_block_start_thinking() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockStart {
                    index,
                    content_block,
                } => {
                    assert_eq!(index, 0);
                    assert!(matches!(
                        content_block,
                        Some(StartContentBlock::Thinking {})
                    ));
                }
                _ => panic!("Expected ContentBlockStart"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    fn start_block(line: &str) -> StartContentBlock {
        match parse_stream_line(line).unwrap() {
            StreamEvent::Stream {
                event:
                    InnerStreamEvent::ContentBlockStart {
                        content_block: Some(block),
                        ..
                    },
            } => block,
            other => panic!("Expected ContentBlockStart, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_content_block_start_server_tool_use_advisor() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"server_tool_use","id":"srvtoolu_01","name":"advisor","input":{}}}}"#;
        match start_block(line) {
            StartContentBlock::ServerToolUse { id, name, .. } => {
                assert_eq!(id, "srvtoolu_01");
                assert_eq!(name, "advisor");
            }
            other => panic!("Expected ServerToolUse, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_advisor_tool_result_redacted_drops_ciphertext() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"advisor_tool_result","tool_use_id":"srvtoolu_01","content":{"type":"advisor_redacted_result","encrypted_content":"EscXCjYIFhgC"}}}}"#;
        let block = start_block(line);
        match &block {
            StartContentBlock::AdvisorToolResult {
                tool_use_id,
                content,
            } => {
                assert_eq!(tool_use_id, "srvtoolu_01");
                assert_eq!(
                    *content,
                    AdvisorResultContent::Redacted { stop_reason: None }
                );
            }
            other => panic!("Expected AdvisorToolResult, got {other:?}"),
        }
        // Re-serialized for the webview: the encrypted blob must not ride along.
        let json = serde_json::to_string(&block).unwrap();
        assert!(!json.contains("EscXCjYIFhgC"), "{json}");
        assert!(
            json.contains(r#""type":"advisor_redacted_result""#),
            "{json}"
        );
    }

    #[test]
    fn test_parse_advisor_tool_result_plaintext_and_error() {
        let text = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"advisor_tool_result","tool_use_id":"a","content":{"type":"advisor_result","text":"Check the parser first.","stop_reason":"end_turn"}}}}"#;
        assert!(matches!(
            start_block(text),
            StartContentBlock::AdvisorToolResult {
                content: AdvisorResultContent::Result { ref text, .. },
                ..
            } if text == "Check the parser first."
        ));

        let err = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"advisor_tool_result","tool_use_id":"a","content":{"type":"advisor_tool_result_error","error_code":"max_uses_exceeded"}}}}"#;
        assert!(matches!(
            start_block(err),
            StartContentBlock::AdvisorToolResult {
                content: AdvisorResultContent::Error { ref error_code },
                ..
            } if error_code == "max_uses_exceeded"
        ));

        // A payload type we don't know yet still parses the block.
        let future = r#"{"type":"stream_event","event":{"type":"content_block_start","index":2,"content_block":{"type":"advisor_tool_result","tool_use_id":"a","content":{"type":"advisor_something_new"}}}}"#;
        assert!(matches!(
            start_block(future),
            StartContentBlock::AdvisorToolResult {
                content: AdvisorResultContent::Unknown,
                ..
            }
        ));
    }

    #[test]
    fn test_parse_assistant_message_with_advisor_blocks() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"server_tool_use","id":"srvtoolu_01","name":"advisor","input":{}},{"type":"advisor_tool_result","tool_use_id":"srvtoolu_01","content":{"type":"advisor_redacted_result","encrypted_content":"xyz"}}]}}"#;
        match parse_stream_line(line).unwrap() {
            StreamEvent::Assistant { message, .. } => {
                assert!(matches!(
                    &message.content[0],
                    ContentBlock::ServerToolUse { id, name } if id == "srvtoolu_01" && name == "advisor"
                ));
                assert!(matches!(
                    &message.content[1],
                    ContentBlock::AdvisorToolResult { tool_use_id, .. } if tool_use_id == "srvtoolu_01"
                ));
            }
            other => panic!("Expected Assistant, got {other:?}"),
        }
    }

    #[test]
    fn test_parse_content_block_delta_thinking() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Let me analyze this..."}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockDelta { index, delta } => {
                    assert_eq!(index, 0);
                    match delta {
                        Delta::Thinking { thinking } => {
                            assert_eq!(thinking, "Let me analyze this...")
                        }
                        _ => panic!("Expected ThinkingDelta"),
                    }
                }
                _ => panic!("Expected ContentBlockDelta"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_assistant_message() {
        let line =
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hello world"}]}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Assistant { message, .. } => {
                assert_eq!(message.content.len(), 1);
                match &message.content[0] {
                    ContentBlock::Text { text } => assert_eq!(text, "Hello world"),
                    _ => panic!("Expected Text content block"),
                }
            }
            _ => panic!("Expected Assistant event"),
        }
    }

    #[test]
    fn test_parse_assistant_message_with_tool_use() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Let me check"},{"type":"tool_use","id":"tu_01","name":"Read"}]}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Assistant { message, .. } => {
                assert_eq!(message.content.len(), 2);
                match &message.content[0] {
                    ContentBlock::Text { text } => assert_eq!(text, "Let me check"),
                    _ => panic!("Expected Text"),
                }
                match &message.content[1] {
                    ContentBlock::ToolUse { id, name } => {
                        assert_eq!(id, "tu_01");
                        assert_eq!(name, "Read");
                    }
                    _ => panic!("Expected ToolUse"),
                }
            }
            _ => panic!("Expected Assistant event"),
        }
    }

    #[test]
    fn test_parse_subagent_assistant_message_keeps_parent_tool_use_id() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Sub-agent report"}]},"parent_tool_use_id":"toolu_x","session_id":"s"}"#;
        let event = parse_stream_line(line).unwrap();
        match &event {
            StreamEvent::Assistant {
                parent_tool_use_id, ..
            } => assert_eq!(parent_tool_use_id.as_deref(), Some("toolu_x")),
            _ => panic!("Expected Assistant event"),
        }
        assert!(event.is_subagent_message());
    }

    #[test]
    fn test_main_session_messages_are_not_subagent_messages() {
        for line in [
            r#"{"type":"assistant","message":{"content":[]},"parent_tool_use_id":null}"#,
            r#"{"type":"assistant","message":{"content":[]}}"#,
            r#"{"type":"assistant","message":{"content":[]},"parent_tool_use_id":""}"#,
            r#"{"type":"user","message":{"role":"user","content":"hi"},"parent_tool_use_id":null}"#,
        ] {
            let event = parse_stream_line(line).unwrap();
            assert!(!event.is_subagent_message(), "{line}");
        }
    }

    #[test]
    fn test_parse_subagent_user_message_keeps_parent_tool_use_id() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_inner","content":"ok"}]},"parent_tool_use_id":"toolu_x"}"#;
        let event = parse_stream_line(line).unwrap();
        assert!(matches!(
            &event,
            StreamEvent::User { parent_tool_use_id: Some(id), .. } if id == "toolu_x"
        ));
        assert!(event.is_subagent_message());
    }

    #[test]
    fn test_main_session_assistant_serializes_without_parent_tool_use_id() {
        let event = parse_stream_line(r#"{"type":"assistant","message":{"content":[]}}"#).unwrap();
        let json = serde_json::to_value(&event).unwrap();
        assert!(json.get("parent_tool_use_id").is_none());
    }

    #[test]
    fn test_parse_result_success() {
        let line = r#"{"type":"result","subtype":"success","result":"full text","total_cost_usd":0.003,"duration_ms":1500}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Result {
                subtype,
                result,
                total_cost_usd,
                duration_ms,
                ..
            } => {
                assert_eq!(subtype, "success");
                assert_eq!(result.unwrap(), "full text");
                assert!((total_cost_usd.unwrap() - 0.003).abs() < f64::EPSILON);
                assert_eq!(duration_ms.unwrap(), 1500);
            }
            _ => panic!("Expected Result event"),
        }
    }

    #[test]
    fn test_parse_result_without_optional_fields() {
        let line = r#"{"type":"result","subtype":"error"}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Result {
                subtype,
                result,
                total_cost_usd,
                duration_ms,
                ..
            } => {
                assert_eq!(subtype, "error");
                assert!(result.is_none());
                assert!(total_cost_usd.is_none());
                assert!(duration_ms.is_none());
            }
            _ => panic!("Expected Result event"),
        }
    }

    #[test]
    fn test_parse_unknown_inner_event_type() {
        let line =
            r#"{"type":"stream_event","event":{"type":"some_future_event_type","data":123}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => {
                assert!(matches!(event, InnerStreamEvent::Unknown));
            }
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_input_json_delta() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockDelta { delta, .. } => {
                    assert!(matches!(
                        delta,
                        Delta::InputJson {
                            partial_json: Some(_)
                        }
                    ));
                }
                _ => panic!("Expected ContentBlockDelta"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_unknown_delta_type() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"some_future_delta","data":123}}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Stream { event } => match event {
                InnerStreamEvent::ContentBlockDelta { delta, .. } => {
                    assert!(matches!(delta, Delta::Unknown));
                }
                _ => panic!("Expected ContentBlockDelta"),
            },
            _ => panic!("Expected Stream event"),
        }
    }

    #[test]
    fn test_parse_unknown_content_block_type() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"some_new_block"}]}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::Assistant { message, .. } => {
                assert_eq!(message.content.len(), 1);
                assert!(matches!(message.content[0], ContentBlock::Unknown));
            }
            _ => panic!("Expected Assistant event"),
        }
    }

    #[test]
    fn test_parse_invalid_json_returns_error() {
        let result = parse_stream_line("not json at all");
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_user_event_with_tool_result() {
        let line = r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu_01","content":"ok"}]}}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::User { message, .. } => {
                let blocks = match &message.content {
                    UserMessageContent::Blocks(b) => b,
                    UserMessageContent::Text(_) => panic!("expected Blocks"),
                };
                assert_eq!(blocks.len(), 1);
                match &blocks[0] {
                    UserContentBlock::ToolResult {
                        tool_use_id,
                        content,
                        ..
                    } => {
                        assert_eq!(tool_use_id, "tu_01");
                        assert_eq!(content.as_str().unwrap(), "ok");
                    }
                    _ => panic!("Expected ToolResult"),
                }
            }
            _ => panic!("Expected User event"),
        }
    }

    #[test]
    fn test_parse_extra_fields_ignored() {
        let line = r#"{"type":"system","subtype":"init","session_id":"abc","extra_field":"ignored","another":42}"#;
        let event = parse_stream_line(line).unwrap();
        match event {
            StreamEvent::System { subtype, .. } => {
                assert_eq!(subtype, "init");
            }
            _ => panic!("Expected System event"),
        }
    }

    #[test]
    fn parse_control_request_can_use_tool() {
        let line = r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"toolu_xyz","input":{"questions":[{"question":"Go?","options":[{"label":"yes"},{"label":"no"}]}]}}}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::ControlRequest {
                request_id,
                request,
            } => {
                assert_eq!(request_id, "req-1");
                match request {
                    ControlRequestInner::CanUseTool {
                        tool_name,
                        tool_use_id,
                        input,
                        agent_id,
                    } => {
                        assert_eq!(tool_name, "AskUserQuestion");
                        assert_eq!(tool_use_id, "toolu_xyz");
                        assert!(input.is_object());
                        assert_eq!(agent_id, None);
                    }
                    _ => panic!("expected CanUseTool"),
                }
            }
            other => panic!("expected ControlRequest, got {other:?}"),
        }
    }

    #[test]
    fn parse_control_request_can_use_tool_with_agent_id() {
        let line = r#"{"type":"control_request","request_id":"req-sub","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_sub","input":{"command":"ls"},"agent_id":"a7f3"}}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::ControlRequest {
                request_id,
                request:
                    ControlRequestInner::CanUseTool {
                        tool_name,
                        tool_use_id,
                        input,
                        agent_id,
                    },
            } => {
                assert_eq!(request_id, "req-sub");
                assert_eq!(tool_name, "Bash");
                assert_eq!(tool_use_id, "toolu_sub");
                assert_eq!(input["command"], "ls");
                assert_eq!(agent_id.as_deref(), Some("a7f3"));
            }
            other => panic!("expected CanUseTool, got {other:?}"),
        }
    }

    #[test]
    fn parse_control_request_unknown_subtype_is_nonfatal() {
        let line =
            r#"{"type":"control_request","request_id":"req-2","request":{"subtype":"mcp_status"}}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::ControlRequest { request, .. } => {
                assert!(matches!(request, ControlRequestInner::Unknown));
            }
            other => panic!("expected ControlRequest, got {other:?}"),
        }
    }

    #[test]
    fn parse_control_response_success() {
        let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"req-3","response":{"session_url":"https://claude.ai/session/abc","connect_url":"https://claude.ai/connect/abc","environment_id":"env_123"}}}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::ControlResponse { response } => {
                assert_eq!(response.subtype, "success");
                assert_eq!(response.request_id, "req-3");
                assert_eq!(
                    response
                        .response
                        .as_ref()
                        .and_then(|v| v.get("environment_id"))
                        .and_then(serde_json::Value::as_str),
                    Some("env_123")
                );
            }
            other => panic!("expected ControlResponse, got {other:?}"),
        }
    }

    #[test]
    fn parse_control_response_error() {
        let line = r#"{"type":"control_response","response":{"subtype":"error","request_id":"req-4","error":"Run claude auth login"}}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::ControlResponse { response } => {
                assert_eq!(response.subtype, "error");
                assert_eq!(response.request_id, "req-4");
                assert_eq!(response.error.as_deref(), Some("Run claude auth login"));
            }
            other => panic!("expected ControlResponse, got {other:?}"),
        }
    }

    #[test]
    fn parse_bridge_state_system_event() {
        let line =
            r#"{"type":"system","subtype":"bridge_state","state":"connected","detail":"ready"}"#;
        let ev = parse_stream_line(line).expect("parse");
        match ev {
            StreamEvent::System {
                subtype,
                state,
                detail,
                ..
            } => {
                assert_eq!(subtype, "bridge_state");
                assert_eq!(state.as_deref(), Some("connected"));
                assert_eq!(detail.as_deref(), Some("ready"));
            }
            other => panic!("expected System, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod token_usage_tests {
    use super::*;

    #[test]
    fn deserializes_result_with_full_usage() {
        let line = r#"{
            "type": "result",
            "subtype": "success",
            "total_cost_usd": 0.12,
            "duration_ms": 4321,
            "usage": {
                "input_tokens": 1200,
                "output_tokens": 340,
                "cache_creation_input_tokens": 500,
                "cache_read_input_tokens": 10000
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Result { usage: Some(u), .. } => {
                assert_eq!(u.input_tokens, 1200);
                assert_eq!(u.output_tokens, 340);
                assert_eq!(u.cache_creation_input_tokens, Some(500));
                assert_eq!(u.cache_read_input_tokens, Some(10000));
            }
            other => panic!("expected Result with usage, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_result_without_usage_or_cache() {
        let line = r#"{
            "type": "result",
            "subtype": "success",
            "total_cost_usd": 0.01,
            "duration_ms": 100
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Result { usage, .. } => assert!(usage.is_none()),
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_result_with_minimal_usage() {
        let line = r#"{
            "type": "result",
            "subtype": "success",
            "usage": { "input_tokens": 10, "output_tokens": 20 }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Result { usage: Some(u), .. } => {
                assert_eq!(u.input_tokens, 10);
                assert_eq!(u.output_tokens, 20);
                assert_eq!(u.cache_creation_input_tokens, None);
                assert_eq!(u.cache_read_input_tokens, None);
            }
            other => panic!("expected Result with usage, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_message_delta_with_usage() {
        let line = r#"{
            "type": "stream_event",
            "event": {
                "type": "message_delta",
                "usage": { "input_tokens": 5, "output_tokens": 7 }
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: Some(u) },
            } => {
                assert_eq!(u.input_tokens, 5);
                assert_eq!(u.output_tokens, 7);
            }
            other => panic!("expected Stream(MessageDelta) with usage, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_message_delta_without_usage() {
        let line = r#"{"type":"stream_event","event":{"type":"message_delta"}}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: None },
            } => {}
            other => panic!("expected Stream(MessageDelta) no usage, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_result_iterations() {
        let line = r#"{
            "type": "result",
            "subtype": "success",
            "usage": {
                "input_tokens": 100,
                "output_tokens": 200,
                "cache_read_input_tokens": 9999,
                "cache_creation_input_tokens": 55,
                "iterations": [
                    {
                        "input_tokens": 1,
                        "output_tokens": 611,
                        "cache_read_input_tokens": 131890,
                        "cache_creation_input_tokens": 573
                    }
                ]
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Result { usage: Some(u), .. } => {
                let iters = u.iterations.expect("iterations should parse");
                assert_eq!(iters.len(), 1);
                assert_eq!(iters[0].input_tokens, 1);
                assert_eq!(iters[0].output_tokens, 611);
                assert_eq!(iters[0].cache_read_input_tokens, Some(131_890));
                assert_eq!(iters[0].cache_creation_input_tokens, Some(573));
            }
            other => panic!("expected Result with iterations, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_result_without_iterations() {
        let line = r#"{
            "type": "result",
            "subtype": "success",
            "usage": { "input_tokens": 10, "output_tokens": 20 }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::Result { usage: Some(u), .. } => {
                assert!(u.iterations.is_none());
            }
            other => panic!("expected Result, got {other:?}"),
        }
    }

    #[test]
    fn round_trip_preserves_iterations() {
        let line = r#"{"type":"result","subtype":"success","usage":{"input_tokens":1,"output_tokens":2,"iterations":[{"input_tokens":3,"output_tokens":4}]}}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let re_encoded = serde_json::to_string(&ev).unwrap();
        assert!(
            re_encoded.contains("\"iterations\""),
            "iterations dropped during round trip: {re_encoded}"
        );
        assert!(
            re_encoded.contains("\"input_tokens\":3"),
            "iteration[0].input_tokens dropped: {re_encoded}"
        );
    }

    #[test]
    fn absent_iterations_are_omitted_not_nulled() {
        let line = r#"{"type":"stream_event","event":{"type":"message_delta","usage":{"input_tokens":5,"output_tokens":7}}}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let re_encoded = serde_json::to_string(&ev).unwrap();
        assert!(
            !re_encoded.contains("\"iterations\""),
            "iterations key should be omitted when absent: {re_encoded}"
        );
    }
}

#[cfg(test)]
mod compaction_tests {
    use super::*;

    #[test]
    fn deserializes_compact_boundary_with_metadata() {
        let line = r#"{
            "type": "system",
            "subtype": "compact_boundary",
            "session_id": "sess-abc",
            "compact_metadata": {
                "trigger": "manual",
                "pre_tokens": 174144,
                "post_tokens": 8782,
                "duration_ms": 94167
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::System {
                subtype,
                compact_metadata: Some(meta),
                ..
            } => {
                assert_eq!(subtype, "compact_boundary");
                assert_eq!(meta.trigger, "manual");
                assert_eq!(meta.pre_tokens, 174144);
                assert_eq!(meta.post_tokens, 8782);
                assert_eq!(meta.duration_ms, 94167);
            }
            other => panic!("expected System(compact_boundary) with metadata, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_status_compacting() {
        let line = r#"{
            "type": "system",
            "subtype": "status",
            "status": "compacting",
            "session_id": "sess-abc"
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::System {
                subtype,
                status: Some(s),
                ..
            } => {
                assert_eq!(subtype, "status");
                assert_eq!(s, "compacting");
            }
            other => panic!("expected System(status:compacting), got {other:?}"),
        }
    }

    #[test]
    fn deserializes_task_notification_system_event() {
        let line = r#"{
            "type": "system",
            "subtype": "task_notification",
            "task_id": "task_123",
            "tool_use_id": "toolu_1",
            "status": "completed",
            "output_file": "/tmp/task_123.output",
            "summary": "Background command completed",
            "session_id": "sess-abc"
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::System {
                subtype,
                task_id,
                tool_use_id,
                status,
                output_file,
                summary,
                ..
            } => {
                assert_eq!(subtype, "task_notification");
                assert_eq!(task_id.as_deref(), Some("task_123"));
                assert_eq!(tool_use_id.as_deref(), Some("toolu_1"));
                assert_eq!(status.as_deref(), Some("completed"));
                assert_eq!(output_file.as_deref(), Some("/tmp/task_123.output"));
                assert_eq!(summary.as_deref(), Some("Background command completed"));
            }
            other => panic!("expected System(task_notification), got {other:?}"),
        }
    }

    #[test]
    fn deserializes_status_null_with_compact_result() {
        let line = r#"{
            "type": "system",
            "subtype": "status",
            "status": null,
            "compact_result": "success",
            "session_id": "sess-abc"
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::System {
                subtype,
                status,
                compact_result: Some(r),
                ..
            } => {
                assert_eq!(subtype, "status");
                assert!(status.is_none());
                assert_eq!(r, "success");
            }
            other => panic!("expected System(status:null + compact_result), got {other:?}"),
        }
    }

    #[test]
    fn deserializes_system_init_without_new_fields() {
        let line = r#"{"type":"system","subtype":"init","session_id":"sess-abc"}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::System {
                subtype,
                status,
                compact_result,
                compact_metadata,
                ..
            } => {
                assert_eq!(subtype, "init");
                assert!(status.is_none());
                assert!(compact_result.is_none());
                assert!(compact_metadata.is_none());
            }
            other => panic!("expected System(init), got {other:?}"),
        }
    }

    #[test]
    fn compact_boundary_round_trip() {
        let line = r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":1,"post_tokens":2,"duration_ms":3}}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let re = serde_json::to_string(&ev).unwrap();
        assert!(
            re.contains("\"compact_metadata\""),
            "compact_metadata dropped: {re}"
        );
        assert!(re.contains("\"trigger\":\"auto\""), "trigger dropped: {re}");
        assert!(re.contains("\"pre_tokens\":1"), "pre_tokens dropped: {re}");
    }

    #[test]
    fn deserializes_user_event_with_blocks_content() {
        let line = r#"{
            "type": "user",
            "message": {
                "role": "user",
                "content": [
                    {"type":"tool_result","tool_use_id":"toolu_1","content":[]}
                ]
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::User {
                message,
                is_synthetic,
                ..
            } => {
                match message.content {
                    UserMessageContent::Blocks(ref blocks) => {
                        assert_eq!(blocks.len(), 1);
                    }
                    UserMessageContent::Text(_) => panic!("expected Blocks"),
                }
                assert!(!is_synthetic);
            }
            other => panic!("expected User event, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_user_event_with_string_content() {
        let line = r#"{
            "type": "user",
            "message": {
                "role": "user",
                "content": "<local-command-stdout>Compacted </local-command-stdout>"
            }
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::User { message, .. } => match message.content {
                UserMessageContent::Text(t) => {
                    assert!(t.contains("Compacted"));
                }
                UserMessageContent::Blocks(_) => panic!("expected Text"),
            },
            other => panic!("expected User event, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_replayed_remote_user_event() {
        let line = r#"{
            "type": "user",
            "message": {
                "role": "user",
                "content": "ping from remote"
            },
            "session_id": "sess-remote",
            "parent_tool_use_id": null,
            "uuid": "remote-msg-1",
            "isReplay": true
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::User {
                message,
                uuid,
                is_replay,
                is_synthetic,
                parent_tool_use_id,
            } => {
                assert!(!is_synthetic);
                assert!(parent_tool_use_id.is_none());
                assert_eq!(uuid.as_deref(), Some("remote-msg-1"));
                assert!(is_replay);
                match message.content {
                    UserMessageContent::Text(t) => {
                        assert_eq!(t, "ping from remote");
                    }
                    UserMessageContent::Blocks(_) => panic!("expected Text"),
                }
            }
            other => panic!("expected User replay event, got {other:?}"),
        }
    }

    #[test]
    fn deserializes_synthetic_user_event() {
        let line = r#"{
            "type": "user",
            "message": {"role":"user","content":"Summary text here"},
            "isSynthetic": true
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        match ev {
            StreamEvent::User {
                message,
                is_synthetic,
                ..
            } => {
                assert!(is_synthetic);
                match message.content {
                    UserMessageContent::Text(t) => {
                        assert_eq!(t, "Summary text here");
                    }
                    UserMessageContent::Blocks(_) => panic!("expected Text"),
                }
            }
            other => panic!("expected User event, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod workflow_progress_tests {
    use super::*;

    /// Shape captured from a real `Workflow` run's `task_progress` event.
    /// Field names inside `workflow_progress` are camelCase while the
    /// enclosing event is snake_case — that split is what this pins.
    #[test]
    fn parses_task_progress_workflow_tree() {
        let line = r#"{
            "type": "system",
            "subtype": "task_progress",
            "task_id": "w4stpeffj",
            "tool_use_id": "toolu_01AxY9PTrqaJ6k9apBCi3kue",
            "description": "Review: review:completeness",
            "last_tool_name": "StructuredOutput",
            "usage": {"total_tokens": 84669, "tool_uses": 38, "duration_ms": 180027},
            "workflow_progress": [
                {"type": "workflow_phase", "index": 1, "title": "Review"},
                {"type": "workflow_agent", "index": 1, "label": "review:completeness",
                 "phaseIndex": 1, "phaseTitle": "Review", "agentId": "ae1e803ca4fd797bf",
                 "model": "claude-opus-4-8", "state": "done", "startedAt": 1782843838042,
                 "queuedAt": 1782843838028, "attempt": 1, "lastToolName": "StructuredOutput",
                 "lastToolSummary": "No functional completeness gaps",
                 "promptPreview": "CONTEXT - a code change", "lastProgressAt": 1782844018069,
                 "tokens": 84669, "toolCalls": 38, "durationMs": 180027,
                 "resultPreview": "{\"summary\":\"...\"}", "cached": false}
            ]
        }"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let StreamEvent::System {
            subtype,
            workflow_progress,
            ..
        } = ev
        else {
            panic!("expected System event");
        };
        assert_eq!(subtype, "task_progress");
        let entries = workflow_progress.expect("workflow_progress parsed");
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            WorkflowProgressEntry::Phase {
                index: 1,
                title: "Review".to_string(),
            }
        );
        let WorkflowProgressEntry::Agent(agent) = &entries[1] else {
            panic!("expected Agent entry, got {:?}", entries[1]);
        };
        assert_eq!(agent.label, "review:completeness");
        assert_eq!(agent.state, "done");
        assert_eq!(agent.phase_title.as_deref(), Some("Review"));
        assert_eq!(agent.tokens, Some(84669));
        assert_eq!(agent.tool_calls, Some(38));
        assert_eq!(agent.duration_ms, Some(180027));
        assert_eq!(agent.cached, Some(false));
    }

    /// An entry kind we don't model must not cost us the rest of the tree —
    /// the surrounding phases and agents still have to parse.
    #[test]
    fn unknown_workflow_progress_entry_does_not_fail_the_line() {
        let line = r#"{"type":"system","subtype":"task_progress","workflow_progress":[
            {"type":"workflow_log","message":"3/10 found"},
            {"type":"workflow_phase","index":2,"title":"Verify"}
        ]}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let StreamEvent::System {
            workflow_progress, ..
        } = ev
        else {
            panic!("expected System event");
        };
        let entries = workflow_progress.expect("workflow_progress parsed");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], WorkflowProgressEntry::Unknown);
        assert_eq!(
            entries[1],
            WorkflowProgressEntry::Phase {
                index: 2,
                title: "Verify".to_string(),
            }
        );
    }

    /// A `workflow_agent` stripped of every optional field must still parse.
    /// Everything is `#[serde(default)]` precisely so one renamed attribute
    /// upstream can't cost us the whole progress tick.
    #[test]
    fn workflow_agent_tolerates_missing_fields() {
        let line = r#"{"type":"system","subtype":"task_progress","workflow_progress":[
            {"type":"workflow_agent"}
        ]}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let StreamEvent::System {
            workflow_progress, ..
        } = ev
        else {
            panic!("expected System event");
        };
        let entries = workflow_progress.expect("workflow_progress parsed");
        let WorkflowProgressEntry::Agent(agent) = &entries[0] else {
            panic!("expected Agent entry");
        };
        assert_eq!(agent.label, "");
        assert_eq!(agent.state, "");
        assert_eq!(agent.tokens, None);
    }

    /// Throttled no-transition ticks omit `workflow_progress` entirely.
    /// It must deserialize to `None` (meaning "unchanged"), and must not be
    /// re-emitted as an explicit `null` on the many system events that never
    /// carry it.
    #[test]
    fn task_progress_without_workflow_tree_is_none_and_not_reserialized() {
        let line = r#"{"type":"system","subtype":"task_progress","task_id":"w4stpeffj"}"#;
        let ev: StreamEvent = serde_json::from_str(line).unwrap();
        let StreamEvent::System {
            workflow_progress, ..
        } = &ev
        else {
            panic!("expected System event");
        };
        assert!(workflow_progress.is_none());
        let re = serde_json::to_string(&ev).unwrap();
        assert!(
            !re.contains("workflow_progress"),
            "absent tree should not be re-emitted: {re}"
        );
    }
}
