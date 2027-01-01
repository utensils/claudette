//! Posts the notice for a turn the provider moved to another model.

use std::path::Path;

use claudette::agent::{AgentEvent, model_switch};
use claudette::db::Database;
use tauri::{AppHandle, Emitter};

/// Save and show the notice when `event` is a model switch; otherwise do
/// nothing.
pub(super) fn post_notice(
    app: &AppHandle,
    db_path: &Path,
    event: &AgentEvent,
    workspace_id: &str,
    chat_session_id: &str,
) {
    let AgentEvent::Stream(stream) = event else {
        return;
    };
    let Some(message) =
        model_switch::notice(stream, workspace_id, chat_session_id, super::now_iso())
    else {
        return;
    };
    let saved = Database::open(db_path).and_then(|db| db.insert_chat_message(&message));
    if let Err(err) = saved {
        tracing::warn!(target: "claudette::chat", error = %err, "failed to save the model-switch notice");
    }
    let _ = app.emit("chat-system-message", &message);
}
