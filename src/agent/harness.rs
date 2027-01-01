use std::path::Path;

use crate::env::WorkspaceEnv;
use crate::env_provider::ResolvedEnv;

use super::acp::AcpSession;
use super::antigravity_acp::AntigravityAcpSession;
use super::codex_app_server::CodexAppServerSession;
use super::{
    AgentEvent, AgentSettings, ControlResponsePayload, FileAttachment, PersistentSession,
    TurnHandle,
};

/// Identifies the process protocol used by an agent session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentHarnessKind {
    ClaudeCode,
    CodexAppServer,
    AntigravityAcp,
    Acp,
}

/// Capabilities that affect which chat/session features a harness can support
/// without the Tauri command layer knowing provider-specific protocol details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentHarnessCapabilities {
    pub persistent_sessions: bool,
    pub steer_turn: bool,
    pub host_permission_prompts: bool,
    pub remote_control: bool,
    pub mcp_config: bool,
    pub attachments: bool,
}

impl AgentHarnessCapabilities {
    pub const fn claude_code() -> Self {
        Self {
            persistent_sessions: true,
            steer_turn: true,
            host_permission_prompts: true,
            remote_control: true,
            mcp_config: true,
            attachments: true,
        }
    }

    pub const fn codex_app_server() -> Self {
        Self {
            persistent_sessions: true,
            steer_turn: true,
            host_permission_prompts: true,
            remote_control: false,
            mcp_config: true,
            attachments: true,
        }
    }

    pub const fn antigravity_acp() -> Self {
        Self {
            persistent_sessions: true,
            steer_turn: false,
            host_permission_prompts: true,
            remote_control: false,
            mcp_config: true,
            attachments: true,
        }
    }

    pub const fn acp() -> Self {
        Self {
            persistent_sessions: true,
            steer_turn: false,
            host_permission_prompts: true,
            remote_control: false,
            mcp_config: true,
            attachments: true,
        }
    }
}

/// Borrowed spawn parameters for a persistent agent session. This keeps the
/// call boundary harness-neutral while preserving the existing Claude Code
/// spawn inputs exactly.
#[derive(Debug)]
pub struct PersistentSessionStart<'a> {
    pub working_dir: &'a Path,
    pub session_id: &'a str,
    pub is_resume: bool,
    pub allowed_tools: &'a [String],
    pub custom_instructions: Option<&'a str>,
    pub settings: &'a AgentSettings,
    pub workspace_env: Option<&'a WorkspaceEnv>,
    pub resolved_env: Option<&'a ResolvedEnv>,
    /// Chat identity for `claudette agent run`; `None` clears inherited vars.
    pub agent_identity: Option<&'a crate::child_run::AgentIdentity>,
}

/// Adapter for the existing Claude Code stream-json process protocol.
pub struct ClaudeCodeHarness;

impl ClaudeCodeHarness {
    pub const KIND: AgentHarnessKind = AgentHarnessKind::ClaudeCode;
    pub const CAPABILITIES: AgentHarnessCapabilities = AgentHarnessCapabilities::claude_code();

    pub async fn start_persistent(
        params: PersistentSessionStart<'_>,
    ) -> Result<PersistentSession, String> {
        PersistentSession::start(
            params.working_dir,
            params.session_id,
            params.is_resume,
            params.allowed_tools,
            params.custom_instructions,
            params.settings,
            params.workspace_env,
            params.resolved_env,
            params.agent_identity,
        )
        .await
    }
}

/// Long-lived session handle owned by the app layer.
///
/// This is intentionally an enum instead of a trait object for the first
/// refactor step: it keeps dispatch explicit, lets each harness expose only the
/// operations it supports, and avoids async-trait plumbing while Claude Code is
/// still the only production variant.
pub enum AgentSession {
    ClaudeCode(PersistentSession),
    CodexAppServer(CodexAppServerSession),
    AntigravityAcp(AntigravityAcpSession),
    Acp(AcpSession),
}

impl AgentSession {
    pub fn from_claude_code(session: PersistentSession) -> Self {
        Self::ClaudeCode(session)
    }

