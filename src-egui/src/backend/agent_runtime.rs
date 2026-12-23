//! Persistent multi-harness agent sessions for the egui shell.
//!
//! One live process per chat session, reused across turns and dispatched on
//! [`AgentBackendConfig::effective_harness`] (never on the backend kind):
//! Claude Code (`PersistentSession`), Codex (`CodexAppServerSession`),
//! Antigravity (`AntigravityAcpSession`) and custom ACP v1 (`AcpSession`).
//! The backend list is read from the `agent_backends_config` setting that
//! installed Tauri releases also wrote; this module never rewrites it.
//!
//! Pending interactive prompts (`AskUserQuestion`, `ExitPlanMode`, tool
//! approvals, and the Claudette MCP `ask_user` / `request_review` tools) are
//! tracked here too, so the reply can be routed back over the CLI's stdin
//! (`control_response`) or the MCP bridge's oneshot, and dropped on teardown
//! so nothing waits forever.

mod flags;
pub(crate) mod reap;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};

use claudette::agent::{
    AcpDialect, AcpPermissionLevel, AcpSession, AcpSessionOptions, AgentSession, AgentSettings,
    AntigravityAcpOptions, AntigravityAcpSession, AntigravityPermissionLevel, ClaudeCodeHarness,
    CodexAppServerOptions, CodexAppServerSession, CodexPermissionLevel, PersistentSessionStart,
};
use claudette::agent_backend::{
    AgentBackendApiProtocol, AgentBackendConfig, AgentBackendKind, AgentBackendRuntime,
    AgentBackendRuntimeHarness,
};
use claudette::agent_mcp::bridge::McpBridgeSession;
use serde_json::Value;
use tokio::sync::oneshot;

/// `app_settings` key holding the backend cards.
pub const BACKENDS_KEY: &str = "agent_backends_config";
/// Tool names the user chose "Always allow" for, per repository (egui-only).
pub const ALWAYS_ALLOW_PREFIX: &str = "egui_permission_allow:";

// ---------------------------------------------------------------------------
// Backend list + harness dispatch (pure)
// ---------------------------------------------------------------------------

/// The provider switches in Settings → Models. Missing keys read as on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendGates {
    pub alternative: bool,
    pub codex: bool,
    pub antigravity: bool,
}

impl BackendGates {
    pub fn from_settings(get: impl Fn(&str) -> Option<String>) -> Self {
        let on = |v: Option<String>| v.as_deref() != Some("false");
        let codex = match get("codex_enabled") {
            Some(v) => v != "false",
            None => on(get("experimental_codex_enabled")),
        };
        Self {
            alternative: on(get("alternative_backends_enabled")),
            codex,
            antigravity: on(get("antigravity_enabled")),
        }
    }

    /// Whether `backend` may run at all under these switches.
    pub fn allows(&self, backend: &AgentBackendConfig) -> bool {
        match backend.kind {
            AgentBackendKind::Anthropic => true,
            AgentBackendKind::CodexNative => self.codex,
            AgentBackendKind::Antigravity => self.antigravity,
            AgentBackendKind::CodexSubscription => false,
            _ => self.alternative,
        }
    }
}

fn normalize_id(id: &str) -> String {
    match id {
        "experimental-codex" | "codex-subscription" => "codex".to_string(),
        other => other.to_string(),
    }
}

/// Built-in backends overlaid with the saved cards (read-only mirror of
/// `load_backend_configs_tolerant`). Unparseable entries are skipped.
pub fn load_backends(raw: Option<&str>, gates: BackendGates) -> Vec<AgentBackendConfig> {
    let mut backends = vec![
        AgentBackendConfig::builtin_anthropic(),
        AgentBackendConfig::builtin_ollama(),
        AgentBackendConfig::builtin_openai_api(),
    ];
    if gates.codex {
        backends.push(AgentBackendConfig::builtin_codex_native());
    }
    backends.push(AgentBackendConfig::builtin_antigravity());
    let Some(raw) = raw else { return backends };
    let Ok(entries) = serde_json::from_str::<Vec<Value>>(raw) else {
        return backends;
    };
    for entry in entries {
        let Ok(mut saved) = serde_json::from_value::<AgentBackendConfig>(entry) else {
            continue;
        };
        let original = saved.id.clone();
        saved.id = normalize_id(&saved.id);
        if saved.id == "codex" && original != saved.id {
            saved.label = "Codex".to_string();
        }
        if saved.label.trim().is_empty() {
            saved.label = saved.id.clone();
        }
        if saved.kind == AgentBackendKind::CodexNative && !gates.codex {
            continue;
        }
        match backends.iter_mut().find(|b| b.id == saved.id) {
            Some(slot) => *slot = saved,
            None => backends.push(saved),
        }
    }
    backends
}

/// Models Claude Code itself owns: they never leave the Anthropic backend
/// unless a backend is named explicitly.
pub fn is_claude_model(model: &str) -> bool {
    let m = model.trim();
    matches!(m, "opus" | "sonnet" | "haiku" | "fable" | "default") || m.starts_with("claude-")
}

pub fn backend_lists_model(backend: &AgentBackendConfig, model: &str) -> bool {
    backend.default_model.as_deref() == Some(model)
        || backend
            .manual_models
            .iter()
            .chain(&backend.discovered_models)
            .any(|m| m.id == model)
}

/// Pick the backend for a turn: an explicit id wins; otherwise a non-Claude
/// model is matched to the (default first) backend that lists it.
pub fn select_backend(
    backends: &[AgentBackendConfig],
    backend_id: Option<&str>,
    model: Option<&str>,
    default_backend: Option<&str>,
) -> Result<AgentBackendConfig, String> {
    let explicit = backend_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(normalize_id);
    if let Some(id) = explicit.as_deref()
        && id != "anthropic"
    {
        return backends
            .iter()
            .find(|b| b.id == id)
            .cloned()
            .ok_or_else(|| format!("Unknown backend `{id}`"));
    }
    // Chats saved before providers were recorded say "anthropic".
    if explicit.as_deref().is_none_or(|id| id == "anthropic")
        && let Some(model) = model.map(str::trim).filter(|m| !m.is_empty())
        && !is_claude_model(model)
    {
        let default = default_backend.map(normalize_id);
        let mut candidates: Vec<&AgentBackendConfig> = backends
            .iter()
            .filter(|b| b.enabled && b.id != "anthropic" && backend_lists_model(b, model))
            .collect();
        candidates.sort_by_key(|b| Some(b.id.as_str()) != default.as_deref());
        if let Some(b) = candidates.first() {
            return Ok((*b).clone());
        }
    }
    backends
        .iter()
        .find(|b| b.id == "anthropic")
        .cloned()
        .ok_or_else(|| "Unknown backend `anthropic`".to_string())
}

fn runtime_hash(backend: &AgentBackendConfig, secret: Option<&str>, model: Option<&str>) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    backend.id.hash(&mut h);
    backend.label.hash(&mut h);
    format!("{:?}", backend.kind).hash(&mut h);
    format!("{:?}", backend.effective_harness()).hash(&mut h);
    backend.base_url.hash(&mut h);
    backend.command.hash(&mut h);
    backend.args.hash(&mut h);
    secret.hash(&mut h);
    model.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// Side-effect-free availability check for a backend (never spawns or aborts
