//! GUI side of scheduled runs waking a sleeping workspace
//! (`claudette::ops::scheduled_wake`): the send path's wake and the
//! scheduler loop's early wake. Decisions live in core; this applies them to
//! `AppState`.

use std::sync::Mutex;
use std::time::Instant;

use chrono::{DateTime, Utc};
use tauri::{AppHandle, Manager};

use claudette::db::Database;
use claudette::model::Workspace;
use claudette::ops::scheduled_wake::{self, FailedSend, SendOrigin};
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
    // Just after this send stamped `workspace_activity` (send.rs) and
    // before its wake: any later stamp is someone else's.
    let woke_at = Instant::now();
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
            &state.run_sends,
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
    if wake.run_woke {
        // Tell `sleep_again_if_send_fails` that this send owns the run
        // wake. Outside its scope (not a scheduled dispatch) nobody asks.
        let _ = SEND_RUN_WOKE.try_with(|owned| {
            *owned.lock().unwrap_or_else(|e| e.into_inner()) = Some(woke_at);
        });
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
                &state.run_sends,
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

tokio::task_local! {
    /// Set by [`wake_for_send`] when the send running in this scope owns
    /// its workspace's run wake ([`scheduled_wake::SendWake::run_woke`]):
    /// the instant just before its wake.
    static SEND_RUN_WOKE: Mutex<Option<Instant>>;
}

/// Run a scheduled send. If it fails and it owned its workspace's run wake
/// (it woke the workspace for the run, or claimed the early wake ahead of
/// it), put the workspace back to sleep with its original reason
/// ([`scheduled_wake::return_after_failed_send`]) and tear it down like a
/// hand sleep, instead of leaving it awake until the auto-sleep sweep gives
/// up on it.
pub(crate) async fn sleep_again_if_send_fails<F>(
    app: &AppHandle,
    chat_session_id: &str,
    send: F,
) -> Result<(), String>
where
    F: std::future::Future<Output = Result<(), String>>,
{
    let state = app.state::<AppState>();
    let Some(ws_id) = Database::open(&state.db_path)
        .ok()
        .and_then(|db| db.get_chat_session(chat_session_id).ok().flatten())
        .map(|session| session.workspace_id)
    else {
        return send.await;
    };
    let _in_flight = state.run_sends.enter(&ws_id);
    let (result, woke_at) = SEND_RUN_WOKE
        .scope(Mutex::new(None), async {
            let result = send.await;
            let woke_at =
                SEND_RUN_WOKE.with(|owned| *owned.lock().unwrap_or_else(|e| e.into_inner()));
            (result, woke_at)
        })
        .await;
    let (Err(_), Some(woke_at)) = (&result, woke_at) else {
        return result;
    };
    // Decide and sleep under the agents write lock, as the auto-sleep sweep
    // does, so a turn that starts meanwhile isn't killed by the teardown.
    let mut agents = state.agents.write().await;
    // The same in-memory rules as the auto-sleep sweep's `still_eligible`.
    let failed = FailedSend {
        run_woke: true,
        selected: state.selected_workspace_id.read().await.as_deref() == Some(ws_id.as_str()),
        agent_running: agents.values().any(|s| {
            s.workspace_id == ws_id
                && (crate::auto_sleep::session_busy(s)
                    || crate::auto_sleep::session_pending(s)
                    || s.persistent_session.is_some())
        }),
        other_sends: state.run_sends.others_in_flight(&ws_id),
        activity_since_wake: activity_since(
            state.workspace_activity.read().await.get(&ws_id).copied(),
            woke_at,
        ),
    };
    let slept = Database::open(&state.db_path)
        .map_err(|e| e.to_string())
        .and_then(|db| {
            let slept = scheduled_wake::return_after_failed_send(
                &db,
                TauriHooks::new(app.clone()).as_ref(),
                &state.run_wake_opens,
                &ws_id,
                failed,
            )
            .map_err(|e| e.to_string())?;
            Ok(if slept {
                Some(crate::commands::workspace_sleep::worktree_path_of(
                    &db, &ws_id,
                )?)
            } else {
                None
            })
        });
    match slept {
        Ok(Some(worktree_path)) => {
            let removed =
                crate::commands::workspace_sleep::take_workspace_sessions(&mut agents, &ws_id);
            drop(agents);
            crate::commands::workspace_sleep::teardown_slept_workspace(
                &ws_id,
                worktree_path.as_deref(),
                removed,
                app,
                &state,
            )
            .await;
            // The workspace may now have an early wake to plan for.
            state.scheduler_notify.notify_one();
        }
        Ok(None) => {}
        Err(error) => tracing::warn!(
            target: "claudette::scheduling",
            workspace_id = %ws_id,
            %error,
            "failed to return a workspace to sleep after a failed scheduled send"
        ),
    }
    result
}

/// Whether the workspace was stamped active (a send started in it, or it
/// was selected) after `woke_at`.
fn activity_since(last_activity: Option<Instant>, woke_at: Instant) -> bool {
    last_activity.is_some_and(|at| at > woke_at)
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
    /// Size of the future an `async fn` returns, without calling it.
    fn future_size3<A, B, C, R>(_: fn(A, B, C) -> R) -> usize {
        std::mem::size_of::<R>()
    }
    fn future_size4<A, B, C, D, R>(_: fn(A, B, C, D) -> R) -> usize {
        std::mem::size_of::<R>()
    }

    /// Regression (#1318): every scheduled run overflowed the 2 MiB tokio
    /// worker stack in debug builds. `send_chat_message`'s future (tens of
    /// KB) sat inline in each future of the scheduler chain, and each
    /// debug-build poll frame reserves several copies of the future it
    /// polls: about 2 MB of frames before the env provider's Lua compile.
    /// `dispatch_prompt_with` boxes the send and `dispatch_task_prompt_inner`
    /// boxes `create_workspace_inner`. Before the boxes: `dispatch_prompt_with`
    /// 69,472 and `dispatch_task_prompt` 73,888 bytes.
    #[test]
    fn scheduler_dispatch_futures_stay_small() {
        let with = future_size4(crate::commands::scheduling::dispatch_prompt_with);
        let inner = future_size3(crate::commands::scheduling::dispatch_task_prompt_inner);
        let task = future_size3(crate::commands::scheduling::dispatch_task_prompt);
        eprintln!(
            "dispatch_prompt_with={with} dispatch_task_prompt_inner={inner} dispatch_task_prompt={task}"
        );
        for (name, size) in [
            ("dispatch_prompt_with", with),
            ("dispatch_task_prompt_inner", inner),
            ("dispatch_task_prompt", task),
        ] {
            assert!(size <= 16 * 1024, "{name} future is {size} bytes");
        }
    }

    use std::time::{Duration, Instant};

    /// A stamp after this send's wake (another send entering the workspace,
    /// or a selection) blocks the return to sleep; this send's own earlier
    /// stamp doesn't.
    #[test]
    fn activity_after_the_wake_blocks_the_return_to_sleep() {
        let own_stamp = Instant::now();
        let woke_at = own_stamp + Duration::from_millis(1);
        assert!(!super::activity_since(None, woke_at));
        assert!(!super::activity_since(Some(own_stamp), woke_at));
        assert!(super::activity_since(
            Some(woke_at + Duration::from_millis(5)),
            woke_at
        ));
    }

    /// The wake instant is taken in `wake_for_send`, which `send.rs` calls
    /// after stamping `workspace_activity` for this send.
    #[test]
    fn send_stamps_activity_before_the_wake() {
        let src = include_str!("commands/chat/send.rs");
        let body = &src[src.find("pub async fn send_chat_message(").unwrap()..];
        let stamp = body.find(".workspace_activity").expect("activity stamp");
        let wake = body
            .find("crate::scheduled_wake::wake_for_send(")
            .expect("wake call");
        assert!(stamp < wake);
    }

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

    /// Scheduled dispatches run inside the scope that learns whether the
    /// send owned its run wake, so a failed one can return it to sleep.
    #[test]
    fn scheduled_dispatch_runs_inside_the_failed_send_scope() {
        let src = include_str!("commands/scheduling.rs");
        let body = &src[src
            .find("pub(crate) async fn dispatch_prompt_with(")
            .unwrap()..];
        assert!(body.contains("if scheduled_task_id.is_some() {"));
        assert!(body.contains("crate::scheduled_wake::sleep_again_if_send_fails("));
    }
}
