//! Live child-process view for a chat (Tasks panel). The sampler, diffing
//! and snapshot type live in `claudette::process_watch`; this module only
//! wires them to `AppState`, the Tauri event bus and a command.

use claudette::agent::AgentEvent;
use claudette::process_watch::{
    ChildProcessSnapshot, ChildProcessWatch, EVENT_NAME, SAMPLE_INTERVAL, watch_root,
};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::broadcast::Receiver;

use crate::state::AppState;

/// Start (or restart) the sampler for a chat whose agent `root_pid` just
/// began a turn. It stops by itself once the chat has neither a running
/// turn nor a running background task, or the process exits.
pub(crate) fn watch(
    app: &AppHandle,
    chat_session_id: &str,
    root_pid: u32,
    exited: Option<Receiver<AgentEvent>>,
) {
    let Some(registry) = app.try_state::<ChildProcessWatch>() else {
        return;
    };
    let active_app = app.clone();
    let active_id = chat_session_id.to_string();
    let emit_app = app.clone();
    registry.start(
        chat_session_id,
        root_pid,
        exited,
        SAMPLE_INTERVAL,
        claudette::process_tree::descendants,
        move || {
            let app = active_app.clone();
            let id = active_id.clone();
            async move { is_active(&app, &id, root_pid).await }
        },
        move |snapshot: &ChildProcessSnapshot| {
            let _ = emit_app.emit(EVENT_NAME, snapshot);
        },
    );
}

async fn is_active(app: &AppHandle, chat_session_id: &str, root_pid: u32) -> bool {
    let state = app.state::<AppState>();
    let agents = state.agents.read().await;
    agents.get(chat_session_id).is_some_and(|session| {
        watch_root(
            session.persistent_session.as_ref().map(|ps| ps.pid()),
            session.active_pid,
            !session.running_background_tasks.is_empty(),
        ) == Some(root_pid)
    })
}

/// The latest child-process snapshot for a chat; empty when idle.
#[tauri::command]
pub fn list_chat_child_processes(
    chat_session_id: String,
    watch: State<'_, ChildProcessWatch>,
) -> ChildProcessSnapshot {
    watch.snapshot(&chat_session_id)
}
