//! Reviewing a pull request in its own read-only workspace: the one path
//! behind the project page, the CLI's IPC method and paired clients.
//!
//! The rules (once per pull request, fork code untrusted, the exact head
//! commit) are core's, in `claudette::ops::review_workspace`. This resolves the
//! provider and the agent, sets a new workspace up like any other create,
//! launches the review turn, and records what was reviewed when that turn ends
//! ([`super::turn`]).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use async_trait::async_trait;
use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::db::Database;
use claudette::model::{CodeTrust, Repository, Workspace};
use claudette::ops::code_trust::StopSessions;
use claudette::ops::review_runs::ReviewLinkView;
use claudette::ops::review_workspace::{
    self as op, ReviewHost, ReviewOutcome, ReviewWorkspaceParams,
};
use claudette::ops::workspace::{
    SetupResult, has_setup_script, read_branch_prefix_settings, resolve_branch_prefix,
};
use claudette::ops::{NotificationEvent, OpsHooks, WorkspaceChangeKind};
use claudette::plugin_runtime::{PluginError, PluginRegistry};
use claudette::pr_review::settings::{ReviewSettingSource, ReviewSettings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::state::REVIEWS;
use crate::backend::code_trust::{TrustHooks, WorkspaceSessions, on_db};
use crate::backend::lifecycle::EguiHooks;
use crate::backend::scheduler::SchedUpdate;
use crate::backend::turn::{SendExtras, TurnOptions, migration, send_message_with};
use crate::backend::{Event, Worker, scm, setup, with_db};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewRequest {
    pub repo_id: String,
    pub number: u64,
    /// The prompt for this review only, with the same variables as the
    /// repository's setting, which applies when this is missing or blank.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Added after the prompt for this review only, as typed.
    #[serde(default)]
    pub note: Option<String>,
    /// Naming a backend or a model replaces the repository's review model.
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Don't run the repository's setup script even if it runs automatically.
    #[serde(default)]
    pub skip_setup: bool,
    /// Values for the repository's declared `required_inputs`.
    #[serde(default)]
    pub input_values: Option<HashMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewStarted {
    pub outcome: ReviewOutcome,
    pub workspace: Workspace,
    pub default_session_id: String,
    /// See `ops::review_workspace::ReviewWorkspaceOutput::is_fork`.
    pub is_fork: Option<bool>,
    pub head_sha: Option<String>,
    pub link: ReviewLinkView,
    pub setup_result: Option<SetupResult>,
    /// The repository has a setup script and it was not run in this new
    /// workspace: it isn't set to run automatically, `skip_setup` was given, or
    /// the code comes from a fork. For a fork it only runs once the user
    /// allowed its code.
    pub setup_skipped: bool,
    /// Where the prompt of the review just started came from. This and the
    /// two below are `None` when a review was already running.
    pub prompt_source: Option<ReviewSettingSource>,
    /// The model it runs on; `None` for the app's or the backend's default.
    pub model: Option<String>,
    pub backend_id: Option<String>,
}

/// The IPC and paired-client form: the request's fields at the top level of
/// `params`.
pub(crate) async fn create_for_ipc(w: &Worker, params: &Value) -> Result<Value, String> {
    let request: ReviewRequest =
        serde_json::from_value(params.clone()).map_err(|e| format!("Invalid parameters: {e}"))?;
    let result = create(w, request).await?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}

/// Never selects the workspace: the user stays where they are.
pub(super) async fn create(w: &Worker, request: ReviewRequest) -> Result<ReviewStarted, String> {
    let (provider, repo, registry) = scm::repo_provider(w, &request.repo_id).await?;
    let provider = provider.ok_or("No SCM provider configured for this repository")?;
    let settings = super::settings::load(w, repo.id.clone()).await?;
    let (backend_id, model) = resolve_agent(w, &settings, &request).await?;

    // Held until the turn is launched, so a second click finds it running.
    let _lock = REVIEWS.lock(&repo.id, request.number).await;

    let host = AppReviewHost {
        w: w.clone(),
        registry: registry.clone(),
        provider: provider.clone(),
        repo: repo.clone(),
        reserved: AtomicBool::new(false),
        workspace: std::sync::Mutex::default(),
    };
    let hooks = TrustHooks(w.clone());
    let (repo_id, number) = (repo.id.clone(), request.number);
    let inputs = request.input_values.clone();
    let out = on_db(w, async move |db| {
        let (mode, custom) = read_branch_prefix_settings(db);
        let prefix = resolve_branch_prefix(&mode, &custom).await;
        let base = crate::backend::data::worktree_base(db);
        let params = ReviewWorkspaceParams {
            repo_id: &repo_id,
            number,
            provider: &provider,
            branch_prefix: &prefix,
            input_values: inputs.as_ref(),
        };
        op::create_review_workspace(db, &hooks, &host, &base, params)
            .await
            .map_err(|e| e.to_string())
    })
    .await?;

    let session = out.default_session_id.as_str();
    super::state::watch(w);
    let launch = out
        .head_sha
        .as_deref()
        .filter(|_| out.outcome != ReviewOutcome::AlreadyRunning)
        .map(|head| REVIEWS.launch(session, &out.workspace.id, head));
    let mut prompt_source = None;
    let mut agent = (None, None);
    let mut setup_result = None;
    let mut setup_skipped = false;
    if out.outcome == ReviewOutcome::Created {
        // The level is pinned by the link; this is what the picker shows.
        store(
            w,
            vec![(
                format!("permission_level:{session}"),
                Some("review".to_string()),
            )],
        )
        .await?;
        let run_setup = runs_setup(&repo, out.workspace.code_trust, &request);
        setup_skipped =
            !run_setup && has_setup_script(Path::new(&repo.path), repo.setup_script.as_deref());
        let policy = setup::Policy::unattended(!run_setup);
        let waits = setup::env_waits(&out.workspace, &repo, policy).await;
        announce(w, &out.workspace, session);
        scm::emit_links(w, &repo.id).await;
        // Detached: the start doesn't wait for the provider.
        scm::fetch_once(w, registry, &out.workspace.id);
        setup_result = setup::after_create(w, &out.workspace, session, &repo, policy, waits).await;
    }
    if let (true, Some(head)) = (
        out.outcome != ReviewOutcome::AlreadyRunning,
        out.head_sha.as_deref(),
    ) {
        put_on_agent(
            w,
            &out.workspace.id,
            session,
            backend_id.clone(),
            model.clone(),
        )
        .await?;
        let template = settings.template(request.prompt.as_deref());
        prompt_source = Some(template.source);
        agent = (backend_id.clone(), model.clone());
        let prompt = out
            .prompt(&template.text, request.note.as_deref())
            .ok_or("The pull request was not looked up")?;
        REVIEWS.begin(session, &out.workspace.id, head);
        let options = TurnOptions {
            model,
            backend_id,
            effort: request.effort,
            plan_mode: false,
            thinking: false,
            fast: false,
            permission_level: "review".to_string(),
            chrome: false,
            disable_1m_context: false,
        };
        launch_turn(w, &out.workspace.id, session, prompt, options).await?;
    }
    if let Some(launch) = launch {
        launch.launched();
    }

    let (backend_id, model) = agent;
    Ok(ReviewStarted {
        outcome: out.outcome,
        workspace: out.workspace,
        default_session_id: out.default_session_id,
        is_fork: out.is_fork,
        head_sha: out.head_sha,
        link: REVIEWS.view(out.link),
        setup_result,
        setup_skipped,
        prompt_source,
        model,
        backend_id,
    })
}

/// Show the new row, here and on paired clients, without selecting it.
fn announce(w: &Worker, workspace: &Workspace, session: &str) {
    w.emitter
        .emit(Event::Scheduler(Box::new(SchedUpdate::WorkspaceAdded {
            workspace: Box::new(workspace.clone()),
            default_session_id: session.to_string(),
        })));
    let hooks = EguiHooks::emitting(w.emitter.clone());
    hooks.workspace_changed(&workspace.id, WorkspaceChangeKind::Created);
    hooks.notification(NotificationEvent::SessionStart);
}

/// Returns once the agent took the prompt, or why it did not.
async fn launch_turn(
    w: &Worker,
    workspace_id: &str,
    session: &str,
    prompt: String,
    options: TurnOptions,
) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let (w, workspace, session) = (w.clone(), workspace_id.to_string(), session.to_string());
    crate::backend::spawn_detached(async move {
        let extras = SendExtras {
            started: Some(tx),
            ..SendExtras::default()
        };
        send_message_with(&w, workspace, session, prompt, options, Vec::new(), extras).await;
    });
    rx.await
        .unwrap_or_else(|_| Err("The agent turn ended before it started".to_string()))
}

/// Write settings and tell the window. A missing value removes the setting.
async fn store(w: &Worker, changes: Vec<(String, Option<String>)>) -> Result<(), String> {
    let rows = changes.clone();
    with_db(w, move |db| {
        for (key, value) in &rows {
            migration::set_setting(db, key, value.as_deref()).map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await?;
    w.emitter.emit(Event::SettingsWritten(changes));
    Ok(())
}

/// Make this the session's agent. Harnesses can't resume each other's
/// conversations; `turn::migration` carries the earlier review over as text
/// when the harness changes. An earlier choice is removed, or it would come
/// back as this session's.
async fn put_on_agent(
    w: &Worker,
    workspace_id: &str,
    session: &str,
    backend_id: Option<String>,
    model: Option<String>,
) -> Result<(), String> {
    let (backend, chosen) = (backend_id.clone(), model.clone());
    let next = with_db(w, move |db| {
        let agent = super::check::resolve(db, backend.as_deref(), chosen.as_deref())?;
        Ok(agent.backend.effective_harness())
    })
    .await?;
    stop_other_harness(w, workspace_id, session, next).await;
    let changes = vec![
        (format!("model:{session}"), model),
        (format!("model_provider:{session}"), backend_id),
    ];
    store(w, changes).await
}

/// The last review's agent may sit idle, and with Claude Remote Control on a
/// message would keep it instead of starting the next one.
async fn stop_other_harness(
    w: &Worker,
    workspace_id: &str,
    session: &str,
    next: AgentBackendRuntimeHarness,
) {
    // Not under a turn someone sent just now. This review is refused then.
    let running = w.running.lock().is_ok_and(|r| r.contains_key(session));
    let runtime = &w.runtime;
    if runtime.reserve_workspace_op(workspace_id, running).is_err() {
        return;
    }
    let live = runtime.sessions.lock().await;
    let other = live.get(session).is_some_and(|l| l.sig.harness != next);
    drop(live);
    if other {
        let prompts = runtime.close(session).await;
        crate::backend::mcp_bridge::resolved(w, session, prompts);
    }
    runtime.release_workspace_op(workspace_id);
}

/// Whether a new review workspace runs the setup script. Nobody is asked here,
/// so it runs only when the user has said it may run unasked.
/// Never in a fork's code: the script calls files of the worktree.
fn runs_setup(repo: &Repository, trust: CodeTrust, request: &ReviewRequest) -> bool {
    repo.setup_script_auto_run && !request.skip_setup && trust.is_trusted()
}

/// The backend and model the review will run on, refused here when it can't
/// host a review, before anything is created.
async fn resolve_agent(
    w: &Worker,
    settings: &ReviewSettings,
    request: &ReviewRequest,
) -> Result<(Option<String>, Option<String>), String> {
    let (settings, request) = (settings.clone(), request.clone());
    with_db(w, move |db| choose_agent(db, &settings, &request)).await
}

/// The request's choice, else the setting, else the app's default. An unusable
/// one is refused with its reason, never swapped for another.
fn choose_agent(
    db: &Database,
    settings: &ReviewSettings,
    request: &ReviewRequest,
) -> Result<(Option<String>, Option<String>), String> {
    let (backend_id, model) =
        settings.agent(request.backend_id.as_deref(), request.model.as_deref());
    let (backend_id, model) = (backend_id.as_deref(), model.as_deref());
    if let Some(issue) = super::check::review_model_issue(db, backend_id, model) {
        return Err(issue.message);
    }
    let super::check::Agent {
        backend,
        backend_id,
        model,
        gates,
    } = super::check::resolve(db, backend_id, model)?;
    let has_secret = backend.has_secret
        || claudette::plugin::load_secure_secret("agentBackendSecrets", &backend.id)
            .ok()
            .flatten()
            .is_some();
    crate::backend::agent_runtime::validate_backend(&backend, gates, has_secret)?;
    op::check_review_harness(backend.effective_harness()).map_err(|e| e.to_string())?;
    Ok((backend_id, model))
}

struct AppReviewHost {
    w: Worker,
    registry: Arc<PluginRegistry>,
    provider: String,
    repo: Repository,
    /// The existing workspace is held against new turns while its files move.
    reserved: AtomicBool,
    workspace: std::sync::Mutex<String>,
}

impl Drop for AppReviewHost {
    fn drop(&mut self) {
        if self.reserved.load(Ordering::Relaxed)
            && let Ok(id) = self.workspace.lock()
        {
            self.w.runtime.release_workspace_op(&id);
        }
    }
}

#[async_trait]
impl StopSessions for AppReviewHost {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        WorkspaceSessions(&self.w).stop_sessions(workspace_id).await
    }
}

#[async_trait]
impl ReviewHost for AppReviewHost {
    async fn get_pull_request(&self, number: u64) -> Result<Value, String> {
        let args = json!({ "number": number });
        let result = scm::repo_call(
            &self.registry,
            &self.provider,
            "get_pull_request",
            args,
            &self.repo,
        )
        .await;
        match result {
            // A provider that can't look one up can't rule out a fork either.
            Err(PluginError::OperationNotSupported(_)) => Ok(json!({ "number": number })),
            other => other.map_err(|e| e.to_string()),
        }
    }

    async fn is_busy(&self, workspace_id: &str) -> bool {
        if is_busy(&self.w, workspace_id).await {
            return true;
        }
        if self.reserved.load(Ordering::Relaxed) {
            return false;
        }
        // A turn that is being prepared read the old code's trust already.
        if self
            .w
            .runtime
            .reserve_workspace_op(workspace_id, false)
            .is_err()
        {
            return true;
        }
        if let Ok(mut id) = self.workspace.lock() {
            *id = workspace_id.to_string();
        }
        self.reserved.store(true, Ordering::Relaxed);
        false
    }
}

/// Whether an agent works in this workspace: in a turn, or as a child agent or
/// background task that outlived its turn.
async fn is_busy(w: &Worker, workspace_id: &str) -> bool {
    let live: Vec<(String, u32, bool)> = {
        let sessions = w.runtime.sessions.lock().await;
        sessions
            .iter()
            .filter(|(_, live)| live.workspace_id == workspace_id)
            .map(|(id, live)| (id.clone(), live.session.pid(), live.progress.busy()))
            .collect()
    };
    for (session, pid, agents) in live {
        if agents
            || w.running.lock().is_ok_and(|r| r.contains_key(&session))
            || REVIEWS.has_live_children(&session, Instant::now())
            || w.runtime.shell_tasks.running(&session, pid).await
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
#[path = "start_tests.rs"]
mod tests;
