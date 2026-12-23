//! Both orchestrator seams over the running egui shell.
//!
//! [`EguiHost`] is `host::FactoryHost` (runs, sessions, sends, liveness,
//! prompts); `manage::AppManager` is `manage::FactoryHost` and calls the
//! helpers here. Workspaces go through `claudette::ops::workspace` with the
//! shell's `EguiHooks`, sends through `backend::turn` (as the scheduler's
//! fires do), and every change reaches the UI as a backend event.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use claudette::agent_backend::AgentBackendKind;
use claudette::db::Database;
use claudette::factory::session_identity::AgentIdentity;
use claudette::model::{ChatSession, RecipeAgent, Workspace};
use claudette::ops::workspace as ops_workspace;
use claudette::ops::{NotificationEvent, OpsHooks, WorkspaceChangeKind};
use claudette::slash_commands::SlashCommand;

use super::host::{
    BackendCheck, CreatedWorkspace, FactoryHost, FactoryRuntime, Host, HostFuture, OnRowCreated,
    RestoreError, RestoredWorkspace, SendSpec, SessionLiveness, app_runtime,
    classify_backend_error,
};
use super::subagent_prompts::{PromptReply, SessionPendingPrompt};
use crate::backend::agent_runtime::{self as rt, Reply};
use crate::backend::factory::FactoryUpdate;
use crate::backend::lifecycle::EguiHooks;
use crate::backend::scheduler::SchedUpdate;
use crate::backend::turn::{SendExtras, TurnOptions};
use crate::backend::{Event, Worker};

/// The running shell as the run orchestrator's host.
pub(crate) struct EguiHost {
    w: Worker,
}

impl EguiHost {
    pub fn for_app(w: &Worker) -> Host {
        Arc::new(Self { w: w.clone() })
    }
}

// ----------------------------------------------------------------- events

/// `factory-updated`: re-read whatever shows the factory.
pub(crate) fn emit_updated(w: &Worker, factory_id: &str) {
    w.emitter
        .emit(Event::Factory(Box::new(FactoryUpdate::Changed {
            factory_id: factory_id.to_string(),
        })));
}

/// A proposal was stored or answered: the chat redraws its card.
pub(crate) fn proposal_changed(
    w: &Worker,
    p: &claudette::model::factory_proposal::FactoryProposal,
) {
    w.emitter
        .emit(Event::Factory(Box::new(FactoryUpdate::ProposalChanged(
            Box::new(p.clone()),
        ))));
}

fn workspace_added(w: &Worker, ws: &Workspace, session_id: &str) {
    w.emitter
        .emit(Event::Scheduler(Box::new(SchedUpdate::WorkspaceAdded {
            workspace: Box::new(ws.clone()),
            default_session_id: session_id.to_string(),
        })));
}

fn session_added(w: &Worker, session: ChatSession) {
    w.emitter
        .emit(Event::Scheduler(Box::new(SchedUpdate::SessionAdded(
            Box::new(session),
        ))));
}

/// `OpsHooks` that pass workspace changes on and drop the session-start
/// sound (`should_suppress_worker_workspace_sound`).
struct QuietHooks(EguiHooks);

impl OpsHooks for QuietHooks {
    fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
        self.0.workspace_changed(workspace_id, kind);
    }
    fn notification(&self, _event: NotificationEvent) {}
}

// ------------------------------------------------------------- workspaces

/// A workspace the factory created, ready to run in.
pub(crate) struct NewWorkspace {
    pub workspace: Workspace,
    pub session_id: String,
    pub setup_failed: bool,
}

