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
use claudette::factory::workspace_hold::WorkspaceHold;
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

pub(crate) use claudette::agent_host::{
    AgentHost, BackendCheck, SendSpec, SessionLiveness, SessionLocks,
};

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
        never_wakes: spec.never_wakes,
        message_id: None,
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

/// What a factory needs besides the sessions themselves ([`AgentHost`]):
/// worker workspaces, the board's updates, the owner's notifications and the
/// orchestrator's in-memory state.
// `async_trait` marks the boxed futures `#[must_use]` again.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub(crate) trait FactoryHost: AgentHost {
    fn runtime(&self) -> &FactoryRuntime;
    /// Create a workspace with a preserved name and run the repository's
    /// setup script, returning once it is ready. When `base_branch_override`
    /// is `Some`, cuts the branch from that ref (e.g. a factory's integration branch).
    /// `on_row_created` gets the workspace id once its row exists, before
    /// the UI hears of it and before setup runs. Created in the repository
    /// `hold` holds; keep the hold until a run names the workspace's chat.
    async fn create_workspace(
        &self,
        hold: &WorkspaceHold,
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
    /// Emit `factory-updated { factory_id }`.
    fn emit_factory_updated(&self, factory_id: &str);
    /// Notify the owner about a high-signal factory owner action. No-op in tests.
    fn notify_owner_action(&self, _factory_id: &str, _action_title: &str, _is_approval: bool) {}
    /// Notify the owner that a member's prompt escalated to them
    /// (`prompt_escalation`), through the attention notification a session
    /// prompt fires, whatever `factory_subagent_notifications` says.
    /// `kind` is the prompt's kind (`question`, `plan`, `approval`).
    fn notify_prompt_escalated(&self, _workspace_id: &str, _kind: &str) {}
    /// [`AgentHost::check_agent`] for a recipe's agent.
    async fn check_backend(&self, agent: &claudette::model::RecipeAgent) -> BackendCheck;
    /// Whether `agent` (its backend and model, the app's default when
    /// unset) resolves to a harness that cannot run slash commands.
    fn lacks_slash_commands(&self, agent: &claudette::model::RecipeAgent) -> bool;
    /// The backend and model a send with `backend_id` and `model` (either
    /// unset for the app's default) runs on, as the model picker names them.
    /// `None` when they do not resolve (the send then fails on its own).
    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<claudette::factory::session_identity::AgentIdentity>;
    /// The chat session the user currently has focused in the frontend, if
    /// known. Used so auto-archiving resolved review-round tabs never closes
    /// a tab the user is actively viewing.
    fn focused_session_id(&self) -> Option<String> {
        None
    }
}

pub(crate) type Host = Arc<dyn FactoryHost>;

#[path = "backend_check.rs"]
mod backend_check;
pub(crate) use backend_check::classify_backend_error;

/// How long the wake waits for more items before messaging the lead.
pub(crate) const WAKE_DEBOUNCE: Duration = Duration::from_secs(3);

/// The orchestrator's in-memory state. See the module docs.
pub(crate) struct FactoryRuntime {
    /// Run ids between `plan_run` and their session going live.
    pub spawning: Mutex<HashSet<String>>,
    pub wake: super::wake::WakeSlots,
    pub wake_debounce: Duration,
    /// The send and turn-end locks of every session a factory drives.
    sessions: SessionLocks,
    /// One lock per workspace a fix round may restore, held from the look at
    /// the workspace until it is restored, so of two fix rounds on one
    /// archived workspace the second finds it restored.
    restores: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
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
    /// Whether the loop that tries prompts waiting for a bot again runs
    /// (`waiting_sends.rs`), and how long it pauses.
    pub retrying: std::sync::atomic::AtomicBool,
    pub busy_retry: Mutex<Duration>,
    /// Whether the prompts that an earlier app process left claimed are dealt
    /// with. This process claims none before that.
    pub recovered: Mutex<bool>,
    /// How sends of such prompts ended, while the database would not take it.
    pub unwritten: Mutex<Vec<super::waiting_sends::Ended>>,
    /// Held from the choice of a reviewer's fallback agent until its run has
    /// it, so that two reviewers never take the same one.
    pub falling_back: tokio::sync::Mutex<()>,
    /// Settled review / merge-review run ids whose idle persistent agent
    /// process has already been released once, so a later manual follow-up
    /// turn in the same tab keeps its warm process.
    pub released_review_runs: Mutex<HashSet<String>>,
    /// Chat session ids from resolved review rounds that were still finishing
    /// their turn when the round resolved; archived as soon as that turn ends.
    pub deferred_round_archives: Mutex<HashSet<String>>,
}

