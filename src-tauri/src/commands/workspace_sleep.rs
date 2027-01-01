//! Sleep / wake commands for a workspace.
//!
//! Sleeping keeps the worktree, branch and chat history, but stops what this
//! process runs for the workspace: agent processes (in-flight turns and the
//! idle persistent CLI), env-provider and file watchers. The persisted flag
//! (`claudette::ops::workspace_sleep`) makes the background loops skip the
//! workspace: SCM / CI polling, branch reconcile and scheduled tasks. The
//! frontend closes the workspace's terminals when it sees the flag.
//!
//! Waking only clears the flag. Everything stopped here comes back lazily:
//! the next chat turn respawns the agent with `--resume`, terminals respawn
//! when their panes are needed again, and env resolves on selection.

use std::path::Path;

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::ops::workspace_sleep;

use crate::commands::chat::background_stop::{self, agent_pids};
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

/// Put a workspace to sleep and stop everything this process runs for it.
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
        workspace_sleep::set_sleeping(&db, TauriHooks::new(app.clone()).as_ref(), id, true)
            .map_err(|e| e.to_string())?;
        db.list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == id)
            .and_then(|w| w.worktree_path)
    };

    // Bots first: their runs end as stopped, and nothing starts one again in a
    // sleeping workspace. Only a workflow that waits for the owner is kept.
    crate::commands::workflow::sleep_workspace_runs(app, id).await;
    background_stop::end_editing_bots(
        app,
        id,
        background_stop::Ending::MayGoOn,
        claudette::model::EndReason::for_sleep,
    )
    .await;
    stop_workspace_agents(id, state).await;

    if let Some(ref wt_path) = worktree_path {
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
    Ok(())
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
        workspace_sleep::set_sleeping(&db, TauriHooks::new(app.clone()).as_ref(), id, false)
            .map_err(|e| e.to_string())?
    };
    if woke {
        // Poll SCM on the next tick instead of waiting out the tier
        // interval, and let the scheduler fire any task held while asleep.
        state.scm_last_polled.write().await.remove(id);
        state.scheduler_notify.notify_one();
    }
    Ok(woke)
}

/// Stop every agent process belonging to `workspace_id` and drop its
/// in-memory session state.
///
/// Unlike `stop_agent`, this also kills the idle persistent CLI, its
/// remote-control monitor and the MCP bridge (dropped with the state).
/// The resume id and turn count live in `chat_sessions`, so the next turn
/// continues the conversation with `--resume`, as after an app restart.
pub(super) async fn stop_workspace_agents(workspace_id: &str, state: &AppState) {
    let removed: Vec<(String, crate::state::AgentSessionState)> = {
        let mut agents = state.agents.write().await;
        let keys: Vec<String> = agents
            .iter()
            .filter(|(_, s)| s.workspace_id == workspace_id)
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|k| agents.remove(&k).map(|s| (k, s)))
            .collect()
    };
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

/// Kill the workspace's agent processes with everything they started, such as
/// MCP servers and background commands. [`stop_workspace_agents`] signals only
/// the agents themselves on Unix.
pub(super) async fn kill_agent_trees(workspace_id: &str, state: &AppState) {
    let roots: Vec<i32> = state
        .agents
        .read()
        .await
        .values()
        .filter(|s| s.workspace_id == workspace_id)
        .flat_map(agent_pids)
        .map(|pid| pid as i32)
        .collect();
    if !roots.is_empty() {
        let _ = tokio::task::spawn_blocking(move || {
            crate::subprocess_cleanup::kill_processes_with_descendants(&roots, 100);
        })
        .await;
    }
}