/// `create_workspace_inner` for the factory: the supplied name kept, the
/// branch cut from `base_branch_override` (or named `branch_name_override`),
/// and the repository's setup script run (the desktop app runs it for
/// backend-created workspaces). `quiet` drops the session-start sound.
/// `on_row_created` links the row to whatever owns it (a factory task)
/// before the UI first shows it.
pub(crate) async fn create_ws(
    w: &Worker,
    repo_id: &str,
    name: &str,
    base_branch_override: Option<String>,
    branch_name_override: Option<String>,
    quiet: bool,
    on_row_created: Option<&OnRowCreated<'_>>,
) -> Result<NewWorkspace, String> {
    let path = w.db_path.clone();
    let handle = tokio::runtime::Handle::current();
    let emitter = w.emitter.clone();
    let (repo_id, name) = (repo_id.to_string(), name.to_string());
    let setup_base = base_branch_override.clone();
    let (out, repo) = crate::backend::blocking(move || {
        handle.block_on(async move {
            let mut db = Database::open(&path).map_err(|e| e.to_string())?;
            let (mode, custom) = ops_workspace::read_branch_prefix_settings(&db);
            let prefix = ops_workspace::resolve_branch_prefix(&mode, &custom).await;
            let base = crate::backend::data::worktree_base(&db);
            let repo = db.get_repository(&repo_id).map_err(|e| e.to_string())?;
            let inputs = repo
                .as_ref()
                .and_then(crate::backend::scheduler::default_repository_inputs);
            let params = ops_workspace::CreateParams {
                repo_id: &repo_id,
                name: &name,
                branch_prefix: &prefix,
                input_values: inputs.as_ref(),
                base_branch_override: base_branch_override.as_deref(),
                branch_name_override: branch_name_override.as_deref(),
                // Cut from the repository's own branches, never from a fork.
                code_trust: claudette::model::CodeTrust::Trusted,
            };
            let out = if quiet {
                let hooks = QuietHooks(EguiHooks::emitting(emitter));
                ops_workspace::create(&mut db, &hooks, &base, params).await
            } else {
                let hooks = EguiHooks::emitting(emitter);
                ops_workspace::create(&mut db, &hooks, &base, params).await
            }
            .map_err(|e| e.to_string())?;
            Ok::<_, String>((out, repo))
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    if let Some(on_row_created) = on_row_created {
        on_row_created(&out.workspace.id);
    }
    use crate::backend::setup::{Policy, after_create, env_waits};
    let waits = match &repo {
        Some(repo) => Some(env_waits(&out.workspace, repo, Policy::Factory).await),
        None => None,
    };
    workspace_added(w, &out.workspace, &out.default_session_id);
    let mut setup_failed = false;
    if let Some((mut repo, waits)) = repo.zip(waits) {
        if let Some(base) = setup_base {
            repo.base_branch = Some(base);
        }
        let setup = after_create(
            w,
            &out.workspace,
            &out.default_session_id,
            &repo,
            Policy::Factory,
            waits,
        )
        .await;
        if let Some(res) = setup
            && !res.success
        {
            setup_failed = true;
            tracing::warn!(
                target: "claudette::factory",
                workspace_id = %out.workspace.id,
                "setup script failed for a factory workspace; continuing"
            );
        }
    }
    Ok(NewWorkspace {
        workspace: out.workspace,
        session_id: out.default_session_id,
        setup_failed,
    })
}

/// Stop a workspace's agents and delete it (a failed factory creation's
/// lead workspace).
pub(crate) async fn discard_ws(w: &Worker, workspace_id: &str) {
    let cmd = crate::backend::lifecycle::LifecycleCmd::Delete {
        workspace_id: workspace_id.to_string(),
    };
    crate::backend::lifecycle::dispatch(w, cmd).await;
}

/// Archive a worker workspace unattended (`worker_archive_args`): agents
/// stopped, the archive script only when the repository auto-runs it, the
/// branch always kept.
pub(crate) async fn archive_worker(w: &Worker, workspace_id: &str) -> Result<(), String> {
    let id = workspace_id.to_string();
    let args = crate::backend::with_db(w, move |db| {
        let repo_id = db
            .workspace_repository_id(&id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Workspace not found".to_string())?;
        let repo = db.get_repository(&repo_id).map_err(|e| e.to_string())?;
        Ok(super::manage::worker_archive_args(repo.as_ref()))
    })
    .await?;
    crate::backend::lifecycle::archive_for_ipc(
        w,
        workspace_id.into(),
        args.delete_branch_override,
        args.skip_archive_script,
    )
    .await
    .map(drop)
}

static CREATING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// The repository's workspace-creation slot (`try_begin_workspace_create`).
pub(crate) fn try_begin_create(repository_id: &str) -> bool {
    CREATING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(repository_id.to_string())
}

pub(crate) fn end_create(repository_id: &str) {
    CREATING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(repository_id);
}

// ------------------------------------------------------------------ sends

/// The composer options a factory send runs with: the session's saved
/// options (or the app's new-chat defaults), with the run's level, plan
/// mode and, when it names one, its backend / model / effort.
pub(crate) fn turn_options(
    settings: &HashMap<String, String>,
    chat_session_id: &str,
    spec: &SendSpec,
) -> TurnOptions {
    let mut o = TurnOptions::from_settings(settings, chat_session_id);
    if spec.backend_id.is_some() || spec.model.is_some() {
        o.backend_id = spec.backend_id.clone();
        o.model = spec.model.clone();
    }
    if spec.effort.is_some() {
        o.effort = spec.effort.clone();
    }
    o.permission_level = spec.permission.clone();
    o.plan_mode = spec.plan_mode.unwrap_or(false);
    o
}

/// Send `prompt` into `chat_session_id` as an app-originated turn and
/// return once the turn started (`dispatch_prompt_with`).
pub(crate) async fn send(
    w: &Worker,
    chat_session_id: &str,
    prompt: &str,
    spec: &SendSpec,
) -> Result<(), String> {
    let cs = chat_session_id.to_string();
    let (workspace_id, settings) = crate::backend::with_db(w, move |db| {
        let session = db
            .get_chat_session(&cs)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Chat session not found".to_string())?;
        let settings: HashMap<String, String> = db
            .list_app_settings_with_prefix("")
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect();
        Ok((session.workspace_id, settings))
    })
    .await?;
    if w.running
        .lock()
        .map(|r| r.contains_key(chat_session_id))
        .unwrap_or(false)
    {
        return Err("A turn is already running in this session".to_string());
    }
    let options = turn_options(&settings, chat_session_id, spec);
    super::notifications::set_quiet_completion(chat_session_id, spec.quiet_completion);
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (w2, cs, prompt) = (w.clone(), chat_session_id.to_string(), prompt.to_string());
    // The turn outlives this call; it is not the owner's send.
    crate::backend::spawn_detached(super::orchestrator::not_the_owner(async move {
        let extras = SendExtras {
            scheduled_task_id: None,
            started: Some(tx),
            ..SendExtras::default()
        };
        crate::backend::turn::send_message_with(
            &w2,
            workspace_id,
            cs,
            prompt,
            options,
            Vec::new(),
            extras,
        )
        .await;
    }));
    rx.await
        .unwrap_or_else(|_| Err("The agent turn ended before it started".to_string()))
}

/// The orchestrator's own Stop (never the owner's).
pub(crate) async fn stop(w: &Worker, chat_session_id: &str) {
    super::orchestrator::not_the_owner(crate::backend::turn::stop_if_running(
        w,
        chat_session_id.to_string(),
        false,
    ))
    .await;
}

// ------------------------------------------------------------- liveness

/// Every session with a live process or a running turn.
pub(crate) async fn live_sessions(w: &Worker) -> HashMap<String, SessionLiveness> {
    let running: HashSet<String> = w
        .running
        .lock()
        .map(|r| r.keys().cloned().collect())
        .unwrap_or_default();
    let steer: HashMap<String, bool> = {
        let sessions = w.runtime.sessions.lock().await;
        sessions
            .iter()
            .map(|(k, l)| (k.clone(), l.session.capabilities().steer_turn))
            .collect()
    };
    let ids: HashSet<&String> = running.iter().chain(steer.keys()).collect();
    ids.into_iter()
        .map(|id| {
            let busy = running.contains(id);
            let input = super::host::LivenessInput {
                active_pid: busy.then_some(1),
                needs_attention: !w.runtime.pending_ids(id).is_empty(),
                running_background_tasks: 0,
                background_wake_active: false,
                steer_capable: steer.get(id).copied().unwrap_or(false),
            };
            (id.clone(), SessionLiveness::of(input))
        })
        .collect()
}

fn pending(w: &Worker, chat_session_id: &str) -> Vec<SessionPendingPrompt> {
    w.runtime
        .pending_snapshot(chat_session_id)
        .into_iter()
        .map(|(request_id, tool_name, input)| SessionPendingPrompt {
            request_id,
            tool_name,
            input,
        })
        .collect()
}

/// The lead's answer or approval, through the card's reply path.
pub(crate) async fn respond(
    w: &Worker,
    chat_session_id: &str,
    request_id: &str,
    reply: PromptReply,
) -> Result<usize, String> {
    let is_plan = w
        .runtime
        .pending_snapshot(chat_session_id)
        .iter()
        .any(|(id, tool, _)| id == request_id && tool == "ExitPlanMode");
    let reply = match reply {
        PromptReply::Answer { answers } => Reply::Answers(answers),
        PromptReply::Approval { approved, reason } if is_plan => Reply::Plan {
            approved,
            accept_edits: false,
            feedback: reason,
        },
        PromptReply::Approval { approved, reason } => Reply::permission(
            if approved {
                rt::PermissionChoice::AllowOnce
            } else {
                rt::PermissionChoice::Deny
            },
            reason.as_deref(),
        ),
    };
    crate::backend::mcp_bridge::answer_result(w, chat_session_id, request_id, reply)
        .await
        .map_err(|e| e.to_string())?;
    Ok(w.runtime.pending_ids(chat_session_id).len())
}

// -------------------------------------------------------------- backends

fn default_backend(db: &Database) -> Option<String> {
    db.get_app_setting("default_agent_backend")
        .ok()
        .flatten()
        .filter(|b| !b.trim().is_empty())
}

/// Whether `agent`'s backend resolves to a runtime (`check_backend`).
pub(crate) fn check_backend_in(db: &Database, agent: &RecipeAgent) -> BackendCheck {
    let (backends, gates) = crate::backend::chat_ops::read_backends(db);
    let default = default_backend(db);
    let named = agent
        .backend_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let backend = match rt::select_backend(
        &backends,
        named.or(default.as_deref()),
        agent.model.as_deref(),
        default.as_deref(),
    ) {
        Ok(b) => b,
        Err(e) => return classify_backend_error(&e),
    };
    if !gates.alternative && backend.kind != AgentBackendKind::Anthropic && named.is_some() {
        // The desktop app runs such an agent on the default runtime.
        let runtime = claudette::agent_backend::AgentBackendRuntime::default();
        return super::host::check_resolved(named, Some(backend.kind), &runtime);
    }
    let has_secret = backend.has_secret
        || claudette::plugin::load_secure_secret("agentBackendSecrets", &backend.id)
            .ok()
            .flatten()
            .is_some();
    match rt::validate_backend(&backend, gates, has_secret) {
        Ok(()) => BackendCheck::Usable,
        Err(e) => classify_backend_error(&e),
    }
}

/// The harness an agent runs on cannot run slash commands (not Claude Code).
pub(crate) fn lacks_slash_commands_in(db: &Database, agent: &RecipeAgent) -> bool {
    let (backends, gates) = crate::backend::chat_ops::read_backends(db);
    let default = default_backend(db);
    let named = agent
        .backend_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    rt::select_backend(
        &backends,
        named.or(default.as_deref()),
        agent.model.as_deref(),
        default.as_deref(),
    )
    .is_ok_and(|b| {
        gates.allows(&b)
            && b.effective_harness()
                != claudette::agent_backend::AgentBackendRuntimeHarness::ClaudeCode
    })
}

/// `agent_identity`: the backend and model a send runs on, as the model
/// picker names them.
pub(crate) fn agent_identity_in(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Option<AgentIdentity> {
    let (backends, gates) = crate::backend::chat_ops::read_backends(db);
    let default = default_backend(db);
    let named = backend_id.map(str::trim).filter(|s| !s.is_empty());
    let app_model = db
        .get_app_setting("default_model")
        .ok()
        .flatten()
        .filter(|m| !m.trim().is_empty());
    // `resolve_backend_request_defaults`: nothing named runs on the app's
    // default backend and model.
    let model = match model.map(str::trim).filter(|s| !s.is_empty()) {
        Some(m) => Some(m.to_string()),
        None if named.is_none() => app_model.clone(),
        None => None,
    };
    let model = model.as_deref();
    let backend = rt::select_backend(
        &backends,
        named.or(default.as_deref()),
        model,
        default.as_deref(),
    )
    .ok()?;
    let is_claude = backend.kind == AgentBackendKind::Anthropic;
    let gated = !gates.allows(&backend);
    if gated || is_claude {
        let model = model
            .filter(|_| is_claude)
            .map(str::to_string)
            .or_else(|| backend.default_model.clone().filter(|_| is_claude))
            .unwrap_or_else(|| match (default.as_deref(), app_model) {
                (None | Some("anthropic"), Some(m)) => m,
                _ => "opus".to_string(),
            });
        return Some(AgentIdentity {
            backend_id: if gated {
                "anthropic".to_string()
            } else {
                backend.id
            },
            label: "Claude".to_string(),
            model,
        });
    }
    let model = model.map(str::to_string).or_else(|| {
        backend.default_model.clone().or_else(|| {
            backend
                .discovered_models
                .first()
                .or_else(|| backend.manual_models.first())
                .map(|m| m.id.clone())
        })
    })?;
    Some(AgentIdentity {
        backend_id: backend.id,
        label: backend.label,
        model,
    })
}

// ------------------------------------------------------------------ host

impl FactoryHost for EguiHost {
    fn db_path(&self) -> &Path {
        &self.w.db_path
    }

    fn runtime(&self) -> &FactoryRuntime {
        app_runtime()
    }

    fn create_workspace<'a>(
        &'a self,
        repo_id: &'a str,
        name: &'a str,
        base_branch_override: Option<&'a str>,
        on_row_created: &'a OnRowCreated<'a>,
    ) -> HostFuture<'a, Result<CreatedWorkspace, String>> {
        Box::pin(async move {
            let quiet =
                super::notifications::should_suppress_worker_workspace_sound(&self.w.db_path);
            let made = create_ws(
                &self.w,
                repo_id,
                name,
                base_branch_override.map(str::to_string),
                None,
                quiet,
                Some(on_row_created),
            )
            .await?;
            Ok(CreatedWorkspace {
                workspace_id: made.workspace.id.clone(),
                default_session_id: made.session_id,
                worktree_path: made.workspace.worktree_path.clone().unwrap_or_default(),
                branch_name: made.workspace.branch_name.clone(),
            })
        })
    }

    fn restore_workspace<'a>(
        &'a self,
        workspace_id: &'a str,
    ) -> HostFuture<'a, Result<RestoredWorkspace, RestoreError>> {
        Box::pin(async move {
            let base = Database::open(&self.w.db_path)
                .map(|db| crate::backend::data::worktree_base(&db))
                .map_err(|e| RestoreError::Failed(e.to_string()))?;
            let hooks = EguiHooks::emitting(self.w.emitter.clone());
            let out = claudette::factory::worker_restore::restore_archived(
                &self.w.db_path,
                &hooks,
                &base,
                workspace_id,
            )
            .await;
            if out.is_ok()
                && let Ok(db) = Database::open(&self.w.db_path)
                && let Ok(list) = db.list_workspaces()
                && let Some(ws) = list.into_iter().find(|x| x.id == workspace_id)
            {
                self.w.emitter.emit(Event::WorkspaceRestored(Box::new(ws)));
            }
            out
        })
    }

    fn create_session<'a>(
        &'a self,
        workspace_id: &'a str,
        name: &'a str,
    ) -> HostFuture<'a, Result<String, String>> {
        Box::pin(async move {
            let (ws, name) = (workspace_id.to_string(), name.to_string());
            let session = crate::backend::with_db(&self.w, move |db| {
                let session = db.create_chat_session(&ws).map_err(|e| e.to_string())?;
                db.rename_chat_session(&session.id, &name)
                    .map_err(|e| e.to_string())?;
                Ok(db
                    .get_chat_session(&session.id)
                    .map_err(|e| e.to_string())?
                    .unwrap_or(session))
            })
            .await?;
            let id = session.id.clone();
            session_added(&self.w, session);
            Ok(id)
        })
    }

    fn send_prompt<'a>(
        &'a self,
        chat_session_id: &'a str,
        prompt: &'a str,
        spec: &'a SendSpec,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move { send(&self.w, chat_session_id, prompt, spec).await })
    }

    fn stop_agent<'a>(&'a self, chat_session_id: &'a str) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            stop(&self.w, chat_session_id).await;
            Ok(())
        })
    }

    fn archive_session<'a>(
        &'a self,
        chat_session_id: &'a str,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            crate::backend::turn::close_session(&self.w, chat_session_id.to_string()).await;
            let cs = chat_session_id.to_string();
            let ws = crate::backend::with_db(&self.w, move |db| {
                let s = db
                    .get_chat_session(&cs)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "Chat session not found".to_string())?;
                db.archive_chat_session(&cs).map_err(|e| e.to_string())?;
                Ok(s.workspace_id)
            })
            .await?;
            self.w.emitter.emit(Event::SessionArchived {
                workspace_id: ws,
                chat_session_id: chat_session_id.to_string(),
                replacement: None,
            });
            Ok(())
        })
    }

    fn live_sessions<'a>(&'a self) -> HostFuture<'a, HashMap<String, SessionLiveness>> {
        Box::pin(async move { live_sessions(&self.w).await })
    }

    fn skills(&self, repo_path: &Path) -> Vec<SlashCommand> {
        claudette::slash_commands::discover_slash_commands(Some(repo_path))
    }

    fn emit_factory_updated(&self, factory_id: &str) {
        emit_updated(&self.w, factory_id);
    }

    fn notify_owner_action(&self, factory_id: &str, action_title: &str, is_approval: bool) {
        super::notifications::notify_owner_action(&self.w, factory_id, action_title, is_approval);
    }

    fn notify_prompt_escalated(&self, workspace_id: &str, kind: &str) {
        super::notifications::notify_prompt_escalated(&self.w, workspace_id, kind);
    }

    fn steer_prompt<'a>(
        &'a self,
        chat_session_id: &'a str,
        prompt: &'a str,
    ) -> HostFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let id = uuid::Uuid::new_v4().to_string();
            super::orchestrator::not_the_owner(crate::backend::steer::steer(
                &self.w,
                chat_session_id,
                Some(id),
                prompt,
            ))
            .await
        })
    }

    fn check_backend<'a>(&'a self, agent: &'a RecipeAgent) -> HostFuture<'a, BackendCheck> {
        Box::pin(async move {
            match Database::open(&self.w.db_path) {
                Ok(db) => check_backend_in(&db, agent),
                Err(e) => BackendCheck::Error(e.to_string()),
            }
        })
    }

    fn lacks_slash_commands(&self, agent: &RecipeAgent) -> bool {
        Database::open(&self.w.db_path).is_ok_and(|db| lacks_slash_commands_in(&db, agent))
    }

    fn command_text(&self, repo_path: &Path, name: &str) -> Option<String> {
        claudette::factory::command_prompts::read_command_text(Some(repo_path), name)
    }

    fn agent_identity(
        &self,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Option<AgentIdentity> {
        let db = Database::open(&self.w.db_path).ok()?;
        agent_identity_in(&db, backend_id, model)
    }

    fn pending_requests<'a>(
        &'a self,
        chat_session_id: &'a str,
    ) -> HostFuture<'a, Vec<SessionPendingPrompt>> {
        Box::pin(async move { pending(&self.w, chat_session_id) })
    }

    fn has_pending_request<'a>(
        &'a self,
        chat_session_id: &'a str,
        request_id: &'a str,
    ) -> HostFuture<'a, bool> {
        Box::pin(async move {
            self.w
                .runtime
                .pending_ids(chat_session_id)
                .iter()
                .any(|id| id == request_id)
        })
    }

    fn respond_to_request<'a>(
        &'a self,
        chat_session_id: &'a str,
        request_id: &'a str,
        reply: PromptReply,
    ) -> HostFuture<'a, Result<usize, String>> {
        Box::pin(async move { respond(&self.w, chat_session_id, request_id, reply).await })
    }
}

/// The data dir's database path (tests build hosts on their own).
#[allow(dead_code)]
pub(crate) fn db_path_of(w: &Worker) -> PathBuf {
    w.db_path.clone()
}
