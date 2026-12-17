//! GUI side of scheduled runs waking a sleeping workspace
//! (`claudette::ops::scheduled_wake`): the send path's wake and the
//! scheduler loop's early wake. Decisions live in core; this applies them to
//! `AppState`.

use chrono::{DateTime, Utc};
use tauri::AppHandle;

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
