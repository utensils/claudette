//! Generic Agent Client Protocol (ACP v1, `agentclientprotocol.com`) client harness.
//!
//! Speaks newline-delimited JSON-RPC 2.0 ACP over stdio against any compliant
//! ACP server (Antigravity `agy acp`, Gemini CLI `gemini --experimental-acp`,
//! Goose `goose acp`, OpenCode `opencode acp`, or custom user-configured CLIs).
//!
//! Dialect-specific quirks (such as Antigravity's OAuth API-key scrubbing,
//! retry notices, and Cloud Code Assist error envelopes) are isolated behind
//! [`AcpDialect`] so the core protocol implementation stays provider-neutral.

mod elicitation;
mod grok;
pub mod protocol;
mod stdout_dispatch;
mod subagents;
pub mod tools;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::AsyncBufReadExt;
use tokio::process::ChildStdin;
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::agent_backend::AgentBackendModel;

use crate::agent::antigravity_acp::{
    ANTIGRAVITY_AUTH_REQUIRED_MESSAGE, agy_uses_api_key, antigravity_acp_args_with_dirs,
    apply_antigravity_acp_env, extract_cloud_code_assist_message, is_antigravity_retry_notice,
    parse_antigravity_turn_failure_notice,
};
use crate::agent::environment::build_agent_command;
use crate::agent::provider_subagents::ChildApprovals;
use crate::agent::{
    AgentEvent, AssistantMessage, ContentBlock, ControlRequestInner, Delta, FileAttachment,
    InnerStreamEvent, StartContentBlock, StreamEvent, TokenUsage, TurnHandle, UserContentBlock,
    UserEventMessage, UserMessageContent,
};

pub use protocol::{
    ACP_AUTH_REQUIRED_CODE, ACP_EFFORT_SUFFIXES, ACP_PROTOCOL_VERSION, AcpAnswer, AcpCapabilities,
    AcpPermissionLevel, AcpRpcError, AcpRpcErrorBody, AcpRpcId, AcpRpcMessage, AcpRpcNotification,
    AcpRpcRequest, AcpRpcResponse, AcpRpcServerResponse, AcpSlashCommand, acp_allow_once_id,
    acp_answer, acp_approval_response_allows, acp_mcp_servers_from_claude_config,
    acp_option_grants, acp_server_request_to_control_event,
    acp_server_request_to_control_event_with_label, build_acp_approval_response_payload,
    build_acp_approval_response_payload_with_option, build_acp_initialize_request,
    build_acp_prompt_blocks, build_acp_prompt_blocks_with_context,
    build_acp_server_response_from_control_response, build_acp_user_input_response_payload,
    check_acp_approval, extract_acp_session_models, extract_acp_tool_output, is_acp_control_input,
    normalize_acp_reasoning_effort, normalize_acp_tool_input, parse_acp_capabilities,
    parse_available_commands, split_level_suffix,
};

use protocol::{
    desired_acp_mode_candidates, extract_acp_exit_code, json_rpc_notification_value,
    json_rpc_request_value, read_acp_message, resolve_effort_config_option, resolve_legacy_mode_id,
    resolve_mode_config_option, resolve_model_config_option, token_usage_from_prompt_result,
    write_acp_message,
};
use tools::{
    has_complete_tool_input, mcp_server_names_from_claude_config,
    normalize_acp_tool_input_for_tool, resolve_acp_tool_name_with_mcp,
};

type AcpStdin = Arc<tokio::sync::Mutex<ChildStdin>>;
type PendingAcpRequests = Arc<tokio::sync::Mutex<BTreeMap<AcpRpcId, PendingAcpRequest>>>;

const ACP_INIT_TIMEOUT: Duration = Duration::from_secs(30);
const ACP_CONTROL_TIMEOUT: Duration = Duration::from_secs(20);
const ACP_STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

/// Provider-specific behavior hooks for an [`AcpSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpDialect {
    /// Standard ACP v1 server (Gemini CLI, Goose, OpenCode, Kiro, custom CLIs).
    #[default]
    Generic,
    /// Grok Build CLI (`grok agent stdio`).
    Grok,
    /// Google Antigravity CLI (`agy acp`).
    Antigravity,
}

impl AcpDialect {
    pub(crate) fn is_generic(&self) -> bool {
        *self == Self::Generic
    }

    fn default_label(self) -> &'static str {
        match self {
            Self::Generic => "ACP",
            Self::Grok => "Grok Build",
            Self::Antigravity => "Antigravity",
        }
    }

    fn default_harness_name(self) -> &'static str {
        match self {
            Self::Generic | Self::Grok => "acp",
            Self::Antigravity => "antigravity",
        }
    }

    fn log_subsystem(self) -> &'static str {
        match self {
            Self::Generic => "acp",
            Self::Grok => "grok-acp",
            Self::Antigravity => "antigravity-acp",
        }
    }
}

struct PendingAcpRequest {
    method: String,
    tx: oneshot::Sender<Result<AcpRpcResponse, AcpRpcError>>,
}

#[derive(Debug, Clone)]
pub struct AcpSessionOptions {
    /// Executable path or name. Required for [`AcpDialect::Generic`]; ignored
    /// when `None` under [`AcpDialect::Antigravity`] (resolves `agy`).
    pub program: Option<PathBuf>,
    /// Arguments passed to `program` for [`AcpDialect::Generic`] (e.g.
    /// `["--experimental-acp"]` or `["acp"]`).
    pub args: Vec<String>,
    pub dialect: AcpDialect,
    /// Display name shown on permission/question cards (defaults to dialect name).
    pub agent_label: Option<String>,
    /// Harness identifier attached to subagent updates (defaults to dialect name).
    pub harness_name: Option<String>,
    pub model: Option<String>,
    pub permission_level: AcpPermissionLevel,
    /// A factory reviewer (the `review` level): the host answers its
    /// permission requests itself ([`crate::agent::review_gate`]).
    pub review_session: bool,
    pub plan_mode: bool,
    pub reasoning_effort: Option<String>,
    pub resume_session_id: Option<String>,
    pub custom_instructions: Option<String>,
    pub additional_dirs: Vec<String>,
    pub mcp_config: Option<String>,
    pub workspace_env: Option<crate::env::WorkspaceEnv>,
    pub resolved_env: Option<crate::env_provider::ResolvedEnv>,
    /// Chat identity for `claudette agent run`; `None` clears inherited vars.
    pub agent_identity: Option<crate::child_run::AgentIdentity>,
    /// Short-lived connectivity probe mode: skips auto-approve flags and never
    /// creates a session automatically.
    pub probe_mode: bool,
}

impl Default for AcpSessionOptions {
    fn default() -> Self {
        Self {
            program: None,
            args: Vec::new(),
            dialect: AcpDialect::Generic,
            agent_label: None,
            harness_name: None,
            model: None,
            permission_level: AcpPermissionLevel::Readonly,
            review_session: false,
            plan_mode: false,
            reasoning_effort: None,
            resume_session_id: None,
            custom_instructions: None,
            additional_dirs: Vec::new(),
            mcp_config: None,
            workspace_env: None,
            resolved_env: None,
            agent_identity: None,
            probe_mode: false,
        }
    }
}

#[derive(Debug, Default)]
struct AcpTurnState {
    text: String,
    last_assistant_text: String,
    thinking: String,
    text_block_open: bool,
    thinking_block_open: bool,
    started_tools: HashSet<String>,
    emitted_input_tools: HashSet<String>,
    tool_names: HashMap<String, String>,
    tool_inputs: HashMap<String, Value>,
    last_context_used: Option<u64>,
    last_context_window: Option<u64>,
    turn_failure_notice: Option<String>,
}

impl AcpTurnState {
    fn reset_for_turn(&mut self) {
        self.text.clear();
        self.last_assistant_text.clear();
        self.thinking.clear();
        self.text_block_open = false;
        self.thinking_block_open = false;
        self.started_tools.clear();
        self.emitted_input_tools.clear();
        self.tool_names.clear();
        self.tool_inputs.clear();
        self.last_context_used = None;
        self.turn_failure_notice = None;
    }

