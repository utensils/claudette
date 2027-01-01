//! Tauri commands and ephemeral in-memory state for Claudette Chat (the
//! app-level configuration & orchestration assistant).
//!
//! Claudette Chat never persists messages or proposals to SQLite, runs in a
//! non-git scratch working directory with read-only visibility into registered
//! repositories, and exposes app-configuration / orchestration actions solely
//! through its dedicated MCP bridge sink ([`sink::AppChatBridgeSink`]).

pub mod runner;
pub mod sink;

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

use claudette::agent::{
    self, AgentSession, acp_answer, build_antigravity_user_input_response_payload,
    build_codex_user_input_response_payload, is_antigravity_acp_control_input,
};
use claudette::agent_mcp::bridge::McpBridgeSession;
use claudette::app_chat::{
    AppChatContext, AppChatFactoryProposal, AppChatMessage, AppChatToolCall,
};
use claudette::db::Database;
use claudette::factory::lua_settings;
use claudette::factory::lua_workflow;
use claudette::factory::recipe;
use claudette::factory::state::NewTask;
use claudette::factory::templates;
use claudette::model::Recipe;

use crate::commands::factory::manage::{
    CreateFactoryInput, create_factory_inner, recipe_for_new_factory_in,
};
use crate::state::AppState;

/// Emitted whenever the ephemeral Claudette Chat snapshot changes (new
/// message, tool call progress, proposal card, status transition, error).
pub const APP_CHAT_STATE_UPDATED_EVENT: &str = "app-chat-state-updated";

/// Emitted for incremental text and thinking deltas while a turn is streaming.
pub const APP_CHAT_DELTA_EVENT: &str = "app-chat-delta";

/// Frontend payload for [`APP_CHAT_DELTA_EVENT`].
#[derive(Debug, Clone, Serialize)]
pub struct AppChatDeltaPayload {
    /// `"text"` or `"thinking"`.
    pub kind: &'static str,
    pub delta: String,
}

/// Interactive question awaiting the user's answer in Claudette Chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppChatPendingQuestion {
    pub tool_use_id: String,
    pub questions: serde_json::Value,
    /// Set when an ACP agent asks a permission as a question: only then did
    /// the host write the options' ids and kinds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_method: Option<String>,
}

impl AppChatPendingQuestion {
    /// The question a control request with this `input` asks.
    fn of_control(
        tool_use_id: &str,
        questions: serde_json::Value,
        input: &serde_json::Value,
    ) -> Self {
        let acp_method = input.get("acpMethod").and_then(serde_json::Value::as_str);
        Self {
            tool_use_id: tool_use_id.to_string(),
            questions,
            acp_method: acp_method.map(str::to_string),
        }
    }
}

/// Backing channel for an in-flight interactive question in Claudette Chat.
pub enum AppChatPendingPermission {
    /// Native CLI `AskUserQuestion` `control_request` awaiting
    /// `AgentSession::send_control_response`.
    Cli {
        request_id: String,
        tool_use_id: String,
        original_input: serde_json::Value,
    },
    /// Claudette MCP `ask_user` tool call suspended inside
    /// [`sink::AppChatBridgeSink`]. Dropping the sender cleanly cancels it.
    Mcp {
        tool_use_id: String,
        reply: oneshot::Sender<serde_json::Value>,
    },
}

impl AppChatPendingPermission {
    pub fn tool_use_id(&self) -> &str {
        match self {
            Self::Cli { tool_use_id, .. } | Self::Mcp { tool_use_id, .. } => tool_use_id,
        }
    }
}

/// Ephemeral in-memory state for Claudette Chat. Never persisted to SQLite.
pub struct AppChatState {
    pub messages: Vec<AppChatMessage>,
    pub proposals: Vec<AppChatFactoryProposal>,
    /// `"idle"`, `"running"`, or `"needs_attention"`.
    pub status: String,
    pub pending_question: Option<AppChatPendingQuestion>,
    pub pending_permission: Option<AppChatPendingPermission>,
    pub streaming_text: String,
    pub streaming_thinking: String,
    pub active_tool_calls: Vec<AppChatToolCall>,
    pub error: Option<String>,
    pub last_context: Option<AppChatContext>,
    /// Ephemeral session UUID, rotated on reset.
    pub session_id: String,
    pub turn_count: u32,
    pub active_pid: Option<u32>,
    pub persistent_session: Option<Arc<AgentSession>>,
    pub mcp_bridge: Option<Arc<McpBridgeSession>>,
    pub session_backend_hash: String,
    /// Monotonically incremented on stop/reset so stale background reader
    /// tasks ignore late events from a superseded turn.
    pub turn_generation: u64,
}

