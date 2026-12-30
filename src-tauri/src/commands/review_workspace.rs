//! Reviewing a pull request in its own read-only workspace: the one path
//! behind the Tauri command, the CLI's IPC method and paired remote clients.
//!
//! The rules (once per pull request, fork code untrusted, the exact head commit) are
//! core's, in `claudette::ops::review_workspace`. This resolves the provider
//! and the agent, provisions a new workspace like any other create, launches
//! the review turn, and records what was reviewed when that turn ends.

use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;

use async_trait::async_trait;
use claudette::agent::AgentEvent;
use claudette::attribution;
use claudette::db::Database;
use claudette::model::{CodeTrust, Repository, Workspace};
use claudette::ops::code_trust::StopSessions;
use claudette::ops::review_runs::ReviewLinkView;
use claudette::ops::review_turns::{self, ReviewCoordinator, WaitsOn};
use claudette::ops::review_workspace::{
    self as op, ReviewHost, ReviewOutcome, ReviewWorkspaceParams,
};
use claudette::ops::workspace::{
    SetupResult, has_setup_script, read_branch_prefix_settings, resolve_branch_prefix,
};
use claudette::ops::{OpsHooks, WorkspaceChangeKind};
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::plugin_runtime::{PluginError, PluginRegistry};
use claudette::pr_review::settings::{ReviewSettingSource, ReviewSettings};
use claudette::scm::workspace_pr;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};

use crate::ops_hooks::TauriHooks;
use crate::state::{AgentSessionState, AppState};

/// Emitted with the [`ReviewLinkView`] of a review workspace when a review
/// starts or ends in it, however it ends (`super::review_state`).
pub(crate) const LINK_UPDATED_EVENT: &str = "workspace-scm-link-updated";

pub(super) static REVIEWS: LazyLock<ReviewCoordinator> = LazyLock::new(ReviewCoordinator::default);

#[derive(Debug, Clone, Default, Deserialize)]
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

#[derive(Debug, Serialize)]
pub struct ReviewWorkspaceResult {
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
    /// the code comes from a fork. `run_workspace_setup` runs it, for a fork
    /// only once the user allowed its code.
    pub setup_skipped: bool,
    /// Where the prompt of the review just started came from. This and the
    /// two below are `None` when a review was already running.
    pub prompt_source: Option<ReviewSettingSource>,
    /// The model it runs on; `None` for the app's or the backend's default.
    pub model: Option<String>,
    pub backend_id: Option<String>,
}

