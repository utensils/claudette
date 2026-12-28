//! "Allow for this workspace": let an untrusted workspace's own scripts, env
//! providers and agent config run (`claudette::code_trust`).
//!
//! The banner and paired devices allow directly: a person clicked there. The
//! local socket can't tell a person from an agent that runs the `claudette`
//! CLI, so a request from it waits for an answer in the app ([`ipc_allow`]).

use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::ops::code_trust::{self, StopSessions};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::oneshot;

use crate::ipc_documents::Caller;
use crate::ops_hooks::TauriHooks;
use crate::state::AppState;

/// Emitted with an [`AllowRequest`]; the app asks the user.
const REQUESTED_EVENT: &str = "allow-code-requested";
/// Emitted with `{ request_id }` when nobody waits for the answer any more.
const CLOSED_EVENT: &str = "allow-code-request-closed";
/// How long a request from the CLI waits for the user.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[tauri::command]
#[tracing::instrument(
    target = "claudette::workspace",
    skip(app, state),
    fields(workspace_id = %id),
)]
pub async fn allow_workspace_code(
    id: String,
    head_sha: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    allow(&id, &head_sha, &app, &state).await
}

/// The commit the workspace is on, shown before the user allows it.
#[tauri::command]
pub async fn workspace_code_head(id: String, state: State<'_, AppState>) -> Result<String, String> {
    head(&id, &state).await
}

pub(crate) async fn head(id: &str, state: &AppState) -> Result<String, String> {
    let mut db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    code_trust::head(&mut db, id)
        .await
        .map_err(|e| e.to_string())
}

/// Open the gate. Returns whether the workspace was untrusted.
///
/// A running agent keeps the config it started with. Its next turn sees that
/// the gate moved and restarts it on the same conversation.
async fn allow(
    id: &str,
    head_sha: &str,
    app: &AppHandle,
    state: &AppState,
) -> Result<bool, String> {
    let mut db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let hooks = TauriHooks::new(app.clone());
    let changed = code_trust::allow(&mut db, hooks.as_ref(), id, head_sha)
        .await
        .map_err(|e| e.to_string())?;
    if let Ok(Some((_, Some(worktree)))) = db.workspace_code_trust(id) {
        state.env_cache.invalidate(Path::new(&worktree), None);
    }
    Ok(changed)
}

// ----- requests from the local socket -----

#[derive(Debug, Clone, Serialize)]
struct AllowRequest {
    request_id: String,
    workspace_id: String,
    workspace_name: String,
    head_sha: String,
}

/// How a request ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Allowed { changed: bool },
    Failed(String),
    Declined,
    TimedOut,
}

/// The one request waiting for the user. One at a time, so that a program
/// asking again and again can't stack up dialogs.
#[derive(Default)]
struct Waiting(Mutex<Option<(AllowRequest, oneshot::Sender<Answer>)>>);

impl Waiting {
    /// Show `request` through `announce` and wait for its answer.
    async fn ask(
        &self,
        request: AllowRequest,
        timeout: Duration,
        announce: impl FnOnce(&AllowRequest),
    ) -> Result<Answer, String> {
        let (tx, rx) = oneshot::channel();
        {
            let mut slot = self.0.lock().map_err(|e| e.to_string())?;
            if slot.is_some() {
                return Err(
                    "Claudette is already asking you to allow a workspace's code. \
                            Answer that first."
                        .into(),
                );
            }
            *slot = Some((request.clone(), tx));
        }
        announce(&request);
        match tokio::time::timeout(timeout, rx).await {
            Ok(answer) => answer.map_err(|_| "The request was dropped".to_string()),
            Err(_) => {
                self.take(&request.request_id);
                Ok(Answer::TimedOut)
            }
        }
    }

    /// The waiting request with this id, which then no longer waits.
    fn take(&self, request_id: &str) -> Option<(AllowRequest, oneshot::Sender<Answer>)> {
        let mut slot = self.0.lock().ok()?;
        slot.take_if(|(request, _)| request.request_id == request_id)
    }
}

