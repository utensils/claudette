//! The bridge sink's half of the `doc_*` tools (#1089). The work is in
//! `claudette::agent_mcp::documents`; this module supplies the identity from
//! the sink (D13), runs the call on a blocking thread with a fresh database
//! connection, and emits `document-changed` after a write.

use std::path::PathBuf;

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::documents::{DocCallContext, handle, harness_label};
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use claudette::db::Database;
use tauri::{AppHandle, Manager};

use crate::document_events::{DocumentChangedPayload, emit_document_changed};
use crate::state::AppState;

pub(crate) async fn handle_document_payload(
    app: AppHandle,
    db_path: PathBuf,
    workspace_id: String,
    chat_session_id: String,
    harness: AgentBackendRuntimeHarness,
    payload: BridgePayload,
) -> BridgeResponse {
    // The user message that started this turn: the chat link stored on the
    // version (same anchor `send_to_user` and `present_conclusion` use).
    let chat_message_id = {
        let state = app.state::<AppState>();
        let agents = state.agents.read().await;
        agents
            .get(&chat_session_id)
            .and_then(|s| s.last_user_msg_id.clone())
    };
    let ctx = DocCallContext {
        harness: harness_label(harness).to_string(),
        workspace_id: workspace_id.clone(),
        chat_session_id: chat_session_id.clone(),
        chat_message_id,
    };
    let root = claudette::path::documents_dir();
    let joined = tokio::task::spawn_blocking(move || {
        Database::open(&db_path)
            .map(|db| handle(&db, root, &ctx, payload))
            .map_err(|e| e.to_string())
    })
    .await;
    let outcome = match joined {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(e)) => return internal(format!("Could not open the database: {e}")),
        Err(e) => return internal(format!("The document call failed: {e}")),
    };
    if let Some(change) = outcome.change {
        emit_document_changed(
            &app,
            &DocumentChangedPayload::from_agent(change, &workspace_id, &chat_session_id),
        );
    }
    outcome.response
}

fn internal(message: String) -> BridgeResponse {
    tracing::warn!(target: "claudette::agent_mcp", %message, "document tool failed");
    BridgeResponse::err_data(
        message.clone(),
        serde_json::json!({ "error": "internal", "message": message }),
    )
}