/// Start a review of a pull request, in a new workspace or its existing one.
/// Never selects the workspace: the user stays where they are.
#[tauri::command]
#[tracing::instrument(target = "claudette::workspace", skip(request, app, state), fields(
    repo_id = %request.repo_id, number = request.number,
))]
pub async fn create_review_workspace(
    request: ReviewRequest,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<ReviewWorkspaceResult, String> {
    create_inner(request, &app, &state).await
}

/// The IPC and paired-remote form: the same fields at the top level of
/// `params`.
pub(crate) async fn ipc_create(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let request: ReviewRequest =
        serde_json::from_value(params.clone()).map_err(|e| format!("Invalid parameters: {e}"))?;
    let state = app
        .try_state::<AppState>()
        .ok_or("App state is not ready")?;
    let result = create_inner(request, app, &state).await?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}

async fn create_inner(
    request: ReviewRequest,
    app: &AppHandle,
    state: &AppState,
) -> Result<ReviewWorkspaceResult, String> {
    let (provider, repo) = super::scm::resolve_repo_provider(state, &request.repo_id).await?;
    let provider = provider.ok_or("No SCM provider configured for this repository")?;
    let settings = super::review_settings::load(state, repo.id.clone()).await?;
    let (backend_id, model) = resolve_agent(state, &settings, &request).await?;

    // Held until the turn is launched, so a second click finds it running.
    let _lock = REVIEWS.lock(&repo.id, request.number).await;

    let mut db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let (prefix_mode, prefix_custom) = read_branch_prefix_settings(&db);
    let prefix = resolve_branch_prefix(&prefix_mode, &prefix_custom).await;
    let worktree_base = state.worktree_base_dir.read().await.clone();
    let host = AppReviewHost {
        app,
        state,
        provider: &provider,
        info: super::scm::make_workspace_info_for_repo(&repo),
    };
    let out = op::create_review_workspace(
        &mut db,
        &TrustHooks(TauriHooks::new(app.clone())),
        &host,
        &worktree_base,
        ReviewWorkspaceParams {
            repo_id: &repo.id,
            number: request.number,
            provider: &provider,
            branch_prefix: &prefix,
            input_values: request.input_values.as_ref(),
        },
    )
    .await
    .map_err(|e| e.to_string())?;

    let session = out.default_session_id.as_str();
    super::review_state::watch(app);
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
        db.set_app_setting(&format!("permission_level:{session}"), "review")
            .map_err(|e| e.to_string())?;
        let run_setup = runs_setup(&repo, out.workspace.code_trust, &request);
        setup_skipped = !run_setup
            && has_setup_script(
                std::path::Path::new(&repo.path),
                repo.setup_script.as_deref(),
            );
        setup_result = super::workspace::provision_created_workspace(
            &repo,
            &out.workspace,
            &out.worktree_path,
            None,
            !run_setup,
            false,
            app,
            state,
        )
        .await;
    }
    if let (true, Some(head)) = (
        out.outcome != ReviewOutcome::AlreadyRunning,
        out.head_sha.as_deref(),
    ) {
        let changes = harness_changes(&db, session, backend_id.as_deref(), model.as_deref())?;
        drop(db);
        if changes {
            // It ends every agent of the workspace, which bots must not count
            // as a failure.
            super::workflow::stop_workspace_runs(app, &out.workspace.id).await;
        }
        put_on_agent(
            state,
            &out.workspace.id,
            session,
            backend_id.as_deref(),
            model.as_deref(),
        )
        .await?;
        let template = settings.template(request.prompt.as_deref());
        prompt_source = Some(template.source);
        agent = (backend_id.clone(), model.clone());
        let prompt = out
            .prompt(&template.text, request.note.as_deref())
            .ok_or("The pull request was not looked up")?;
        REVIEWS.begin(session, &out.workspace.id, head);
        let send = sent_for_caller(&state.db_path, session, |message_id| {
            super::scheduling::dispatch_prompt_with(
                app.clone(),
                session.to_string(),
                prompt,
                super::scheduling::DispatchOptions {
                    backend_id,
                    model,
                    effort: request.effort,
                    permission_level: Some("review".to_string()),
                    message_id: Some(message_id),
                    ..Default::default()
                },
            )
        });
        // Whoever asked for the review started its agent.
        let by = super::factory::started_by::started_by()?;
        super::remote_work::send_for(&state.db_path, session, by.into(), send).await?;
    }
    if let Some(launch) = launch {
        launch.launched();
    }

    let (backend_id, model) = agent;
    Ok(ReviewWorkspaceResult {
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

/// Send the prompt of a review under a new message id. When another device
/// asked for the review, the prompt is recorded as sent by it.
async fn sent_for_caller<F: Future<Output = Result<(), String>>>(
    db_path: &Path,
    session: &str,
    send: impl FnOnce(String) -> F,
) -> Result<(), String> {
    let message_id = uuid::Uuid::new_v4().to_string();
    let claimed = super::factory::started_by::remote_caller()
        .map(|caller| attribution::claim_sent_for(db_path, &caller, session, &message_id))
        .transpose()
        .map_err(|e| e.to_string())?
        .flatten();
    let sent = send(message_id).await;
    if let Some(claimed) = claimed {
        claimed.finish(sent.is_ok());
    }
    sent
}

/// Make this the session's agent. Harnesses can't resume each other's
/// conversations, so when the harness changes the earlier review is carried
/// over as text, as when the model picker changes it.
async fn put_on_agent(
    state: &AppState,
    workspace_id: &str,
    session: &str,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<(), String> {
    let changes = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        harness_changes(&db, session, backend_id, model)?
    };
    if changes {
        // The migration forgets an idle process without stopping it.
        super::workspace_code_trust::WorkspaceSessions(state)
            .stop_agents(workspace_id)
            .await;
        super::chat::lifecycle::migrate_session_harness(state, session).await?;
    }
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    for (key, value) in [("model", model), ("model_provider", backend_id)] {
        let key = format!("{key}:{session}");
        // Left behind, an earlier choice would come back as this session's.
        match value {
            Some(value) => db.set_app_setting(&key, value),
            None => db.delete_app_setting(&key),
        }
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Whether the session has a conversation that another harness than this
/// agent's holds, or may hold: carrying one over needlessly loses nothing,
/// resuming a foreign one fails the review.
fn harness_changes(
    db: &Database,
    session: &str,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<bool, String> {
    let chat = db
        .get_chat_session(session)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    if chat.session_id.is_none() {
        return Ok(false);
    }
    let next = super::agent_backends::agent_harness(db, backend_id, model)?;
    // What the session is set to; the picker carries it over when that changes.
    let stored = |key: &str| {
        db.get_app_setting(&format!("{key}:{session}"))
            .map_err(|e| e.to_string())
    };
    let (backend_id, model) = (stored("model_provider")?, stored("model")?);
    let set_to =
        super::agent_backends::agent_harness(db, backend_id.as_deref(), model.as_deref()).ok();
    // What its last turn ran on: a session on the app's default has nothing
    // stored, and the default may have changed since.
    let last_turn = db
        .list_turn_usage_for_sessions(&[session.to_string()])
        .map_err(|e| e.to_string())?
        .pop()
        .and_then(|turn| turn.harness);
    Ok(set_to != Some(next) || last_turn.is_some_and(|last| json!(next) != json!(last)))
}

/// Whether a new review workspace runs the setup script. Nobody is asked here,
/// so it runs only when the user has said it may run unasked.
/// Never in a fork's code: the script calls files of the worktree.
fn runs_setup(repo: &Repository, trust: CodeTrust, request: &ReviewRequest) -> bool {
    repo.setup_script_auto_run && !request.skip_setup && trust.is_trusted()
}

/// `provision_created_workspace` fires the `Created` hooks, as for every other
/// create, so the op's own are dropped. A trust change is only told here.
struct TrustHooks(std::sync::Arc<TauriHooks>);

impl OpsHooks for TrustHooks {
    fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
        if kind == WorkspaceChangeKind::CodeTrustChanged {
            self.0.workspace_changed(workspace_id, kind);
        }
    }
}

/// The backend and model the review will run on, refused here when it can't
/// host a review, before anything is created. `None` keeps the app default.
async fn resolve_agent(
    state: &AppState,
    settings: &ReviewSettings,
    request: &ReviewRequest,
) -> Result<(Option<String>, Option<String>), String> {
    let (backend_id, model) = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        choose_agent(&db, settings, request)?
    };
    let runtime = super::agent_backends::resolve_backend_runtime(
        state,
        backend_id.as_deref(),
        model.as_deref(),
    )
    .await?;
    op::check_review_harness(runtime.harness).map_err(|e| e.to_string())?;
    Ok((backend_id, model))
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
    if let Some(issue) = super::agent_backends::review_model_issue(db, backend_id, model) {
        return Err(issue.message);
    }
    super::agent_backends::resolve_backend_request_defaults(db, backend_id, model)
}

struct AppReviewHost<'a> {
    app: &'a AppHandle,
    state: &'a AppState,
    provider: &'a str,
    info: WorkspaceInfo,
}

#[async_trait]
impl StopSessions for AppReviewHost<'_> {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        // Before their agents end, or the runs count as failed.
        super::workflow::stop_workspace_runs(self.app, workspace_id).await;
        super::workspace_code_trust::WorkspaceSessions(self.state)
            .stop_sessions(workspace_id)
            .await
    }
}

#[async_trait]
impl ReviewHost for AppReviewHost<'_> {
    async fn get_pull_request(&self, number: u64) -> Result<Value, String> {
        let registry = self.state.plugins_snapshot().await;
        let _permit = self
            .state
            .scm_semaphore
            .acquire()
            .await
            .map_err(|e| e.to_string())?;
        let result = registry
            .call_operation(
                self.provider,
                "get_pull_request",
                json!({ "number": number }),
                self.info.clone(),
            )
            .await;
        match result {
            // A provider that can't look one up can't rule out a fork either.
            Err(PluginError::OperationNotSupported(_)) => Ok(json!({ "number": number })),
            other => other.map_err(|e| e.to_string()),
        }
    }

    async fn is_busy(&self, workspace_id: &str) -> bool {
        let agents = self.state.agents.read().await;
        agents
            .iter()
            .any(|(id, s)| s.workspace_id == workspace_id && session_is_busy(id, s))
    }
}