    pub fn from_codex_app_server(session: CodexAppServerSession) -> Self {
        Self::CodexAppServer(session)
    }

    pub fn from_antigravity_acp(session: AntigravityAcpSession) -> Self {
        Self::AntigravityAcp(session)
    }

    pub fn from_acp(session: AcpSession) -> Self {
        Self::Acp(session)
    }

    pub fn kind(&self) -> AgentHarnessKind {
        match self {
            Self::ClaudeCode(_) => AgentHarnessKind::ClaudeCode,
            Self::CodexAppServer(_) => AgentHarnessKind::CodexAppServer,
            Self::AntigravityAcp(_) => AgentHarnessKind::AntigravityAcp,
            Self::Acp(_) => AgentHarnessKind::Acp,
        }
    }

    pub fn capabilities(&self) -> AgentHarnessCapabilities {
        match self {
            Self::ClaudeCode(_) => AgentHarnessCapabilities::claude_code(),
            Self::CodexAppServer(_) => AgentHarnessCapabilities::codex_app_server(),
            Self::AntigravityAcp(_) => AgentHarnessCapabilities::antigravity_acp(),
            Self::Acp(_) => AgentHarnessCapabilities::acp(),
        }
    }

    pub fn pid(&self) -> u32 {
        match self {
            Self::ClaudeCode(session) => session.pid(),
            Self::CodexAppServer(session) => session.pid(),
            Self::AntigravityAcp(session) => session.pid(),
            Self::Acp(session) => session.pid(),
        }
    }

    /// Choose the Codex access program for the turns sent after this call.
    /// Other harnesses have none. See [`super::cyber_access`].
    pub fn set_cyber_access_program(&self, program: Option<String>) {
        if let Self::CodexAppServer(session) = self {
            session.set_cyber_access_program(program);
        }
    }

    pub async fn send_turn_with_uuid(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
        user_message_uuid: &str,
    ) -> Result<TurnHandle, String> {
        match self {
            Self::ClaudeCode(session) => {
                session
                    .send_turn_with_uuid(prompt, attachments, user_message_uuid)
                    .await
            }
            Self::CodexAppServer(session) => session.send_turn(prompt, attachments).await,
            Self::AntigravityAcp(session) => session.send_turn(prompt, attachments).await,
            Self::Acp(session) => session.send_turn(prompt, attachments).await,
        }
    }

    pub async fn steer_user_message(
        &self,
        prompt: &str,
        attachments: &[FileAttachment],
        user_message_uuid: &str,
    ) -> Result<(), String> {
        match self {
            Self::ClaudeCode(session) => {
                session
                    .steer_user_message(prompt, attachments, user_message_uuid)
                    .await
            }
            Self::CodexAppServer(session) => session.steer_turn(prompt, attachments).await,
            Self::AntigravityAcp(_) => {
                Err("Antigravity ACP does not support mid-turn steering yet".to_string())
            }
            Self::Acp(_) => Err("ACP does not support mid-turn steering yet".to_string()),
        }
    }

    /// Retained child prompts for this connection, independent of stream lag.
    pub fn child_control_replay(&self) -> Option<super::ChildControlReplay> {
        match self {
            Self::ClaudeCode(session) => Some(session.child_control_replay()),
            Self::CodexAppServer(session) => Some(session.child_control_replay()),
            Self::AntigravityAcp(session) => Some(session.child_control_replay()),
            Self::Acp(session) => Some(session.child_control_replay()),
        }
    }

    /// See [`super::PersistentSession::child_request_put_to_user`]. The other
    /// harnesses forward only requests that wait on the user.
    pub fn child_request_put_to_user(&self, request_id: &str) {
        if let Self::ClaudeCode(session) = self {
            session.child_request_put_to_user(request_id);
        }
    }

    /// Mark an external-turn monitor (Claude Remote Control) active on this
    /// session for the lifetime of the returned guard. `None` for harnesses
    /// without Remote Control.
    pub fn attach_external_turn_monitor(&self) -> Option<super::ExternalTurnMonitorGuard> {
        match self {
            Self::ClaudeCode(session) => Some(session.attach_external_turn_monitor()),
            Self::CodexAppServer(_) | Self::AntigravityAcp(_) | Self::Acp(_) => None,
        }
    }

