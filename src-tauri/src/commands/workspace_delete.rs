//! Non-blocking workspace deletion.
//!
//! Deleting a workspace used to await `git worktree remove --force`, agent
//! process teardown, and post-delete SQLite housekeeping (orphan-blob GC +
//! incremental vacuum) before returning from the Tauri command. On worktrees
//! with large build directories (`target/`, `node_modules/`), that hung the
//! Delete modal for tens of seconds.
//!
//! This module splits deletion into two phases:
//! 1. **Foreground (milliseconds):** validate `check_removable`, commit the
//!    atomic DB delete + frozen summary row (deferring housekeeping), and emit
//!    `workspaces-changed (Deleted)` so the UI and tray update immediately.
//! 2. **Background (`tokio::spawn`):** tear down agent processes, unregister
//!    watchers, clean up repo-scoped MCP state if it was the last workspace,
//!    stage-rename and unlink the worktree + delete the branch, and run the
//!    deferred SQLite housekeeping.

use std::path::Path;
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};

use claudette::db::{Database, PostDeleteHousekeeping};
use claudette::mcp_supervisor::McpSupervisor;
use claudette::ops::{OpsHooks, WorkspaceChangeKind, workspace as ops_workspace};

use crate::ops_hooks::TauriHooks;
use crate::state::{AgentSessionState, AppState};

enum DeleteCommit {
    AlreadyGone,
    Committed(DeleteCleanupPlan),
}

struct DeleteCleanupPlan {
    workspace_id: String,
    repo_id: String,
    repo_path: Option<String>,
    worktree_path: Option<String>,
    branch_name: String,
    was_last_workspace: bool,
    owed_housekeeping: PostDeleteHousekeeping,
}

/// Commit the workspace deletion in SQLite and gather everything the
/// background cleanup task needs. Runs inside `spawn_blocking` so SQLite I/O
/// never stalls a Tokio worker thread.
fn commit_delete_in_db(db_path: &Path, id: &str) -> Result<DeleteCommit, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;

    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let Some(ws) = workspaces.iter().find(|w| w.id == id) else {
        return Ok(DeleteCommit::AlreadyGone);
    };

    ops_workspace::check_removable(&db, id).map_err(|e| e.to_string())?;
    let repo_id = ws.repository_id.clone();
    let worktree_path = ws.worktree_path.clone();
    let branch_name = ws.branch_name.clone();

    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let repo_path = repos
        .iter()
        .find(|r| r.id == repo_id)
        .map(|r| r.path.clone());

    // Cascade deletes chat messages and terminal tabs. Materializes a frozen
    // summary row into `deleted_workspace_summaries` in the same transaction so
    // lifetime dashboard stats survive the cascade; orphan-blob GC, incremental
    // vacuum, and child-run log sweep are deferred to the background task.
    let owed_housekeeping = db
        .delete_workspace_with_summary_deferring_housekeeping(id)
        .map_err(|e| e.to_string())?;

    let remaining = db.list_workspaces().unwrap_or_default();
    let was_last_workspace = !remaining.iter().any(|w| w.repository_id == repo_id);

    Ok(DeleteCommit::Committed(DeleteCleanupPlan {
        workspace_id: id.to_string(),
        repo_id,
        repo_path,
        worktree_path,
        branch_name,
        was_last_workspace,
        owed_housekeeping,
    }))
}

/// Shared body of [`crate::commands::workspace::delete_workspace`].
pub(crate) async fn delete_workspace_inner(
    id: String,
    app: AppHandle,
    state: &AppState,
) -> Result<(), String> {
    let db_path = state.db_path.clone();
    let id_for_db = id.clone();
    let committed = tokio::task::spawn_blocking(move || commit_delete_in_db(&db_path, &id_for_db))
        .await
        .map_err(|e| format!("delete_workspace join error: {e}"))??;

    // Announce the delete through the shared hooks (rebuilds the tray and
    // emits `workspaces-changed { kind: "deleted" }`). Even when the row is
    // already gone, still announce it: a sidebar row can outlive its DB row
    // (a prior delete whose IPC response WebView2 dropped), and this event is
    // the backstop that reconciles that ghost away.
    TauriHooks::new(app.clone()).workspace_changed(&id, WorkspaceChangeKind::Deleted);

    if let DeleteCommit::Committed(plan) = committed {
        tokio::spawn(run_background_cleanup(app, plan));
    }

    Ok(())
}