/// a live gateway server). Used by factory preflight checks.
pub fn validate_backend(
    backend: &AgentBackendConfig,
    gates: BackendGates,
    has_secret: bool,
) -> Result<(), String> {
    if backend.kind == AgentBackendKind::Anthropic {
        return Ok(());
    }
    if !gates.allows(backend) {
        return Err(format!(
            "{} is switched off in Settings → Models.",
            backend.label
        ));
    }
    if !backend.enabled {
        return Err(format!("Backend `{}` is disabled", backend.label));
    }
    match backend.effective_harness() {
        AgentBackendRuntimeHarness::CodexAppServer | AgentBackendRuntimeHarness::AntigravityAcp => {
            Ok(())
        }
        AgentBackendRuntimeHarness::Acp => {
            if backend
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_none()
            {
                return Err(format!(
                    "ACP backend `{}` is missing a command in Settings → Models",
                    backend.label
                ));
            }
            Ok(())
        }
        AgentBackendRuntimeHarness::ClaudeCode => {
            let messages_endpoint = backend.kind == AgentBackendKind::OpenAiApi
                && backend.effective_api_protocol() == AgentBackendApiProtocol::AnthropicMessages;
            if backend.kind == AgentBackendKind::OpenAiApi && !messages_endpoint && !has_secret {
                return Err(
                    "OpenAI API backend requires an API key in Settings → Models".to_string(),
                );
            }
            Ok(())
        }
    }
}

/// Resolve the process runtime for `backend`, dispatching on its effective
/// harness. `secret` is the card's stored API key (when it has one).
pub fn runtime_for(
    backend: &AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
    gates: BackendGates,
) -> Result<AgentBackendRuntime, String> {
    if backend.kind == AgentBackendKind::Anthropic {
        return Ok(AgentBackendRuntime {
            backend_id: Some(backend.id.clone()),
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            ..Default::default()
        });
    }
    if !gates.allows(backend) {
        return Err(format!(
            "{} is switched off in Settings → Models.",
            backend.label
        ));
    }
    if !backend.enabled {
        return Err(format!("Backend `{}` is disabled", backend.label));
    }
    let base = AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: backend.effective_harness(),
        hash: runtime_hash(backend, None, None),
        ..Default::default()
    };
    match backend.effective_harness() {
        AgentBackendRuntimeHarness::CodexAppServer => Ok(AgentBackendRuntime {
            hash: runtime_hash(backend, None, model),
            ..base
        }),
        AgentBackendRuntimeHarness::AntigravityAcp => Ok(base),
        AgentBackendRuntimeHarness::Acp => {
            let command = backend
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!(
                        "ACP backend `{}` is missing a command in Settings → Models",
                        backend.label
                    )
                })?;
            Ok(AgentBackendRuntime {
                acp_command: Some(command.to_string()),
                acp_args: backend.args.clone(),
                acp_label: Some(backend.label.clone()),
                ..base
            })
        }
        AgentBackendRuntimeHarness::ClaudeCode => {
            let messages_endpoint = backend.kind == AgentBackendKind::OpenAiApi
                && backend.effective_api_protocol() == AgentBackendApiProtocol::AnthropicMessages;
            if backend.kind.needs_gateway() && !messages_endpoint {
                return super::gateway::runtime(backend, model, secret);
            }
            Ok(direct_claude_runtime(backend, model, secret))
        }
    }
}

/// `build_claude_code_direct_runtime`: an Anthropic-compatible endpoint.
fn direct_claude_runtime(
    backend: &AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
) -> AgentBackendRuntime {
    let base_url = backend
        .base_url
        .clone()
        .unwrap_or_else(|| "http://localhost:11434".to_string());
    let mut env = vec![
        ("ANTHROPIC_BASE_URL".to_string(), base_url),
        (
            "ANTHROPIC_AUTH_TOKEN".to_string(),
            secret.clone().unwrap_or_else(|| "ollama".to_string()),
        ),
    ];
    if backend.kind == AgentBackendKind::Ollama {
        env.push(("ANTHROPIC_API_KEY".to_string(), String::new()));
        env.push((
            "CLAUDE_CODE_ATTRIBUTION_HEADER".to_string(),
            "0".to_string(),
        ));
    } else if let Some(secret) = secret.clone() {
        env.push(("ANTHROPIC_API_KEY".to_string(), secret));
    }
    if backend.model_discovery {
        env.push((
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".to_string(),
            "1".to_string(),
        ));
    }
    if let Some(model) = model.filter(|m| !m.trim().is_empty()) {
        for key in [
            "ANTHROPIC_CUSTOM_MODEL_OPTION",
            "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
        ] {
            env.push((key.to_string(), model.to_string()));
        }
        env.push((
            "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION".to_string(),
            format!("{} via Claudette", backend.label),
        ));
        env.push(("CLAUDE_CODE_SUBAGENT_MODEL".to_string(), model.to_string()));
    }
    AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::ClaudeCode,
        env,
        hash: runtime_hash(backend, secret.as_deref(), model),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Spawn signature (drift → respawn)
// ---------------------------------------------------------------------------

/// Everything a live process was spawned with that a turn cannot change
/// in place. A mismatch tears the process down and resumes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub harness: AgentBackendRuntimeHarness,
    pub runtime_hash: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub permission_level: String,
    pub plan_mode: bool,
    pub fast_mode: bool,
    pub thinking: bool,
    /// `--chrome` / the 1M-context opt-out are spawn flags too.
    pub chrome: bool,
    pub disable_1m_context: bool,
    pub additional_dirs: Vec<String>,
    pub extra_claude_flags: Vec<(String, Option<String>)>,
}

/// Any spawn setting differs. A plan session whose plan was approved respawns without
/// `--permission-mode plan`.
pub fn drifted(live: &Signature, exited_plan: bool, next: &Signature) -> bool {
    live != next || (live.plan_mode && exited_plan)
}

// ---------------------------------------------------------------------------
// Permission decisions (pure)
// ---------------------------------------------------------------------------

/// How a `can_use_tool` request is handled.
#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    /// Show an interactive card and wait for the user.
    Prompt(PromptKind),
    /// Answer straight away with this `control_response` payload.
    Respond(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PromptKind {
    Question,
    Plan,
    Permission,
}

pub fn is_approval_tool(tool_name: &str) -> bool {
    claudette::agent::is_codex_approval_tool_name(tool_name)
}

/// Route one request. `AskUserQuestion` / `ExitPlanMode` / harness approvals
/// always prompt. Anything else follows `build_permission_response` (allow in
/// bypass, deny under plan or read-only), except at the `standard` level,
/// where the user is asked instead of the request being refused outright,
/// and tools the user chose "Always allow" for pass.
pub fn route_request(
    tool_name: &str,
    input: &Value,
    allowed_tools: &[String],
    permission_level: &str,
    plan_mode: bool,
    exited_plan: bool,
    always_allowed: &HashSet<String>,
) -> Route {
    match tool_name {
        "AskUserQuestion" => return Route::Prompt(PromptKind::Question),
        "ExitPlanMode" => return Route::Prompt(PromptKind::Plan),
        t if is_approval_tool(t) => return Route::Prompt(PromptKind::Permission),
        _ => {}
    }
    let base = claudette::chat::build_permission_response(
        allowed_tools,
        plan_mode,
        exited_plan,
        tool_name,
        input,
    );
    let allowed = base.get("behavior").and_then(Value::as_str) == Some("allow");
    let plan_active = plan_mode && !exited_plan;
    if allowed {
        Route::Respond(base)
    } else if !plan_active && permission_level == "standard" && always_allowed.contains(tool_name) {
        Route::Respond(allow(input))
    } else if permission_level == "standard" && !plan_active {
        Route::Prompt(PromptKind::Permission)
    } else {
        Route::Respond(base)
    }
}

/// The input goes back without the worker's id, which only labels its card.
pub fn allow(input: &Value) -> Value {
    let input = claudette::agent::strip_subagent_run_id(input);
    serde_json::json!({ "behavior": "allow", "updatedInput": input })
}

/// A user's answer to a pending card.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// `AskUserQuestion`: answers keyed by question text.
    Answers(HashMap<String, String>),
    /// `ExitPlanMode` / `request_review`.
    Plan {
        approved: bool,
        accept_edits: bool,
        feedback: Option<String>,
    },
    /// Tool approval.
    Permission(PermissionChoice),
    /// A refusal that says why. Only a Claude tool prompt carries the words
    /// back; provider protocols have no field for them.
    DenyWithReason(String),
}

