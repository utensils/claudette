//! The seams the run orchestrator drives the app through: create a
//! workspace, create a session, send a prompt, stop an agent, see which
//! sessions are live, and announce a change. [`TauriHost`] is the real app;
//! tests use the fake in `fake_host.rs`, so orchestration runs without
//! agents or worktrees.
//!
//! [`FactoryRuntime`] is the orchestrator's in-memory state: the runs being
//! spawned (which reconcile must leave alone) and the per-factory wake
//! slots. It is process-global and not persisted; everything that must
//! survive a restart lives in the factory event log.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use claudette::db::Database;
use claudette::slash_commands::SlashCommand;

use crate::commands::scheduling::DispatchOptions;
use crate::commands::workspace::OnRowCreated;
use crate::state::AppState;

/// A worker workspace the host created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CreatedWorkspace {
    pub workspace_id: String,
    pub default_session_id: String,
    pub worktree_path: String,
    pub branch_name: String,
}

pub(crate) use claudette::factory::worker_restore::{RestoreError, RestoredWorkspace};

/// How a prompt is sent into a factory session. `permission` is not
/// optional: `send_chat_message` treats a missing level as `full`, so every
/// factory send names its level, a reviewer's above all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SendSpec {
    pub permission: String,
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Suppress clean `Finished` completion notifications (still alerts on
    /// `Error`). True only for autonomous factory lead wake turns.
    pub quiet_completion: bool,
    /// Plan-mode override for this turn (`Some(true)` keeps/enters plan mode,
    /// `Some(false)` / `None` runs normally).
    pub plan_mode: Option<bool>,
}

/// What the host knows about a session with a live agent entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SessionLiveness {
    /// A turn is in flight.
    pub busy: bool,
    /// The session waits on a question, plan or approval.
    pub needs_attention: bool,
    /// Background tasks the agent started are still running, or their
    /// completion turn is about to be injected: the agent is not done.
    pub background: bool,
    /// A turn is in flight in a persistent session whose harness can steer
    /// it, so a message can be steered into it (a nudge).
    pub steerable: bool,
}

impl SessionLiveness {
    /// Whether a new prompt may be sent now. A session waiting on a person
    /// is not idle (a new send would deny the pending prompt), and neither
    /// is one with background tasks (their completion turn is still to come).
    pub fn idle(self) -> bool {
        !self.busy && !self.needs_attention && !self.background
    }

    /// Whether the lead may be woken now. Background tasks do not hold the
    /// wake back: a lead's watcher may never end.
    pub fn accepts_wake(self) -> bool {
        !self.busy && !self.needs_attention
    }

    /// The liveness of one agent entry in `AppState.agents`.
    pub fn of(agent: LivenessInput) -> Self {
        Self {
            busy: agent.active_pid.is_some(),
            needs_attention: agent.needs_attention,
            background: agent.running_background_tasks > 0 || agent.background_wake_active,
            steerable: agent.active_pid.is_some() && agent.steer_capable,
        }
    }
}

/// The fields of an `AgentSessionState` that decide [`SessionLiveness`],
/// named so the mapping is checked by name, not position.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct LivenessInput {
    pub active_pid: Option<u32>,
    pub needs_attention: bool,
    pub running_background_tasks: usize,
    pub background_wake_active: bool,
    /// The session has a persistent agent process whose harness can steer
    /// a running turn (Claude Code, Codex app-server; not ACP).
    pub steer_capable: bool,
}

/// The scheduler dispatch options for a factory prompt (D21): the level,
/// backend, model and effort from `spec`, and nothing else.
pub(crate) fn dispatch_options(spec: &SendSpec) -> DispatchOptions {
    DispatchOptions {
        backend_id: spec.backend_id.clone(),
        model: spec.model.clone(),
        effort: spec.effort.clone(),
        permission_level: Some(spec.permission.clone()),
        plan_mode: spec.plan_mode,
        scheduled_task_id: None,
        announce_session: None,
        quiet_completion: spec.quiet_completion,
    }
}

/// How factory worker workspaces are created: setup runs, and the supplied
/// name is preserved (no branch auto-rename). Field names equal
/// `create_workspace_inner`'s parameters; a test checks the call's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WorkspaceCreateFlags {
    pub skip_setup: bool,
    pub preserve_supplied_name: bool,
}