impl Default for AppChatState {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            proposals: Vec::new(),
            status: "idle".to_string(),
            pending_question: None,
            pending_permission: None,
            streaming_text: String::new(),
            streaming_thinking: String::new(),
            active_tool_calls: Vec::new(),
            error: None,
            last_context: None,
            session_id: uuid::Uuid::new_v4().to_string(),
            turn_count: 0,
            active_pid: None,
            persistent_session: None,
            mcp_bridge: None,
            session_backend_hash: String::new(),
            turn_generation: 0,
        }
    }
}

impl AppChatState {
    /// Materialize the wire snapshot sent to the frontend.
    pub fn snapshot(&self) -> AppChatStateSnapshot {
        AppChatStateSnapshot {
            messages: self.messages.clone(),
            proposals: self.proposals.clone(),
            status: self.status.clone(),
            pending_question: self.pending_question.clone(),
            streaming_text: self.streaming_text.clone(),
            streaming_thinking: self.streaming_thinking.clone(),
            active_tool_calls: self.active_tool_calls.clone(),
            error: self.error.clone(),
        }
    }

    /// Stop the current turn and clear transient turn state while keeping
    /// finalized messages and proposals intact. Returns any subprocess PID
    /// that the caller should terminate outside the write lock.
    pub fn clear_for_stop(&mut self) -> Option<u32> {
        self.turn_generation = self.turn_generation.wrapping_add(1);
        let pid = self
            .persistent_session
            .as_ref()
            .map(|ps| ps.pid())
            .or(self.active_pid);
        self.active_pid = None;
        self.persistent_session = None;
        self.mcp_bridge = None;
        self.session_backend_hash.clear();
        // Dropping an MCP pending permission unblocks the awaiting bridge
        // handler cleanly with cancellation.
        self.pending_permission = None;
        self.pending_question = None;
        self.streaming_text.clear();
        self.streaming_thinking.clear();
        self.active_tool_calls.clear();
        self.status = "idle".to_string();
        pid
    }

    /// Wipe the ephemeral conversation and rotate the session ID. Returns any
    /// subprocess PID that the caller should terminate outside the write lock.
    pub fn clear_for_reset(&mut self) -> Option<u32> {
        let pid = self.clear_for_stop();
        self.messages.clear();
        self.proposals.clear();
        self.error = None;
        self.last_context = None;
        self.turn_count = 0;
        self.session_id = uuid::Uuid::new_v4().to_string();
        pid
    }

    /// Mark an open proposal as dismissed. Returns an error if missing or no
    /// longer open.
    pub fn dismiss_proposal(&mut self, proposal_id: &str) -> Result<(), String> {
        let proposal = self
            .proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| format!("Factory proposal not found: {proposal_id}"))?;
        if proposal.status != "open" {
            return Err(format!(
                "Factory proposal {proposal_id} is already {}",
                proposal.status
            ));
        }
        proposal.status = "dismissed".to_string();
        Ok(())
    }

    /// Mark an open proposal as accepted and attach its created factory ID.
    pub fn mark_proposal_accepted(
        &mut self,
        proposal_id: &str,
        factory_id: String,
    ) -> Result<(), String> {
        let proposal = self
            .proposals
            .iter_mut()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| format!("Factory proposal not found: {proposal_id}"))?;
        proposal.status = "accepted".to_string();
        proposal.factory_id = Some(factory_id);
        Ok(())
    }
}

/// Wire snapshot returned by `app_chat_get_state` and emitted via
/// `app-chat-state-updated`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppChatStateSnapshot {
    pub messages: Vec<AppChatMessage>,
    pub proposals: Vec<AppChatFactoryProposal>,
    pub status: String,
    pub pending_question: Option<AppChatPendingQuestion>,
    pub streaming_text: String,
    pub streaming_thinking: String,
    pub active_tool_calls: Vec<AppChatToolCall>,
    pub error: Option<String>,
}

/// Result returned by `app_chat_accept_factory_proposal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcceptAppChatProposalResult {
    pub proposal_id: String,
    pub factory_id: String,
    pub lead_workspace_id: String,
    pub started: bool,
}

