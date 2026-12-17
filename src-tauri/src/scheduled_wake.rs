//! GUI side of scheduled runs waking a sleeping workspace
//! (`claudette::ops::scheduled_wake`): the send path's wake and the
//! scheduler loop's early wake. Decisions live in core; this applies them to
//! `AppState`.

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Manager};

use claudette::db::Database;
use claudette::model::Workspace;
use claudette::ops::scheduled_wake::{self, SendOrigin};
use claudette::sleep_settings::SleepSettings;

use crate::ops_hooks::TauriHooks;
use crate::state::AppState;

/// Wake `ws` as a send into it needs (see
/// [`scheduled_wake::wake_for_send`]). Returns whether the turn does its
/// per-workspace background work (registers the env-provider watcher).
pub(crate) async fn wake_for_send(
    ws: &Workspace,
    scheduled: bool,
    app: &AppHandle,
    state: &AppState,
) -> Result<bool, String> {
    let origin = SendOrigin {
        scheduled,
        by_owner: crate::commands::factory::orchestrator::by_the_owner(),
    };
    let wake = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        scheduled_wake::wake_for_send(
            &db,
            TauriHooks::new(app.clone()).as_ref(),
            &state.run_wake_opens,
            ws,
            origin,
            || is_selected(state, &ws.id),
        )
        .map_err(|e| e.to_string())?
    };
    if wake.force_scm_poll {
        state.scm_last_polled.write().await.remove(&ws.id);
    }
    if wake.notify_scheduler {
        state.scheduler_notify.notify_one();
    }
    Ok(wake.background_work)
}

/// One early-wake pass for the scheduler loop. Returns when the next one is
/// due, if any. Errors are logged: a failed pass is retried on the next
/// tick.
pub(crate) async fn wake_early(app: &AppHandle, state: &AppState) -> Option<DateTime<Utc>> {
    let result = Database::open(&state.db_path)
        .map_err(|e| e.to_string())
        .and_then(|db| {
            scheduled_wake::wake_early(
                &db,
                TauriHooks::new(app.clone()).as_ref(),
                &state.run_wake_opens,
                &SleepSettings::load(&db),
                Utc::now(),
                |id| is_selected(state, id),
            )
            .map_err(|e| e.to_string())
        });
    match result {
        Ok(pass) => {
            for id in &pass.woken {
                if is_selected(state, id) {
                    state.scm_last_polled.write().await.remove(id);
                }
            }
            pass.next_at
        }
        Err(error) => {
            tracing::warn!(
                target: "claudette::scheduling",
                %error,
                "early wake for scheduled runs failed"
            );
            None
        }
    }
}

/// Run a scheduled send. If it fails and the workspace was asleep before
/// it (so the send run-woke it and the turn never started), put the
/// workspace back to sleep with its original reason
/// ([`scheduled_wake::return_after_failed_send`]) instead of leaving it
/// awake until the auto-sleep sweep gives up on it.
pub(crate) async fn sleep_again_if_send_fails<F>(
    app: &AppHandle,
    chat_session_id: &str,
    send: F,
) -> Result<(), String>
where
    F: std::future::Future<Output = Result<(), String>>,
{
    let state = app.state::<AppState>();
    let before = Database::open(&state.db_path).ok().and_then(|db| {
        let ws_id = db.get_chat_session(chat_session_id).ok()??.workspace_id;
        let ws = db
            .list_workspaces()
            .ok()?
            .into_iter()
            .find(|w| w.id == ws_id)?;
        Some((ws.id, ws.sleeping, ws.worktree_path))
    });
    let result = send.await;
    let (Err(_), Some((ws_id, true, worktree_path))) = (&result, before) else {
        return result;
    };
    let selected = state.selected_workspace_id.read().await.as_deref() == Some(ws_id.as_str());
    let agent_running = state.agents.read().await.values().any(|s| {
        s.workspace_id == ws_id && (s.active_pid.is_some() || s.persistent_session.is_some())
    });
    let slept = Database::open(&state.db_path)
        .map_err(|e| e.to_string())
        .and_then(|db| {
            scheduled_wake::return_after_failed_send(
                &db,
                TauriHooks::new(app.clone()).as_ref(),
                &state.run_wake_opens,
                &ws_id,
                true,
                selected,
                agent_running,
            )
            .map_err(|e| e.to_string())
        });
    match slept {
        Ok(true) => {
            // No agent is running and a run wake registers no watcher, but
            // drop any as a hand sleep does, in case the user opened it
            // during the failed send.
            if let Some(wt) = worktree_path.as_deref() {
                if let Some(watcher) = state.env_watcher.read().await.as_ref() {
                    watcher.unregister(std::path::Path::new(wt), None);
                }
                state.env_cache.invalidate(std::path::Path::new(wt), None);
            }
            if let Some(watcher) = state.file_watcher.read().await.as_ref() {
                watcher.unregister_workspace(&ws_id);
            }
        }
        Ok(false) => {}
        Err(error) => tracing::warn!(
            target: "claudette::scheduling",
            workspace_id = %ws_id,
            %error,
            "failed to return a workspace to sleep after a failed scheduled send"
        ),
    }
    result
}

/// Whether `workspace_id` is the workspace on screen.
///
/// Called right after a run wake writes its marker. A `try_read` that fails
/// means `notify_workspace_selected` holds the lock to change the
/// selection; it records the open itself afterwards, when it already sees
/// the marker, so answering `false` loses nothing.
fn is_selected(state: &AppState, workspace_id: &str) -> bool {
    state
        .selected_workspace_id
        .try_read()
        .is_ok_and(|selected| selected.as_deref() == Some(workspace_id))
}

#[cfg(test)]
mod tests {
    /// The send path must route its wake through [`super::wake_for_send`]
    /// and register the env-provider watcher only when that says so: a run
    /// wake registers no watcher. Source-level pin, like the factory's
    /// `send_chat_message` call-shape tests.
    #[test]
    fn send_registers_the_env_watcher_only_with_background_work() {
        let src = include_str!("commands/chat/send.rs");
        let body = &src[src.find("pub async fn send_chat_message(").unwrap()..];
        assert!(
            body.contains("crate::scheduled_wake::wake_for_send("),
            "send_chat_message must wake through scheduled_wake::wake_for_send"
        );
        assert!(
            !body.contains("wake_workspace_inner("),
            "a full wake in the send path would undo the run wake"
        );
        let call = body
            .find("crate::commands::env::register_resolved_with_watcher(")
            .expect("watcher registration call");
        let gate = body[..call]
            .rfind("if background_work {")
            .expect("watcher registration must be gated on background_work");
        assert!(
            !body[gate..call].contains('}'),
            "the watcher call must sit directly inside the background_work gate"
        );
    }
}
