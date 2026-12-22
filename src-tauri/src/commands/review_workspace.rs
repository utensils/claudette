//! Reviewing a pull request in its own read-only workspace: the one path
//! behind the Tauri command, the CLI's IPC method and paired remote clients.
//!
//! The rules (once per pull request, fork code untrusted, the exact head commit) are
//! core's, in `claudette::ops::review_workspace`. This resolves the provider
//! and the agent, provisions a new workspace like any other create, launches
//! the review turn, and records what was reviewed when that turn ends.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Instant;

use async_trait::async_trait;
use claudette::agent::AgentEvent;
use claudette::db::{Database, WorkspaceScmLinkRow};
use claudette::model::{CodeTrust, Repository, Workspace};
use claudette::ops::code_trust::StopSessions;
use claudette::ops::review_turns::{self, ReviewCoordinator};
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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::ops_hooks::TauriHooks;
use crate::state::{AgentSessionState, AppState};

/// Emitted with the [`WorkspaceScmLinkRow`] of a review workspace when it is
/// created, moved to a new head, or its review finishes.
pub(crate) const LINK_UPDATED_EVENT: &str = "workspace-scm-link-updated";

static REVIEWS: LazyLock<ReviewCoordinator> = LazyLock::new(ReviewCoordinator::default);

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
    pub link: WorkspaceScmLinkRow,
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
    let mut prompt_source = None;
    let mut agent = (None, None);
    let mut setup_result = None;
    let mut setup_skipped = false;
    if out.outcome == ReviewOutcome::Created {
        // The level is pinned by the link; this is what the picker shows.
        db.set_app_setting(&format!("permission_level:{session}"), "review")
            .map_err(|e| e.to_string())?;
        let _ = app.emit(LINK_UPDATED_EVENT, &out.link);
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
        drop(db);
        put_on_agent(
            state,
            &out.workspace.id,
            session,
            backend_id.as_deref(),
            model.as_deref(),
        )
        .await?;
        let _ = app.emit(LINK_UPDATED_EVENT, &out.link);
        let template = settings.template(request.prompt.as_deref());
        prompt_source = Some(template.source);
        agent = (backend_id.clone(), model.clone());
        let prompt = out
            .prompt(&template.text, request.note.as_deref())
            .ok_or("The pull request was not looked up")?;
        REVIEWS.begin(session, &out.workspace.id, head);
        let sent = super::scheduling::dispatch_prompt_with(
            app.clone(),
            session.to_string(),
            prompt,
            super::scheduling::DispatchOptions {
                backend_id,
                model,
                effort: request.effort,
                permission_level: Some("review".to_string()),
                ..Default::default()
            },
        )
        .await;
        if let Err(e) = sent {
            REVIEWS.cancel(session);
            return Err(e);
        }
    }

    let (backend_id, model) = agent;
    Ok(ReviewWorkspaceResult {
        outcome: out.outcome,
        workspace: out.workspace,
        default_session_id: out.default_session_id,
        is_fork: out.is_fork,
        head_sha: out.head_sha,
        link: out.link,
        setup_result,
        setup_skipped,
        prompt_source,
        model,
        backend_id,
    })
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
    state: &'a AppState,
    provider: &'a str,
    info: WorkspaceInfo,
}

#[async_trait]
impl StopSessions for AppReviewHost<'_> {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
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
        || REVIEWS.has_live_children(chat_session_id, Instant::now())
}

// ----- the review turn -----

/// The review a chat turn carries out, watched to its end. The rules are
/// core's, in `claudette::ops::review_turns`.
#[derive(Debug)]
pub(crate) struct ReviewTurn {
    session: String,
    turn: review_turns::ReviewTurn,
}

impl ReviewTurn {
    pub(crate) fn claim(chat_session_id: &str) -> Option<Self> {
        REVIEWS
            .claim(chat_session_id, Instant::now())
            .map(|turn| Self {
                session: chat_session_id.to_string(),
                turn,
            })
    }

    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        REVIEWS.observe(&self.session, &mut self.turn, event, Instant::now());
    }

    /// The turn's event stream closed. Settles the review in the background;
    /// never blocks the stream.
    pub(crate) fn finish(self, app: &AppHandle) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let waits = waits_on_user(state.agents.read().await.get(&self.session));
            let recorded = Database::open(&state.db_path)
                .and_then(|db| REVIEWS.finish(&db, &self.session, self.turn, waits));
            match recorded {
                Ok(Some(link)) => {
                    let _ = app.emit(LINK_UPDATED_EVENT, &link);
                }
                Ok(None) => {}
                Err(e) => tracing::error!(
                    target: "claudette::workspace",
                    chat_session_id = %self.session,
                    error = %e,
                    "could not record the reviewed commit"
                ),
            }
        });
    }
}

/// Whether the session stopped on a plan to approve or a question to answer:
/// its turn has only paused, however its `Result` reads.
fn waits_on_user(session: Option<&AgentSessionState>) -> bool {
    session.is_some_and(|s| s.needs_attention || !s.pending_permissions.is_empty())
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
            super::scm::fetch_branch_scm_results(registry, scm_semaphore, provider, branch, info)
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
