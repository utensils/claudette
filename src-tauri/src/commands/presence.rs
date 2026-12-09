//! Presence of the person at this computer (#1127). Thin wrappers over
//! `claudette::presence`; guests report theirs with the `presence.update`
//! remote method instead.

use claudette::presence::{LOCAL_PARTICIPANT, PresenceReport, WorkspacePresence};
use tauri::AppHandle;

/// Say the local user is in `workspace_id` (and, optionally, which chat,
/// whether they are typing, and whether a terminal has focus). Returns
/// the workspace's presence. The window calls this every
/// `claudette::presence::REPORT_INTERVAL` while it shows a workspace.
#[tauri::command]
pub async fn presence_report_local(
    app: AppHandle,
    workspace_id: String,
    chat_session_id: Option<String>,
    typing: bool,
    in_terminal: bool,
) -> Result<WorkspacePresence, String> {
    if workspace_id.is_empty() {
        return Err("missing workspace_id".into());
    }
    let report = PresenceReport {
        workspace_id,
        chat_session_id: chat_session_id.filter(|c| !c.is_empty()),
        typing,
        in_terminal,
    };
    Ok(crate::presence::hub(&app).report(LOCAL_PARTICIPANT, None, report))
}

/// The local user shows no workspace any more.
#[tauri::command]
pub async fn presence_leave_local(app: AppHandle) -> Result<(), String> {
    crate::presence::hub(&app).leave(LOCAL_PARTICIPANT);
    Ok(())
}
