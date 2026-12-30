//! Changes (A2) on the headless server: arms for the methods this area declares
//! (`claudette::model::capabilities::changes`) with the server among their
//! hosts. Only this area's work edits this file.
//!
//! Pull request status and creation need SCM provider plugins, which this
//! server does not host, so they are desktop-only (decision D4).

use std::sync::Arc;

use claudette::db::Database;
use claudette::ops::changes;
use serde_json::Value;

use crate::ws::ServerState;

/// Serve `method` if this area owns it on this host; `None` otherwise.
/// Add arms as `match method { "name" => Some(..), _ => None }`.
pub(super) async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "list_workspace_commits" => Some(list_workspace_commits(state, params).await),
        "get_workspace_churn" => Some(get_workspace_churn(state, params)),
        _ => None,
    }
}

async fn list_workspace_commits(state: &ServerState, params: &Value) -> Result<Value, String> {
    let workspace_id = changes::workspace_id(params).map_err(|e| e.to_string())?;
    let limit = changes::commit_limit(params).map_err(|e| e.to_string())?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let commits = changes::workspace_commits(&db, &workspace_id, limit)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::to_value(commits).map_err(|e| e.to_string())
}

fn get_workspace_churn(state: &ServerState, params: &Value) -> Result<Value, String> {
    let ids = changes::churn_workspace_ids(params).map_err(|e| e.to_string())?;
    let rows = changes::workspace_churn(&state.db_path, &ids).map_err(|e| e.to_string())?;
    serde_json::to_value(rows).map_err(|e| e.to_string())
}