/// Every OS process an agent session can own, deduplicated.
fn agent_pids(session: &AgentSessionState) -> Vec<u32> {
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

/// Perform slow teardown for an already-committed workspace delete without
/// blocking the user or the Tauri IPC response.
async fn run_background_cleanup(app: AppHandle, plan: DeleteCleanupPlan) {
    let state = app.state::<AppState>();
    let supervisor = app.state::<Arc<McpSupervisor>>();

    // 1. Stop any running agents and clear in-memory session state BEFORE
    //    touching the worktree on disk so child processes release directory
    //    handles (especially important on Windows).
    let removed_sessions: Vec<(String, AgentSessionState)> = {
        let mut agents = state.agents.write().await;
        let to_remove: Vec<String> = agents
            .iter()
            .filter(|(_, s)| s.workspace_id == plan.workspace_id)
            .map(|(k, _)| k.clone())
            .collect();
        crate::commands::chat::send::turn_usage::forget(&to_remove);
        to_remove
            .into_iter()
            .filter_map(|key| agents.remove(&key).map(|s| (key, s)))
            .collect()
    };

    if !removed_sessions.is_empty() {
        for (chat_session_id, session) in removed_sessions {
            state.drain_mcp_replies_for_session(&chat_session_id).await;
            for pid in agent_pids(&session) {
                let _ = claudette::agent::stop_agent(pid).await;
            }
        }
        // Re-sync tray icon now that any running agent entries for this
        // workspace have been evicted from `state.agents`.
        crate::tray::rebuild_tray(&app);
    }

    // 2. Drop env-provider & file-watcher registrations rooted at this
    //    workspace so OS watch counts stay bounded and directory handles are
    //    released before disk removal.
    if let Some(ref wt_path) = plan.worktree_path {
        if let Some(watcher) = state.env_watcher.read().await.as_ref() {
            watcher.unregister(Path::new(wt_path), None);
        }
        state.env_cache.invalidate(Path::new(wt_path), None);
    }
    if let Some(watcher) = state.file_watcher.read().await.as_ref() {
        watcher.unregister_workspace(&plan.workspace_id);
    }

    // 3. If this was the last workspace for the repo, clean up MCP supervisor
    //    state and clear the frontend's stale MCP status indicator.
    if plan.was_last_workspace {
        supervisor.remove_repo(&plan.repo_id).await;
        let _ = app.emit("mcp-status-cleared", &plan.repo_id);
    }

    // 4. Remove worktree (atomically staged out of the way when inside
    //    `worktree_base_dir`) and force-delete the branch.
    if let Some(ref repo_path) = plan.repo_path {
        let worktree_base = state.worktree_base_dir.read().await.clone();
        claudette::git::remove_worktree_and_branch_fast(
            repo_path,
            plan.worktree_path.as_deref(),
            &plan.branch_name,
            Some(&worktree_base),
        )
        .await;
    }

    // 5. Run deferred SQLite post-delete housekeeping (orphan-blob GC,
    //    incremental vacuum, child-run log sweep) on a blocking thread.
    if !plan.owed_housekeeping.is_empty() {
        let db_path = state.db_path.clone();
        let work = plan.owed_housekeeping;
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(db) = Database::open(&db_path) {
                db.run_post_delete_housekeeping(work);
            }
        })
        .await;
    }

    tracing::debug!(
        target: "claudette::workspace",
        workspace_id = %plan.workspace_id,
        "background workspace delete cleanup finished"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::{Repository, Workspace, WorkspaceStatus};

    fn make_repo(id: &str, path: &str) -> Repository {
        Repository {
            id: id.into(),
            path: path.into(),
            name: "repo".into(),
            path_slug: "repo".into(),
            icon: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        }
    }

    fn make_workspace(id: &str, repo_id: &str, name: &str, wt: Option<&str>) -> Workspace {
        Workspace {
            id: id.into(),
            repository_id: repo_id.into(),
            name: name.into(),
            branch_name: format!("claudette/{name}"),
            worktree_path: wt.map(String::from),
            status: WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: "2026-01-01T00:00:00Z".into(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        }
    }

    #[test]
    fn commit_delete_in_db_deletes_row_and_captures_cleanup_plan() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&make_repo("r1", "/tmp/repo")).unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "feat-a", Some("/tmp/wt/a")))
                .unwrap();
        }

        let committed = commit_delete_in_db(&db_path, "w1").unwrap();
        let DeleteCommit::Committed(plan) = committed else {
            panic!("expected Committed plan");
        };
        assert_eq!(plan.workspace_id, "w1");
        assert_eq!(plan.repo_id, "r1");
        assert_eq!(plan.repo_path.as_deref(), Some("/tmp/repo"));
        assert_eq!(plan.worktree_path.as_deref(), Some("/tmp/wt/a"));
        assert_eq!(plan.branch_name, "claudette/feat-a");
        assert!(plan.was_last_workspace);
        assert!(!plan.owed_housekeeping.is_empty());

        // Row is already gone from SQLite immediately after foreground commit.
        let db = Database::open(&db_path).unwrap();
        assert!(db.list_workspaces().unwrap().is_empty());
    }

    #[test]
    fn commit_delete_in_db_is_idempotent_when_workspace_missing() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let _ = Database::open(&db_path).unwrap();

        let committed = commit_delete_in_db(&db_path, "nonexistent").unwrap();
        assert!(matches!(committed, DeleteCommit::AlreadyGone));
    }

    #[test]
    fn commit_delete_in_db_marks_not_last_workspace_when_sibling_exists() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&make_repo("r1", "/tmp/repo")).unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "feat-a", None))
                .unwrap();
            db.insert_workspace(&make_workspace("w2", "r1", "feat-b", None))
                .unwrap();
        }

        let DeleteCommit::Committed(plan) = commit_delete_in_db(&db_path, "w1").unwrap() else {
            panic!("expected Committed plan");
        };
        assert!(!plan.was_last_workspace);
    }
}