impl FactoryRuntime {
    pub fn new(wake_debounce: Duration) -> Self {
        Self {
            spawning: Mutex::new(HashSet::new()),
            wake: Default::default(),
            wake_debounce,
            sessions: SessionLocks::default(),
            restores: Mutex::default(),
            membership: Default::default(),
            ticks: Default::default(),
            stall: Default::default(),
            auto_advance: true,
            advancing: Mutex::default(),
            retrying: Default::default(),
            busy_retry: Mutex::new(super::waiting_sends::BUSY_RETRY),
            recovered: Mutex::default(),
            unwritten: Mutex::default(),
            falling_back: Default::default(),
            released_review_runs: Mutex::default(),
            deferred_round_archives: Mutex::default(),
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

    /// The restore lock of a workspace, made on first use.
    pub fn restore_lock(&self, workspace_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.restores
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(workspace_id.to_string())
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

/// `send_lock`, `turn_end_lock`, `wait_for_send` and `send_wait_limit` are
/// the session locks' own.
impl std::ops::Deref for FactoryRuntime {
    type Target = SessionLocks;

    fn deref(&self) -> &SessionLocks {
        &self.sessions
    }
}

static RUNTIME: LazyLock<FactoryRuntime> = LazyLock::new(|| FactoryRuntime::new(WAKE_DEBOUNCE));

/// The app's [`FactoryRuntime`], for the hooks that must decide before they
/// build a host.
pub(crate) fn app_runtime() -> &'static FactoryRuntime {
    &RUNTIME
}

/// The app as an [`AgentHost`] and a [`FactoryHost`].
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
impl AgentHost for TauriHost {
    fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn session_locks(&self) -> &SessionLocks {
        &app_runtime().sessions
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

    async fn release_idle_session(&self, chat_session_id: &str) -> Result<(), String> {
        crate::commands::chat::session::release_idle_session(&self.app, chat_session_id)
            .await
            .map(|_| ())
    }

    async fn stop_background(&self, chat_session_id: &str) -> Result<(), String> {
        crate::commands::chat::background_stop::stop_background(&self.app, chat_session_id).await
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
        crate::commands::workflow::turn::live_sessions(&self.app.state::<AppState>()).await
    }

    fn skills(&self, repo_path: &Path) -> Vec<SlashCommand> {
        claudette::slash_commands::discover_slash_commands(Some(repo_path))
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

    fn command_text(&self, repo_path: &Path, name: &str) -> Option<String> {
        claudette::factory::command_prompts::read_command_text(Some(repo_path), name)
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

    async fn check_agent(&self, backend_id: Option<&str>, model: Option<&str>) -> BackendCheck {
        self.check_backend(&claudette::model::RecipeAgent {
            backend_id: backend_id.map(str::to_string),
            model: model.map(str::to_string),
            ..Default::default()
        })
        .await
    }
}

#[async_trait::async_trait]
impl FactoryHost for TauriHost {
    fn runtime(&self) -> &FactoryRuntime {
        app_runtime()
    }

    async fn create_workspace(
        &self,
        hold: &WorkspaceHold,
        name: &str,
        base_branch_override: Option<&str>,
        on_row_created: &OnRowCreated<'_>,
    ) -> Result<CreatedWorkspace, String> {
        let state = self.app.state::<AppState>();
        let flags = WORKER_WORKSPACE;
        let out = crate::commands::workspace::create_workspace_inner(
            hold.repository_id(),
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

    fn focused_session_id(&self) -> Option<String> {
        self.app
            .state::<AppState>()
            .selected_chat_session_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<claudette::factory::session_identity::AgentIdentity> {
        let db = Database::open(&self.db_path).ok()?;
        crate::commands::agent_backends::agent_identity(&db, backend_id, model).ok()
    }
}

#[cfg(test)]
#[path = "fake_host.rs"]
pub(crate) mod fake;

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent_host::LivenessInput;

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
            never_wakes: false,
        };
        let o = dispatch_options(&spec);
        assert_eq!(o.permission_level.as_deref(), Some("review"));
        assert_eq!(o.backend_id.as_deref(), Some("codex"));
        assert_eq!(o.model.as_deref(), Some("m"));
        assert_eq!(o.effort.as_deref(), Some("high"));
        assert_eq!(o.plan_mode, None);
        assert!(o.scheduled_task_id.is_none() && o.announce_session.is_none());
        assert!(!o.quiet_completion && !o.never_wakes);

        let quiet_spec = SendSpec {
            quiet_completion: true,
            plan_mode: Some(true),
            never_wakes: true,
            ..spec
        };
        let quiet_opts = dispatch_options(&quiet_spec);
        assert!(quiet_opts.quiet_completion && quiet_opts.never_wakes);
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
        let at = want.iter().position(|p| p == "never_wakes").unwrap();
        assert!(args[at].starts_with("never_wakes."), "{}", args[at]);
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

    /// A Stop waits on the factory runtime's locks, so a caller that only
    /// knows [`AgentHost`] must send under the same ones.
    #[test]
    fn a_general_caller_shares_the_factory_runtimes_session_locks() {
        let host = fake::FakeHost::new(Path::new("/no/such/claudette.db")).host();
        let general: Arc<dyn AgentHost> = host.clone();
        assert!(Arc::ptr_eq(
            &general.session_locks().send_lock("s"),
            &host.runtime().send_lock("s")
        ));
        assert!(Arc::ptr_eq(
            &general.session_locks().turn_end_lock("s"),
            &host.runtime().turn_end_lock("s")
        ));
        // The app's host needs a running app, so read that it does the same.
        let source = include_str!("host.rs");
        let app = &source[source.find("impl AgentHost for TauriHost {").unwrap()..];
        let locks = &app[app.find("fn session_locks").unwrap()..];
        let locks = &locks[..locks.find("    }").unwrap()];
        assert!(locks.contains("&app_runtime().sessions"));
    }
}
