//! Changes (A2) on the desktop host: arms for the methods this area declares
//! (`claudette::model::capabilities::changes`) with the desktop among their
//! hosts. Only this area's work edits this file.
//!
//! Pull request status and creation go through the desktop's own SCM
//! commands (`commands::scm`), so a phone sees the same cache, provider
//! resolution, cache invalidation and missing-CLI events as the desktop UI.

#![cfg_attr(not(feature = "server"), allow(dead_code))]

use std::future::Future;
use std::sync::LazyLock;

use claudette::db::Database;
use claudette::ops::changes::{self, PullRequestGates, PullRequestHost};
use claudette::scm::types::PullRequest;
use claudette::scm::workspace_pr::NewPullRequest;
use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::commands::scm;
use crate::state::AppState;

/// Creates for one workspace run one at a time (exactly-once for retries).
static PR_GATES: LazyLock<PullRequestGates> = LazyLock::new(PullRequestGates::default);

/// Serve `method` if this area owns it on this host; `None` otherwise.
/// Add arms as `match method { "name" => Some(..), _ => None }`.
pub(super) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "list_workspace_commits" => Some(list_workspace_commits(app, params).await),
        "get_workspace_churn" => Some(get_workspace_churn(app, params)),
        "get_pr_status" => Some(get_pr_status(app, params).await),
        "create_pull_request" => Some(create_pull_request(app, params).await),
        _ => None,
    }
}

async fn list_workspace_commits(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let workspace_id = changes::workspace_id(params).map_err(|e| e.to_string())?;
    let limit = changes::commit_limit(params).map_err(|e| e.to_string())?;
    let db_path = app.state::<AppState>().db_path.clone();
    let db = Database::open(&db_path).map_err(|e| e.to_string())?;
    let commits = changes::workspace_commits(&db, &workspace_id, limit)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(commits).map_err(|e| e.to_string())
}

fn get_workspace_churn(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let ids = changes::churn_workspace_ids(params).map_err(|e| e.to_string())?;
    let rows = changes::workspace_churn(&app.state::<AppState>().db_path, &ids)
        .map_err(|e| e.to_string())?;
    serde_json::to_value(rows).map_err(|e| e.to_string())
}

/// The desktop SCM panel's own read (`load_scm_detail`, 10 s cache).
async fn get_pr_status(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let workspace_id = changes::workspace_id(params).map_err(|e| e.to_string())?;
    let detail = scm::load_scm_detail(workspace_id, app.state::<AppState>()).await?;
    let status = changes::PrStatus::new(
        detail.workspace_id,
        detail.provider,
        detail.pull_request,
        detail.ci_checks,
        detail.error,
    );
    serde_json::to_value(status).map_err(|e| e.to_string())
}

async fn create_pull_request(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let workspace_id = changes::workspace_id(params).map_err(|e| e.to_string())?;
    let request = changes::new_pull_request(params).map_err(|e| e.to_string())?;
    let host = DesktopScm { app };
    let out = changes::create_pull_request_once(&host, &PR_GATES, &workspace_id, &request)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(out).map_err(|e| e.to_string())
}

/// The desktop's SCM commands as [`PullRequestHost`].
struct DesktopScm<'a> {
    app: &'a AppHandle,
}

impl PullRequestHost for DesktopScm<'_> {
    /// `scm_refresh`: drops the cached detail and fetches it again.
    fn current_pull_request(
        &self,
        workspace_id: &str,
    ) -> impl Future<Output = Result<Option<PullRequest>, String>> + Send {
        let app = self.app.clone();
        let workspace_id = workspace_id.to_string();
        async move {
            let detail = scm::scm_refresh(workspace_id, app.state::<AppState>()).await?;
            // A missing CLI is reported as `scm_create_pr` reports it.
            changes::pr_lookup(detail.pull_request, detail.error)
                .map_err(|err| crate::missing_cli::handle_err(&app, &err).unwrap_or(err))
        }
    }

    /// `scm_create_pr`, exactly as the desktop's "Create PR" calls it.
    fn open_pull_request(
        &self,
        workspace_id: &str,
        request: &NewPullRequest,
    ) -> impl Future<Output = Result<PullRequest, String>> + Send {
        let app = self.app.clone();
        let workspace_id = workspace_id.to_string();
        let request = request.clone();
        async move {
            scm::scm_create_pr(
                workspace_id,
                request.title,
                request.body,
                request.base,
                request.draft,
                app.clone(),
                app.state::<AppState>(),
            )
            .await
        }
    }
}
