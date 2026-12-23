//! Archived workspace cleanup shared by the native dialog and CLI.
//! The archived-state check and the DB delete must occur in one transaction.

use super::{Event, Worker, lifecycle, with_db};
use claudette::db::{Database, PostDeleteHousekeeping};
use claudette::model::{EndReason, WorkspaceStatus};
use claudette::ops::{OpsHooks, WorkspaceChangeKind};
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone)]
pub enum Request {
    Scan {
        token: u64,
        ids: Vec<String>,
    },
    Estimate {
        token: u64,
        ids: Vec<String>,
    },
    Delete {
        token: u64,
        ids: Vec<String>,
        cancel: Arc<AtomicBool>,
    },
}

#[derive(Debug, Clone)]
pub enum Update {
    Scan(u64, Result<HashMap<String, u64>, String>),
    Estimate(u64, Result<u64, String>),
    Progress(u64, String, Outcome),
    Finished(u64, Result<Report, String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Deleted,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Failure {
    pub id: String,
    pub error: String,
}

#[derive(Default, Debug, Clone, serde::Serialize)]
pub struct Report {
    pub deleted: Vec<String>,
    pub failed: Vec<Failure>,
    pub cancelled: Vec<String>,
}

// Only inspect archived candidates. Storage's full scan also walks active
// projects and orphan directories, neither of which belongs in this dialog.
fn scan(db: &Database, ids: Vec<String>) -> Result<HashMap<String, u64>, String> {
    let ids: HashSet<_> = ids.into_iter().collect();
    let mut sizes = HashMap::new();
    for ws in db.list_workspaces().map_err(|e| e.to_string())? {
        if ws.status == WorkspaceStatus::Archived && ids.contains(&ws.id) {
            let bytes = match ws.worktree_path.as_deref().map(std::path::Path::new) {
                Some(path) if path.is_dir() => {
                    super::settings::workspace::directory_size_bytes(path)
                }
                _ => db
                    .reclaimable_checkpoint_bytes(&ws.id)
                    .map_err(|e| e.to_string())?,
            };
            sizes.insert(ws.id, bytes);
        }
    }
    Ok(sizes)
}

fn estimate(db: &Database, ids: &[String]) -> Result<u64, String> {
    let refs: Vec<_> = ids.iter().map(String::as_str).collect();
    db.reclaimable_checkpoint_bytes_for_workspaces(&refs)
        .map_err(|e| e.to_string())
}

pub async fn dispatch(w: &Worker, request: Request) {
    let emit = |update| w.emitter.emit(Event::Cleanup(Box::new(update)));
    match request {
        Request::Scan { token, ids } => emit(Update::Scan(
            token,
            with_db(w, move |db| scan(db, ids)).await,
        )),
        Request::Estimate { token, ids } => emit(Update::Estimate(
            token,
            with_db(w, move |db| estimate(db, &ids)).await,
        )),
        Request::Delete { token, ids, cancel } => {
            let result = delete(w, &ids, &cancel, |id, status| {
                emit(Update::Progress(token, id, status))
            })
            .await;
            emit(Update::Finished(token, result));
        }
    }
}

/// A cancellation takes effect between rows. A row whose DELETE committed
/// must finish its associated Git and session cleanup even if Cancel is hit.
pub async fn delete(
    w: &Worker,
    ids: &[String],
    cancel: &AtomicBool,
    mut progress: impl FnMut(String, Outcome),
) -> Result<Report, String> {
    let mut report = Report::default();
    if ids.is_empty() {
        return Ok(report);
    }
    let (workspaces, repos) = with_db(w, |db| {
        let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
        let repos = db.list_repositories().map_err(|e| e.to_string())?;
        Ok((workspaces, repos))
    })
    .await?;
    let mut owed = PostDeleteHousekeeping::default();
    for id in ids {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled.push(id.clone());
            progress(id.clone(), Outcome::Cancelled);
            continue;
        }
        let row = id.clone();
        let result = with_db(w, move |db| {
            db.try_delete_archived_workspace_deferring_housekeeping(&row)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "workspace no longer archived".to_owned())
        })
        .await;
        match result {
            Ok(work) => owed.merge(work),
            Err(error) => {
                progress(id.clone(), Outcome::Failed(error.clone()));
                report.failed.push(Failure {
                    id: id.clone(),
                    error,
                });
                continue;
            }
        }
        lifecycle::stop_workspace_agents(w, id, |_| EndReason::Completed).await;
        if let Some(ws) = workspaces.iter().find(|ws| &ws.id == id)
            && let Some(repo) = repos.iter().find(|repo| repo.id == ws.repository_id)
        {
            if let Some(wt) = &ws.worktree_path {
                let _ = claudette::git::remove_worktree(&repo.path, wt, true).await;
                super::env_watch::forget(std::path::Path::new(wt));
            }
            let _ = claudette::git::branch_delete(&repo.path, &ws.branch_name).await;
        }
        report.deleted.push(id.clone());
        w.emitter.emit(Event::Lifecycle(Box::new(
            lifecycle::LifecycleUpdate::Deleted {
                workspace_id: id.clone(),
                result: Ok(()),
            },
        )));
        progress(id.clone(), Outcome::Deleted);
    }
    if !report.deleted.is_empty() {
        let _ = with_db(w, move |db| {
            db.run_post_delete_housekeeping(owed);
            Ok(())
        })
        .await;
        lifecycle::EguiHooks::emitting(w.emitter.clone())
            .workspaces_changed_bulk(&report.deleted, WorkspaceChangeKind::Deleted);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::fixtures::{repository, workspace};
    use claudette::model::{ChatMessage, ChatRole, CheckpointFile, ConversationCheckpoint};
    use std::sync::Mutex;

    fn fixture() -> (tempfile::TempDir, Worker, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        let mut r = repository("r", "sandbox", 0);
        r.path = dir.path().join("scratch").to_string_lossy().into_owned();
        db.insert_repository(&r).unwrap();
        for id in ["one", "two", "live"] {
            let mut row = workspace(id, "r", id);
            row.worktree_path = None;
            if id != "live" {
                row.status = WorkspaceStatus::Archived;
            }
            db.insert_workspace(&row).unwrap();
        }
        let (emitter, _) = super::super::Emitter::test_pair();
        let w = Worker {
            db_path,
            emitter,
            running: Arc::new(Mutex::new(HashMap::new())),
            runtime: Default::default(),
        };
        (dir, w, db)
    }

    #[tokio::test]
    async fn cancel_between_rows_skips_the_remaining_archives_and_never_deletes_a_live_workspace() {
        let (_dir, w, db) = fixture();
        let cancel = AtomicBool::new(false);
        let ids = ["live", "one", "two"].map(str::to_owned);
        let mut progress = vec![];
        let report = delete(&w, &ids, &cancel, |id, state| {
            if state == Outcome::Deleted {
                cancel.store(true, Ordering::Relaxed);
            }
            progress.push((id, state));
        })
        .await
        .unwrap();
        assert_eq!(report.deleted, ["one"]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].id, "live");
        assert_eq!(report.cancelled, ["two"]);
        assert_eq!(
            progress,
            vec![
                (
                    "live".to_owned(),
                    Outcome::Failed("workspace no longer archived".into())
                ),
                ("one".into(), Outcome::Deleted),
                ("two".into(), Outcome::Cancelled)
            ]
        );
        let left = db.list_workspaces().unwrap();
        assert_eq!(left.len(), 2);
        assert!(
            left.iter()
                .any(|w| w.id == "two" && w.status == WorkspaceStatus::Archived)
        );
        assert!(
            left.iter()
                .any(|w| w.id == "live" && w.status == WorkspaceStatus::Active)
        );
    }