pub(crate) fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

pub(crate) fn emit_state_updated(app: &AppHandle, snapshot: &AppChatStateSnapshot) {
    let _ = app.emit(APP_CHAT_STATE_UPDATED_EVENT, snapshot);
}

pub(crate) fn emit_delta(app: &AppHandle, kind: &'static str, delta: String) {
    let _ = app.emit(APP_CHAT_DELTA_EVENT, AppChatDeltaPayload { kind, delta });
}

/// Look up a named recipe template (case-insensitive) across user-saved
/// templates first, then built-in templates.
pub(crate) fn find_recipe_template(db: &Database, template_name: &str) -> Result<Recipe, String> {
    let wanted = template_name.trim().to_lowercase();
    let saved = recipe::load_recipe_templates(db).map_err(|e| e.to_string())?;
    if let Some(found) = saved.into_iter().find(|t| t.name.to_lowercase() == wanted) {
        return Ok(found.recipe);
    }
    if let Some(found) = templates::builtin_templates()
        .into_iter()
        .find(|t| t.name.to_lowercase() == wanted)
    {
        return Ok(found.recipe);
    }
    Err(format!("Recipe template not found: {template_name:?}"))
}

/// Resolve the effective [`Recipe`] for accepting an [`AppChatFactoryProposal`].
///
/// Priority:
/// 1. `workflow_lua` with static roles -> use the parsed recipe directly.
/// 2. Hook-only `workflow_lua` -> load `recipe_template` (if set) or the
///    repository's default recipe via [`recipe_for_new_factory_in`], then
///    attach the script, with its guidance if it has any.
/// 3. `recipe_template` only -> load that template.
/// 4. Neither -> use [`recipe_for_new_factory_in`].
pub(crate) fn resolve_proposal_recipe(
    db: &Database,
    proposal: &AppChatFactoryProposal,
) -> Result<Recipe, String> {
    let lua_source = proposal
        .workflow_lua
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let template_name = proposal
        .recipe_template
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(src) = lua_source {
        let summary = lua_workflow::parse_lua_workflow(src).map_err(|e| e.to_string())?;
        if let Some(recipe) = summary.recipe {
            return Ok(recipe);
        }
        let mut base = match template_name {
            Some(name) => find_recipe_template(db, name)?,
            None => {
                recipe_for_new_factory_in(db, &proposal.repository_id)
                    .map_err(|e| e.to_string())?
                    .recipe
            }
        };
        lua_settings::attach(&mut base, src).map_err(|e| e.to_string())?;
        return Ok(base);
    }

    if let Some(name) = template_name {
        return find_recipe_template(db, name);
    }

    Ok(recipe_for_new_factory_in(db, &proposal.repository_id)
        .map_err(|e| e.to_string())?
        .recipe)
}