static WAITING: LazyLock<Waiting> = LazyLock::new(Waiting::default);

/// Whether this caller has to ask the user in the app. Anything can connect to
/// the local socket, including an agent in the untrusted workspace itself.
fn must_ask(caller: Caller) -> bool {
    match caller {
        Caller::LocalCli => true,
        Caller::PairedRemote => false,
    }
}

/// `allow_workspace_code` over the local socket or from a paired device.
pub(crate) async fn ipc_allow(
    app: &AppHandle,
    caller: Caller,
    workspace_id: &str,
    head_sha: Option<&str>,
) -> Result<Value, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or("App state is not ready")?;
    if !must_ask(caller) {
        let head_sha = head_sha.ok_or("missing head_sha")?;
        let changed = allow(workspace_id, head_sha, app, &state).await?;
        return Ok(json!({ "changed": changed }));
    }

    let workspace = Database::open(&state.db_path)
        .and_then(|db| db.list_workspaces())
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or("Workspace not found")?;
    if workspace.code_trust.is_trusted() {
        return Ok(json!({ "changed": false }));
    }
    let request = AllowRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        workspace_name: workspace.name,
        // What the dialog shows, whatever the caller sent.
        head_sha: head(workspace_id, &state).await?,
    };
    let request_id = request.request_id.clone();
    let answer = WAITING
        .ask(request, ANSWER_TIMEOUT, |request| {
            let _ = app.emit(REQUESTED_EVENT, request);
            // Visible, but without taking the focus from what the user does.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ =
                    window.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        })
        .await?;
    let _ = app.emit(CLOSED_EVENT, json!({ "request_id": request_id }));
    match answer {
        Answer::Allowed { changed } => Ok(json!({ "changed": changed })),
        Answer::Failed(error) => Err(error),
        Answer::Declined => Err("Declined in the Claudette app. The code stays off.".into()),
        Answer::TimedOut => Err("Nobody answered in the Claudette app. The code stays off.".into()),
    }
}

/// The user's answer to a request from the local socket. Resolves to whether
/// the workspace was untrusted; `false` when they declined.
#[tauri::command]
pub async fn answer_allow_code_request(
    request_id: String,
    allowed: bool,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    let (request, reply) = WAITING
        .take(&request_id)
        .ok_or("This request is no longer waiting for an answer")?;
    if !allowed {
        let _ = reply.send(Answer::Declined);
        return Ok(false);
    }
    let result = allow(&request.workspace_id, &request.head_sha, &app, &state).await;
    let _ = reply.send(match &result {
        Ok(changed) => Answer::Allowed { changed: *changed },
        Err(error) => Answer::Failed(error.clone()),
    });
    result
}

// ----- stopping what runs -----

/// Stops a workspace's agents and terminals before its code is replaced.
pub(crate) struct WorkspaceSessions<'a>(pub &'a AppState);

impl WorkspaceSessions<'_> {
    /// Stop the agents, idle ones and what they started included. Their
    /// conversations can still be resumed. Terminals stay open.
    pub(crate) async fn stop_agents(&self, workspace_id: &str) {
        // An editing bot keeps the workspace until its commands are gone.
        super::chat::background_stop::end_editing_bots_quietly(self.0, workspace_id).await;
        super::workspace_sleep::kill_agent_trees(workspace_id, self.0).await;
        super::workspace_sleep::stop_workspace_agents(workspace_id, self.0).await;
    }
}

#[async_trait::async_trait]
impl StopSessions for WorkspaceSessions<'_> {
    async fn stop_sessions(&self, workspace_id: &str) -> Result<(), String> {
        self.stop_agents(workspace_id).await;
        crate::pty::close_workspace_ptys(workspace_id, self.0).await;
        Ok(())
    }
}

#[cfg(test)]
#[path = "workspace_code_trust_tests.rs"]
mod tests;