/// Whether an agent works in this session: in a turn, or as a child agent or
/// background task that outlived its turn.
fn session_is_busy(chat_session_id: &str, session: &AgentSessionState) -> bool {
    session.active_pid.is_some()
        || !session.running_background_tasks.is_empty()
        || session.background_wake_active
        || session.teardown.is_running()
        || REVIEWS.has_live_children(chat_session_id, Instant::now())
}

// ----- the review turn -----

/// The review a chat turn carries out, watched to its end. The rules are
/// core's, in `claudette::ops::review_turns`.
#[derive(Debug)]
pub(crate) struct ReviewTurn {
    session: String,
    /// Taken when the turn ends.
    turn: Option<review_turns::ReviewTurn>,
}

/// Dropped without an end: a turn that got stuck, or that another loop took
/// over.
impl Drop for ReviewTurn {
    fn drop(&mut self) {
        if let Some(turn) = self.turn.take() {
            REVIEWS.abandon(&self.session, turn);
        }
    }
}

impl ReviewTurn {
    pub(crate) fn claim(chat_session_id: &str) -> Option<Self> {
        REVIEWS
            .claim(chat_session_id, Instant::now())
            .map(|turn| Self {
                session: chat_session_id.to_string(),
                turn: Some(turn),
            })
    }

    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        if let Some(turn) = self.turn.as_mut() {
            REVIEWS.observe(&self.session, turn, event, Instant::now());
        }
    }

    /// The turn's event stream closed. Settles the review in the background;
    /// never blocks the stream.
    pub(crate) fn finish(mut self, app: &AppHandle) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let waits = waits_on(state.agents.read().await.get(&self.session));
            let recorded = Database::open(&state.db_path)
                .and_then(|db| REVIEWS.finish(&db, &self.session, turn, waits, Instant::now()));
            if let Err(e) = recorded {
                tracing::error!(
                    target: "claudette::workspace",
                    chat_session_id = %self.session,
                    error = %e,
                    "could not record the reviewed commit"
                );
            }
        });
    }
}