impl Reply {
    /// The answer to a permission prompt, with the reason when refusing.
    pub fn permission(choice: PermissionChoice, reason: Option<&str>) -> Self {
        match reason.map(str::trim).filter(|r| !r.is_empty()) {
            Some(reason) if choice == PermissionChoice::Deny => Self::DenyWithReason(reason.into()),
            _ => Self::Permission(choice),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionChoice {
    AllowOnce,
    AlwaysAllow,
    Deny,
}

impl PermissionChoice {
    /// The permission advertised by this exact button. Preserve the provider's
    /// opaque id: a default "approve" can fall back to a permanent grant.
    pub fn acp_option(self, input: &Value) -> Option<&Value> {
        let options = input.get("acpOptions")?.as_array()?;
        let kinds: &[&str] = match self {
            Self::AllowOnce => &["allow_once"],
            Self::AlwaysAllow => &["allow_always"],
            Self::Deny => &["reject_once", "reject_always"],
        };
        kinds.iter().find_map(|kind| {
            options.iter().find(|option| {
                option.get("kind").and_then(Value::as_str) == Some(*kind)
                    && option
                        .get("optionId")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.trim().is_empty())
            })
        })
    }
}

/// Where a pending prompt's answer goes.
pub enum ReplyTo {
    /// The CLI is blocked on stdin: answer with a `control_response`.
    Control {
        request_id: String,
        child_generation: Option<i64>,
    },
    /// An MCP tool call is blocked inside the bridge.
    Mcp(oneshot::Sender<Value>),
}

impl std::fmt::Debug for ReplyTo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Control { request_id, .. } => write!(f, "Control({request_id})"),
            Self::Mcp(_) => write!(f, "Mcp"),
        }
    }
}

#[derive(Debug)]
pub struct Pending {
    pub chat_session_id: String,
    pub workspace_id: String,
    pub tool_name: String,
    pub input: Value,
    pub kind: PromptKind,
    pub reply_to: ReplyTo,
}

/// Build the payload for a reply: the `control_response` body for the CLI
/// route, or the MCP tool result for the bridge route.
#[cfg(test)]
pub fn reply_payload(p: &Pending, reply: &Reply) -> Result<Value, String> {
    reply_payload_with_option(p, reply, None)
}