    fn drain_text_and_thinking(&mut self) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        if self.thinking_block_open {
            self.thinking_block_open = false;
            events.push(AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::ContentBlockStop { index: 1 },
            }));
        }
        if self.text_block_open {
            self.text_block_open = false;
            events.push(AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::ContentBlockStop { index: 0 },
            }));
        }
        let mut blocks = Vec::new();
        if !self.thinking.is_empty() {
            blocks.push(ContentBlock::Thinking {
                thinking: std::mem::take(&mut self.thinking),
            });
        }
        if !self.text.is_empty() {
            let drained_text = std::mem::take(&mut self.text);
            if !drained_text.trim().is_empty() {
                self.last_assistant_text = drained_text.clone();
            }
            blocks.push(ContentBlock::Text { text: drained_text });
        }
        if !blocks.is_empty() {
            events.push(AgentEvent::Stream(StreamEvent::Assistant {
                message: AssistantMessage {
                    content: blocks,
                    model: None,
                },
                parent_tool_use_id: None,
            }));
        }
        events
    }
}

pub struct AcpSession {
    pid: u32,
    dialect: AcpDialect,
    agent_label: String,
    harness_name: String,
    child_approvals: ChildApprovals,
    delegations: subagents::Delegations,
    stdin: Option<AcpStdin>,
    event_tx: broadcast::Sender<AgentEvent>,
    pending: PendingAcpRequests,
    next_request_id: AtomicI64,
    working_dir: PathBuf,
    model: Arc<tokio::sync::Mutex<Option<String>>>,
    permission_level: Arc<tokio::sync::Mutex<AcpPermissionLevel>>,
    review_session: bool,
    plan_mode: Arc<tokio::sync::Mutex<bool>>,
    reasoning_effort: Arc<tokio::sync::Mutex<Option<String>>>,
    resume_session_id: Option<String>,
    custom_instructions: Option<String>,
    mcp_config: Option<String>,
    known_mcp_servers: Arc<Vec<String>>,
    /// This session's child-run credential, used only to scrub stderr and
    /// RPC error messages; `None` for probes.
    child_auth: Option<String>,
    capabilities: Arc<tokio::sync::Mutex<AcpCapabilities>>,
    acp_session_id: Arc<tokio::sync::Mutex<Option<String>>>,
    config_options: Arc<tokio::sync::Mutex<Vec<Value>>>,
    current_mode: Arc<tokio::sync::Mutex<Option<String>>>,
    available_commands: Arc<tokio::sync::Mutex<Vec<AcpSlashCommand>>>,
    turn_state: Arc<tokio::sync::Mutex<AcpTurnState>>,
}

