//! The seams the run orchestrator drives the app through: create a
//! workspace, create a session, send a prompt, stop an agent, see which
//! sessions are live, and announce a change. [`super::egui_host::EguiHost`] is the real app;
//! tests use the fake in `fake_host.rs`, so orchestration runs without
//! agents or worktrees.
//!
//! [`FactoryRuntime`] is the orchestrator's in-memory state: the runs being
//! spawned (which reconcile must leave alone) and the per-factory wake
//! slots. It is process-global and not persisted; everything that must
//! survive a restart lives in the factory event log.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use claudette::slash_commands::SlashCommand;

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

/// A host operation's future: the trait is used as `dyn`, so its async
/// methods return boxed futures.
pub(crate) type HostFuture<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Told a new workspace's id once its row exists, before the UI hears of it
/// and before setup runs.
pub(crate) type OnRowCreated<'a> = dyn Fn(&str) + Send + Sync + 'a;

pub(crate) trait FactoryHost: Send + Sync + 'static {
    fn db_path(&self) -> &Path;
    fn runtime(&self) -> &FactoryRuntime;
    /// Create a workspace with a preserved name and run the repository's
    /// setup script, returning once it is ready. When `base_branch_override`
    /// is `Some`, cuts the branch from that ref (e.g. a factory's integration branch).
    /// `on_row_created` gets the workspace id once its row exists, before
    /// the UI hears of it and before setup runs.
    fn create_workspace<'a>(
        &'a self,
        repo_id: &'a str,
        name: &'a str,
        base_branch_override: Option<&'a str>,
        on_row_created: &'a OnRowCreated<'a>,
    ) -> HostFuture<'a, Result<CreatedWorkspace, String>>;
    /// Restore an archived workspace (`worker_restore::restore_archived`):
    /// the same row, a worktree on its own branch. The setup script is not
    /// run. The error says what is missing.
    fn restore_workspace<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> HostFuture<'a, Result<RestoredWorkspace, RestoreError>>;
    /// Create a fresh chat session tab named `name`.
    fn create_session<'a>(
        &'a self,
        workspace_id: &'a str,
        name: &'a str,
    ) -> HostFuture<'a, Result<String, String>>;
    /// The head commit of `worktree` and its merge base with `base_branch`,
    /// each `None` when git cannot tell.
    fn branch_shas<'a>(
        &'a self,
        worktree: &'a str,
        base_branch: &'a str,
    ) -> HostFuture<'a, (Option<String>, Option<String>)> {
        Box::pin(claudette::factory::review_rounds::resolve::branch_shas(
            worktree,
            base_branch,
        ))
    }
    /// Send `prompt` as a user turn. Returns once the turn has started.
    fn send_prompt<'a>(
        &'a self,
        chat_session_id: &'a str,
        prompt: &'a str,
        spec: &'a SendSpec,
    ) -> HostFuture<'a, Result<(), String>>;
    /// Stop the session's agent through the ordinary Stop path.
    fn stop_agent<'a>(&'a self, chat_session_id: &'a str) -> HostFuture<'a, Result<(), String>>;
    /// Archive a session tab (reversible), without opening a replacement.
    fn archive_session<'a>(
        &'a self,
        chat_session_id: &'a str,
    ) -> HostFuture<'a, Result<(), String>>;
    /// Every session with a live agent entry.
    fn live_sessions<'a>(&'a self) -> HostFuture<'a, HashMap<String, SessionLiveness>>;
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
    fn steer_prompt<'a>(
        &'a self,
        chat_session_id: &'a str,
        prompt: &'a str,
    ) -> HostFuture<'a, Result<(), String>>;
    /// Whether `agent`'s backend can run a turn. Sign-in and quota are only
    /// found out by sending.
    fn check_backend<'a>(
        &'a self,
        agent: &'a claudette::model::RecipeAgent,
    ) -> HostFuture<'a, BackendCheck>;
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
    fn pending_requests<'a>(
        &'a self,
        chat_session_id: &'a str,
    ) -> HostFuture<'a, Vec<super::subagent_prompts::SessionPendingPrompt>>;
    /// Whether `request_id` is currently pending on `chat_session_id`.
    fn has_pending_request<'a>(
        &'a self,
        chat_session_id: &'a str,
        request_id: &'a str,
    ) -> HostFuture<'a, bool> {
        Box::pin(async move {
            self.pending_requests(chat_session_id)
                .await
                .iter()
                .any(|p| p.request_id == request_id)
        })
    }
    /// Deliver the lead's answer or approval decision to a pending prompt on
    /// `chat_session_id`, returning how many pending prompts remain on it.
    fn respond_to_request<'a>(
        &'a self,
        chat_session_id: &'a str,
        request_id: &'a str,
        reply: super::subagent_prompts::PromptReply,
    ) -> HostFuture<'a, Result<usize, String>>;

    /// One session's live state, or `None` when it has no agent entry.
    fn session<'a>(&'a self, chat_session_id: &'a str) -> HostFuture<'a, Option<SessionLiveness>> {
        Box::pin(async move { self.live_sessions().await.get(chat_session_id).copied() })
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
pub(crate) use backend_check::{check_resolved, classify_backend_error};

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

pub(crate) use super::egui_host::EguiHost;

#[cfg(test)]
#[path = "fake_host.rs"]
pub(crate) mod fake;
