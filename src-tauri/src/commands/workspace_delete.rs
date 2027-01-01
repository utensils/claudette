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
use claudette::ops::kept_worktree::{Kept, KeptLookups};
use claudette::ops::{OpsHooks, WorkspaceChangeKind, workspace as ops_workspace};

use crate::commands::chat::background_stop::end_workspace_sessions;
use crate::ops_hooks::TauriHooks;
use crate::state::AppState;

enum DeleteCommit {
    AlreadyGone,
    Committed(DeleteCleanupPlan),
}

struct DeleteCleanupPlan {
    workspace_id: String,
    session_ids: Vec<String>,
    repo_id: String,
    repo_path: Option<String>,
    worktree_path: Option<String>,
    branch_name: String,
    /// `None` keeps the branch.
    created_branch: Option<String>,
    was_last_workspace: bool,
    owed_housekeeping: PostDeleteHousekeeping,
}

/// Commit the workspace deletion in SQLite and gather everything the
/// background cleanup task needs. Runs inside `spawn_blocking` so SQLite I/O
/// never stalls a Tokio worker thread.
///
/// `settle` runs once the delete is allowed and before the rows are gone: the
/// cascade takes the workflow runs too, and nobody could stop those any more.
fn commit_delete_in_db(
    db_path: &Path,
    id: &str,
    settle: impl FnOnce(),
) -> Result<DeleteCommit, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;

    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let Some(ws) = workspaces.iter().find(|w| w.id == id) else {
        return Ok(DeleteCommit::AlreadyGone);
    };

    ops_workspace::check_removable(&db, id).map_err(|e| e.to_string())?;
    settle();
    let sessions = db
        .list_chat_sessions_for_workspace(id, true)
        .map_err(|e| e.to_string())?;
    let session_ids = sessions.into_iter().map(|s| s.id).collect();
    let repo_id = ws.repository_id.clone();
    let worktree_path = ws.worktree_path.clone();
    let branch_name = ws.branch_name.clone();
    // Read before the row goes: the background cleanup needs it.
    let created_branch = db.workspace_created_branch(id).map_err(|e| e.to_string())?;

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
        session_ids,
        repo_id,
        repo_path,
        worktree_path,
        branch_name,
        created_branch,
        was_last_workspace,
        owed_housekeeping,
    }))
}

/// [`commit_delete_in_db`], with a plan that keeps the branch if archive kept
/// the worktree.
async fn commit_delete(
    db_path: &Path,
    worktree_base: &Path,
    id: &str,
    settle: impl FnOnce() + Send + 'static,
) -> Result<DeleteCommit, String> {
    // Asked while the row is there.
    let kept = {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
        KeptLookups::load(&db, worktree_base).map_err(|e| e.to_string())?
    };
    let kept = kept.find(id).await;
    let (db_path, id) = (db_path.to_path_buf(), id.to_string());
    let commit = move || commit_delete_in_db(&db_path, &id, settle);
    let mut committed = tokio::task::spawn_blocking(commit)
        .await
        .map_err(|e| format!("delete_workspace join error: {e}"))??;
    if let DeleteCommit::Committed(plan) = &mut committed {
        plan.created_branch = deletable_branch(plan.created_branch.take(), &kept);
    }
    Ok(committed)
}

/// The branch to delete with a workspace: the one Claudette made for it,
/// unless a worktree that archive kept needs it, wherever its HEAD is.
fn deletable_branch(created: Option<String>, kept: &Kept) -> Option<String> {
    created.filter(|_| !kept.needs_branch())
}

/// One row of a bulk delete, gone from the database.
pub(crate) struct DeletedRow {
    pub housekeeping: PostDeleteHousekeeping,
    /// The branch to delete too. `None` keeps it.
    pub branch: Option<String>,
}

/// Delete an archived workspace's row, unless it is not archived any more.
pub(crate) fn delete_archived_row(
    db: &Database,
    id: &str,
    kept: &Kept,
) -> Result<DeletedRow, String> {
    let created = db.workspace_created_branch(id).ok().flatten();
    let deleted = db.try_delete_archived_workspace_deferring_housekeeping(id);
    match deleted.map_err(|e| e.to_string())? {
        Some(housekeeping) => Ok(DeletedRow {
            housekeeping,
            branch: deletable_branch(created, kept),
        }),
        None => Err("workspace no longer archived".to_string()),
    }
}

