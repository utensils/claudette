//! Sleep / wake commands for a workspace.
//!
//! Sleeping keeps the worktree, branch and chat history, but stops what this
//! process runs for the workspace: agent processes (in-flight turns and the
//! idle persistent CLI), env-provider and file watchers. The persisted flag
//! (`claudette::ops::workspace_sleep`) makes the background loops skip the
//! workspace: SCM / CI polling and branch reconcile. A scheduled task still
//! fires and wakes the workspace for the run only (`crate::scheduled_wake`).
//! The frontend closes the workspace's terminals when it sees the flag.
//!
//! Waking only clears the flag. Everything stopped here comes back lazily:
//! the next chat turn respawns the agent with `--resume`, terminals respawn
//! when their panes are needed again, and env resolves on selection.

use std::path::Path;

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::model::SleepReason;
use claudette::ops::workspace_sleep;

use crate::ops_hooks::TauriHooks;
use crate::state::AppState;

#[tauri::command]
#[tracing::instrument(
    target = "claudette::workspace",
    skip(app, state),
    fields(workspace_id = %id),
)]
pub async fn sleep_workspace(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    sleep_workspace_inner(&id, &app, &state).await
}

#[tauri::command]
#[tracing::instrument(
    target = "claudette::workspace",
    skip(app, state),
    fields(workspace_id = %id),
)]
pub async fn wake_workspace(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<bool, String> {
    wake_workspace_inner(&id, &app, &state).await
}

/// The user marked a workspace unread by hand. Auto-sleep then keeps it
/// awake until it is opened again, as for a result the user hasn't seen.
/// In memory only, like the UI's unread dot.
#[tauri::command]
pub fn mark_workspace_unread(id: String) {
    crate::auto_sleep::ACTIVITY.mark_unread(&id);
}

/// Put a workspace to sleep by hand ([`SleepReason::User`]) and stop
/// everything this process runs for it.
///
/// The flag is written first, so a background loop that ticks during the
/// teardown already sees the workspace as asleep.
pub(crate) async fn sleep_workspace_inner(
    id: &str,
    app: &AppHandle,
    state: &AppState,
) -> Result<(), String> {
    let worktree_path = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        workspace_sleep::sleep(
            &db,
            TauriHooks::new(app.clone()).as_ref(),
            id,
            SleepReason::User,
        )
        .map_err(|e| e.to_string())?;
        worktree_path_of(&db, id)?
    };

    let removed = take_workspace_sessions(&mut *state.agents.write().await, id);
    teardown_slept_workspace(id, worktree_path.as_deref(), removed, app, state).await;
    Ok(())
}

/// A workspace's worktree path, read after its sleep flag was written.
pub(crate) fn worktree_path_of(db: &Database, id: &str) -> Result<Option<String>, String> {
    Ok(db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == id)
        .and_then(|w| w.worktree_path))
}

/// Stop everything this process runs for a workspace whose sleep flag is
/// already written: the agent sessions `removed` from `AppState.agents`
/// (see [`take_workspace_sessions`]), env and file watchers. Shared by the
/// hand sleep and the auto-sleep sweep (`crate::auto_sleep`), so both tear
/// down the same way.
pub(crate) async fn teardown_slept_workspace(
    id: &str,
    worktree_path: Option<&str>,
    removed: Vec<(String, crate::state::AgentSessionState)>,
    app: &AppHandle,
    state: &AppState,
) {
    stop_workspace_agents(removed, state).await;

    if let Some(wt_path) = worktree_path {
        if let Some(watcher) = state.env_watcher.read().await.as_ref() {
            watcher.unregister(Path::new(wt_path), None);
        }
        // The watcher is gone, so a cached env could go stale while the
        // workspace sleeps. Drop it and resolve fresh on wake.
        state.env_cache.invalidate(Path::new(wt_path), None);
    }
    if let Some(watcher) = state.file_watcher.read().await.as_ref() {
        watcher.unregister_workspace(id);
    }

    crate::tray::rebuild_tray(app);
}

/// Wake a workspace. Returns whether it was asleep.
///
/// Cheap when the workspace is already awake (one UPDATE, no events), so
/// callers can wake unconditionally before doing work in a workspace.
pub(crate) async fn wake_workspace_inner(
    id: &str,
    app: &AppHandle,
    state: &AppState,
) -> Result<bool, String> {
    let woke = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        workspace_sleep::wake(&db, TauriHooks::new(app.clone()).as_ref(), id)
            .map_err(|e| e.to_string())?
    };
    if woke {
        // Poll SCM on the next tick instead of waiting out the tier
        // interval, and let the scheduler re-read its deadlines.
        state.scm_last_polled.write().await.remove(id);
        state.scheduler_notify.notify_one();
    }
    Ok(woke)
}

/// Remove every agent session of `workspace_id` from `agents` (the
/// caller holds the write lock), for [`teardown_slept_workspace`].
pub(crate) fn take_workspace_sessions(
    agents: &mut std::collections::HashMap<String, crate::state::AgentSessionState>,
    workspace_id: &str,
) -> Vec<(String, crate::state::AgentSessionState)> {
    let keys: Vec<String> = agents
        .iter()
        .filter(|(_, s)| s.workspace_id == workspace_id)
        .map(|(k, _)| k.clone())
        .collect();
    keys.into_iter()
        .filter_map(|k| agents.remove(&k).map(|s| (k, s)))
        .collect()
}

/// Stop every agent process of the sessions `removed` from
/// `AppState.agents`, dropping their in-memory state.
///
/// Unlike `stop_agent`, this also kills the idle persistent CLI, its
/// remote-control monitor and the MCP bridge (dropped with the state).
/// The resume id and turn count live in `chat_sessions`, so the next turn
/// continues the conversation with `--resume`, as after an app restart.
async fn stop_workspace_agents(
    removed: Vec<(String, crate::state::AgentSessionState)>,
    state: &AppState,
) {
    if removed.is_empty() {
        return;
    }

    let db = Database::open(&state.db_path).ok();
    for (chat_session_id, session) in removed {
        state.drain_mcp_replies_for_session(&chat_session_id).await;

        let mid_turn = session.active_pid.is_some();
        for pid in agent_pids(&session) {
            if let Err(err) = claudette::agent::stop_agent(pid).await {
                tracing::debug!(
                    target: "claudette::workspace",
                    pid,
                    error = %err,
                    "agent process already gone on sleep"
                );
            }
        }
        if let Some(db) = db.as_ref()
            && !session.session_id.is_empty()
        {
            // An interrupted turn is a failed session; an idle one ended
            // cleanly.
            let _ = db.end_agent_session(
                &session.session_id,
                claudette::model::EndReason::for_sleep(mid_turn),
            );
        }
    }
}

/// Every OS process an agent session can own, deduplicated.
fn agent_pids(session: &crate::state::AgentSessionState) -> Vec<u32> {
    let mut pids = Vec::new();
    for pid in [
        session.persistent_session.as_ref().map(|ps| ps.pid()),
        session.active_pid,
        session.claude_remote_control_monitor_pid,
    ]
    .into_iter()
    .flatten()
    {
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    pids
}