    #[test]
    fn cleanup_estimate_counts_only_checkpoint_data_freed_by_the_selection() {
        let (_dir, _w, db) = fixture();
        let ids = ["one", "two"].map(str::to_owned);
        for id in &ids {
            let cs = db.create_chat_session(id).unwrap();
            let msg = ChatMessage {
                id: id.clone(),
                workspace_id: id.clone(),
                chat_session_id: cs.id.clone(),
                role: ChatRole::Assistant,
                content: "test".into(),
                cost_usd: None,
                duration_ms: None,
                created_at: String::new(),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
            };
            db.insert_chat_message(&msg).unwrap();
            db.insert_checkpoint(&ConversationCheckpoint {
                id: id.clone(),
                workspace_id: id.clone(),
                chat_session_id: cs.id,
                message_id: id.clone(),
                commit_hash: None,
                has_file_state: true,
                turn_index: 0,
                message_count: 1,
                created_at: String::new(),
            })
            .unwrap();
            db.insert_checkpoint_files(&[CheckpointFile {
                id: id.clone(),
                checkpoint_id: id.clone(),
                file_path: "shared.txt".into(),
                content: Some(vec![42u8; 512]),
                blob_sha256: None,
                file_mode: 0o100644,
            }])
            .unwrap();
        }
        let sizes = scan(&db, vec!["one".into(), "two".into(), "live".into()]).unwrap();
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes["one"], 0);
        assert_eq!(sizes["two"], 0);
        assert_eq!(estimate(&db, &[]).unwrap(), 0);
        assert_eq!(estimate(&db, &ids[..1]).unwrap(), 0);
        assert_eq!(estimate(&db, &ids).unwrap(), 512);
    }
}
