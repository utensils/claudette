//! The bridge sink's half of the `doc_*` tools (`doc_guide`, `doc_search`,
//! `doc_create`, `doc_edit`, `doc_replace`, `doc_get`, `doc_versions`,
//! `doc_update_meta`):
//! the work is `claudette::agent_mcp::documents::handle`; this supplies the
//! caller's identity from the sink, runs it on a fresh connection off the
//! async runtime, and tells the UI which document changed.

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::documents::{DocCallContext, handle, harness_label};
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use claudette::db::Database;

use super::documents::DocsUpdate;
use super::{Event, Worker};

pub async fn handle_payload(
    w: &Worker,
    workspace_id: &str,
    chat_session_id: &str,
    harness: AgentBackendRuntimeHarness,
    payload: BridgePayload,
) -> BridgeResponse {
    // The user message that started this turn (the chat link on the version).
    let chat_message_id = w
        .runtime
        .turn_anchor
        .lock()
        .ok()
        .and_then(|m| m.get(chat_session_id).cloned());
    let ctx = DocCallContext {
        harness: harness_label(harness).to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        chat_message_id,
    };
    let db_path = w.db_path.clone();
    let root = claudette::path::documents_dir();
    let joined = crate::backend::blocking(move || {
        Database::open(&db_path)
            .map(|db| handle(&db, root, &ctx, payload))
            .map_err(|e| e.to_string())
    })
    .await;
    let outcome = match joined {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return internal(format!("Could not open the database: {e}")),
        Err(e) => return internal(format!("The document call failed: {e}")),
    };
    if let Some(change) = outcome.change {
        w.emitter
            .emit(Event::Documents(Box::new(DocsUpdate::Changed {
                ids: vec![change.document_id],
                notice: None,
            })));
    }
    outcome.response
}

fn internal(message: String) -> BridgeResponse {
    tracing::warn!(target: "claudette_egui::mcp", %message, "document tool failed");
    BridgeResponse::err_data(
        message.clone(),
        serde_json::json!({ "error": "internal", "message": message }),
    )
}