impl AcpSession {
    pub async fn start_with_options(
        working_dir: &Path,
        client_version: &str,
        options: AcpSessionOptions,
    ) -> Result<Self, String> {
        crate::missing_cli::precheck_cwd(working_dir)?;

        let dialect = options.dialect;
        let agent_label = options
            .agent_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dialect.default_label())
            .to_string();
        crate::code_trust::agent::refuse_acp(
            crate::code_trust::for_spawn(working_dir, options.resolved_env.as_ref()),
            &agent_label,
        )?;
        let harness_name = options
            .harness_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dialect.default_harness_name())
            .to_string();

        let instructions = crate::session_dirs::append_additional_dirs_instructions(
            options.custom_instructions.as_deref(),
            &options.additional_dirs,
        );
        let (program, args) = match dialect {
            AcpDialect::Antigravity => {
                let agy_path = match options.program {
                    Some(p) => p,
                    None => crate::agent::binary::resolve_agy_path().await.into(),
                };
                let args = antigravity_acp_args_with_dirs(
                    options.permission_level,
                    options.plan_mode,
                    options.probe_mode,
                    &options.additional_dirs,
                );
                (agy_path, args)
            }
            AcpDialect::Generic | AcpDialect::Grok => {
                let program = options
                    .program
                    .filter(|p| !p.as_os_str().is_empty())
                    .ok_or_else(|| "ACP backend is missing a command to execute".to_string())?;
                let mut args = options.args;
                if dialect == AcpDialect::Grok
                    && let Some(rules) = &instructions
                {
                    // Global flag, before the agent subcommand. The command
                    // banner redacts this flag, just as it does for Claude.
                    // A leading newline keeps Markdown bullets from being
                    // parsed as CLI options while preserving a separate value.
                    args.splice(
                        0..0,
                        ["--append-system-prompt".into(), format!("\n{rules}")],
                    );
                }
                (program, args)
            }
        };

        let built_command = build_agent_command(
            program.as_os_str(),
            &args,
            working_dir,
            options.resolved_env.as_ref(),
        )
        .await;
        let mut cmd = built_command.command;
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());

        match dialect {
            AcpDialect::Antigravity => {
                apply_antigravity_acp_env(&mut cmd, agy_uses_api_key(dirs::home_dir().as_deref()));
            }
            AcpDialect::Generic | AcpDialect::Grok => {
                // Never leak an outer Claudette MCP token into an ACP server's
                // environment (its shell commands would inherit it).
                cmd.env_remove(crate::agent_mcp::server::ENV_TOKEN);
            }
        }

        if let Some(env) = options.workspace_env.as_ref() {
            env.apply(&mut cmd);
        }
        let agent_identity = options.agent_identity.filter(|_| !options.probe_mode);
        crate::child_run::apply_agent_identity(&mut cmd, agent_identity.as_ref());
        let child_auth = agent_identity
            .as_ref()
            .map(|identity| identity.child_auth().to_string());

        let grok_key = dialect == AcpDialect::Grok && grok::key_present(&cmd);
        let program_display = program.to_string_lossy().into_owned();
        let mut child = cmd.spawn().map_err(|e| {
            if dialect == AcpDialect::Grok {
                crate::missing_cli::map_spawn_err(&e, "grok", || {
                    format!("Failed to start Grok Build: {e}")
                })
            } else if dialect == AcpDialect::Antigravity {
                crate::missing_cli::map_spawn_err(&e, "agy", || {
                    format!("Failed to spawn Antigravity ACP server: {e}")
                })
            } else {
                format!("Failed to spawn ACP server `{program_display}`: {e}")
            }
        })?;
        let pid = child
            .id()
            .ok_or_else(|| format!("{agent_label} ACP server exited immediately"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("Failed to capture {agent_label} ACP stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("Failed to capture {agent_label} ACP stdout"))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| format!("Failed to capture {agent_label} ACP stderr"))?;

        let known_mcp_servers = Arc::new(mcp_server_names_from_claude_config(
            options.mcp_config.as_deref(),
        ));
        let (event_tx, _) = broadcast::channel(2048);
        let session = Self {
            pid,
            dialect,
            agent_label,
            harness_name,
            stdin: Some(Arc::new(tokio::sync::Mutex::new(stdin))),
            child_approvals: ChildApprovals::default(),
            delegations: subagents::Delegations::default(),
            event_tx,
            pending: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            next_request_id: AtomicI64::new(1),
            working_dir: working_dir.to_path_buf(),
            model: Arc::new(tokio::sync::Mutex::new(options.model)),
            permission_level: Arc::new(tokio::sync::Mutex::new(options.permission_level)),
            review_session: options.review_session,
            plan_mode: Arc::new(tokio::sync::Mutex::new(options.plan_mode)),
            reasoning_effort: Arc::new(tokio::sync::Mutex::new(normalize_acp_reasoning_effort(
                options.reasoning_effort.as_deref(),
            ))),
            resume_session_id: options.resume_session_id,
            custom_instructions: instructions,
            mcp_config: options.mcp_config,
            known_mcp_servers,
            child_auth: child_auth.clone(),
            capabilities: Arc::new(tokio::sync::Mutex::new(AcpCapabilities::default())),
            acp_session_id: Arc::new(tokio::sync::Mutex::new(None)),
            config_options: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            current_mode: Arc::new(tokio::sync::Mutex::new(None)),
            available_commands: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            turn_state: Arc::new(tokio::sync::Mutex::new(AcpTurnState::default())),
        };

        session.spawn_stdout_reader(stdout);
        let stderr_task = session.spawn_stderr_reader(stderr, child_auth);
        session.spawn_exit_watcher(child, stderr_task);

        let command_line = crate::agent::args::format_redacted_invocation(
            &built_command.invocation_program,
            &built_command.invocation_args,
        );
        let _ = session
            .event_tx
            .send(AgentEvent::Stream(StreamEvent::system_command_line(
                command_line,
            )));

        if let Err(err) = session.initialize(client_version, grok_key).await {
            fail_pending_requests(&session.pending, "ACP initialize failed").await;
            let _ = crate::agent::process::stop_agent_graceful(pid).await;
            return Err(err);
        }

        if !options.probe_mode
            && session.resume_session_id.is_some()
            && let Err(err) = session.ensure_session().await
        {
            fail_pending_requests(&session.pending, "ACP resume failed").await;
            let _ = crate::agent::process::stop_agent_graceful(pid).await;
            return Err(err);
        }

        Ok(session)
    }

    #[doc(hidden)]
    pub fn new_for_test(pid: u32, dialect: AcpDialect) -> Self {
        let (event_tx, _) = broadcast::channel(128);
        Self {
            pid,
            dialect,
            agent_label: dialect.default_label().to_string(),
            harness_name: dialect.default_harness_name().to_string(),
            stdin: None,
            child_approvals: ChildApprovals::default(),
            delegations: subagents::Delegations::default(),
            event_tx,
            pending: Arc::new(tokio::sync::Mutex::new(BTreeMap::new())),
            next_request_id: AtomicI64::new(1),
            working_dir: PathBuf::from("/tmp"),
            model: Arc::new(tokio::sync::Mutex::new(None)),
            permission_level: Arc::new(tokio::sync::Mutex::new(AcpPermissionLevel::Readonly)),
            review_session: false,
            plan_mode: Arc::new(tokio::sync::Mutex::new(false)),
            reasoning_effort: Arc::new(tokio::sync::Mutex::new(None)),
            resume_session_id: None,
            custom_instructions: None,
            mcp_config: None,
            known_mcp_servers: Arc::new(Vec::new()),
            child_auth: None,
            capabilities: Arc::new(tokio::sync::Mutex::new(AcpCapabilities::default())),
            acp_session_id: Arc::new(tokio::sync::Mutex::new(None)),
            config_options: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            current_mode: Arc::new(tokio::sync::Mutex::new(None)),
            available_commands: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            turn_state: Arc::new(tokio::sync::Mutex::new(AcpTurnState::default())),
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn dialect(&self) -> AcpDialect {
        self.dialect
    }

    pub(crate) fn child_control_replay(&self) -> crate::agent::ChildControlReplay {
        self.child_approvals
            .replay(self.dialect.default_harness_name())
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AgentEvent> {
        self.event_tx.subscribe()
    }

    pub async fn agent_version(&self) -> Option<String> {
        self.capabilities.lock().await.agent_version.clone()
    }

    pub async fn agent_name(&self) -> Option<String> {
        self.capabilities.lock().await.agent_name.clone()
    }

    pub async fn capabilities(&self) -> AcpCapabilities {
        self.capabilities.lock().await.clone()
    }

    pub async fn available_commands(&self) -> Vec<AcpSlashCommand> {
        self.available_commands.lock().await.clone()
    }

    /// Lightweight readiness + auth probe using `session/list { cwd }` so no
    /// stray conversation is created on disk.
    pub async fn list_sessions_probe(&self) -> Result<(), String> {
        let request = AcpRpcRequest {
            id: AcpRpcId::Integer(self.next_id()),
            method: "session/list".to_string(),
            params: Some(json!({
                "cwd": self.working_dir,
            })),
        };
        self.send_request(request, Some(ACP_CONTROL_TIMEOUT))
            .await
            .map(|_| ())
    }

    /// Discover available models from a generic ACP server by opening a
    /// temporary session (`session/new`), reading `configOptions` / `models`,
    /// and closing it with `session/close` when advertised.
    pub async fn discover_models(
        &self,
        default_context_window: u32,
    ) -> Result<Vec<AgentBackendModel>, String> {
        let response = self
            .send_request(
                AcpRpcRequest {
                    id: AcpRpcId::Integer(self.next_id()),
                    method: "session/new".to_string(),
                    params: Some(json!({
                        "cwd": self.working_dir,
                        "mcpServers": [],
                    })),
                },
                Some(ACP_CONTROL_TIMEOUT),
            )
            .await?;
        let models = extract_acp_session_models(&response.result, default_context_window);
        if self.capabilities.lock().await.close_session
            && let Some(sid) = response.result.get("sessionId").and_then(Value::as_str)
        {
            let _ = self
                .send_request(
                    AcpRpcRequest {
                        id: AcpRpcId::Integer(self.next_id()),
                        method: "session/close".to_string(),
                        params: Some(json!({ "sessionId": sid })),
                    },
                    Some(ACP_CONTROL_TIMEOUT),
                )
                .await;
        }
        Ok(models)
    }

    /// Cleanly close the active ACP session when `sessionCapabilities.close`
    /// is advertised.
    pub async fn close_session(&self) -> Result<(), String> {
        if !self.capabilities.lock().await.close_session {
            return Ok(());
        }
        let session_id = self.acp_session_id.lock().await.take();
        let Some(session_id) = session_id else {
            return Ok(());
        };
        self.send_request(
            AcpRpcRequest {
                id: AcpRpcId::Integer(self.next_id()),
                method: "session/close".to_string(),
                params: Some(json!({ "sessionId": session_id })),
            },
            Some(ACP_CONTROL_TIMEOUT),
        )
        .await
        .map(|_| ())
    }

    /// Fork the active ACP session when `sessionCapabilities.fork` is
    /// advertised, returning the forked session ID.
    pub async fn fork_session(&self) -> Result<String, String> {
        if !self.capabilities.lock().await.fork_session {
            return Err(format!(
                "{} ACP server does not advertise session/fork support",
                self.agent_label
            ));
        }
        let session_id = self
            .acp_session_id
            .lock()
            .await
            .clone()
            .ok_or_else(|| format!("{} ACP has no active session to fork", self.agent_label))?;
        let response = self
            .send_request(
                AcpRpcRequest {
                    id: AcpRpcId::Integer(self.next_id()),
                    method: "session/fork".to_string(),
                    params: Some(json!({
                        "sessionId": session_id,
                        "cwd": self.working_dir,
                    })),
                },
                Some(ACP_CONTROL_TIMEOUT),
            )
            .await?;
        response
            .result
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                format!(
                    "{} ACP `session/fork` did not return a sessionId",
                    self.agent_label
                )
            })
    }

    pub async fn send_turn(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
    ) -> Result<TurnHandle, String> {
        let mut broadcast_rx = self.event_tx.subscribe();
        let session_id = self.ensure_session().await?;
        let (accepts_images, accepts_embedded_context) = {
            let caps = self.capabilities.lock().await;
            (caps.accepts_images, caps.embedded_context)
        };
        let blocks = build_acp_prompt_blocks_with_context(
            prompt,
            attachments,
            accepts_images,
            accepts_embedded_context,
        )?;

        {
            let mut state = self.turn_state.lock().await;
            state.reset_for_turn();
        }

        let _ = self.event_tx.send(acp_init_system_event(&session_id));

        let request = AcpRpcRequest {
            id: AcpRpcId::Integer(self.next_id()),
            method: "session/prompt".to_string(),
            params: Some(json!({
                "sessionId": session_id,
                "prompt": blocks,
            })),
        };

        let stdin = self
            .stdin
            .clone()
            .ok_or_else(|| format!("{} ACP stdin is not available", self.agent_label))?;
        let pending = self.pending.clone();
        let event_tx = self.event_tx.clone();
        let turn_state = self.turn_state.clone();
        let plan_mode_flag = self.plan_mode.clone();
        let current_mode_flag = self.current_mode.clone();
        let child_auth = self.child_auth.clone();
        let dialect = self.dialect;
        let agent_label = self.agent_label.clone();
        let harness_name = self.harness_name.clone();
        let child_approvals = self.child_approvals.clone();
        let delegations = self.delegations.clone();
        let started_at = Instant::now();

        let (tx, rx) = oneshot::channel();
        {
            let mut map = pending.lock().await;
            map.insert(
                request.id.clone(),
                PendingAcpRequest {
                    method: request.method.clone(),
                    tx,
                },
            );
        }
        let write_result = {
            let mut writer = stdin.lock().await;
            write_acp_message(&mut *writer, &json_rpc_request_value(&request)).await
        };
        if let Err(err) = write_result {
            pending.lock().await.remove(&request.id);
            return Err(err);
        }

        tokio::spawn(async move {
            let outcome = rx.await;
            let duration_ms = Some(started_at.elapsed().as_millis() as i64);
            let (drained, failure_notice, last_window, last_context_used, last_assistant_text) = {
                let mut state = turn_state.lock().await;
                let drained = state.drain_text_and_thinking();
                let notice = state.turn_failure_notice.take();
                let window = state.last_context_window;
                let used = state.last_context_used.take();
                let last_text = std::mem::take(&mut state.last_assistant_text);
                (drained, notice, window, used, last_text)
            };
            for ev in drained {
                let _ = event_tx.send(ev);
            }
            let in_plan_mode = *plan_mode_flag.lock().await
                || current_mode_flag.lock().await.as_deref() == Some("plan");
            let (result_event, fallback_status) = match outcome {
                Ok(Ok(response)) => {
                    let stop_reason = response
                        .result
                        .get("stopReason")
                        .and_then(Value::as_str)
                        .unwrap_or("end_turn");
                    let usage = token_usage_from_prompt_result(
                        &response.result,
                        last_window,
                        last_context_used,
                    );
                    if let Some(notice) = failure_notice {
                        (
                            AgentEvent::Stream(StreamEvent::Result {
                                subtype: "error".to_string(),
                                result: Some(notice),
                                total_cost_usd: None,
                                duration_ms,
                                usage,
                                model_usage: None,
                                is_error: None,
                            }),
                            Some("failed"),
                        )
                    } else if stop_reason == "refusal" {
                        (
                            AgentEvent::Stream(StreamEvent::Result {
                                subtype: "error".to_string(),
                                result: Some(format!("{agent_label} refused the prompt.")),
                                total_cost_usd: None,
                                duration_ms,
                                usage,
                                model_usage: None,
                                is_error: None,
                            }),
                            Some("failed"),
                        )
                    } else {
                        let fallback_status = if matches!(stop_reason, "cancelled" | "canceled") {
                            Some("stopped")
                        } else {
                            Some("completed")
                        };
                        if in_plan_mode
                            && stop_reason == "end_turn"
                            && !last_assistant_text.trim().is_empty()
                        {
                            let tool_use_id = format!("acp-plan-approval-{}", uuid::Uuid::new_v4());
                            let _ =
                                event_tx.send(AgentEvent::Stream(StreamEvent::ControlRequest {
                                    request_id: format!("synthetic-acp-plan-{tool_use_id}"),
                                    request: ControlRequestInner::CanUseTool {
                                        tool_name: "ExitPlanMode".to_string(),
                                        tool_use_id,
                                        input: json!({
                                            "codexSyntheticPlan": true,
                                            "acpSyntheticPlan": true,
                                            "codexPlanContent": last_assistant_text,
                                            "allowedPrompts": [],
                                        }),
                                        agent_id: None,
                                    },
                                }));
                        }
                        (
                            AgentEvent::Stream(StreamEvent::Result {
                                subtype: "success".to_string(),
                                result: None,
                                total_cost_usd: None,
                                duration_ms,
                                usage,
                                model_usage: None,
                                is_error: None,
                            }),
                            fallback_status,
                        )
                    }
                }
                Ok(Err(rpc_error)) => {
                    let fallback_status = if rpc_error.error.code == -32800 {
                        Some("stopped")
                    } else {
                        Some("failed")
                    };
                    (
                        AgentEvent::Stream(StreamEvent::Result {
                            subtype: "error".to_string(),
                            result: Some(
                                crate::child_run::redact_child_auth_text(
                                    &format_acp_rpc_error_for_dialect(
                                        dialect,
                                        &agent_label,
                                        "session/prompt",
                                        &rpc_error,
                                    ),
                                    child_auth.as_deref(),
                                )
                                .into_owned(),
                            ),
                            total_cost_usd: None,
                            duration_ms,
                            usage: None,
                            model_usage: None,
                            is_error: None,
                        }),
                        fallback_status,
                    )
                }
                Err(_) => (
                    AgentEvent::Stream(StreamEvent::Result {
                        subtype: "error".to_string(),
                        result: Some(format!(
                            "{agent_label} ACP response channel closed before the turn completed."
                        )),
                        total_cost_usd: None,
                        duration_ms,
                        usage: None,
                        model_usage: None,
                        is_error: None,
                    }),
                    None,
                ),
            };
            delegations.finish_turn(fallback_status, &child_approvals, &harness_name, &event_tx);
            let _ = event_tx.send(result_event);
        });

        let (mpsc_tx, mpsc_rx) = mpsc::channel::<AgentEvent>(128);
        let subsystem = self.dialect.log_subsystem();
        tokio::spawn(async move {
            loop {
                match broadcast_rx.recv().await {
                    Ok(event) => {
                        let is_turn_end =
                            matches!(&event, AgentEvent::Stream(StreamEvent::Result { .. }));
                        let is_process_exit = matches!(&event, AgentEvent::ProcessExited(_));
                        if mpsc_tx.send(event).await.is_err() {
                            break;
                        }
                        if is_turn_end || is_process_exit {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(
                            target: "claudette::agent",
                            subsystem,
                            dropped_events = n,
                            "broadcast lag — ACP per-turn receiver missed events"
                        );
                    }
                }
            }
        });

        Ok(TurnHandle {
            event_rx: mpsc_rx,
            pid: self.pid,
        })
    }

    pub async fn interrupt_turn(&self) -> Result<(), String> {
        let session_id =
            self.acp_session_id.lock().await.clone().ok_or_else(|| {
                format!("{} ACP has no active session to cancel", self.agent_label)
            })?;
        self.send_notification(AcpRpcNotification {
            method: "session/cancel".to_string(),
            params: Some(json!({ "sessionId": session_id })),
        })
        .await
    }

    pub async fn send_control_response(
        &self,
        request_id: &str,
        response: Value,
    ) -> Result<(), String> {
        let server_response =
            build_acp_server_response_from_control_response(request_id, response)?;
        let stdin = self
            .stdin
            .as_ref()
            .ok_or_else(|| format!("{} ACP stdin is not available", self.agent_label))?;
        let mut writer = stdin.lock().await;
        write_acp_message(&mut *writer, &server_response).await?;
        self.child_approvals
            .answered(request_id, &self.harness_name, &self.event_tx);
        Ok(())
    }

    async fn initialize(&self, client_version: &str, grok_key: bool) -> Result<(), String> {
        let request = build_acp_initialize_request(self.next_id(), client_version);
        let response = self.send_request(request, Some(ACP_INIT_TIMEOUT)).await?;
        let protocol_version = response
            .result
            .get("protocolVersion")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        if protocol_version != ACP_PROTOCOL_VERSION {
            return Err(format!(
                "Unsupported {} ACP protocol version: {protocol_version}",
                self.agent_label
            ));
        }
        if self.dialect == AcpDialect::Grok {
            let request = grok::authenticate(self.next_id(), &response.result, grok_key)?;
            self.send_request(request, Some(ACP_CONTROL_TIMEOUT))
                .await?;
            *self.available_commands.lock().await =
                parse_available_commands(&response.result["_meta"]);
        }
        let caps = parse_acp_capabilities(&response.result);
        *self.capabilities.lock().await = caps;
        Ok(())
    }

    async fn ensure_session(&self) -> Result<String, String> {
        if let Some(session_id) = self.acp_session_id.lock().await.clone() {
            return Ok(session_id);
        }
        let caps = self.capabilities.lock().await.clone();
        let mcp_servers = acp_mcp_servers_from_claude_config(self.mcp_config.as_deref());
        let meta = if caps.supports_system_prompt_append
            && let Some(instructions) = self
                .custom_instructions
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            Some(json!({
                "antigravity": {
                    "systemPrompt": {
                        "append": instructions,
                    }
                }
            }))
        } else {
            None
        };

        let (session_id, response_value) =
            if let Some(resume_id) = self.resume_session_id.as_deref() {
                let method = if caps.resume_session {
                    "session/resume"
                } else if caps.load_session {
                    "session/load"
                } else {
                    return Err(format!(
                        "{} ACP server does not support resuming sessions",
                        self.agent_label
                    ));
                };
                let mut params = json!({
                    "sessionId": resume_id,
                    "cwd": self.working_dir,
                    "mcpServers": mcp_servers,
                });
                if let Some(meta) = meta.clone()
                    && let Some(obj) = params.as_object_mut()
                {
                    obj.insert("_meta".to_string(), meta);
                }
                let id = AcpRpcId::Integer(self.next_id());
                if method == "session/load" {
                    self.delegations.begin_load(id.clone());
                }
                let response = self
                    .send_request(
                        AcpRpcRequest {
                            id,
                            method: method.to_string(),
                            params: Some(params),
                        },
                        Some(ACP_CONTROL_TIMEOUT),
                    )
                    .await?;
                let sid = response
                    .result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or(resume_id)
                    .to_string();
                (sid, response.result)
            } else {
                let mut params = json!({
                    "cwd": self.working_dir,
                    "mcpServers": mcp_servers,
                });
                if let Some(meta) = meta
                    && let Some(obj) = params.as_object_mut()
                {
                    obj.insert("_meta".to_string(), meta);
                }
                let response = self
                    .send_request(
                        AcpRpcRequest {
                            id: AcpRpcId::Integer(self.next_id()),
                            method: "session/new".to_string(),
                            params: Some(params),
                        },
                        Some(ACP_CONTROL_TIMEOUT),
                    )
                    .await?;
                let sid = response
                    .result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        format!(
                            "{} ACP `session/new` did not return a sessionId",
                            self.agent_label
                        )
                    })?
                    .to_string();
                (sid, response.result)
            };

        *self.acp_session_id.lock().await = Some(session_id.clone());
        if let Err(error) = self
            .apply_session_options(&session_id, &response_value)
            .await
        {
            let _ = self.close_session().await;
            *self.acp_session_id.lock().await = None;
            return Err(error);
        }
        Ok(session_id)
    }

    /// Apply model, reasoning effort, and mode changes live on the running ACP
    /// session via `session/set_config_option`, avoiding a subprocess restart.
    pub async fn update_session_config(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        permission_level: AcpPermissionLevel,
        plan_mode: bool,
    ) -> Result<(), String> {
        *self.model.lock().await = model.map(str::to_string);
        *self.reasoning_effort.lock().await = normalize_acp_reasoning_effort(effort);
        *self.permission_level.lock().await = permission_level;
        *self.plan_mode.lock().await = plan_mode;

        let Some(session_id) = self.acp_session_id.lock().await.clone() else {
            return Ok(());
        };
        let cached = self.config_options.lock().await.clone();
        let synthetic_result = json!({ "configOptions": cached });
        self.apply_session_options(&session_id, &synthetic_result)
            .await
    }

    async fn apply_session_options(
        &self,
        session_id: &str,
        session_result: &Value,
    ) -> Result<(), String> {
        let mut config_options = session_result
            .get("configOptions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        // 1. Model selection (with optional leveled-ID decomposition).
        let requested_model = self.model.lock().await.clone();
        let mut effective_effort = self.reasoning_effort.lock().await.clone();
        if let Some(requested_model) = requested_model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            if let Some((config_id, target_value, inferred_effort)) =
                resolve_model_config_option(&config_options, requested_model)
            {
                if effective_effort.is_none() {
                    effective_effort = inferred_effort;
                }
                if let Some(updated) = self
                    .set_config_option(session_id, &config_id, &target_value)
                    .await?
                {
                    config_options = updated;
                }
            } else {
                let selection = self
                    .send_request(
                        AcpRpcRequest {
                            id: AcpRpcId::Integer(self.next_id()),
                            method: "session/set_model".to_string(),
                            params: Some(json!({
                                "sessionId": session_id,
                                "modelId": requested_model,
                            })),
                        },
                        Some(ACP_CONTROL_TIMEOUT),
                    )
                    .await;
                if self.dialect == AcpDialect::Grok {
                    selection?;
                }
            }
        }

        // 2. Reasoning effort (`category: "thought_level"`).
        if let Some(effort) = effective_effort.as_deref()
            && let Some((config_id, value)) = resolve_effort_config_option(&config_options, effort)
            && let Some(updated) = self
                .set_config_option(session_id, &config_id, &value)
                .await?
        {
            config_options = updated;
        }

        // 3. Session mode (`plan`, `accept-edits`, `auto`, `default`).
        let permission_level = *self.permission_level.lock().await;
        let plan_mode = *self.plan_mode.lock().await;
        let grok_mode =
            (self.dialect == AcpDialect::Grok).then(|| grok::mode(permission_level, plan_mode));
        let desired_modes = match grok_mode {
            Some(mode) => vec![mode],
            None => desired_acp_mode_candidates(permission_level, plan_mode),
        };
        if let Some((config_id, mode_value)) =
            resolve_mode_config_option(&config_options, &desired_modes)
        {
            if let Some(updated) = self
                .set_config_option(session_id, &config_id, &mode_value)
                .await?
            {
                config_options = updated;
            }
            *self.current_mode.lock().await = Some(mode_value);
        } else if let Some(mode_id) = grok_mode
            .map(str::to_string)
            .or_else(|| resolve_legacy_mode_id(session_result, &desired_modes))
        {
            let selection = self
                .send_request(
                    AcpRpcRequest {
                        id: AcpRpcId::Integer(self.next_id()),
                        method: "session/set_mode".to_string(),
                        params: Some(json!({
                            "sessionId": session_id,
                            "modeId": mode_id,
                        })),
                    },
                    Some(ACP_CONTROL_TIMEOUT),
                )
                .await;
            if self.dialect == AcpDialect::Grok {
                selection?;
            }
            *self.current_mode.lock().await = Some(mode_id);
        }

        if !config_options.is_empty() {
            *self.config_options.lock().await = config_options;
        }
        Ok(())
    }

    async fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &str,
    ) -> Result<Option<Vec<Value>>, String> {
        let response = self
            .send_request(
                AcpRpcRequest {
                    id: AcpRpcId::Integer(self.next_id()),
                    method: "session/set_config_option".to_string(),
                    params: Some(json!({
                        "sessionId": session_id,
                        "configId": config_id,
                        "value": value,
                    })),
                },
                Some(ACP_CONTROL_TIMEOUT),
            )
            .await;
        match response {
            Ok(resp) => Ok(resp
                .result
                .get("configOptions")
                .and_then(Value::as_array)
                .cloned()),
            // A rejected Grok selection must not send the prompt to Auto
            // (or to the old model). Keep existing ACP dialects best-effort.
            Err(err) if self.dialect == AcpDialect::Grok => Err(err),
            Err(err) => {
                tracing::warn!(
                    target: "claudette::agent",
                    subsystem = self.dialect.log_subsystem(),
                    pid = self.pid,
                    config_id,
                    value,
                    error = %err,
                    "failed to apply ACP config option"
                );
                Ok(None)
            }
        }
    }

    async fn send_request(
        &self,
        request: AcpRpcRequest,
        timeout: Option<Duration>,
    ) -> Result<AcpRpcResponse, String> {
        let stdin = self
            .stdin
            .as_ref()
            .ok_or_else(|| format!("{} ACP stdin is not available", self.agent_label))?;
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().await;
            pending.insert(
                request.id.clone(),
                PendingAcpRequest {
                    method: request.method.clone(),
                    tx,
                },
            );
        }
        let write_result = {
            let mut writer = stdin.lock().await;
            write_acp_message(&mut *writer, &json_rpc_request_value(&request)).await
        };
        if let Err(err) = write_result {
            self.pending.lock().await.remove(&request.id);
            return Err(err);
        }
        let awaited = match timeout {
            Some(limit) => match tokio::time::timeout(limit, rx).await {
                Ok(result) => result,
                Err(_) => {
                    self.pending.lock().await.remove(&request.id);
                    return Err(format!(
                        "{} ACP `{}` timed out after {}s",
                        self.agent_label,
                        request.method,
                        limit.as_secs()
                    ));
                }
            },
            None => rx.await,
        };
        match awaited.map_err(|_| {
            format!(
                "{} ACP response channel closed for `{}`",
                self.agent_label, request.method
            )
        })? {
            Ok(response) => Ok(response),
            Err(error) => Err(crate::child_run::redact_child_auth_text(
                &format_acp_rpc_error_for_dialect(
                    self.dialect,
                    &self.agent_label,
                    &request.method,
                    &error,
                ),
                self.child_auth.as_deref(),
            )
            .into_owned()),
        }
    }

    async fn send_notification(&self, notification: AcpRpcNotification) -> Result<(), String> {
        let stdin = self
            .stdin
            .as_ref()
            .ok_or_else(|| format!("{} ACP stdin is not available", self.agent_label))?;
        let mut writer = stdin.lock().await;
        write_acp_message(&mut *writer, &json_rpc_notification_value(&notification)).await
    }

    fn next_id(&self) -> i64 {
        self.next_request_id.fetch_add(1, Ordering::Relaxed)
    }

    fn spawn_stdout_reader(&self, stdout: tokio::process::ChildStdout) {
        let event_tx = self.event_tx.clone();
        let approvals = self.child_approvals.clone();
        let delegations = self.delegations.clone();
        let pending = self.pending.clone();
        let stdin = self.stdin.clone();
        let turn_state = self.turn_state.clone();
        let available_commands = self.available_commands.clone();
        let config_options = self.config_options.clone();
        let current_mode = self.current_mode.clone();
        let plan_mode = self.plan_mode.clone();
        let known_mcp_servers = self.known_mcp_servers.clone();
        let root_session = self.acp_session_id.clone();
        let resume_session = self.resume_session_id.clone();
        let dialect = self.dialect;
        let agent_label = self.agent_label.clone();
        let harness_name = self.harness_name.clone();
        let pid = self.pid;
        let mut dispatch = stdout_dispatch::StdoutDispatch {
            pid,
            dialect,
            review_session: self.review_session,
            worktree: self.working_dir.clone(),
            agent_label,
            harness_name,
            event_tx: event_tx.clone(),
            approvals,
            pending: pending.clone(),
            stdin,
            turn_state,
            available_commands,
            config_options,
            current_mode,
            plan_mode,
            known_mcp_servers,
            root_session,
            resume_session,
            delegations,
        };
        tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(stdout);
            loop {
                match read_acp_message(&mut reader).await {
                    Ok(Some(message)) => dispatch.dispatch(message).await,
                    Ok(None) => {
                        fail_pending_requests(&pending, "ACP stdout closed before responding")
                            .await;
                        break;
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "claudette::agent",
                            subsystem = dialect.log_subsystem(),
                            pid,
                            error = %err,
                            "failed to read ACP stdout"
                        );
                        let _ = event_tx.send(AgentEvent::Stderr(err.clone()));
                        fail_pending_requests(&pending, &err).await;
                        break;
                    }
                }
            }
        });
    }

    fn spawn_stderr_reader(
        &self,
        stderr: tokio::process::ChildStderr,
        child_auth: Option<String>,
    ) -> tokio::task::JoinHandle<()> {
        let event_tx = self.event_tx.clone();
        let subsystem = self.dialect.log_subsystem();
        let pid = self.pid;
        tokio::spawn(async move {
            let mut reader = tokio::io::BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let scrubbed = crate::child_run::redact_child_auth_text(
                            trimmed,
                            child_auth.as_deref(),
                        );
                        tracing::debug!(
                            target: "claudette::agent",
                            subsystem,
                            pid,
                            line = %scrubbed,
                            "acp stderr"
                        );
                        let _ = event_tx.send(AgentEvent::Stderr(scrubbed.into_owned()));
                    }
                    Err(err) => {
                        tracing::warn!(
                            target: "claudette::agent",
                            subsystem,
                            pid,
                            error = %err,
                            "failed to read ACP stderr"
                        );
                        break;
                    }
                }
            }
        })
    }

    fn spawn_exit_watcher(
        &self,
        mut child: tokio::process::Child,
        stderr_task: tokio::task::JoinHandle<()>,
    ) {
        let event_tx = self.event_tx.clone();
        let approvals = self.child_approvals.clone();
        let pending = self.pending.clone();
        tokio::spawn(async move {
            let status = child.wait().await.ok().and_then(|s| s.code());
            let _ = tokio::time::timeout(ACP_STDERR_DRAIN_TIMEOUT, stderr_task).await;
            fail_pending_requests(&pending, "ACP process exited").await;
            approvals.closed(&event_tx);
            let _ = event_tx.send(AgentEvent::ProcessExited(status));
        });
    }
}

