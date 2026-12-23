//! The app's side of `claudette::workflow::workspace_turn`: what every turn
//! start of the app asks, and the watcher that gives turns back.

use std::time::Duration;

use claudette::agent_host::{LivenessInput, SessionLiveness};
use claudette::workflow::workspace_turn::{Editor, Live, StartedTurn};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{CmdResult, RUNTIME, executor, internal};
use crate::commands::factory::host::TauriHost;
use crate::state::{AppState, ClaudeRemoteControlLifecycle};

/// Emitted with [`WorkspaceTurnChanged`] when a bot that edits files begins or
/// is done.
const WORKSPACE_TURN_CHANGED_EVENT: &str = "workspace-turn-changed";

/// How soon a bot notices that the workspace is idle, and everybody else that
/// a bot is done.
const LOOK_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize)]
struct WorkspaceTurnChanged<'a> {
    workspace_id: &'a str,
}

/// Every session with a live agent entry.
pub(crate) async fn live_sessions(state: &AppState) -> Live {
    let agents = state.agents.read().await;
    let live = agents.iter().map(|(id, s)| {
        let input = LivenessInput {
            active_pid: s.active_pid,
            needs_attention: s.needs_attention,
            running_background_tasks: s.running_background_tasks.len(),
            background_wake_active: s.background_wake_active,
            steer_capable: s
                .persistent_session
                .as_ref()
                .is_some_and(|p| p.capabilities().steer_turn),
            remote_control: matches!(
                s.claude_remote_control.state,
                ClaudeRemoteControlLifecycle::Enabling
                    | ClaudeRemoteControlLifecycle::Ready
                    | ClaudeRemoteControlLifecycle::Connected
                    | ClaudeRemoteControlLifecycle::Reconnecting
            ),
        };
        (id.clone(), SessionLiveness::of(input))
    });
    live.collect()
}

/// Ask for a turn in the session, before anything is saved or sent for it.
/// Keep the result until `AppState.agents` shows the turn. Never call it while
/// holding that lock.
pub(crate) async fn begin_turn(
    state: &AppState,
    chat_session_id: &str,
) -> Result<StartedTurn, String> {
    let live = live_sessions(state);
    let begun = RUNTIME.turns.begin(&state.db_path, chat_session_id, live);
    begun.await.map_err(String::from)
}

/// [`begin_turn`] for a turn that an agent began by itself, so that it can only
/// be stopped. An editing bot waits for background tasks and Remote Control, so
/// there should be none while it works.
pub(crate) async fn begin_observed_turn(
    app: &AppHandle,
    chat_session_id: &str,
) -> Option<StartedTurn> {
    match begin_turn(&app.state::<AppState>(), chat_session_id).await {
        Ok(turn) => Some(turn),
        Err(e) => {
            tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "stopping a turn that began while a bot edits files");
            let host = TauriHost::for_app(app);
            let session = chat_session_id.to_string();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = host.stop_agent(&session).await {
                    tracing::warn!(target: "claudette::workflow", chat_session_id = %session, error = %e, "could not stop it");
                }
            });
            None
        }
    }
}

/// [`begin_turn`], waiting for as long as a bot edits files.
pub(crate) async fn wait_for_turn(state: &AppState, chat_session_id: &str) -> Option<StartedTurn> {
    loop {
        match begin_turn(state, chat_session_id).await {
            Ok(turn) => return Some(turn),
            Err(e) if claudette::workflow::workspace_turn::is_workspace_busy(&e) => {
                tokio::time::sleep(LOOK_EVERY).await;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "a turn was dropped");
                return None;
            }
        }
    }
}

/// The bot that edits files in the workspace now, if one does.
pub(crate) async fn workspace_editor(
    state: &AppState,
    workspace_id: &str,
) -> Result<Option<Editor>, String> {
    let live = live_sessions(state);
    let editor = RUNTIME.turns.editor(&state.db_path, workspace_id, live);
    editor.await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_workspace_turn(
    workspace_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<Editor>> {
    workspace_editor(&state, &workspace_id)
        .await
        .map_err(internal)
}

pub(super) fn emit_turn_changed(app: &AppHandle, workspace_id: &str) {
    let _ = app.emit(
        WORKSPACE_TURN_CHANGED_EVENT,
        &WorkspaceTurnChanged { workspace_id },
    );
    // Scheduled prompts that were held back are due.
    app.state::<AppState>().scheduler_notify.notify_one();
}

/// Looks after the bots that edit files, for as long as there are any. Every
/// way a turn can end is seen here, so none needs a call of its own.
pub(super) fn start_watcher(app: &AppHandle) {
    let executor = executor(app);
    tauri::async_runtime::spawn(async move {
        loop {
            if RUNTIME.turns.in_use() {
                // On its own task: a bot that is starting must not hold up the
                // release of another workspace.
                let look = executor.clone();
                tauri::async_runtime::spawn(async move {
                    look.settle_turns(chrono::Utc::now()).await;
                });
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}