/// Whether the session stopped on a plan to approve or a question to answer:
/// its turn has only paused, however its `Result` reads. A child agent's open
/// request also raises the session's attention.
fn waits_on(session: Option<&AgentSessionState>) -> WaitsOn {
    let Some(session) = session else {
        return WaitsOn::Nothing;
    };
    let pending = &session.pending_permissions;
    if pending.values().any(|p| !p.child_owned) {
        WaitsOn::User
    } else if !pending.is_empty() {
        WaitsOn::ChildRequest
    } else if session.needs_attention {
        WaitsOn::User
    } else {
        WaitsOn::Nothing
    }
}

/// An event of a chat's agent process, in or between turns.
pub(crate) fn observe_process(chat_session_id: &str, pid: u32, event: &AgentEvent) {
    REVIEWS.observe_process(chat_session_id, pid, event, Instant::now());
}

pub(crate) fn process_gone(chat_session_id: &str, pid: u32) {
    REVIEWS.process_gone(chat_session_id, pid);
}

/// The user stopped the session: whatever its turn still reports, the review
/// did not finish.
pub(crate) fn on_user_stop(chat_session_id: &str) {
    REVIEWS.cancel(chat_session_id);
}

// ----- pull request status -----

/// The pull request a review workspace reviews.
pub(super) fn reviewed_pr(db: &Database, workspace_id: &str) -> Option<u64> {
    let link = db.review_link_row(workspace_id).ok()??;
    u64::try_from(link.number).ok()
}

type PluginResult = Result<Value, PluginError>;

/// The pull request and CI results for a workspace, and the branch to match
/// the pull request by. Found by `branch`, or for a review workspace, whose
/// branch no pull request has, by number.
pub(super) async fn fetch_scm_results(
    registry: &PluginRegistry,
    scm_semaphore: &tokio::sync::Semaphore,
    provider: &str,
    review_pr: Option<u64>,
    branch: &str,
    info: WorkspaceInfo,
) -> Result<(String, PluginResult, PluginResult), String> {
    let Some(number) = review_pr else {
        let (prs, ci) =
            workspace_pr::fetch_pr_and_checks(registry, scm_semaphore, provider, branch, info)
                .await?;
        return Ok((branch.to_string(), prs, ci));
    };
    let call = async |operation: &str, args: Value| {
        let _permit = scm_semaphore.acquire().await.map_err(|e| e.to_string())?;
        Ok::<_, String>(
            registry
                .call_operation(provider, operation, args, info.clone())
                .await,
        )
    };
    let pr = call("get_pull_request", json!({ "number": number })).await?;
    let pr_branch = pr
        .as_ref()
        .ok()
        .and_then(|pr| pr.get("branch")?.as_str())
        .unwrap_or(branch)
        .to_string();
    let ci = call(
        "ci_status",
        json!({ "number": number, "branch": pr_branch }),
    )
    .await?;
    Ok((pr_branch, pr.map(|pr| json!([pr])), ci))
}

#[cfg(test)]
#[path = "review_workspace_tests.rs"]
mod tests;