fn acp_init_system_event(session_id: &str) -> AgentEvent {
    AgentEvent::Stream(StreamEvent::System {
        subtype: "init".to_string(),
        session_id: Some(session_id.to_string()),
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
    })
}

pub fn format_acp_rpc_error_for_dialect(
    dialect: AcpDialect,
    agent_label: &str,
    method: &str,
    error: &AcpRpcError,
) -> String {
    if error.error.code == ACP_AUTH_REQUIRED_CODE {
        if dialect == AcpDialect::Grok {
            return grok::AUTH_REQUIRED.to_string();
        }
        if dialect == AcpDialect::Antigravity {
            return ANTIGRAVITY_AUTH_REQUIRED_MESSAGE.to_string();
        }
        return format!(
            "{agent_label} requires authentication. Authenticate the CLI in a terminal, then send the message again."
        );
    }
    let raw_detail = error
        .error
        .data
        .as_ref()
        .and_then(|d| {
            d.as_str()
                .or_else(|| d.get("details").and_then(Value::as_str))
                .or_else(|| d.get("message").and_then(Value::as_str))
        })
        .unwrap_or(error.error.message.as_str());
    if dialect == AcpDialect::Antigravity
        && let Some(cloud_msg) = extract_cloud_code_assist_message(raw_detail)
    {
        return cloud_msg;
    }
    format!("{agent_label} ACP `{method}` failed: {raw_detail}")
}