    /// Receiver for turns the Claude CLI starts on its own (see
    /// [`super::detached_turn`]). `None` for other harnesses, which do not
    /// start turns by themselves, and after the first call.
    pub fn take_detached_turns(
        &self,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<super::detached_turn::DetachedTurnSignal>>
    {
        match self {
            Self::ClaudeCode(session) => session.take_detached_turns(),
            Self::CodexAppServer(_) | Self::AntigravityAcp(_) | Self::Acp(_) => None,
        }
    }

    /// How many turns the process has started on its own. Always 0 for
    /// harnesses that never do.
    pub fn detached_turns_started(&self) -> u64 {
        match self {
            Self::ClaudeCode(session) => session.detached_turns_started(),
            Self::CodexAppServer(_) | Self::AntigravityAcp(_) | Self::Acp(_) => 0,
        }
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<AgentEvent> {
        match self {
            Self::ClaudeCode(session) => session.subscribe(),
            Self::CodexAppServer(session) => session.subscribe(),
            Self::AntigravityAcp(session) => session.subscribe(),
            Self::Acp(session) => session.subscribe(),
        }
    }

    pub async fn send_control_response(
        &self,
        request_id: &str,
        response: serde_json::Value,
    ) -> Result<(), String> {
        match self {
            Self::ClaudeCode(session) => session.send_control_response(request_id, response).await,
            Self::CodexAppServer(session) => {
                session.send_control_response(request_id, response).await
            }
            Self::AntigravityAcp(session) => {
                session.send_control_response(request_id, response).await
            }
            Self::Acp(session) => session.send_control_response(request_id, response).await,
        }
    }

    pub async fn send_task_stop(&self, task_id: &str) -> Result<(), String> {
        match self {
            Self::ClaudeCode(session) => session.send_task_stop(task_id).await,
            Self::CodexAppServer(_) => {
                Err(format!("Codex app-server cannot stop task `{task_id}` yet"))
            }
            Self::AntigravityAcp(_) => {
                Err(format!("Antigravity ACP cannot stop task `{task_id}` yet"))
            }
            Self::Acp(_) => Err(format!("ACP cannot stop task `{task_id}` yet")),
        }
    }

    pub async fn interrupt_turn(&self) -> Result<(), String> {
        match self {
            Self::ClaudeCode(session) => super::process::stop_agent(session.pid()).await,
            Self::CodexAppServer(session) => session.interrupt_turn().await,
            Self::AntigravityAcp(session) => session.interrupt_turn().await,
            Self::Acp(session) => session.interrupt_turn().await,
        }
    }

    /// Trigger native context compaction on the active session. Returns a
    /// [`TurnHandle`] shaped exactly like `send_turn_with_uuid()`'s so the
    /// caller (`send_chat_message`) can plug it into the same per-turn
    /// event pump without branching. Each harness has a different protocol:
    /// - Claude CLI: the literal `"/compact"` user-input string is handled
    ///   by the CLI itself, so callers route it through `send_turn_with_uuid`
    ///   instead of this method.
    /// - Codex app-server: issues `thread/compact/start` and broadcasts a
    ///   synthetic `compacting` status event; the `ContextCompaction` item
    ///   later flows through the stream as a `compact_boundary` + `Result`
    ///   pair.
    pub async fn start_compact(&self) -> Result<TurnHandle, String> {
        match self {
            Self::ClaudeCode(_) => Err(
                "Claude Code compaction is handled by the CLI via the `/compact` user input — \
                 do not call start_compact() on this harness."
                    .to_string(),
            ),
            Self::CodexAppServer(session) => session.start_compact().await,
            Self::AntigravityAcp(_) => Err(
                "Antigravity ACP does not expose a separate start_compact RPC; send `/compact` directly."
                    .to_string(),
            ),
            Self::Acp(_) => Err(
                "ACP does not expose a separate start_compact RPC; send `/compact` directly."
                    .to_string(),
            ),
        }
    }

    pub async fn set_remote_control(
        &self,
        enabled: bool,
    ) -> Result<ControlResponsePayload, String> {
        match self {
            Self::ClaudeCode(session) => session.set_remote_control(enabled).await,
            Self::CodexAppServer(_) => {
                Err("Codex app-server does not support Claude Remote Control".to_string())
            }
            Self::AntigravityAcp(_) => {
                Err("Antigravity ACP does not support Claude Remote Control".to_string())
            }
            Self::Acp(_) => Err("ACP does not support Claude Remote Control".to_string()),
        }
    }

    /// Slash commands dynamically advertised by an ACP server (`available_commands_update`).
    /// Empty for harnesses that use static file-based slash discovery.
    pub async fn acp_available_commands(&self) -> Vec<super::acp::AcpSlashCommand> {
        match self {
            Self::AntigravityAcp(session) => session.available_commands().await,
            Self::Acp(session) => session.available_commands().await,
            Self::ClaudeCode(_) | Self::CodexAppServer(_) => Vec::new(),
        }
    }

    /// Apply model, effort, and mode changes live on an active ACP session
    /// without tearing down the subprocess.
    pub async fn update_acp_session_config(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        permission_level: super::acp::AcpPermissionLevel,
        plan_mode: bool,
    ) -> Result<(), String> {
        match self {
            Self::AntigravityAcp(session) => {
                session
                    .update_session_config(model, effort, permission_level, plan_mode)
                    .await
            }
            Self::Acp(session) => {
                session
                    .update_session_config(model, effort, permission_level, plan_mode)
                    .await
            }
            Self::ClaudeCode(_) | Self::CodexAppServer(_) => Ok(()),
        }
    }

    /// Fork the active ACP session via `session/fork` when supported by the
    /// harness, returning the new remote session ID.
    pub async fn fork_acp_session(&self) -> Option<Result<String, String>> {
        match self {
            Self::AntigravityAcp(session) => Some(session.fork_session().await),
            Self::Acp(session) => Some(session.fork_session().await),
            Self::ClaudeCode(_) | Self::CodexAppServer(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_harness_preserves_current_capabilities() {
        assert_eq!(ClaudeCodeHarness::KIND, AgentHarnessKind::ClaudeCode);
        assert_eq!(
            ClaudeCodeHarness::CAPABILITIES,
            AgentHarnessCapabilities {
                persistent_sessions: true,
                steer_turn: true,
                host_permission_prompts: true,
                remote_control: true,
                mcp_config: true,
                attachments: true,
            }
        );
    }

    #[test]
    fn codex_app_server_capabilities_are_harness_specific() {
        assert_eq!(
            AgentHarnessCapabilities::codex_app_server(),
            AgentHarnessCapabilities {
                persistent_sessions: true,
                steer_turn: true,
                host_permission_prompts: true,
                remote_control: false,
                mcp_config: true,
                attachments: true,
            }
        );
    }

    #[test]
    fn antigravity_acp_capabilities_are_harness_specific() {
        assert_eq!(
            AgentHarnessCapabilities::antigravity_acp(),
            AgentHarnessCapabilities {
                persistent_sessions: true,
                steer_turn: false,
                host_permission_prompts: true,
                remote_control: false,
                mcp_config: true,
                attachments: true,
            }
        );
    }

    #[test]
    fn agent_session_capabilities_stay_explicit_per_variant() {
        assert!(AgentHarnessCapabilities::claude_code().remote_control);
        assert!(!AgentHarnessCapabilities::codex_app_server().remote_control);
        assert!(!AgentHarnessCapabilities::antigravity_acp().remote_control);
    }

    #[test]
    fn codex_agent_session_reports_native_kind_and_capabilities() {
        let session =
            AgentSession::from_codex_app_server(CodexAppServerSession::new_for_test(1234));

        assert_eq!(session.kind(), AgentHarnessKind::CodexAppServer);
        assert_eq!(session.pid(), 1234);
        assert_eq!(
            session.capabilities(),
            AgentHarnessCapabilities::codex_app_server()
        );
    }
}