fn derive_factory_name(proposal: &AppChatFactoryProposal) -> String {
    if let Some(name) = proposal
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_string();
    }
    let first_line = proposal
        .goal
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Factory")
        .trim();
    let compact: String = first_line.chars().take(60).collect();
    if compact.is_empty() {
        "Factory".to_string()
    } else {
        compact
    }
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn app_chat_get_state(
    state: State<'_, AppState>,
) -> Result<AppChatStateSnapshot, String> {
    let app_chat = state.app_chat.read().await;
    Ok(app_chat.snapshot())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn app_chat_send_message(
    content: String,
    context: Option<AppChatContext>,
    backend_id: Option<String>,
    model: Option<String>,
    thinking_enabled: Option<bool>,
    effort: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    runner::send_message(
        content,
        context,
        backend_id,
        model,
        thinking_enabled,
        effort,
        app,
        state.inner(),
    )
    .await
}

#[tauri::command]
pub async fn app_chat_stop(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let (pid, snapshot) = {
        let mut app_chat = state.app_chat.write().await;
        let pid = app_chat.clear_for_stop();
        (pid, app_chat.snapshot())
    };
    emit_state_updated(&app, &snapshot);
    if let Some(pid) = pid
        && let Err(e) = agent::stop_agent(pid).await
    {
        tracing::warn!(
            target: "claudette::app_chat",
            pid,
            error = %e,
            "failed to stop Claudette Chat agent process"
        );
    }
    Ok(())
}

#[tauri::command]
pub async fn app_chat_reset(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let (pid, snapshot) = {
        let mut app_chat = state.app_chat.write().await;
        let pid = app_chat.clear_for_reset();
        (pid, app_chat.snapshot())
    };
    emit_state_updated(&app, &snapshot);
    if let Some(pid) = pid
        && let Err(e) = agent::stop_agent(pid).await
    {
        tracing::warn!(
            target: "claudette::app_chat",
            pid,
            error = %e,
            "failed to stop Claudette Chat agent process on reset"
        );
    }
    Ok(())
}

/// Take down the question `tool_use_id` for its answer. An answer that cannot
/// be sent leaves it, so it can be answered again.
fn take_answered(
    app_chat: &mut AppChatState,
    tool_use_id: &str,
    answers: &HashMap<String, String>,
    option_id: Option<&str>,
) -> Result<AppChatPendingPermission, String> {
    match app_chat.pending_permission.as_ref() {
        None => {
            return Err(format!("No pending question for tool_use_id {tool_use_id}"));
        }
        Some(p) if p.tool_use_id() != tool_use_id => {
            return Err(format!(
                "Pending question tool_use_id mismatch: expected {}, got {tool_use_id}",
                p.tool_use_id()
            ));
        }
        Some(AppChatPendingPermission::Cli { original_input, .. }) => {
            acp_answer(original_input, answers, option_id)?;
        }
        Some(_) => {}
    }
    Ok(app_chat
        .pending_permission
        .take()
        .expect("checked pending_permission above"))
}

#[tauri::command]
pub async fn app_chat_submit_answer(
    tool_use_id: String,
    answers: HashMap<String, String>,
    option_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let (pending, ps, snapshot) = {
        let mut app_chat = state.app_chat.write().await;
        let pending = take_answered(&mut app_chat, &tool_use_id, &answers, option_id.as_deref())?;
        let ps = app_chat.persistent_session.clone();
        app_chat.pending_question = None;
        app_chat.status = "running".to_string();
        (pending, ps, app_chat.snapshot())
    };

    emit_state_updated(&app, &snapshot);

    match pending {
        AppChatPendingPermission::Mcp { reply, .. } => {
            let value = serde_json::to_value(&answers)
                .map_err(|e| format!("Failed to encode answers: {e}"))?;
            reply
                .send(value)
                .map_err(|_| "Claudette Chat question was already cancelled".to_string())?;
        }
        AppChatPendingPermission::Cli {
            request_id,
            original_input,
            ..
        } => {
            let ps = ps.ok_or("Claudette Chat agent session is no longer active")?;
            let mut updated_input = original_input.clone();
            if !updated_input.is_object() {
                updated_input = serde_json::Value::Object(serde_json::Map::new());
            }
            if let Some(obj) = updated_input.as_object_mut() {
                let answers_value = serde_json::to_value(&answers)
                    .map_err(|e| format!("Failed to encode answers: {e}"))?;
                obj.insert("answers".to_string(), answers_value);
            }
            let response = if is_antigravity_acp_control_input(&original_input) {
                build_antigravity_user_input_response_payload(
                    &original_input,
                    &answers,
                    option_id.as_deref(),
                )?
            } else if original_input
                .get("codexMethod")
                .and_then(serde_json::Value::as_str)
                .is_some()
            {
                build_codex_user_input_response_payload(&original_input, &answers)?
            } else {
                serde_json::json!({
                    "behavior": "allow",
                    "updatedInput": updated_input,
                })
            };
            ps.send_control_response(&request_id, response).await?;
        }
    }

    Ok(())
}

#[tauri::command]
pub async fn app_chat_accept_factory_proposal(
    proposal_id: String,
    start_immediately: Option<bool>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AcceptAppChatProposalResult, String> {
    let proposal = {
        let app_chat = state.app_chat.read().await;
        let found = app_chat
            .proposals
            .iter()
            .find(|p| p.id == proposal_id)
            .ok_or_else(|| format!("Factory proposal not found: {proposal_id}"))?;
        if found.status != "open" {
            return Err(format!(
                "Factory proposal {proposal_id} is already {}",
                found.status
            ));
        }
        found.clone()
    };

    let recipe = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        resolve_proposal_recipe(&db, &proposal)?
    };

    let tasks: Vec<NewTask> = proposal
        .tasks
        .iter()
        .map(|t| NewTask {
            title: t.title.clone(),
            spec: t.spec.clone(),
            acceptance: t.acceptance.clone(),
            risk: t.risk,
            hot_files: t.hot_files.clone(),
            depends_on_index: t.depends_on.clone(),
            ..NewTask::default()
        })
        .collect();

    let started = start_immediately.unwrap_or(true);
    let input = CreateFactoryInput {
        repository_id: proposal.repository_id.clone(),
        name: derive_factory_name(&proposal),
        goal: proposal.goal.clone(),
        recipe: Some(recipe),
        max_workers: proposal.max_workers,
        tasks,
        start: Some(started),
        ..CreateFactoryInput::default()
    };

    let factory = create_factory_inner(&app, state.inner(), input)
        .await
        .map_err(|e| e.to_string())?;

    let snapshot = {
        let mut app_chat = state.app_chat.write().await;
        app_chat.mark_proposal_accepted(&proposal_id, factory.id.clone())?;
        app_chat.snapshot()
    };
    emit_state_updated(&app, &snapshot);

    Ok(AcceptAppChatProposalResult {
        proposal_id,
        factory_id: factory.id,
        lead_workspace_id: factory.lead_workspace_id,
        started,
    })
}

#[tauri::command]
pub async fn app_chat_dismiss_factory_proposal(
    proposal_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let snapshot = {
        let mut app_chat = state.app_chat.write().await;
        app_chat.dismiss_proposal(&proposal_id)?;
        app_chat.snapshot()
    };
    emit_state_updated(&app, &snapshot);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card believes an option's id and kind only with `acp_method`.
    #[test]
    fn a_pending_question_says_whether_an_acp_agent_asks_a_permission() {
        let questions = serde_json::json!([{"question": "Go on?"}]);
        let ask = |input| AppChatPendingQuestion::of_control("t", questions.clone(), &input);
        let acp = ask(serde_json::json!({"acpMethod": "session/request_permission"}));
        let acp = serde_json::to_value(acp).unwrap();
        assert_eq!(acp["acp_method"], "session/request_permission");
        let other = serde_json::to_value(ask(serde_json::json!({}))).unwrap();
        assert!(other.get("acp_method").is_none(), "{other}");
    }

    use claudette::model::Repository;
    use claudette::model::factory_proposal::ProposedTask;
    use tempfile::tempdir;

    fn sample_proposal(repo_id: &str) -> AppChatFactoryProposal {
        AppChatFactoryProposal {
            id: "prop-1".to_string(),
            repository_id: repo_id.to_string(),
            repository_name: "demo".to_string(),
            name: Some("Auth Cleanup".to_string()),
            goal: "Split auth module cleanly".to_string(),
            reason: "Two independent submodules".to_string(),
            max_workers: Some(2),
            tasks: vec![ProposedTask {
                title: "Extract token parser".to_string(),
                spec: "Move token parser into its own file".to_string(),
                acceptance: vec!["cargo test passes".to_string()],
                risk: None,
                depends_on: vec![],
                hot_files: vec!["src/auth.rs".to_string()],
            }],
            recipe_template: None,
            workflow_lua: None,
            status: "open".to_string(),
            factory_id: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
        }
    }

    fn db_with_repo() -> (tempfile::TempDir, Database, String) {
        let dir = tempdir().unwrap();
        let repo_dir = dir.path().join("demo-repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let repo = Repository {
            id: "repo-1".to_string(),
            name: "demo".to_string(),
            path: repo_dir.to_string_lossy().into_owned(),
            path_slug: "demo".to_string(),
            icon: None,
            created_at: "2026-01-01T00:00:00Z".to_string(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        (dir, db, repo.id)
    }

    /// An answer that fits two options is refused with the question kept; the
    /// option's id then answers it.
    #[test]
    fn a_refused_answer_leaves_the_question() {
        let mut chat = AppChatState::default();
        chat.pending_permission = Some(AppChatPendingPermission::Cli {
            request_id: "r".into(),
            tool_use_id: "q".into(),
            original_input: serde_json::json!({
                "acpMethod": "session/request_permission",
                "acpOptions": [
                    { "optionId": "once", "name": "Allow", "kind": "allow_once" },
                    { "optionId": "always", "name": "Allow", "kind": "allow_always" },
                ],
            }),
        });
        let answers = HashMap::from([("Go on?".to_string(), "Allow".to_string())]);
        let err = take_answered(&mut chat, "q", &answers, None).err().unwrap();
        assert!(err.starts_with("answer_ambiguous: "), "{err}");
        assert!(chat.pending_permission.is_some());
        assert!(take_answered(&mut chat, "q", &answers, Some("once")).is_ok());
        assert!(chat.pending_permission.is_none());
    }

    #[test]
    fn app_chat_state_snapshot_and_proposal_lifecycle() {
        let mut state = AppChatState::default();
        let initial_sid = state.session_id.clone();
        assert_eq!(state.status, "idle");
        assert!(state.snapshot().messages.is_empty());

        state.proposals.push(sample_proposal("repo-1"));
        state.messages.push(AppChatMessage {
            id: "m1".to_string(),
            role: "user".to_string(),
            content: "Propose a factory".to_string(),
            thinking: None,
            tool_calls: vec![],
            created_at: "2026-01-01T00:00:00Z".to_string(),
        });

        let snap = state.snapshot();
        assert_eq!(snap.messages.len(), 1);
        assert_eq!(snap.proposals.len(), 1);
        assert_eq!(snap.proposals[0].status, "open");

        state.dismiss_proposal("prop-1").unwrap();
        assert_eq!(state.proposals[0].status, "dismissed");
        assert!(state.dismiss_proposal("prop-1").is_err());

        // Add second proposal and accept it.
        let mut p2 = sample_proposal("repo-1");
        p2.id = "prop-2".to_string();
        state.proposals.push(p2);
        state
            .mark_proposal_accepted("prop-2", "fac-42".to_string())
            .unwrap();
        assert_eq!(state.proposals[1].status, "accepted");
        assert_eq!(state.proposals[1].factory_id.as_deref(), Some("fac-42"));

        // Stop clears streaming fields and bumps generation but preserves messages/proposals.
        state.status = "running".to_string();
        state.streaming_text = "partial".to_string();
        let gen_before_stop = state.turn_generation;
        state.clear_for_stop();
        assert_eq!(state.status, "idle");
        assert!(state.streaming_text.is_empty());
        assert_eq!(state.turn_generation, gen_before_stop + 1);
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.proposals.len(), 2);

        // Reset wipes everything and rotates session_id.
        let gen_before_reset = state.turn_generation;
        state.clear_for_reset();
        assert!(state.messages.is_empty());
        assert!(state.proposals.is_empty());
        assert_eq!(state.turn_generation, gen_before_reset + 1);
        assert_ne!(state.session_id, initial_sid);
    }

    #[test]
    fn resolve_proposal_recipe_handles_default_template_and_lua_workflows() {
        let (_dir, db, repo_id) = db_with_repo();

        // 1. Default recipe when neither template nor workflow_lua is set.
        let p_default = sample_proposal(&repo_id);
        let r_default = resolve_proposal_recipe(&db, &p_default).unwrap();
        assert!(!r_default.roles.is_empty());
        assert!(r_default.workflow_lua.is_none());

        // 2. Named saved template.
        let mut custom_recipe = recipe::default_recipe();
        custom_recipe.guidance = "Strict CI checks".to_string();
        templates::save_template(&db, "Strict", custom_recipe).unwrap();

        let mut p_tpl = sample_proposal(&repo_id);
        p_tpl.recipe_template = Some("strict".to_string());
        let r_tpl = resolve_proposal_recipe(&db, &p_tpl).unwrap();
        assert_eq!(r_tpl.guidance, "Strict CI checks");

        // 3. Hook-only Lua workflow layered onto a template.
        let hook_lua = r#"
return {
    select_worker = function(ctx)
        if ctx.task.risk == "risky" then
            return { model = "opus", reason = "risky task" }
        end
        return nil
    end,
}
"#;
        let mut p_hook = sample_proposal(&repo_id);
        p_hook.recipe_template = Some("Strict".to_string());
        p_hook.workflow_lua = Some(hook_lua.to_string());
        let r_hook = resolve_proposal_recipe(&db, &p_hook).unwrap();
        assert_eq!(r_hook.guidance, "Strict CI checks");
        assert!(
            r_hook
                .workflow_lua
                .as_deref()
                .unwrap()
                .contains("select_worker")
        );

        // 4. Its guidance, when it sets some, replaces the template's.
        p_hook.workflow_lua = Some(r#"return { guidance = "From Lua" }"#.into());
        let r_guided = resolve_proposal_recipe(&db, &p_hook).unwrap();
        assert_eq!(r_guided.guidance, "From Lua");
    }
}
