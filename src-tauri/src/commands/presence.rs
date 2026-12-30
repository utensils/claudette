//! Presence of the person at this computer (#1127). Thin wrappers over
//! `claudette::presence`; guests report theirs with the `presence.update`
//! remote method instead.

use claudette::db::Database;
use claudette::presence::{LOCAL_PARTICIPANT, PresenceReport, WorkspacePresence};
use tauri::AppHandle;

use crate::state::AppState;

/// Say the local user is in `workspace_id` (and, optionally, which chat,
/// whether they are typing, and whether a terminal has focus). Returns
/// the workspace's presence. The window calls this every
/// `claudette::presence::REPORT_INTERVAL` while it shows a workspace.
#[tauri::command]
pub async fn presence_report_local(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    workspace_id: String,
    chat_session_id: Option<String>,
    typing: bool,
    in_terminal: bool,
) -> Result<WorkspacePresence, String> {
    let report = PresenceReport {
        workspace_id,
        chat_session_id: chat_session_id.filter(|c| !c.is_empty()),
        typing,
        in_terminal,
    };
    // The hub checks the workspace exists and drops a chat outside it, as
    // for a guest's report: scoped guests see this report too.
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    crate::presence::hub(&app).report(LOCAL_PARTICIPANT, None, report, &db)
}

/// The local user shows no workspace any more.
#[tauri::command]
pub async fn presence_leave_local(app: AppHandle) -> Result<(), String> {
    crate::presence::hub(&app).leave(LOCAL_PARTICIPANT);
    Ok(())
}