/// [`reply_payload`] preserving an explicit ACP `option_id` chosen by the
/// caller (validated against the prompt's offered `acpOptions`).
pub fn reply_payload_with_option(
    p: &Pending,
    reply: &Reply,
    explicit_option_id: Option<&str>,
) -> Result<Value, String> {
    let acp = claudette::agent::is_acp_control_input(&p.input);
    let codex = p.input.get("codexMethod").and_then(Value::as_str).is_some();
    let mcp = matches!(p.reply_to, ReplyTo::Mcp(_));
    match reply {
        Reply::Answers(answers) => {
            if mcp {
                return serde_json::to_value(answers).map_err(|e| e.to_string());
            }
            if acp {
                return claudette::agent::build_acp_user_input_response_payload(&p.input, answers);
            }
            if codex {
                return claudette::agent::build_codex_user_input_response_payload(
                    &p.input, answers,
                );
            }
            let mut updated = if p.input.is_object() {
                p.input.clone()
            } else {
                Value::Object(Default::default())
            };
            if let Some(obj) = updated.as_object_mut() {
                obj.insert(
                    "answers".into(),
                    serde_json::to_value(answers).map_err(|e| e.to_string())?,
                );
            }
            Ok(allow(&updated))
        }
        Reply::Plan {
            approved,
            accept_edits,
            feedback,
        } => {
            let note = feedback.as_deref().map(str::trim).filter(|s| !s.is_empty());
            if mcp {
                let verdict = match (approved, note.is_some()) {
                    (true, _) => "approve",
                    (false, true) => "suggest",
                    (false, false) => "deny",
                };
                return Ok(serde_json::json!({ "verdict": verdict, "note": note }));
            }
            if acp {
                return claudette::agent::acp::build_acp_approval_response_payload_with_option(
                    &p.input,
                    *approved,
                    explicit_option_id,
                );
            }
            if *approved {
                let mut v = allow(&p.input);
                if *accept_edits {
                    v["updatedPermissions"] = serde_json::json!([
                        { "type": "setMode", "mode": "acceptEdits", "destination": "session" }
                    ]);
                }
                Ok(v)
            } else {
                let feedback = note.unwrap_or("Plan denied. Please revise the approach.");
                Ok(serde_json::json!({
                    "behavior": "deny",
                    "message": format!(
                        "{feedback}\n\nRevise the plan to address this feedback, then call ExitPlanMode again to present the updated plan for approval. Do not begin implementation until the user approves the revised plan."
                    ),
                }))
            }
        }
        Reply::DenyWithReason(reason) => {
            let deny = Reply::Permission(PermissionChoice::Deny);
            let mut payload = reply_payload_with_option(p, &deny, explicit_option_id)?;
            if !acp
                && !is_approval_tool(&p.tool_name)
                && let Some(Value::String(message)) = payload.get_mut("message")
            {
                message.push(' ');
                message.push_str(reason);
            }
            Ok(payload)
        }
        Reply::Permission(choice) => {
            let approved = *choice != PermissionChoice::Deny;
            if acp {
                let option = explicit_option_id
                    .or_else(|| choice.acp_option(&p.input)?.get("optionId")?.as_str());
                if approved && option.is_none() {
                    return Err("The requested permission was not offered by the agent.".into());
                }
                return claudette::agent::acp::build_acp_approval_response_payload_with_option(
                    &p.input, approved, option,
                );
            }
            if is_approval_tool(&p.tool_name) {
                return claudette::agent::build_codex_approval_response_payload(
                    &p.tool_name,
                    &p.input,
                    approved,
                );
            }
            if approved {
                Ok(allow(&p.input))
            } else {
                Ok(serde_json::json!({
                    "behavior": "deny",
                    "message": format!("The user denied {}.", p.tool_name),
                }))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Live sessions
// ---------------------------------------------------------------------------

pub struct Live {
    pub session: Arc<AgentSession>,
    pub workspace_id: String,
    pub sig: Signature,
    /// The workspace environment the process was spawned with.
    pub(super) env: super::turn::env_drift::Stamp,
    /// The CLI / thread id the process runs (canonicalised on `init`).
    pub session_id: String,
    pub allowed_tools: Vec<String>,
    pub exited_plan: bool,
    /// Claude Code snapshots plugin tools at launch. Reload on the next
    /// turn, without interrupting a turn or losing a background task.
    pub mcp_config_dirty: bool,
    /// Kept alive for the process's lifetime; dropping it unlinks the socket.
    pub _bridge: Option<Arc<McpBridgeSession>>,
    pub generation: i64,
    pub progress: super::turn::progress::Store,
    pub _shell_watch: oneshot::Sender<()>,
    pub(super) remote: super::turn::remote_control::Bridge,
}

pub fn harness_label(h: AgentBackendRuntimeHarness) -> &'static str {
    match h {
        AgentBackendRuntimeHarness::ClaudeCode => "Claude Code",
        AgentBackendRuntimeHarness::CodexAppServer => "Codex",
        AgentBackendRuntimeHarness::AntigravityAcp => "Antigravity",
        AgentBackendRuntimeHarness::Acp => "ACP",
    }
}

type SendAckTx = oneshot::Sender<Result<(), String>>;
type SendAckMap = HashMap<String, std::collections::VecDeque<(u64, SendAckTx)>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TurnKind {
    Hosted,
    FollowUp,
    Clear,
}

struct TurnSlot {
    id: u64,
    workspace: String,
    kind: TurnKind,
}

#[derive(Default)]
struct CoordState {
    turns: HashMap<String, TurnSlot>,
    /// Workspaces currently undergoing a destructive op (rollback, unattended archive).
    workspace_ops: std::collections::HashSet<String>,
}

#[derive(Default)]
pub struct Runtime {
    pub shell_tasks: super::background_tasks::Jobs,
    /// The running process of each chat, for turns Claudette starts itself.
    pub(in crate::backend) follow_ups: Mutex<HashMap<String, Arc<super::turn::follow_up::Process>>>,
    pub process_watch: claudette::process_watch::ChildProcessWatch,
    pub sessions: tokio::sync::Mutex<HashMap<String, Live>>,
    pending: Mutex<HashMap<(String, String), Pending>>,
    /// The user message the running turn answers, per chat session (the
    /// anchor for `send_to_user` attachments).
    pub turn_anchor: Mutex<HashMap<String, String>>,
    /// Atomic turn ownership and workspace-level exclusion for rollback /
    /// unattended archive.
    coord: Mutex<CoordState>,
    /// Sessions whose attention was explicitly cleared via `clear_attention`;
    /// cleared again as soon as a new prompt arrives for the session.
    attention_cleared: Mutex<std::collections::HashSet<String>>,
    /// One-shot acceptance channels for immediate IPC `send_chat_message`
    /// calls, keyed by `chat_session_id`, so the CLI learns when backend
    /// preparation fails without adding fields to `SendParams`/`CliSend`.
    send_acks: Mutex<SendAckMap>,
    /// Lazily discovered `claude --help` flag definitions.
    pub flag_defs: flags::FlagCatalog,
    /// The conversation a rollback kept, sent ahead of the session's next
    /// prompt (`pending_history_prelude`; `backend::rollback`).
    history_prelude: Mutex<HashMap<String, String>>,
    pub(super) unattended: super::turn::attended::Unattended,
    /// Processes of a workspace that would not end. Its files stay as they are
    /// while one of them runs.
    survivors: Mutex<HashMap<String, Vec<claudette::process_tree::ProcessId>>>,
}

impl Runtime {
    /// Atomically claim exclusive turn ownership for `chat_session_id` in
    /// `workspace_id`, refusing if a destructive workspace op (rollback /
    /// unattended archive) is active or if another turn owns the session.
    pub fn reserve_turn(
        &self,
        workspace_id: &str,
        chat_session_id: &str,
        turn_id: u64,
    ) -> Result<(), String> {
        if self.try_reserve_turn(workspace_id, chat_session_id, turn_id, TurnKind::Hosted)? {
            Ok(())
        } else {
            Err("An agent turn is already running in this session".to_string())
        }
    }

    pub(super) fn reserve_clear(&self, ws: &str, cs: &str, id: u64) -> Result<(), String> {
        if self.try_reserve_turn(ws, cs, id, TurnKind::Clear)? {
            Ok(())
        } else {
            Err("Cannot clear conversation while the agent is running".into())
        }
    }

    /// The composer may retry a competing turn. Never retry an archive
    /// or rollback, which can invalidate the workspace or the chat.
    pub(super) fn try_reserve_turn(
        &self,
        workspace_id: &str,
        chat_session_id: &str,
        turn_id: u64,
        kind: TurnKind,
    ) -> Result<bool, String> {
        let mut c = self
            .coord
            .lock()
            .map_err(|_| "Runtime coordination lock poisoned".to_string())?;
        if c.workspace_ops.contains(workspace_id) {
            return Err("Workspace is busy with a rollback or archive".to_string());
        }
        if let Some(active) = c.turns.get(chat_session_id) {
            if active.kind == TurnKind::Clear {
                return Err("This conversation is being cleared".into());
            }
            return Ok(false);
        }
        c.turns.insert(
            chat_session_id.to_string(),
            TurnSlot {
                id: turn_id,
                workspace: workspace_id.to_owned(),
                kind,
            },
        );
        Ok(true)
    }

    pub fn owns_turn(&self, cs: &str, id: u64) -> bool {
        self.coord
            .lock()
            .is_ok_and(|c| c.turns.get(cs).is_some_and(|slot| slot.id == id))
    }

    /// Release turn ownership iff `turn_id` still matches the active owner.
    pub fn release_turn(&self, chat_session_id: &str, turn_id: u64) -> bool {
        let Ok(mut c) = self.coord.lock() else {
            return false;
        };
        if c.turns.get(chat_session_id).map(|slot| slot.id) == Some(turn_id) {
            c.turns.remove(chat_session_id);
            true
        } else {
            false
        }
    }

    /// Atomically claim exclusive workspace ownership for a rollback or
    /// unattended archive, refusing if any turn is running in `workspace_id`
    /// (including `extra_running` from `Worker.running` for tests/legacy).
    pub fn reserve_workspace_op(
        &self,
        workspace_id: &str,
        extra_running: bool,
    ) -> Result<(), String> {
        let mut c = self
            .coord
            .lock()
            .map_err(|_| "Runtime coordination lock poisoned".to_string())?;
        if c.workspace_ops.contains(workspace_id) {
            return Err("Another operation is already in progress for this workspace".to_string());
        }
        if extra_running || c.turns.values().any(|slot| slot.workspace == workspace_id) {
            return Err("Cannot proceed while an agent is running in this workspace".to_string());
        }
        c.workspace_ops.insert(workspace_id.to_string());
        Ok(())
    }

    /// Release a previously reserved workspace op.
    pub fn release_workspace_op(&self, workspace_id: &str) {
        if let Ok(mut c) = self.coord.lock() {
            c.workspace_ops.remove(workspace_id);
        }
    }

    pub(super) fn take_survivors(&self, ws: &str) -> Vec<claudette::process_tree::ProcessId> {
        let mut all = self.survivors.lock().unwrap_or_else(|e| e.into_inner());
        all.remove(ws).unwrap_or_default()
    }

    pub(super) fn keep_survivors(&self, ws: &str, left: Vec<claudette::process_tree::ProcessId>) {
        let mut all = self.survivors.lock().unwrap_or_else(|e| e.into_inner());
        all.entry(ws.to_string()).or_default().extend(left);
    }

    pub fn mark_attention_cleared(&self, chat_session_id: &str) {
        if let Ok(mut s) = self.attention_cleared.lock() {
            s.insert(chat_session_id.to_string());
        }
    }

    pub fn clear_attention_ack(&self, chat_session_id: &str) {
        if let Ok(mut s) = self.attention_cleared.lock() {
            s.remove(chat_session_id);
        }
    }

    pub fn is_attention_cleared(&self, chat_session_id: &str) -> bool {
        self.attention_cleared
            .lock()
            .is_ok_and(|s| s.contains(chat_session_id))
    }

    pub fn register_send_ack(
        &self,
        chat_session_id: &str,
        tx: oneshot::Sender<Result<(), String>>,
    ) -> u64 {
        static NEXT_ACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_ACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut m) = self.send_acks.lock() {
            m.entry(chat_session_id.to_string())
                .or_default()
                .push_back((id, tx));
        }
        id
    }

    pub fn cancel_send_ack(&self, chat_session_id: &str, id: u64) {
        if let Ok(mut m) = self.send_acks.lock()
            && let Some(q) = m.get_mut(chat_session_id)
        {
            q.retain(|(entry_id, _)| *entry_id != id);
            if q.is_empty() {
                m.remove(chat_session_id);
            }
        }
    }

    pub fn take_send_ack(
        &self,
        chat_session_id: &str,
        id: u64,
    ) -> Option<oneshot::Sender<Result<(), String>>> {
        let mut m = self.send_acks.lock().ok()?;
        let q = m.get_mut(chat_session_id)?;
        let pos = q.iter().position(|(entry_id, _)| *entry_id == id)?;
        let (_, tx) = q.remove(pos)?;
        if q.is_empty() {
            m.remove(chat_session_id);
        }
        Some(tx)
    }
    pub fn set_history_prelude(&self, chat_session_id: &str, prelude: Option<String>) {
        if let Ok(mut m) = self.history_prelude.lock() {
            match prelude {
                Some(p) => m.insert(chat_session_id.to_string(), p),
                None => m.remove(chat_session_id),
            };
        }
    }

    pub fn take_history_prelude(&self, chat_session_id: &str) -> Option<String> {
        self.history_prelude.lock().ok()?.remove(chat_session_id)
    }

    pub fn insert_pending(&self, tool_use_id: String, p: Pending) {
        if let Ok(mut m) = self.pending.lock() {
            m.insert((p.chat_session_id.clone(), tool_use_id), p);
        }
    }

    pub fn take_pending(&self, chat_session_id: &str, tool_use_id: &str) -> Option<Pending> {
        self.pending
            .lock()
            .ok()?
            .remove(&(chat_session_id.to_string(), tool_use_id.to_string()))
    }

    /// Put a pending entry back (a reply failed validation).
    pub fn restore_pending(&self, tool_use_id: String, p: Pending) {
        self.insert_pending(tool_use_id, p);
    }

    pub fn pending_ids(&self, chat_session_id: &str) -> Vec<String> {
        self.pending
            .lock()
            .map(|m| {
                m.keys()
                    .filter(|(cs, _)| cs == chat_session_id)
                    .map(|(_, id)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A session's pending prompts as `(tool_use_id, tool_name, input)`,
    /// sorted by id (the CLI snapshot's `pending_controls`).
    pub fn pending_snapshot(&self, chat_session_id: &str) -> Vec<(String, String, Value)> {
        let mut out: Vec<(String, String, Value)> = self
            .pending
            .lock()
            .map(|m| {
                m.iter()
                    .filter(|((cs, _), _)| cs == chat_session_id)
                    .map(|((_, id), p)| (id.clone(), p.tool_name.clone(), p.input.clone()))
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Drop every pending prompt of a session. MCP waiters see their sender
    /// dropped and return an error to the agent instead of hanging.
    pub fn drain_pending(&self, chat_session_id: &str) -> Vec<String> {
        self.drain_matching(chat_session_id, |_| true)
    }

    /// Whether prompts of the turn itself, and of its child agents, wait for
    /// an answer.
    pub(super) fn pending_owners(&self, cs: &str) -> (bool, bool) {
        let Ok(pending) = self.pending.lock() else {
            return (false, false);
        };
        let mut owners = (false, false);
        for p in pending.values().filter(|p| p.chat_session_id == cs) {
            match p.reply_to {
                ReplyTo::Control {
                    child_generation: Some(_),
                    ..
                } => owners.1 = true,
                _ => owners.0 = true,
            }
        }
        owners
    }

    /// A child's approval is owned by the process, not the parent prompt.
    pub(super) fn drain_turn_prompts(&self, cs: &str) -> Vec<String> {
        self.drain_matching(cs, |p| {
            // Answered after its turn ends (`plan_replies`).
            if crate::plan_replies::is_synthetic(&p.tool_name, &p.input) {
                return false;
            }
            !matches!(
                p.reply_to,
                ReplyTo::Control {
                    child_generation: Some(_),
                    ..
                }
            )
        })
    }

    pub(super) fn resolve_child(&self, cs: &str, tool: &str, generation: i64) -> bool {
        let Ok(mut m) = self.pending.lock() else {
            return false;
        };
        let key = (cs.to_owned(), tool.to_owned());
        if m.get(&key).is_some_and(
            |p| matches!(p.reply_to,ReplyTo::Control{child_generation:Some(g),..} if g==generation),
        ) {
            m.remove(&key);
            true
        } else {
            false
        }
    }

    fn drain_matching(
        &self,
        chat_session_id: &str,
        remove: impl Fn(&Pending) -> bool,
    ) -> Vec<String> {
        let Ok(mut m) = self.pending.lock() else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        m.retain(|(cs, id), p| {
            if cs == chat_session_id && remove(p) {
                ids.push(id.clone());
                false
            } else {
                true
            }
        });
        ids
    }

    /// Stop and forget one session's process.
    pub async fn close(&self, chat_session_id: &str) -> Vec<String> {
        let live = self.sessions.lock().await.remove(chat_session_id);
        if let Some(live) = live {
            let _ = claudette::agent::stop_agent_graceful(live.session.pid()).await;
        }
        self.drain_pending(chat_session_id)
    }

    /// Stop every process concurrently (app exit).
    pub async fn shutdown(&self) {
        let all: Vec<Live> = self.sessions.lock().await.drain().map(|(_, l)| l).collect();
        reap::stop_trees(all.iter().map(|l| l.session.pid()).collect()).await;
        if let Ok(mut m) = self.pending.lock() {
            m.clear();
        }
    }
}

/// Spawn parameters for one process.
pub struct Spawn<'a> {
    pub worktree: &'a str,
    pub session_id: &'a str,
    pub is_resume: bool,
    pub allowed_tools: &'a [String],
    pub custom_instructions: Option<&'a str>,
    pub settings: &'a AgentSettings,
    pub permission_level: &'a str,
    /// The pull request a project-page reviewer may ask to post on.
    pub review_post_url: Option<&'a str>,
    pub ws_env: &'a claudette::env::WorkspaceEnv,
    pub resolved_env: &'a claudette::env_provider::ResolvedEnv,
    /// `CLAUDETTE_INSTANCE` / `CLAUDETTE_SESSION_ID` / `CLAUDETTE_CHILD_AUTH`,
    /// so the agent's descendants can register child runs over IPC.
    pub agent_identity: Option<&'a claudette::child_run::AgentIdentity>,
}

/// Start a persistent session on the runtime's harness.
pub async fn spawn(p: Spawn<'_>) -> Result<AgentSession, String> {
    let dir = Path::new(p.worktree);
    let s = p.settings;
    let codex_level = CodexPermissionLevel::from_claudette_level(p.permission_level);
    let review = claudette::agent::review_gate::is_review_session(codex_level);
    let acp_level = match codex_level {
        CodexPermissionLevel::Readonly | CodexPermissionLevel::Review => {
            AcpPermissionLevel::Readonly
        }
        CodexPermissionLevel::Standard => AcpPermissionLevel::Standard,
        CodexPermissionLevel::Full => AcpPermissionLevel::Full,
    };
    let resume = p.is_resume.then(|| p.session_id.to_string());
    let version = env!("CARGO_PKG_VERSION");
    match s.backend_runtime.harness {
        AgentBackendRuntimeHarness::ClaudeCode => {
            let session = ClaudeCodeHarness::start_persistent(PersistentSessionStart {
                working_dir: dir,
                session_id: p.session_id,
                is_resume: p.is_resume,
                allowed_tools: p.allowed_tools,
                custom_instructions: p.custom_instructions,
                settings: s,
                workspace_env: Some(p.ws_env),
                resolved_env: Some(p.resolved_env),
                agent_identity: p.agent_identity,
            })
            .await?;
            Ok(AgentSession::from_claude_code(session))
        }
        AgentBackendRuntimeHarness::CodexAppServer => {
            let session = CodexAppServerSession::start_with_options(
                dir,
                version,
                CodexAppServerOptions {
                    model: s.model.clone(),
                    permission_level: codex_level,
                    review_post_url: p.review_post_url.map(str::to_string),
                    plan_mode: s.plan_mode,
                    fast_mode: s.fast_mode,
                    reasoning_effort: s.effort.clone(),
                    resume_thread_id: resume,
                    custom_instructions: s.instructions(p.custom_instructions, false),
                    additional_dirs: s.additional_dirs.clone(),
                    mcp_config: s.mcp_config.clone(),
                    workspace_env: Some(p.ws_env.clone()),
                    resolved_env: Some(p.resolved_env.clone()),
                    agent_identity: p.agent_identity.cloned(),
                    probe_mode: false,
                },
            )
            .await?;
            Ok(AgentSession::from_codex_app_server(session))
        }
        AgentBackendRuntimeHarness::AntigravityAcp => {
            let level = match acp_level {
                AcpPermissionLevel::Readonly => AntigravityPermissionLevel::Readonly,
                AcpPermissionLevel::Standard => AntigravityPermissionLevel::Standard,
                AcpPermissionLevel::Full => AntigravityPermissionLevel::Full,
            };
            let session = AntigravityAcpSession::start_with_options(
                dir,
                version,
                AntigravityAcpOptions {
                    model: s.model.clone(),
                    permission_level: level,
                    review_session: review,
                    plan_mode: s.plan_mode,
                    reasoning_effort: s.effort.clone(),
                    resume_session_id: resume,
                    custom_instructions: p.custom_instructions.map(str::to_string),
                    additional_dirs: s.additional_dirs.clone(),
                    mcp_config: s.mcp_config.clone(),
                    workspace_env: Some(p.ws_env.clone()),
                    resolved_env: Some(p.resolved_env.clone()),
                    agent_identity: p.agent_identity.cloned(),
                    probe_mode: false,
                },
            )
            .await?;
            Ok(AgentSession::from_antigravity_acp(session))
        }
        AgentBackendRuntimeHarness::Acp => {
            let session = AcpSession::start_with_options(
                dir,
                version,
                AcpSessionOptions {
                    program: s
                        .backend_runtime
                        .acp_command
                        .as_deref()
                        .map(std::path::PathBuf::from),
                    args: s.backend_runtime.acp_args.clone(),
                    dialect: AcpDialect::Generic,
                    agent_label: s.backend_runtime.acp_label.clone(),
                    harness_name: Some("acp".to_string()),
                    model: s.model.clone(),
                    permission_level: acp_level,
                    review_session: review,
                    plan_mode: s.plan_mode,
                    reasoning_effort: s.effort.clone(),
                    resume_session_id: resume,
                    custom_instructions: p.custom_instructions.map(str::to_string),
                    additional_dirs: s.additional_dirs.clone(),
                    mcp_config: s.mcp_config.clone(),
                    workspace_env: Some(p.ws_env.clone()),
                    resolved_env: Some(p.resolved_env.clone()),
                    agent_identity: p.agent_identity.cloned(),
                    probe_mode: false,
                },
            )
            .await?;
            Ok(AgentSession::from_acp(session))
        }
    }
}

/// Repo-scoped "Always allow" tool names.
pub fn parse_always_allow(raw: Option<&str>) -> HashSet<String> {
    raw.and_then(|r| serde_json::from_str::<Vec<String>>(r).ok())
        .unwrap_or_default()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ON: BackendGates = BackendGates {
        alternative: true,
        codex: true,
        antigravity: true,
    };

    fn custom_acp() -> AgentBackendConfig {
        AgentBackendConfig {
            id: "goose".into(),
            label: "Goose".into(),
            kind: AgentBackendKind::CustomAcp,
            command: Some("goose".into()),
            args: vec!["acp".into()],
            enabled: true,
            ..AgentBackendConfig::builtin_ollama()
        }
    }

    #[test]
    fn gates_default_on_and_read_switches() {
        let gates = BackendGates::from_settings(|_| None);
        assert_eq!(gates, ALL_ON);
        let off = BackendGates::from_settings(|k| (k == "codex_enabled").then(|| "false".into()));
        assert!(!off.codex && off.antigravity && off.alternative);
        let legacy = BackendGates::from_settings(|k| {
            (k == "experimental_codex_enabled").then(|| "false".into())
        });
        assert!(!legacy.codex);
    }

    #[test]
    fn saved_cards_overlay_builtins_and_normalize_legacy_codex() {
        let mut codex = AgentBackendConfig::builtin_codex_native();
        codex.id = "experimental-codex".into();
        codex.label = "Experimental Codex".into();
        let raw = serde_json::to_string(&vec![
            serde_json::to_value(&codex).unwrap(),
            serde_json::to_value(custom_acp()).unwrap(),
            serde_json::json!({"id": "pi", "kind": "pi"}),
        ])
        .unwrap();
        let list = load_backends(Some(&raw), ALL_ON);
        assert_eq!(list.iter().filter(|b| b.id == "codex").count(), 1);
        assert_eq!(
            list.iter().find(|b| b.id == "codex").unwrap().label,
            "Codex"
        );
        assert!(list.iter().any(|b| b.id == "goose"));
        assert!(!list.iter().any(|b| b.id == "pi"));
        let no_codex = load_backends(
            Some(&raw),
            BackendGates {
                codex: false,
                ..ALL_ON
            },
        );
        assert!(!no_codex.iter().any(|b| b.id == "codex"));
    }

    #[test]
    fn harness_dispatch_follows_effective_harness() {
        let mut list = load_backends(None, ALL_ON);
        // Auto-detect enables Antigravity once `agy` is found.
        for b in &mut list {
            b.enabled = true;
        }
        let pick = |id: Option<&str>, model: Option<&str>| {
            let b = select_backend(&list, id, model, None).unwrap();
            runtime_for(&b, model, None, ALL_ON).unwrap().harness
        };
        assert_eq!(
            pick(None, Some("opus")),
            AgentBackendRuntimeHarness::ClaudeCode
        );
        assert_eq!(
            pick(Some("codex"), Some("gpt-6.2")),
            AgentBackendRuntimeHarness::CodexAppServer
        );
        assert_eq!(
            pick(Some("antigravity"), None),
            AgentBackendRuntimeHarness::AntigravityAcp
        );
        let mut with_acp = list.clone();
        with_acp.push(custom_acp());
        let acp = select_backend(&with_acp, Some("goose"), None, None).unwrap();
        let rt = runtime_for(&acp, None, None, ALL_ON).unwrap();
        assert_eq!(rt.harness, AgentBackendRuntimeHarness::Acp);
        assert_eq!(rt.acp_command.as_deref(), Some("goose"));
        assert_eq!(rt.acp_args, vec!["acp".to_string()]);
    }

    #[test]
    fn pinned_harness_outside_the_kind_is_ignored() {
        let mut b = AgentBackendConfig::builtin_codex_native();
        b.runtime_harness = Some(AgentBackendRuntimeHarness::ClaudeCode);
        let rt = runtime_for(&b, None, None, ALL_ON).unwrap();
        assert_eq!(rt.harness, AgentBackendRuntimeHarness::CodexAppServer);
    }

    #[test]
    fn non_claude_models_find_their_backend() {
        let list = load_backends(None, ALL_ON);
        let codex = AgentBackendConfig::builtin_codex_native();
        let model = codex
            .manual_models
            .first()
            .map(|m| m.id.clone())
            .expect("codex seeds models");
        let b = select_backend(&list, None, Some(&model), None).unwrap();
        assert_eq!(b.id, "codex");
        // Claude-owned ids never leave Anthropic implicitly.
        let b = select_backend(&list, None, Some("claude-fable-5-2"), Some("codex")).unwrap();
        assert_eq!(b.id, "anthropic");
        assert!(select_backend(&list, Some("nope"), None, None).is_err());
        // Ids and defaults an earlier release stored.
        for old in ["codex-subscription", "experimental-codex", "anthropic"] {
            let b = select_backend(&list, Some(old), Some(&model), None).unwrap();
            assert_eq!(b.id, "codex", "{old}");
        }
        let b = select_backend(&list, Some("anthropic"), Some("opus"), Some("codex")).unwrap();
        assert_eq!(b.id, "anthropic");
    }

    #[test]
    fn gated_and_gateway_backends_refuse_to_start() {
        let codex = AgentBackendConfig::builtin_codex_native();
        let off = BackendGates {
            codex: false,
            ..ALL_ON
        };
        assert!(runtime_for(&codex, None, None, off).is_err());
        let openai = AgentBackendConfig {
            enabled: true,
            ..AgentBackendConfig::builtin_openai_api()
        };
        let err = runtime_for(&openai, None, None, ALL_ON).unwrap_err();
        assert!(err.contains("requires an API key"), "{err}");
        let ollama = AgentBackendConfig {
            enabled: true,
            ..AgentBackendConfig::builtin_ollama()
        };
        let rt = runtime_for(&ollama, Some("qwen3"), None, ALL_ON).unwrap();
        assert!(
            rt.env
                .iter()
                .any(|(k, v)| k == "ANTHROPIC_CUSTOM_MODEL_OPTION" && v == "qwen3")
        );
    }

    fn sig() -> Signature {
        Signature {
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            runtime_hash: String::new(),
            model: Some("opus".into()),
            effort: None,
            permission_level: "full".into(),
            plan_mode: false,
            fast_mode: false,
            thinking: false,
            chrome: false,
            disable_1m_context: false,
            additional_dirs: Vec::new(),
            extra_claude_flags: Vec::new(),
        }
    }

    #[test]
    fn drift_respawns_on_spawn_flags_and_approved_plans() {
        let a = sig();
        assert!(!drifted(&a, false, &a.clone()));
        let b = Signature {
            model: Some("sonnet".into()),
            ..sig()
        };
        assert!(drifted(&a, false, &b));
        let effort = Signature {
            effort: Some("high".into()),
            ..sig()
        };
        assert!(drifted(&a, false, &effort));
        let flags = Signature {
            extra_claude_flags: vec![("--verbose".into(), None)],
            ..sig()
        };
        assert!(drifted(&a, false, &flags));
        let plan = Signature {
            plan_mode: true,
            ..sig()
        };
        assert!(!drifted(&plan, false, &plan.clone()));
        assert!(drifted(&plan, true, &plan.clone()));
        let dirs = Signature {
            additional_dirs: vec!["/tmp".into()],
            ..sig()
        };
        assert!(drifted(&a, false, &dirs));
    }

    #[test]
    fn routing_prompts_for_interactive_tools() {
        let none = HashSet::new();
        let full = claudette::permissions::tools_for_level("full");
        let std_tools = claudette::permissions::tools_for_level("standard");
        let input = serde_json::json!({"command": "rm -rf build"});
        let r =
            |tool: &str, tools: &[String], level: &str, plan: bool, allowed: &HashSet<String>| {
                route_request(tool, &input, tools, level, plan, false, allowed)
            };
        assert_eq!(
            r("AskUserQuestion", &full, "full", false, &none),
            Route::Prompt(PromptKind::Question)
        );
        assert_eq!(
            r("ExitPlanMode", &full, "full", true, &none),
            Route::Prompt(PromptKind::Plan)
        );
        assert_eq!(
            r("CodexCommandApproval", &full, "full", false, &none),
            Route::Prompt(PromptKind::Permission)
        );
        // Bypass allows; standard asks; plan mode denies.
        assert!(
            matches!(r("Bash", &full, "full", false, &none), Route::Respond(v) if v["behavior"] == "allow")
        );
        assert_eq!(
            r("Bash", &std_tools, "standard", false, &none),
            Route::Prompt(PromptKind::Permission)
        );
        assert!(
            matches!(r("Bash", &std_tools, "standard", true, &none), Route::Respond(v) if v["behavior"] == "deny")
        );
        let always: HashSet<String> = ["Bash".to_string()].into();
        assert!(
            matches!(r("Bash", &std_tools, "standard", false, &always), Route::Respond(v) if v["behavior"] == "allow")
        );
        let ro = claudette::permissions::tools_for_level("readonly");
        assert!(
            matches!(r("Bash", &ro, "readonly", false, &none), Route::Respond(v) if v["behavior"] == "deny")
        );
    }

    fn pending(tool: &str, input: Value, mcp: bool) -> (Pending, Option<oneshot::Receiver<Value>>) {
        let (reply_to, rx) = if mcp {
            let (tx, rx) = oneshot::channel();
            (ReplyTo::Mcp(tx), Some(rx))
        } else {
            (
                ReplyTo::Control {
                    request_id: "req".into(),
                    child_generation: None,
                },
                None,
            )
        };
        (
            Pending {
                chat_session_id: "cs".into(),
                workspace_id: "ws".into(),
                tool_name: tool.into(),
                input,
                kind: PromptKind::Question,
                reply_to,
            },
            rx,
        )
    }

    #[test]
    fn a_workers_id_is_not_sent_back_with_its_input() {
        let question = serde_json::json!({"questions": [], "subagent_run_id": "worker-9"});
        let (p, _) = pending("AskUserQuestion", question, false);
        let v = reply_payload(&p, &Reply::Answers(HashMap::new())).unwrap();
        assert!(v["updatedInput"]["questions"].is_array());
        assert!(v["updatedInput"].get("subagent_run_id").is_none());
        let (p, _) = pending(
            "ExitPlanMode",
            serde_json::json!({"plan": "go", "subagent_run_id": "worker-9"}),
            false,
        );
        let approve = Reply::Plan {
            approved: true,
            accept_edits: false,
            feedback: None,
        };
        let v = reply_payload(&p, &approve).unwrap();
        assert_eq!(v["updatedInput"], serde_json::json!({"plan": "go"}));
    }

    #[test]
    fn answers_layer_onto_the_tool_input() {
        let (p, _) = pending(
            "AskUserQuestion",
            serde_json::json!({"questions": [{"question": "Go?"}]}),
            false,
        );
        let answers: HashMap<String, String> = [("Go?".into(), "yes".into())].into();
        let v = reply_payload(&p, &Reply::Answers(answers.clone())).unwrap();
        assert_eq!(v["behavior"], "allow");
        assert_eq!(v["updatedInput"]["answers"]["Go?"], "yes");
        assert!(v["updatedInput"]["questions"].is_array());
        // The MCP route returns the bare answers map (the `ask_user` contract).
        let (p, _) = pending("AskUserQuestion", serde_json::json!({}), true);
        let v = reply_payload(&p, &Reply::Answers(answers)).unwrap();
        assert_eq!(v, serde_json::json!({"Go?": "yes"}));
    }

    #[test]
    fn plan_replies_map_to_verdicts_and_modes() {
        let (p, _) = pending("ExitPlanMode", serde_json::json!({"plan": "x"}), false);
        let ok = reply_payload(
            &p,
            &Reply::Plan {
                approved: true,
                accept_edits: true,
                feedback: None,
            },
        )
        .unwrap();
        assert_eq!(ok["behavior"], "allow");
        assert_eq!(ok["updatedPermissions"][0]["mode"], "acceptEdits");
        let deny = reply_payload(
            &p,
            &Reply::Plan {
                approved: false,
                accept_edits: false,
                feedback: Some("smaller steps".into()),
            },
        )
        .unwrap();
        assert_eq!(deny["behavior"], "deny");
        assert!(
            deny["message"]
                .as_str()
                .unwrap()
                .starts_with("smaller steps")
        );
        let (p, _) = pending("ExitPlanMode", serde_json::json!({}), true);
        let v = |approved, feedback: Option<&str>| {
            reply_payload(
                &p,
                &Reply::Plan {
                    approved,
                    accept_edits: false,
                    feedback: feedback.map(str::to_string),
                },
            )
            .unwrap()["verdict"]
                .clone()
        };
        assert_eq!(v(true, None), "approve");
        assert_eq!(v(false, Some("tweak")), "suggest");
        assert_eq!(v(false, Some("  ")), "deny");
    }

    #[test]
    fn provider_approval_buttons_never_substitute_another_permission() {
        let (mut p, _) = pending(
            "CodexCommandApproval",
            serde_json::json!({
                "acpMethod":"session/request_permission","acpOptions":[
                    {"optionId":"one","kind":"allow_once"},
                    {"optionId":"permanent","kind":"allow_always"},
                    {"optionId":"no","kind":"reject_once"}
                ]
            }),
            false,
        );
        p.kind = PromptKind::Permission;
        for (choice, id) in [
            (PermissionChoice::AlwaysAllow, "permanent"),
            (PermissionChoice::AllowOnce, "one"),
            (PermissionChoice::Deny, "no"),
        ] {
            let v = reply_payload(&p, &Reply::Permission(choice)).unwrap();
            assert_eq!(v["response"]["outcome"]["optionId"], id);
        }
        p.input["acpOptions"].as_array_mut().unwrap().remove(0);
        assert!(reply_payload(&p, &Reply::Permission(PermissionChoice::AllowOnce)).is_err());
    }

    #[test]
    fn permission_replies_allow_or_deny() {
        let (p, _) = pending("Bash", serde_json::json!({"command": "ls"}), false);
        let v = reply_payload(&p, &Reply::Permission(PermissionChoice::AlwaysAllow)).unwrap();
        assert_eq!(v["behavior"], "allow");
        assert_eq!(v["updatedInput"]["command"], "ls");
        let v = reply_payload(&p, &Reply::Permission(PermissionChoice::Deny)).unwrap();
        assert_eq!(v["behavior"], "deny");
        let why = Reply::DenyWithReason("use rg".into());
        let v = reply_payload(&p, &why).unwrap();
        assert_eq!(v["behavior"], "deny");
        assert!(v["message"].as_str().unwrap().ends_with(". use rg"));
    }

    #[test]
    fn teardown_drops_mcp_waiters() {
        let rt = Runtime::default();
        let (p, rx) = pending("AskUserQuestion", serde_json::json!({}), true);
        rt.insert_pending("t1".into(), p);
        let (mut other, _) = pending("Bash", serde_json::json!({}), false);
        other.chat_session_id = "other".into();
        rt.insert_pending("t2".into(), other);
        assert_eq!(rt.pending_ids("cs"), vec!["t1".to_string()]);
        assert_eq!(rt.drain_pending("cs"), vec!["t1".to_string()]);
        // The receiver sees the sender dropped instead of waiting forever.
        assert!(rx.unwrap().blocking_recv().is_err());
        assert!(rt.take_pending("other", "t2").is_some());
    }

    #[test]
    fn child_questions_survive_the_parent_result_and_ignore_stale_disconnects() {
        let rt = Runtime::default();
        let (mut child, _) = pending("AskUserQuestion", serde_json::json!({}), false);
        child.reply_to = ReplyTo::Control {
            request_id: "worker-4".into(),
            child_generation: Some(4),
        };
        rt.insert_pending("child".into(), child);
        rt.insert_pending(
            "parent".into(),
            pending("Bash", serde_json::json!({}), false).0,
        );
        assert_eq!(rt.drain_turn_prompts("cs"), vec!["parent"]);
        assert!(!rt.resolve_child("cs", "child", 3));
        assert_eq!(rt.pending_ids("cs"), vec!["child"]);
        assert!(rt.resolve_child("cs", "child", 4));
        assert!(rt.pending_ids("cs").is_empty());
    }

    #[test]
    fn pending_prompts_are_scoped_per_session() {
        let rt = Runtime::default();
        let (p1, _) = pending("Bash", serde_json::json!({}), false);
        let (mut p2, _) = pending("Edit", serde_json::json!({}), false);
        p2.chat_session_id = "cs2".into();
        // Same tool_use_id across two sessions must not overwrite or steal.
        rt.insert_pending("dup".into(), p1);
        rt.insert_pending("dup".into(), p2);
        let taken1 = rt.take_pending("cs", "dup").expect("cs prompt present");
        assert_eq!(taken1.tool_name, "Bash");
        assert!(rt.take_pending("cs", "dup").is_none());
        let taken2 = rt.take_pending("cs2", "dup").expect("cs2 prompt intact");
        assert_eq!(taken2.tool_name, "Edit");
    }

    #[test]
    fn always_allow_does_not_bypass_readonly_or_review() {
        let always: HashSet<String> = ["Bash".to_string()].into_iter().collect();
        let readonly_tools = claudette::permissions::tools_for_level("readonly");
        let review_tools = claudette::permissions::tools_for_level("review");
        for (level, tools) in [("readonly", &readonly_tools), ("review", &review_tools)] {
            let route = route_request(
                "Bash",
                &serde_json::json!({"command": "rm -rf /"}),
                tools,
                level,
                false,
                false,
                &always,
            );
            match route {
                Route::Respond(v) => assert_eq!(
                    v.get("behavior").and_then(Value::as_str),
                    Some("deny"),
                    "always_allow must not allow Bash under {level}"
                ),
                other => panic!("expected deny under {level}, got {other:?}"),
            }
        }
        // Under standard mode, always_allow still permits the tool.
        let standard_tools = claudette::permissions::tools_for_level("standard");
        let route = route_request(
            "Bash",
            &serde_json::json!({"command": "ls"}),
            &standard_tools,
            "standard",
            false,
            false,
            &always,
        );
        match route {
            Route::Respond(v) => {
                assert_eq!(v.get("behavior").and_then(Value::as_str), Some("allow"))
            }
            other => panic!("expected allow under standard, got {other:?}"),
        }
    }

    #[test]
    fn always_allow_parses_tolerantly() {
        assert!(parse_always_allow(None).is_empty());
        assert!(parse_always_allow(Some("nope")).is_empty());
        let set = parse_always_allow(Some(r#"["Bash","Edit"]"#));
        assert!(set.contains("Bash") && set.contains("Edit"));
    }
}
