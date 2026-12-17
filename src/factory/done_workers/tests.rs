use std::collections::HashSet;

use super::*;
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::state::{get_task, pause_factory};
use crate::factory::test_support::*;
use crate::model::{Factory, FactoryTask, RoleKind, WorkspaceStatus};

const WORKER: &str = r#"{"status":"completed","prUrl":null,"branch":"b",
    "checks":[],"decisions":[],"unverified":[],"summary":"done"}"#;

/// A task whose implement run finished in `ws`, then put in `stage`.
fn worked(db: &Database, f: &Factory, title: &str, ws: &str, stage: TaskStage) -> FactoryTask {
    let task = add_task(db, f, title);
    let run = plan_ok(db, f, Some(&task), RoleKind::Implement);
    mark_running(db, &run.id, ws, &format!("s-{ws}")).unwrap();
    settle_run(
        db,
        &run.id,
        RunOutcome::Completed {
            report: Some(serde_json::from_str(WORKER).unwrap()),
        },
    )
    .unwrap();
    force_stage(db, &get_task(db, &task.id).unwrap(), stage)
}

fn ids(db: &Database, live: &HashSet<String>) -> Vec<String> {
    done_worker_workspaces(db, live)
        .unwrap()
        .into_iter()
        .map(|w| w.workspace_id)
        .collect()
}

#[test]
fn a_done_tasks_active_workspace_qualifies_and_others_do_not() {
    let (db, f) = db_with_factory();
    let done = worked(&db, &f, "done", "w1", TaskStage::Done);
    worked(&db, &f, "awaiting", "w2", TaskStage::AwaitingApproval);
    assert_eq!(
        done_worker_workspaces(&db, &HashSet::new()).unwrap(),
        [DoneWorker {
            factory_id: f.id.clone(),
            task_id: done.id,
            workspace_id: "w1".into(),
        }]
    );
}

#[test]
fn an_archived_workspace_is_left_alone() {
    let (db, f) = db_with_factory();
    worked(&db, &f, "done", "w1", TaskStage::Done);
    db.update_workspace_status("w1", &WorkspaceStatus::Archived, None)
        .unwrap();
    assert!(ids(&db, &HashSet::new()).is_empty());
}

#[test]
fn a_workspace_a_live_run_holds_is_kept() {
    let (db, f) = db_with_factory();
    // A run still working in the workspace of a task marked done.
    let task = add_task(&db, &f, "done");
    let run = plan_ok(&db, &f, Some(&task), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", "s-w1").unwrap();
    force_stage(&db, &get_task(&db, &task.id).unwrap(), TaskStage::Done);
    assert!(ids(&db, &HashSet::new()).is_empty(), "unsettled run");
}

#[test]
fn a_workspace_with_a_live_session_is_kept() {
    // Say the owner follows up in the finished workspace by hand.
    let (db, f) = db_with_factory();
    worked(&db, &f, "done", "w1", TaskStage::Done);
    let session = db.create_chat_session("w1").unwrap();
    assert!(ids(&db, &HashSet::from([session.id])).is_empty());
    assert_eq!(ids(&db, &HashSet::new()), ["w1"]);
}

#[test]
fn a_paused_factory_counts() {
    let (db, f) = db_with_factory();
    worked(&db, &f, "done", "w1", TaskStage::Done);
    pause_factory(&db, &f.id).unwrap();
    assert_eq!(ids(&db, &HashSet::new()), ["w1"]);
}