#[allow(clippy::too_many_arguments)]
async fn route_acp_message(
    pid: u32,
    dialect: AcpDialect,
    agent_label: &str,
    event_tx: &broadcast::Sender<AgentEvent>,
    pending: &PendingAcpRequests,
    stdin: Option<&AcpStdin>,
    turn_state: &Arc<tokio::sync::Mutex<AcpTurnState>>,
    available_commands: &Arc<tokio::sync::Mutex<Vec<AcpSlashCommand>>>,
    config_options: &Arc<tokio::sync::Mutex<Vec<Value>>>,
    current_mode: &Arc<tokio::sync::Mutex<Option<String>>>,
    plan_mode: &Arc<tokio::sync::Mutex<bool>>,
    known_mcp_servers: &[String],
    message: AcpRpcMessage,
) {
    match message {
        AcpRpcMessage::Response(response) => {
            let req = {
                let mut map = pending.lock().await;
                response.id.as_ref().and_then(|id| map.remove(id))
            };
            if let Some(req) = req {
                let _ = req.tx.send(Ok(response));
            }
        }
        AcpRpcMessage::Error(error) => {
            let req = {
                let mut map = pending.lock().await;
                error.id.as_ref().and_then(|id| map.remove(id))
            };
            if let Some(req) = req {
                let _ = req.tx.send(Err(error));
            }
        }
        AcpRpcMessage::Notification(notification) => {
            if notification.method == "session/update"
                && let Some(params) = notification.params.as_ref()
                && let Some(update) = params.get("update")
            {
                let events = handle_acp_session_update(
                    dialect,
                    turn_state,
                    available_commands,
                    config_options,
                    current_mode,
                    plan_mode,
                    known_mcp_servers,
                    update,
                )
                .await;
                for event in events {
                    let _ = event_tx.send(event);
                }
            }
        }
        AcpRpcMessage::Request(request) => {
            match acp_server_request_to_control_event_with_label(&request, agent_label) {
                Ok(Some(event)) => {
                    let _ = event_tx.send(event);
                }
                Ok(None) => {
                    if let Some(stdin) = stdin {
                        let mut writer = stdin.lock().await;
                        let err_msg = json!({
                            "jsonrpc": "2.0",
                            "id": request.id,
                            "error": {
                                "code": -32601,
                                "message": format!("ACP client method `{}` is not implemented", request.method),
                            }
                        });
                        let _ = write_acp_message(&mut *writer, &err_msg).await;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        target: "claudette::agent",
                        subsystem = dialect.log_subsystem(),
                        pid,
                        method = %request.method,
                        error = %err,
                        "failed to route ACP server request"
                    );
                    if let Some(stdin) = stdin {
                        let mut writer = stdin.lock().await;
                        let err_msg = json!({
                            "jsonrpc": "2.0",
                            "id": request.id,
                            "error": {
                                "code": -32602,
                                "message": err,
                            }
                        });
                        let _ = write_acp_message(&mut *writer, &err_msg).await;
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_acp_session_update(
    dialect: AcpDialect,
    turn_state: &Arc<tokio::sync::Mutex<AcpTurnState>>,
    available_commands: &Arc<tokio::sync::Mutex<Vec<AcpSlashCommand>>>,
    config_options: &Arc<tokio::sync::Mutex<Vec<Value>>>,
    current_mode: &Arc<tokio::sync::Mutex<Option<String>>>,
    plan_mode: &Arc<tokio::sync::Mutex<bool>>,
    known_mcp_servers: &[String],
    update: &Value,
) -> Vec<AgentEvent> {
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "agent_message_chunk" => {
            let Some(text) = update
                .get("content")
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
            else {
                return Vec::new();
            };
            if text.is_empty()
                || (dialect == AcpDialect::Antigravity && is_antigravity_retry_notice(text))
            {
                return Vec::new();
            }
            if dialect == AcpDialect::Antigravity
                && let Some(failure) = parse_antigravity_turn_failure_notice(text)
            {
                let mut state = turn_state.lock().await;
                state.turn_failure_notice = Some(failure);
                return Vec::new();
            }
            let mut state = turn_state.lock().await;
            let mut events = Vec::new();
            if state.thinking_block_open {
                state.thinking_block_open = false;
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStop { index: 1 },
                }));
            }
            if !state.text_block_open {
                state.text_block_open = true;
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStart {
                        index: 0,
                        content_block: Some(StartContentBlock::Text {}),
                    },
                }));
            }
            state.text.push_str(text);
            events.push(AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::ContentBlockDelta {
                    index: 0,
                    delta: Delta::Text {
                        text: text.to_string(),
                    },
                },
            }));
            events
        }
        "agent_thought_chunk" => {
            let Some(thinking) = update
                .get("content")
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                .and_then(|c| c.get("text"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Vec::new();
            };
            let mut state = turn_state.lock().await;
            let mut events = Vec::new();
            if !state.thinking_block_open {
                state.thinking_block_open = true;
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStart {
                        index: 1,
                        content_block: Some(StartContentBlock::Thinking {}),
                    },
                }));
            }
            state.thinking.push_str(thinking);
            events.push(AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::ContentBlockDelta {
                    index: 1,
                    delta: Delta::Thinking {
                        thinking: thinking.to_string(),
                    },
                },
            }));
            events
        }
        "tool_call" | "tool_call_update" => {
            let Some(tool_call_id) = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            else {
                return Vec::new();
            };
            let mut events = Vec::new();
            let mut state = turn_state.lock().await;
            let tool_name = resolve_acp_tool_name_with_mcp(
                update,
                state.tool_names.get(tool_call_id).map(String::as_str),
                known_mcp_servers,
            );
            state
                .tool_names
                .insert(tool_call_id.to_string(), tool_name.clone());

            let normalized_input = normalize_acp_tool_input_for_tool(update, &tool_name);
            if let Some(input) = normalized_input {
                state.tool_inputs.insert(tool_call_id.to_string(), input);
            }

            let status = update.get("status").and_then(Value::as_str);
            let is_terminal = matches!(status, Some("completed" | "failed"));
            let index = acp_tool_block_index(tool_call_id);

            if state.started_tools.insert(tool_call_id.to_string()) {
                events.extend(state.drain_text_and_thinking());
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStart {
                        index,
                        content_block: Some(StartContentBlock::ToolUse {
                            id: tool_call_id.to_string(),
                            name: tool_name.clone(),
                            input: None,
                        }),
                    },
                }));
            }

            let latest_input = state.tool_inputs.get(tool_call_id).cloned();
            let should_emit_input = !state.emitted_input_tools.contains(tool_call_id)
                && (is_terminal || has_complete_tool_input(&tool_name, latest_input.as_ref()));
            if should_emit_input {
                state.emitted_input_tools.insert(tool_call_id.to_string());
                let input = latest_input.unwrap_or_else(|| json!({}));
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockDelta {
                        index,
                        delta: Delta::ToolUse {
                            partial_json: Some(input.to_string()),
                        },
                    },
                }));
                events.push(AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStop { index },
                }));
            }

            if is_terminal {
                let output = extract_acp_tool_output(update).unwrap_or_default();
                let is_error = status == Some("failed")
                    || extract_acp_exit_code(update).is_some_and(|code| code != 0);
                events.push(AgentEvent::Stream(StreamEvent::User {
                    message: UserEventMessage {
                        content: UserMessageContent::Blocks(vec![UserContentBlock::ToolResult {
                            tool_use_id: tool_call_id.to_string(),
                            content: Value::String(output),
                            is_error: Some(is_error),
                        }]),
                    },
                    uuid: None,
                    is_replay: false,
                    is_synthetic: true,
                    parent_tool_use_id: None,
                }));
            }
            events
        }
        "usage_update" => {
            let used = update.get("used").and_then(Value::as_u64);
            let size = update.get("size").and_then(Value::as_u64);
            let mut state = turn_state.lock().await;
            if let Some(u) = used {
                state.last_context_used = Some(u);
            }
            if let Some(s) = size
                && s > 0
            {
                state.last_context_window = Some(s);
            }
            let used = used.unwrap_or(0);
            let usage = TokenUsage {
                total_tokens: Some(used),
                input_tokens: used,
                output_tokens: 0,
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
                model_context_window: size.filter(|&s| s > 0).or(state.last_context_window),
                iterations: None,
            };
            vec![AgentEvent::Stream(StreamEvent::Stream {
                event: InnerStreamEvent::MessageDelta { usage: Some(usage) },
            })]
        }
        "plan" => {
            let Some(entries) = update.get("entries").and_then(Value::as_array) else {
                return Vec::new();
            };
            let todos: Vec<Value> = entries
                .iter()
                .filter_map(|entry| {
                    let content = entry.get("content").and_then(Value::as_str)?.trim();
                    if content.is_empty() {
                        return None;
                    }
                    let status = entry
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending");
                    Some(json!({
                        "content": content,
                        "status": status,
                    }))
                })
                .collect();
            if todos.is_empty() {
                return Vec::new();
            }
            let input = json!({ "todos": todos });
            let tool_use_id = format!("acp-plan-{}", uuid::Uuid::new_v4());
            let index = acp_tool_block_index(&tool_use_id);
            vec![
                AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStart {
                        index,
                        content_block: Some(StartContentBlock::ToolUse {
                            id: tool_use_id.clone(),
                            name: "TodoWrite".to_string(),
                            input: None,
                        }),
                    },
                }),
                AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockDelta {
                        index,
                        delta: Delta::ToolUse {
                            partial_json: Some(input.to_string()),
                        },
                    },
                }),
                AgentEvent::Stream(StreamEvent::Stream {
                    event: InnerStreamEvent::ContentBlockStop { index },
                }),
                AgentEvent::Stream(StreamEvent::User {
                    message: UserEventMessage {
                        content: UserMessageContent::Blocks(vec![UserContentBlock::ToolResult {
                            tool_use_id,
                            content: Value::String("Plan updated".to_string()),
                            is_error: None,
                        }]),
                    },
                    uuid: None,
                    is_replay: false,
                    is_synthetic: true,
                    parent_tool_use_id: None,
                }),
            ]
        }
        "available_commands_update" => {
            let commands = parse_available_commands(update);
            *available_commands.lock().await = commands;
            vec![acp_system_event("acp_commands_updated", None)]
        }
        "current_mode_update" => {
            let mode_id = update
                .get("currentModeId")
                .or_else(|| update.get("modeId"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(mode) = mode_id {
                *current_mode.lock().await = Some(mode.clone());
                *plan_mode.lock().await = mode == "plan";
                vec![acp_system_event("acp_mode_changed", Some(mode))]
            } else {
                Vec::new()
            }
        }
        "config_option_update" => {
            if let Some(opts) = update.get("configOptions").and_then(Value::as_array) {
                *config_options.lock().await = opts.clone();
                if let Some(mode_val) = opts
                    .iter()
                    .find(|o| {
                        o.get("category").and_then(Value::as_str) == Some("mode")
                            || o.get("id").and_then(Value::as_str) == Some("mode")
                    })
                    .and_then(|o| o.get("currentValue"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    *current_mode.lock().await = Some(mode_val.clone());
                    *plan_mode.lock().await = mode_val == "plan";
                    return vec![acp_system_event("acp_mode_changed", Some(mode_val))];
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn acp_system_event(subtype: &str, state: Option<String>) -> AgentEvent {
    AgentEvent::Stream(StreamEvent::System {
        subtype: subtype.to_string(),
        session_id: None,
        state,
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
    })
}

fn acp_tool_block_index(tool_call_id: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    tool_call_id.hash(&mut hasher);
    2 + (hasher.finish() as usize % 10_000)
}

async fn fail_pending_requests(pending: &PendingAcpRequests, reason: &str) {
    let drained = {
        let mut map = pending.lock().await;
        std::mem::take(&mut *map)
    };
    for (id, request) in drained {
        let _ = request.tx.send(Err(AcpRpcError {
            id: Some(id),
            error: AcpRpcErrorBody {
                code: -32001,
                message: reason.to_string(),
                data: Some(json!({ "method": request.method })),
            },
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_request_advertises_subagents_and_elicitation() {
        let req = build_acp_initialize_request(1, "0.29.0");
        let caps = &req.params.as_ref().unwrap()["clientCapabilities"];
        assert_eq!(caps["elicitation"]["form"], json!({}));
        assert_eq!(caps["subagents"], json!({}));
        assert_eq!(caps["fs"]["readTextFile"], json!(false));
        assert_eq!(caps["terminal"], json!(false));
    }

    #[test]
    fn parse_capabilities_reads_embedded_context_close_and_fork() {
        let caps = parse_acp_capabilities(&json!({
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": { "image": true, "embeddedContext": true },
                "sessionCapabilities": { "resume": {}, "close": {}, "fork": {}, "list": {} },
                "_meta": { "antigravity": { "systemPrompt": { "append": true } } }
            },
            "agentInfo": { "name": "Gemini CLI", "version": "0.5.0" }
        }));
        assert!(caps.load_session);
        assert!(caps.resume_session);
        assert!(caps.close_session);
        assert!(caps.fork_session);
        assert!(caps.list_sessions);
        assert!(caps.accepts_images);
        assert!(caps.embedded_context);
        assert!(caps.supports_system_prompt_append);
        assert_eq!(caps.agent_name.as_deref(), Some("Gemini CLI"));
        assert_eq!(caps.agent_version.as_deref(), Some("0.5.0"));
    }

    #[test]
    fn prompt_blocks_use_resource_when_embedded_context_advertised() {
        let attachment = FileAttachment {
            media_type: "text/rust".to_string(),
            data_base64: String::new(),
            filename: Some("/work/repo/src/lib.rs".to_string()),
            text_content: Some("pub fn hi() {}\n".to_string()),
        };
        let blocks = build_acp_prompt_blocks_with_context(
            "check this",
            std::slice::from_ref(&attachment),
            true,
            true,
        )
        .unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1]["type"], "resource");
        assert_eq!(blocks[1]["resource"]["uri"], "file:///work/repo/src/lib.rs");
        assert_eq!(blocks[1]["resource"]["mimeType"], "text/rust");
        assert_eq!(blocks[1]["resource"]["text"], "pub fn hi() {}\n");

        // Fallback to plain text when embeddedContext is not advertised.
        let fallback =
            build_acp_prompt_blocks_with_context("check this", &[attachment], true, false).unwrap();
        assert_eq!(fallback[1]["type"], "text");
        assert!(
            fallback[1]["text"]
                .as_str()
                .unwrap()
                .contains("Attached file (/work/repo/src/lib.rs):")
        );
    }

    #[test]
    fn extract_session_models_reads_config_options_and_legacy_models() {
        let from_config = extract_acp_session_models(
            &json!({
                "configOptions": [{
                    "id": "model",
                    "category": "model",
                    "options": [
                        { "value": "gemini-2.5-pro", "name": "Gemini 2.5 Pro" },
                        { "value": "gemini-2.5-flash", "name": "Gemini 2.5 Flash" }
                    ]
                }]
            }),
            1_000_000,
        );
        assert_eq!(from_config.len(), 2);
        assert_eq!(from_config[0].id, "gemini-2.5-pro");
        assert_eq!(from_config[0].label, "Gemini 2.5 Pro");
        assert_eq!(from_config[0].context_window_tokens, 1_000_000);

        let from_legacy = extract_acp_session_models(
            &json!({
                "models": {
                    "availableModels": [
                        { "modelId": "goose-default", "name": "Goose Default" }
                    ]
                }
            }),
            200_000,
        );
        assert_eq!(from_legacy.len(), 1);
        assert_eq!(from_legacy[0].id, "goose-default");
        assert_eq!(from_legacy[0].label, "Goose Default");
    }

    #[test]
    fn effort_normalization_preserves_max_and_downgrades_gracefully() {
        assert_eq!(
            normalize_acp_reasoning_effort(Some("max")).as_deref(),
            Some("max")
        );
        let opts_with_max = vec![json!({
            "id": "thought_level",
            "category": "thought_level",
            "options": [{ "value": "high" }, { "value": "xhigh" }, { "value": "max" }]
        })];
        assert_eq!(
            resolve_effort_config_option(&opts_with_max, "max"),
            Some(("thought_level".into(), "max".into()))
        );
        let opts_without_max = vec![json!({
            "id": "thought_level",
            "category": "thought_level",
            "options": [{ "value": "high" }, { "value": "xhigh" }]
        })];
        assert_eq!(
            resolve_effort_config_option(&opts_without_max, "max"),
            Some(("thought_level".into(), "xhigh".into()))
        );
    }

    #[test]
    fn parse_available_commands_extracts_slash_commands() {
        let cmds = parse_available_commands(&json!({
            "availableCommands": [
                { "name": "review", "description": "Review changes", "input": { "hint": "target branch" } },
                { "name": "compact", "description": "Compact context" }
            ]
        }));
        assert_eq!(cmds.len(), 2);
        assert_eq!(cmds[0].name, "review");
        assert_eq!(cmds[0].input_hint.as_deref(), Some("target branch"));
        assert_eq!(cmds[1].name, "compact");
        assert_eq!(cmds[1].input_hint, None);
    }

    #[tokio::test]
    async fn usage_update_tracks_last_context_used_and_resets_per_turn() {
        let turn_state = Arc::new(tokio::sync::Mutex::new(AcpTurnState::default()));
        let available_commands = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let config_options = Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let current_mode = Arc::new(tokio::sync::Mutex::new(None));
        let plan_mode = Arc::new(tokio::sync::Mutex::new(false));

        // Startup zero followed by multi-step context growth (matches `agy acp`).
        for update in [
            json!({ "sessionUpdate": "usage_update", "used": 0, "size": 1_048_576 }),
            json!({ "sessionUpdate": "usage_update", "used": 16_562, "size": 1_048_576 }),
            json!({ "sessionUpdate": "usage_update", "used": 17_909, "size": 1_048_576 }),
        ] {
            let events = handle_acp_session_update(
                AcpDialect::Antigravity,
                &turn_state,
                &available_commands,
                &config_options,
                &current_mode,
                &plan_mode,
                &[],
                &update,
            )
            .await;
            assert_eq!(events.len(), 1);
        }

        {
            let mut state = turn_state.lock().await;
            assert_eq!(state.last_context_used, Some(17_909));
            assert_eq!(state.last_context_window, Some(1_048_576));

            // Starting the next turn clears per-turn context fill but keeps window size.
            state.reset_for_turn();
            assert_eq!(state.last_context_used, None);
            assert_eq!(state.last_context_window, Some(1_048_576));
        }
    }
}