pub(crate) const WORKER_WORKSPACE: WorkspaceCreateFlags = WorkspaceCreateFlags {
    skip_setup: false,
    preserve_supplied_name: true,
};

// `async_trait` marks the boxed futures `#[must_use]` again.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub(crate) trait FactoryHost: Send + Sync + 'static {
    fn db_path(&self) -> &Path;
    fn runtime(&self) -> &FactoryRuntime;
    /// Create a workspace with a preserved name and run the repository's
    /// setup script, returning once it is ready. When `base_branch_override`
    /// is `Some`, cuts the branch from that ref (e.g. a factory's integration branch).
    /// `on_row_created` gets the workspace id once its row exists, before
    /// the UI hears of it and before setup runs.
    async fn create_workspace(
        &self,
        repo_id: &str,
        name: &str,
        base_branch_override: Option<&str>,
        on_row_created: &OnRowCreated<'_>,
    ) -> Result<CreatedWorkspace, String>;
    /// Restore an archived workspace (`worker_restore::restore_archived`):
    /// the same row, a worktree on its own branch. The setup script is not
    /// run. The error says what is missing.
    async fn restore_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<RestoredWorkspace, RestoreError>;
    /// Create a fresh chat session tab named `name`.
    async fn create_session(&self, workspace_id: &str, name: &str) -> Result<String, String>;
    /// The head commit of `worktree` and its merge base with `base_branch`,
    /// each `None` when git cannot tell.
    async fn branch_shas(
        &self,
        worktree: &str,
        base_branch: &str,
    ) -> (Option<String>, Option<String>) {
        claudette::factory::review_rounds::resolve::branch_shas(worktree, base_branch).await
    }
    /// Send `prompt` as a user turn. Returns once the turn has started.
    async fn send_prompt(
        &self,
        chat_session_id: &str,
        prompt: &str,
        spec: &SendSpec,
    ) -> Result<(), String>;
    /// Stop the session's agent through the ordinary Stop path.
    async fn stop_agent(&self, chat_session_id: &str) -> Result<(), String>;
    /// Archive a session tab (reversible), without opening a replacement.
    async fn archive_session(&self, chat_session_id: &str) -> Result<(), String>;
    /// Every session with a live agent entry.
    async fn live_sessions(&self) -> HashMap<String, SessionLiveness>;
    /// The skills and commands a prompt may name, for the repository.
    fn skills(&self, repo_path: &Path) -> Vec<SlashCommand>;
    /// Emit `factory-updated { factory_id }`.
    fn emit_factory_updated(&self, factory_id: &str);
    /// Notify the owner about a high-signal factory owner action. No-op in tests.
    fn notify_owner_action(&self, _factory_id: &str, _action_title: &str, _is_approval: bool) {}
    /// Notify the owner that a member's prompt escalated to them
    /// (`prompt_escalation`), through the attention notification a session
    /// prompt fires, whatever `factory_subagent_notifications` says.
    /// `kind` is the prompt's kind (`question`, `plan`, `approval`).
    fn notify_prompt_escalated(&self, _workspace_id: &str, _kind: &str) {}
    /// Steer `prompt` into the session's running turn, as the composer's
    /// steer does. Fails when the session has no steerable turn.
    async fn steer_prompt(&self, chat_session_id: &str, prompt: &str) -> Result<(), String>;
    /// Whether `agent`'s backend can run a turn. Sign-in and quota are only
    /// found out by sending.
    async fn check_backend(&self, agent: &claudette::model::RecipeAgent) -> BackendCheck;
    /// Whether `agent` (its backend and model, the app's default when
    /// unset) resolves to a harness that cannot run slash commands.
    fn lacks_slash_commands(&self, agent: &claudette::model::RecipeAgent) -> bool;
    /// The text of slash command `name` when it is a command file of the
    /// repository or the user (`command_prompts::read_command_text`).
    fn command_text(&self, repo_path: &Path, name: &str) -> Option<String>;
    /// The backend and model a send with `backend_id` and `model` (either
    /// unset for the app's default) runs on, as the model picker names them.
    /// `None` when they do not resolve (the send then fails on its own).
    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<claudette::factory::session_identity::AgentIdentity>;
    /// Pending interactive prompts on `chat_session_id`.
    async fn pending_requests(
        &self,
        chat_session_id: &str,
    ) -> Vec<super::subagent_prompts::SessionPendingPrompt>;
    /// Whether `request_id` is currently pending on `chat_session_id`.
    async fn has_pending_request(&self, chat_session_id: &str, request_id: &str) -> bool {
        self.pending_requests(chat_session_id)
            .await
            .iter()
            .any(|p| p.request_id == request_id)
    }
    /// Deliver the lead's answer or approval decision to a pending prompt on
    /// `chat_session_id`, returning how many pending prompts remain on it.
    async fn respond_to_request(
        &self,
        chat_session_id: &str,
        request_id: &str,
        reply: super::subagent_prompts::PromptReply,
    ) -> Result<usize, String>;

    /// One session's live state, or `None` when it has no agent entry.
    async fn session(&self, chat_session_id: &str) -> Option<SessionLiveness> {
        self.live_sessions().await.get(chat_session_id).copied()
    }
}