/// Shared body of [`crate::commands::workspace::delete_workspace`].
pub(crate) async fn delete_workspace_inner(
    id: String,
    app: AppHandle,
    state: &AppState,
) -> Result<(), String> {
    let base = state.worktree_base_dir.read().await.clone();
    let (app_for_db, settled_id) = (app.clone(), id.clone());
    let settle = move || crate::commands::workflow::settle_workspace_runs(&app_for_db, &settled_id);
    let committed = commit_delete(&state.db_path, &base, &id, settle).await?;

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

/// Perform slow teardown for an already-committed workspace delete without
/// blocking the user or the Tauri IPC response.
async fn run_background_cleanup(app: AppHandle, plan: DeleteCleanupPlan) {
    let state = app.state::<AppState>();
    let supervisor = app.state::<Arc<McpSupervisor>>();

    // 1. Stop any running agents and clear in-memory session state BEFORE
    //    touching the worktree on disk so child processes release directory
    //    handles (especially important on Windows).
    //    A bot that was being started when the delete came is ended as well.
    end_workspace_sessions(&state, &plan.workspace_id).await;
    crate::commands::workflow::wait_for_sends(&app, &plan.session_ids).await;
    end_workspace_sessions(&state, &plan.workspace_id).await;
    crate::commands::workflow::wait_for_commands(&app, &plan.workspace_id).await;
    crate::commands::workflow::forget_deleted(&app).await;
    // Re-sync tray icon now that any running agent entries for this
    // workspace have been evicted from `state.agents`.
    crate::tray::rebuild_tray(&app);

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
    //    `worktree_base_dir`) and force-delete the branch if Claudette made it.
    if let Some(ref repo_path) = plan.repo_path {
        let worktree_base = state.worktree_base_dir.read().await.clone();
        claudette::git::remove_worktree_and_branch_fast(
            repo_path,
            plan.worktree_path.as_deref(),
            plan.created_branch.as_deref(),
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
pub(crate) mod tests {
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

    pub(crate) fn insert_workspace(db: &Database) {
        db.insert_repository(&make_repo("r1", "/tmp/repo")).unwrap();
        let workspace = make_workspace("w1", "r1", "feat-a", Some("/tmp/wt/a"));
        db.insert_workspace(&workspace).unwrap();
    }

    #[test]
    fn commit_delete_in_db_deletes_row_and_captures_cleanup_plan() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            insert_workspace(&db);
        }

        let chat = {
            let db = Database::open(&db_path).unwrap();
            db.default_session_id_for_workspace("w1").unwrap().unwrap()
        };
        let settled = std::cell::Cell::new(false);
        let settle = || {
            let db = Database::open(&db_path).unwrap();
            settled.set(!db.list_workspaces().unwrap().is_empty());
        };
        let committed = commit_delete_in_db(&db_path, "w1", settle).unwrap();
        let DeleteCommit::Committed(plan) = committed else {
            panic!("expected Committed plan");
        };
        assert_eq!(plan.workspace_id, "w1");
        assert_eq!(plan.repo_id, "r1");
        assert_eq!(plan.repo_path.as_deref(), Some("/tmp/repo"));
        assert_eq!(plan.worktree_path.as_deref(), Some("/tmp/wt/a"));
        assert_eq!(plan.branch_name, "claudette/feat-a");
        assert_eq!(plan.created_branch.as_deref(), Some("claudette/feat-a"));
        assert!(plan.was_last_workspace);
        assert!(!plan.owed_housekeeping.is_empty());

        assert_eq!(plan.session_ids, [chat]);
        // The runs were settled while there was something to settle.
        assert!(settled.get());

        // Row is already gone from SQLite immediately after foreground commit.
        let db = Database::open(&db_path).unwrap();
        assert!(db.list_workspaces().unwrap().is_empty());
    }

    #[test]
    fn commit_delete_in_db_is_idempotent_when_workspace_missing() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let _ = Database::open(&db_path).unwrap();

        let committed =
            commit_delete_in_db(&db_path, "nonexistent", || panic!("nothing to settle")).unwrap();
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

        let DeleteCommit::Committed(plan) = commit_delete_in_db(&db_path, "w1", || {}).unwrap()
        else {
            panic!("expected Committed plan");
        };
        assert!(!plan.was_last_workspace);
    }

    use crate::commands::worktree_claims::tests::Fx;

    /// The fixture's row, and what the lookup says about its worktree. With
    /// `gone`, the worktree was deleted by hand.
    async fn archived(gone: bool) -> (Fx, String) {
        let fx = Fx::new().await;
        if gone {
            std::fs::remove_dir_all(&fx.kept).unwrap();
        }
        let db = Database::open(&fx.db_path).unwrap();
        let id = db.list_workspaces().unwrap().remove(0).id;
        (fx, id)
    }

    #[tokio::test]
    async fn deleting_a_workspace_keeps_the_branch_of_its_kept_worktree() {
        for gone in [false, true] {
            let (fx, id) = archived(gone).await;
            let commit = commit_delete(&fx.db_path, &fx.base, &id, || {}).await;
            let DeleteCommit::Committed(plan) = commit.unwrap() else {
                panic!("expected Committed plan");
            };
            let branch = gone.then_some("test/feature");
            assert_eq!(plan.created_branch.as_deref(), branch, "gone: {gone}");
        }
    }

    #[tokio::test]
    async fn a_bulk_delete_keeps_the_branch_of_a_kept_worktree() {
        for gone in [false, true] {
            let (fx, id) = archived(gone).await;
            let db = Database::open(&fx.db_path).unwrap();
            let kept = KeptLookups::load(&db, &fx.base).unwrap().find(&id).await;
            let row = delete_archived_row(&db, &id, &kept).unwrap();
            let branch = gone.then_some("test/feature");
            assert_eq!(row.branch.as_deref(), branch, "gone: {gone}");
            assert!(delete_archived_row(&db, &id, &kept).is_err(), "only once");
        }
    }
}
