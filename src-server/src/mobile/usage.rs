//! Usage (A3) on the headless server: arms for the methods this area declares
//! (`claudette::model::capabilities::usage`) with the server among their
//! hosts. Only this area's work edits this file.
//!
//! The server serves what its database alone answers (the usage
//! summary). Plan limits, the model list and photo sends are
//! desktop-only (D4): the server holds none of the desktop's usage caches
//! or backend settings, and its send path takes no attachments.

use std::sync::Arc;

use claudette::ops::usage as ops_usage;
use serde_json::Value;

use crate::ws::ServerState;

/// Serve `method` if this area owns it on this host; `None` otherwise.
pub(super) async fn dispatch(
    state: &Arc<ServerState>,
    method: &str,
    _params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "get_usage_summary" => Some(
            ops_usage::usage_summary(&state.db_path)
                .map_err(|e| e.to_string())
                .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string())),
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn serves_the_summary_and_leaves_desktop_methods_alone() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("t.db");
        claudette::db::Database::open(&db_path).unwrap();
        let state = Arc::new(ServerState::new(db_path, dir.path().to_path_buf()));

        let summary = dispatch(&state, "get_usage_summary", &Value::Null)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(summary["today"]["cost_usd"], 0.0);
        assert!(summary.get("30d").is_some());

        for m in ["get_plan_limits", "list_models", "send_chat_photos"] {
            assert!(dispatch(&state, m, &Value::Null).await.is_none(), "{m}");
        }
    }
}