pub(crate) type Host = Arc<dyn FactoryHost>;

/// What [`FactoryHost::check_backend`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BackendCheck {
    Usable,
    /// A definite cause (D36): not configured, disabled, unknown model, no
    /// API key. A fallback may stand in.
    Unavailable(String),
    /// Anything else (model discovery, the database): the member fails with
    /// this error and the reviewing model is never switched silently.
    Error(String),
}

#[path = "backend_check.rs"]
mod backend_check;
pub(crate) use backend_check::classify_backend_error;

/// How long a stop waits for a send that is starting the agent. A send
/// returns once the turn starts; environment setup (direnv, nix) can take a
/// while, but not this long.
pub(crate) const SEND_WAIT_LIMIT: Duration = Duration::from_secs(120);

/// How long the wake waits for more items before messaging the lead.
pub(crate) const WAKE_DEBOUNCE: Duration = Duration::from_secs(3);

/// The orchestrator's in-memory state. See the module docs.
pub(crate) struct FactoryRuntime {
    /// Run ids between `plan_run` and their session going live.
    pub spawning: Mutex<HashSet<String>>,
    pub wake: super::wake::WakeSlots,
    pub wake_debounce: Duration,
    /// One lock per session with a factory run, held while a turn end is
    /// acted on, so two stream loops ending on one result act in turn.
    turn_ends: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// One lock per session the orchestrator sends into, held from the
    /// run's status check until the send returns, so a stop can wait out
    /// a send that is starting the agent.
    sends: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// One lock per workspace a fix round may restore, held from the look at
    /// the workspace until it is restored, so of two fix rounds on one
    /// archived workspace the second finds it restored.
    restores: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// How long a stop waits for a send before it goes ahead anyway.
    pub send_wait_limit: Mutex<Duration>,
    /// Which sessions may be in a factory, so ordinary sessions skip the
    /// factory hooks without a database read. Loaded when the app starts
    /// (`supervisor::start`); until then every session takes the DB path.
    pub membership: claudette::factory::membership::Membership,
    /// Supervisor ticks so far (the membership refresh runs every few).
    pub ticks: std::sync::atomic::AtomicU64,
    /// Stall detection's memory (`stall.rs`): the newest stream event per
    /// session, the runs last seen silent, and the live sessions as of the
    /// last supervisor tick.
    pub stall: super::stall::StallMemory,
    /// Whether the deterministic state machine automatically advances tasks
    /// between runs without waking the lead. `true` in production; tests of
    /// manual low-level primitives may disable it.
    pub auto_advance: bool,
    /// One lock per factory held while `state_machine::advance_with` runs.
    advancing: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl FactoryRuntime {
    pub fn new(wake_debounce: Duration) -> Self {
        Self {
            spawning: Mutex::new(HashSet::new()),
            wake: Default::default(),
            wake_debounce,
            turn_ends: Mutex::default(),
            sends: Mutex::default(),
            restores: Mutex::default(),
            send_wait_limit: Mutex::new(SEND_WAIT_LIMIT),
            membership: Default::default(),
            ticks: Default::default(),
            stall: Default::default(),
            auto_advance: true,
            advancing: Mutex::default(),
        }
    }

    #[cfg(test)]
    pub fn with_auto_advance(mut self, enabled: bool) -> Self {
        self.auto_advance = enabled;
        self
    }

    /// Per-factory lock serializing `state_machine::advance_with`.
    pub fn advance_lock(&self, factory_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.advancing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(factory_id.to_string())
            .or_default()
            .clone()
    }

    /// The send lock of a session, made on first use.
    pub fn send_lock(&self, chat_session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.sends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(chat_session_id.to_string())
            .or_default()
            .clone()
    }

    /// Return once no orchestrator send into the session is in flight, or
    /// after [`Self::send_wait_limit`] (a stuck send must not hold up the
    /// supervisor or a Stop for long; the stop then goes ahead as before).
    /// A session never sent into has no lock and does not wait.
    pub async fn wait_for_send(&self, chat_session_id: &str) {
        let lock = self
            .sends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(chat_session_id)
            .cloned();
        let Some(lock) = lock else { return };
        let limit = *self
            .send_wait_limit
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if tokio::time::timeout(limit, lock.lock()).await.is_err() {
            tracing::warn!(
                target: "claudette::factory",
                chat_session_id = %chat_session_id,
                "a send into this session is still starting; stopping without waiting"
            );
        }
    }

    /// The restore lock of a workspace, made on first use.
    pub fn restore_lock(&self, workspace_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.restores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(workspace_id.to_string())
            .or_default()
            .clone()
    }

    /// The turn-end lock of a session.
    pub fn turn_end_lock(&self, chat_session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turn_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(chat_session_id.to_string())
            .or_default()
            .clone()
    }

    /// The runs being spawned right now.
    pub fn spawning_snapshot(&self) -> HashSet<String> {
        self.spawning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

static RUNTIME: LazyLock<FactoryRuntime> = LazyLock::new(|| FactoryRuntime::new(WAKE_DEBOUNCE));

/// The app's [`FactoryRuntime`], for the hooks that must decide before they
/// build a host.
pub(crate) fn app_runtime() -> &'static FactoryRuntime {
    &RUNTIME
}

/// The app as a [`FactoryHost`].
pub(crate) struct TauriHost {
    app: AppHandle,
    db_path: PathBuf,
}

impl TauriHost {
    pub fn for_app(app: &AppHandle) -> Host {
        Arc::new(Self {
            app: app.clone(),
            db_path: app.state::<AppState>().db_path.clone(),
        })
    }
}

#[async_trait::async_trait]
impl FactoryHost for TauriHost {
    fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn runtime(&self) -> &FactoryRuntime {
        app_runtime()
    }

    async fn create_workspace(
        &self,
        repo_id: &str,
        name: &str,
        base_branch_override: Option<&str>,
        on_row_created: &OnRowCreated<'_>,
    ) -> Result<CreatedWorkspace, String> {
        let state = self.app.state::<AppState>();
        let flags = WORKER_WORKSPACE;
        let out = crate::commands::workspace::create_workspace_inner(
            repo_id,
            name,
            flags.skip_setup,
            flags.preserve_supplied_name,
            None,
            base_branch_override,
            None,
            super::notifications::should_suppress_worker_workspace_sound(&self.db_path),
            Some(on_row_created),
            &self.app,
            &state,
        )
        .await?;
        if let Some(setup) = out.setup_result.as_ref()
            && !setup.success
        {
            tracing::warn!(
                target: "claudette::factory",
                workspace_id = %out.workspace.id,
                "setup script failed for a factory worker workspace; continuing"
            );
        }
        Ok(CreatedWorkspace {
            workspace_id: out.workspace.id.clone(),
            default_session_id: out.default_session_id,
            worktree_path: out.workspace.worktree_path.clone().unwrap_or_default(),
            branch_name: out.workspace.branch_name.clone(),
        })
    }

    async fn restore_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<RestoredWorkspace, RestoreError> {
        let state = self.app.state::<AppState>();
        let worktree_base = state.worktree_base_dir.read().await.clone();
        // The hooks rebuild the tray and tell the sidebar, as the owner's
        // Restore does.
        let hooks = crate::ops_hooks::TauriHooks::new(self.app.clone());
        claudette::factory::worker_restore::restore_archived(
            &self.db_path,
            hooks.as_ref(),
            &worktree_base,
            workspace_id,
        )
        .await
    }

    async fn create_session(&self, workspace_id: &str, name: &str) -> Result<String, String> {
        let db = Database::open(&self.db_path).map_err(|e| e.to_string())?;
        let session = db
            .create_chat_session(workspace_id)
            .map_err(|e| e.to_string())?;
        db.rename_chat_session(&session.id, name)
            .map_err(|e| e.to_string())?;
        if let Ok(Some(session)) = db.get_chat_session(&session.id) {
            let _ = self.app.emit("chat-session-created", &session);
        }
        Ok(session.id)
    }

    // D21: the scheduler's dispatch path, which persists the user row and
    // mirrors it into the live store.
    async fn send_prompt(
        &self,
        chat_session_id: &str,
        prompt: &str,
        spec: &SendSpec,
    ) -> Result<(), String> {
        crate::commands::scheduling::dispatch_prompt_with(
            self.app.clone(),
            chat_session_id.to_string(),
            prompt.to_string(),
            dispatch_options(spec),
        )
        .await
    }

    async fn stop_agent(&self, chat_session_id: &str) -> Result<(), String> {
        // The orchestrator's own stop: never the owner's Stop.
        super::orchestrator::not_the_owner(crate::commands::chat::lifecycle::stop_agent(
            chat_session_id.to_string(),
            self.app.clone(),
            self.app.state::<AppState>(),
        ))
        .await
    }

    async fn archive_session(&self, chat_session_id: &str) -> Result<(), String> {
        crate::commands::chat::session::archive_chat_session(
            self.app.clone(),
            chat_session_id.to_string(),
            Some(false),
            self.app.state::<AppState>(),
        )
        .await
        .map(|_| ())
    }

    async fn live_sessions(&self) -> HashMap<String, SessionLiveness> {
        let state = self.app.state::<AppState>();
        let agents = state.agents.read().await;
        agents
            .iter()
            .map(|(id, s)| {
                (
                    id.clone(),
                    SessionLiveness::of(LivenessInput {
                        active_pid: s.active_pid,
                        needs_attention: s.needs_attention,
                        running_background_tasks: s.running_background_tasks.len(),
                        background_wake_active: s.background_wake_active,
                        steer_capable: s
                            .persistent_session
                            .as_ref()
                            .is_some_and(|p| p.capabilities().steer_turn),
                    }),
                )
            })
            .collect()
    }

    fn skills(&self, repo_path: &Path) -> Vec<SlashCommand> {
        claudette::slash_commands::discover_slash_commands(Some(repo_path))
    }

    fn emit_factory_updated(&self, factory_id: &str) {
        // The same emit path as T6a's management commands.
        super::manage::emit_updated(&self.app, factory_id);
    }

    fn notify_owner_action(&self, factory_id: &str, action_title: &str, is_approval: bool) {
        super::notifications::notify_owner_action(&self.app, factory_id, action_title, is_approval);
    }

    fn notify_prompt_escalated(&self, workspace_id: &str, kind: &str) {
        super::notifications::notify_prompt_escalated(&self.app, workspace_id, kind);
    }

    async fn steer_prompt(&self, chat_session_id: &str, prompt: &str) -> Result<(), String> {
        // Not the owner's message: it must not release a hold on the
        // lead's wakes.
        let message_id = uuid::Uuid::new_v4().to_string();
        super::orchestrator::not_the_owner(crate::commands::chat::send::steer_queued_chat_message(
            chat_session_id.to_string(),
            Some(message_id.clone()),
            prompt.to_string(),
            None,
            None,
            self.app.state::<AppState>(),
        ))
        .await?;
        // The row is persisted under `message_id`; mirror it into the live
        // store as `dispatch_prompt_with` does, so an open chat shows it.
        if let Ok(db) = Database::open(&self.db_path)
            && let Ok(Some(session)) = db.get_chat_session(chat_session_id)
        {
            let message = claudette::model::ChatMessage {
                id: message_id,
                workspace_id: session.workspace_id,
                chat_session_id: chat_session_id.to_string(),
                role: claudette::model::ChatRole::User,
                content: prompt.to_string(),
                cost_usd: None,
                duration_ms: None,
                created_at: crate::commands::chat::now_iso(),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
                author: None,
            };
            let _ = self.app.emit("chat-message", &message);
        }
        Ok(())
    }

    async fn check_backend(&self, agent: &claudette::model::RecipeAgent) -> BackendCheck {
        // The same resolution `send_chat_message` does first, without a send.
        let db = match Database::open(&self.db_path) {
            Ok(db) => db,
            Err(e) => return BackendCheck::Error(e.to_string()),
        };
        let resolved = crate::commands::agent_backends::resolve_backend_request_defaults(
            &db,
            agent.backend_id.as_deref(),
            agent.model.as_deref(),
        );
        let (backend_id, model) = match resolved {
            Ok(v) => v,
            Err(e) => return classify_backend_error(&e),
        };
        let named_kind = agent
            .backend_id
            .as_deref()
            .and_then(|id| crate::commands::agent_backends::backend_kind_for_id(&db, id));
        drop(db);
        let state = self.app.state::<AppState>();
        match crate::commands::agent_backends::resolve_backend_runtime(
            &state,
            backend_id.as_deref(),
            model.as_deref(),
        )
        .await
        {
            Ok(runtime) => {
                backend_check::check_resolved(agent.backend_id.as_deref(), named_kind, &runtime)
            }
            Err(e) => classify_backend_error(&e),
        }
    }

    fn lacks_slash_commands(&self, agent: &claudette::model::RecipeAgent) -> bool {
        Database::open(&self.db_path).is_ok_and(|db| {
            crate::commands::agent_backends::lacks_slash_commands(
                &db,
                agent.backend_id.as_deref(),
                agent.model.as_deref(),
            )
        })
    }

    fn command_text(&self, repo_path: &Path, name: &str) -> Option<String> {
        claudette::factory::command_prompts::read_command_text(Some(repo_path), name)
    }

    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<claudette::factory::session_identity::AgentIdentity> {
        let db = Database::open(&self.db_path).ok()?;
        crate::commands::agent_backends::agent_identity(&db, backend_id, model).ok()
    }

    async fn pending_requests(
        &self,
        chat_session_id: &str,
    ) -> Vec<super::subagent_prompts::SessionPendingPrompt> {
        super::subagent_prompts::tauri_pending_requests(&self.app, chat_session_id).await
    }

    async fn has_pending_request(&self, chat_session_id: &str, request_id: &str) -> bool {
        let state = self.app.state::<AppState>();
        let agents = state.agents.read().await;
        agents
            .get(chat_session_id)
            .is_some_and(|s| s.pending_permissions.contains_key(request_id))
    }

    async fn respond_to_request(
        &self,
        chat_session_id: &str,
        request_id: &str,
        reply: super::subagent_prompts::PromptReply,
    ) -> Result<usize, String> {
        super::subagent_prompts::tauri_respond_to_request(
            &self.app,
            chat_session_id,
            request_id,
            reply,
        )
        .await
    }
}

#[cfg(test)]
#[path = "fake_host.rs"]
pub(crate) mod fake;

#[cfg(test)]
mod tests {
    use super::*;

    /// The parameter names of `fn_name` in `source`, in order.
    fn params(source: &str, fn_name: &str) -> Vec<String> {
        let start = source.find(fn_name).unwrap_or_else(|| panic!("{fn_name}"));
        let open = start + source[start..].find('(').unwrap();
        let close = open + source[open..].find(") ->").unwrap();
        // Split on commas outside `<...>` and `(...)`.
        let mut parts = Vec::new();
        let (mut depth, mut current) = (0i32, String::new());
        let code: String = source[open + 1..close]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for c in code.chars() {
            match c {
                '<' | '(' => depth += 1,
                '>' | ')' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(std::mem::take(&mut current));
                    continue;
                }
                _ => {}
            }
            current.push(c);
        }
        parts.push(current);
        parts
            .iter()
            .filter_map(|p| {
                // Drop comment lines; the name is before the first `:`.
                let code: String = p
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let name = code
                    .split(':')
                    .next()?
                    .trim()
                    .trim_start_matches("mut ")
                    .trim();
                (!name.is_empty()).then(|| name.to_string())
            })
            .collect()
    }

    /// The `a.<field>` / `flags.<field>` names a call passes, in order.
    fn passed(source: &str, call: &str, prefix: &str) -> Vec<String> {
        let start = source.find(call).unwrap_or_else(|| panic!("{call}"));
        let body = &source[start..start + source[start..].find(".await").unwrap()];
        body.split(prefix)
            .skip(1)
            .map(|s| {
                s.chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect()
            })
            .collect()
    }

    #[test]
    fn dispatch_options_carry_the_level_backend_model_and_effort_and_nothing_else() {
        let spec = SendSpec {
            permission: "review".into(),
            backend_id: Some("codex".into()),
            model: Some("m".into()),
            effort: Some("high".into()),
            quiet_completion: false,
            plan_mode: None,
        };
        let o = dispatch_options(&spec);
        assert_eq!(o.permission_level.as_deref(), Some("review"));
        assert_eq!(o.backend_id.as_deref(), Some("codex"));
        assert_eq!(o.model.as_deref(), Some("m"));
        assert_eq!(o.effort.as_deref(), Some("high"));
        assert_eq!(o.plan_mode, None);
        assert!(o.scheduled_task_id.is_none() && o.announce_session.is_none());
        assert!(!o.quiet_completion);

        let quiet_spec = SendSpec {
            quiet_completion: true,
            plan_mode: Some(true),
            ..spec
        };
        let quiet_opts = dispatch_options(&quiet_spec);
        assert!(quiet_opts.quiet_completion);
        assert_eq!(quiet_opts.plan_mode, Some(true));
    }

    #[test]
    fn the_dispatch_path_passes_each_option_to_the_parameter_of_its_name() {
        // `dispatch_prompt_with` (T6a's) destructures the options into locals
        // named like `send_chat_message`'s parameters; check its call puts
        // each where the signature expects it.
        let send = include_str!("../chat/send.rs");
        let want = params(send, "pub async fn send_chat_message(");
        let scheduling = include_str!("../scheduling.rs");
        let body = &scheduling[scheduling
            .find("pub(crate) async fn dispatch_prompt_with(")
            .unwrap()..];
        let call = &body[body.find("send_chat_message(").unwrap() + "send_chat_message(".len()..];
        let call = &call[..call.find(".await").unwrap()];
        let args: Vec<String> = call
            .split(',')
            .map(|a| a.trim().trim_end_matches(')').trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        for name in [
            "permission_level",
            "model",
            "plan_mode",
            "effort",
            "backend_id",
        ] {
            let at = want.iter().position(|p| p == name).unwrap();
            assert_eq!(args[at], name, "argument {at}");
        }
    }

    #[test]
    fn worker_workspaces_run_setup_and_keep_their_name() {
        assert_eq!(
            WORKER_WORKSPACE,
            WorkspaceCreateFlags {
                skip_setup: false,
                preserve_supplied_name: true,
            }
        );
        let ws = include_str!("../workspace.rs");
        let want = params(ws, "pub(crate) async fn create_workspace_inner(");
        assert_eq!(&want[2..4], ["skip_setup", "preserve_supplied_name"]);
        let host = include_str!("host.rs");
        let got = passed(
            host,
            "crate::commands::workspace::create_workspace_inner(",
            "flags.",
        );
        assert_eq!(got, ["skip_setup", "preserve_supplied_name"]);
    }

    #[test]
    fn liveness_maps_each_agent_field() {
        let idle = SessionLiveness::of(LivenessInput::default());
        assert_eq!(idle, SessionLiveness::default());
        assert!(idle.idle() && idle.accepts_wake());
        let busy = SessionLiveness::of(LivenessInput {
            active_pid: Some(7),
            ..Default::default()
        });
        assert!(busy.busy && !busy.needs_attention && !busy.background);
        let asking = SessionLiveness::of(LivenessInput {
            needs_attention: true,
            ..Default::default()
        });
        assert!(asking.needs_attention && !asking.busy && !asking.background);
        for input in [
            LivenessInput {
                running_background_tasks: 1,
                ..Default::default()
            },
            LivenessInput {
                background_wake_active: true,
                ..Default::default()
            },
        ] {
            let bg = SessionLiveness::of(input);
            assert!(bg.background && !bg.busy && !bg.needs_attention);
            assert!(!bg.idle(), "no reminder while background work runs");
            assert!(bg.accepts_wake(), "the lead is still woken");
        }
        assert!(!busy.accepts_wake() && !asking.accepts_wake());
    }
}
