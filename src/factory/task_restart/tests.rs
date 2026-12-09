use super::*;
use crate::factory::approval::{TaskApproval, task_approval};
use crate::factory::journal::{add_owner_action, complete_owner_action, list_open_owner_actions};
use crate::factory::owner_review::LEFT_AWAITING_APPROVAL_REASON;
use crate::factory::review_merge::{ReviewGroup, SealOutcome, new_group_id, seal_group};
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::state::{get_task, pause_factory};
use crate::factory::test_support::*;
use crate::model::{Factory, RoleKind, WorkspaceStatus};

const WORKER: &str = r#"{"status":"completed","prUrl":null,"branch":"b",
    "checks":[],"decisions":[],"unverified":[],"summary":"done"}"#;

/// A task whose implement run finished in workspace `ws`: in flight, the
/// workspace attached, nothing running.
fn worked(db: &Database, f: &Factory, title: &str, ws: &str) -> FactoryTask {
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
    get_task(db, &task.id).unwrap()
}

fn archive(db: &Database, ws: &str) {
    db.update_workspace_status(ws, &WorkspaceStatus::Archived, None)
        .unwrap();
}

fn workspace(db: &Database, id: &str) -> crate::model::Workspace {
    db.list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.id == id)
        .unwrap()
}

fn restart(db: &Database, f: &Factory, task: &FactoryTask, by: RestartBy) -> Result<TaskRestart> {
    let ws = attached_workspace(db, &f.id, &task.id)?;
    restart_task(
        db,
        &f.id,
        &task.id,
        "the branch is beyond repair",
        by,
        ws.as_deref(),
    )
}

/// The whole factory state a refused restart must leave alone.
fn state(db: &Database, task: &FactoryTask) -> (FactoryTask, i64, i64) {
    (
        get_task(db, &task.id).unwrap(),
        count(db, "factory_events"),
        count(db, "factory_runs"),
    )
}

fn refusal(result: Result<TaskRestart>) -> RestartRefusal {
    match result {
        Err(FactoryError::TaskRestartRefused { why, .. }) => why,
        other => panic!("expected a restart refusal, got {other:?}"),
    }
}

#[test]
fn a_restart_detaches_the_workspace_and_returns_the_task_to_the_backlog() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "Add login", "w1");
    assert_eq!(task.stage, TaskStage::InFlight);
    archive(&db, "w1");
    let before = workspace(&db, "w1");

    let done = restart(&db, &f, &task, RestartBy::Agent).unwrap();
    assert_eq!(done.from, TaskStage::InFlight);
    assert_eq!(done.task.stage, TaskStage::Backlog);
    assert_eq!(done.task.workspace_id, None);
    assert_eq!(get_task(&db, &task.id).unwrap(), done.task);
    assert_eq!(
        done.workspace,
        Some(DetachedWorkspace {
            id: "w1".into(),
            name: before.name.clone(),
            branch_name: before.branch_name.clone(),
            archived: true,
        })
    );
    // Nothing of the workspace changed: the row, its status, its branch.
    let after = workspace(&db, "w1");
    assert_eq!(
        (
            after.status,
            after.name,
            after.branch_name,
            after.worktree_path
        ),
        (
            WorkspaceStatus::Archived,
            before.name.clone(),
            before.branch_name.clone(),
            before.worktree_path.clone()
        )
    );

    // The event is a numbered decision on the task, so the drawer and the
    // decision log show it, with the reason and the old workspace.
    let event = &done.event;
    assert_eq!(event.kind, FactoryEventKind::Decision);
    assert!(event.seq.is_some());
    assert_eq!(event.task_id.as_deref(), Some(task.id.as_str()));
    assert!(
        event.body.contains("Add login")
            && event.body.contains(&before.name)
            && event.body.contains(&before.branch_name)
            && event.body.contains("Reason: the branch is beyond repair"),
        "{}",
        event.body
    );
    let data = event.data.as_ref().unwrap();
    assert_eq!(data["event"], TASK_RESTARTED);
    assert_eq!(data["reason"], "the branch is beyond repair");
    assert_eq!(data["workspace_id"], "w1");
    assert_eq!(data["branch"], before.branch_name.as_str());
    assert_eq!(data["from"], "in_flight");
    assert_eq!(data["by"], "agent");
    let status = crate::factory::status::factory_status(&db, &f.id).unwrap();
    assert_eq!(status.recent_decisions.last().unwrap().event_id, event.id);
    // The move itself is in the log like any other.
    let moved = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.kind == FactoryEventKind::StageChanged)
        .unwrap();
    assert_eq!(
        moved.data,
        Some(serde_json::json!({ "from": "in_flight", "to": "backlog" }))
    );

    // The next implement run attaches whatever workspace it is given: a
    // fresh one, since the task has none.
    let run = plan_ok(&db, &f, Some(&done.task), RoleKind::Implement);
    mark_running(&db, &run.id, "w2", "s-w2").unwrap();
    assert_eq!(
        get_task(&db, &task.id).unwrap().workspace_id.as_deref(),
        Some("w2")
    );
    assert!(workspace_released(&db, "w1").unwrap());
    assert!(!workspace_released(&db, "w2").unwrap());
}

#[test]
fn a_backlog_task_that_kept_its_workspace_is_restarted_without_a_stage_move() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    // Unclaimed: back in the backlog, the workspace still attached.
    let task = crate::factory::state::move_task(&db, &task.id, TaskStage::Backlog, None).unwrap();
    assert_eq!(task.workspace_id.as_deref(), Some("w1"));
    let events = count(&db, "factory_events");

    let done = restart(&db, &f, &task, RestartBy::Owner).unwrap();
    assert_eq!(
        (done.from, done.task.stage),
        (TaskStage::Backlog, TaskStage::Backlog)
    );
    assert_eq!(done.task.workspace_id, None);
    // An active workspace is reported as such; this layer leaves it alone.
    assert!(!done.workspace.as_ref().unwrap().archived);
    assert_eq!(workspace(&db, "w1").status, WorkspaceStatus::Active);
    assert_eq!(done.event.data.as_ref().unwrap()["by"], "owner");
    assert_eq!(
        count(&db, "factory_events"),
        events + 1,
        "the decision only"
    );

    // Again: there is nothing left to start over.
    let state_before = state(&db, &task);
    assert_eq!(
        refusal(restart(&db, &f, &task, RestartBy::Owner)),
        RestartRefusal::NothingToRestart
    );
    assert_eq!(state(&db, &task), state_before);
}

#[test]
fn a_task_whose_workspace_row_was_deleted_still_returns_to_the_backlog() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    db.delete_workspace_with_summary("w1").unwrap();
    let task = get_task(&db, &task.id).unwrap();
    assert_eq!(task.workspace_id, None, "the delete cleared the link");
    let done = restart(&db, &f, &task, RestartBy::Agent).unwrap();
    assert_eq!(done.task.stage, TaskStage::Backlog);
    assert_eq!(done.workspace, None);
    assert!(done.event.data.as_ref().unwrap()["workspace_id"].is_null());
}

#[test]
fn a_restart_is_refused_for_each_of_these_and_writes_nothing() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");

    // Another factory's task is not found, like a missing one.
    let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
    let before = state(&db, &task);
    for (factory, id) in [(&other, task.id.as_str()), (&f, "no-such-task")] {
        assert!(matches!(
            attached_workspace(&db, &factory.id, id),
            Err(FactoryError::NotFound { what: "task", .. })
        ));
        assert!(matches!(
            restart_task(&db, &factory.id, id, "why", RestartBy::Owner, Some("w1")),
            Err(FactoryError::NotFound { what: "task", .. })
        ));
    }

    // No reason.
    assert!(matches!(
        restart_task(&db, &f.id, &task.id, "  ", RestartBy::Agent, Some("w1")),
        Err(FactoryError::Invalid(_))
    ));

    // The workspace is not the one the caller looked at.
    for stale in [None, Some("w2")] {
        assert_eq!(
            refusal(restart_task(
                &db,
                &f.id,
                &task.id,
                "why",
                RestartBy::Agent,
                stale
            )),
            RestartRefusal::WorkspaceChanged
        );
    }
    assert_eq!(state(&db, &task), before);

    // A paused factory.
    pause_factory(&db, &f.id).unwrap();
    assert!(matches!(
        restart(&db, &f, &task, RestartBy::Owner),
        Err(FactoryError::FactoryNotActive { .. })
    ));
    crate::factory::state::resume_factory(&db, &f.id).unwrap();

    // An unsettled run of any kind on the task, queued or running.
    let fix = plan_ok(&db, &f, Some(&task), RoleKind::Fix);
    let refused_for = |run_id: &str| {
        let before = state(&db, &task);
        match restart(&db, &f, &task, RestartBy::Owner) {
            Err(FactoryError::TaskHasActiveRun { run_id: held, .. }) => assert_eq!(held, run_id),
            other => panic!("{other:?}"),
        }
        assert_eq!(state(&db, &task), before);
    };
    refused_for(&fix.id);
    mark_running(&db, &fix.id, "w1", "s-w1").unwrap();
    refused_for(&fix.id);
    settle_run(&db, &fix.id, RunOutcome::Stopped { reason: None }).unwrap();
    let review = plan_ok(&db, &f, Some(&task), RoleKind::Review);
    refused_for(&review.id);
    settle_run(&db, &review.id, RunOutcome::Stopped { reason: None }).unwrap();
    let merge = plan_ok(&db, &f, Some(&task), RoleKind::MergeReview);
    refused_for(&merge.id);
    settle_run(&db, &merge.id, RunOutcome::Stopped { reason: None }).unwrap();

    // A review round whose reviewers all reported but whose merge has not
    // been planned yet: no run is unsettled, the group is still open.
    let group = ReviewGroup {
        group_id: new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(task.id.clone()),
        role_id: "review".into(),
        members: vec!["m1".into(), "m2".into()],
        sealed_at: String::new(),
    };
    assert_eq!(seal_group(&db, &group).unwrap(), SealOutcome::Sealed);
    let before = state(&db, &task);
    assert_eq!(
        refusal(restart(&db, &f, &task, RestartBy::Owner)),
        RestartRefusal::ReviewOpen
    );
    assert_eq!(state(&db, &task), before);

    // A finished task, for the owner too.
    let done = add_task(&db, &f, "done");
    let done = force_stage(&db, &done, TaskStage::Done);
    let before = state(&db, &done);
    for by in [RestartBy::Agent, RestartBy::Owner] {
        assert_eq!(refusal(restart(&db, &f, &done, by)), RestartRefusal::Done);
    }
    assert_eq!(state(&db, &done), before);
}

/// Move `task` to awaiting approval with one open approval request.
fn awaiting(db: &Database, f: &Factory, task: &FactoryTask) -> i64 {
    use crate::factory::state::move_task;
    move_task(db, &task.id, TaskStage::InReview, None).unwrap();
    move_task(db, &task.id, TaskStage::AwaitingApproval, None).unwrap();
    add_owner_action(db, &f.id, Some(&task.id), "Approve")
        .unwrap()
        .id
}

#[test]
fn an_agent_cannot_start_over_a_task_the_owner_approved_but_the_owner_can() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    let ask = awaiting(&db, &f, &task);
    complete_owner_action(&db, &f.id, ask, "ok").unwrap();
    assert_eq!(
        task_approval(&db, &f.id, &task.id).unwrap(),
        TaskApproval::Approved
    );

    let before = state(&db, &task);
    assert_eq!(
        refusal(restart(&db, &f, &task, RestartBy::Agent)),
        RestartRefusal::Approved
    );
    assert_eq!(state(&db, &task), before);
    assert_eq!(
        task_approval(&db, &f.id, &task.id).unwrap(),
        TaskApproval::Approved
    );

    let done = restart(&db, &f, &task, RestartBy::Owner).unwrap();
    assert_eq!(done.task.stage, TaskStage::Backlog);
    assert_eq!(done.from, TaskStage::AwaitingApproval);
}

#[test]
fn a_restart_closes_an_open_approval_round_as_an_unclaim_does() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    let ask = awaiting(&db, &f, &task);
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);

    // Not yet approved: the lead may start it over.
    restart(&db, &f, &task, RestartBy::Agent).unwrap();
    assert!(list_open_owner_actions(&db, &f.id).unwrap().is_empty());
    let closed = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == FactoryEventKind::OwnerActionDone)
        .unwrap();
    assert_eq!(
        closed.data,
        Some(serde_json::json!({ "action_id": ask, "reason": LEFT_AWAITING_APPROVAL_REASON }))
    );
    // A closed request is never an approval.
    assert_ne!(
        task_approval(&db, &f.id, &task.id).unwrap(),
        TaskApproval::Approved
    );
}

/// The event is written last. If it cannot be, the detach, the stage move
/// and the closed approval round all roll back with it.
#[test]
fn a_failure_after_the_detach_leaves_nothing_half_done() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    awaiting(&db, &f, &task);
    let task = get_task(&db, &task.id).unwrap();
    db.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_restart_event BEFORE INSERT ON factory_events
             WHEN json_extract(NEW.data_json, '$.event') = 'task_restarted'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let before = state(&db, &task);
    let err = restart(&db, &f, &task, RestartBy::Agent).unwrap_err();
    assert!(matches!(err, FactoryError::Db(_)), "{err}");
    assert_eq!(state(&db, &task), before);
    let now = get_task(&db, &task.id).unwrap();
    assert_eq!(now.workspace_id.as_deref(), Some("w1"), "still attached");
    assert_eq!(now.stage, TaskStage::AwaitingApproval);
    assert_eq!(
        list_open_owner_actions(&db, &f.id).unwrap().len(),
        1,
        "the approval request is still open"
    );

    // With the fault gone the same call goes through.
    db.conn()
        .execute_batch("DROP TRIGGER fail_restart_event")
        .unwrap();
    restart(&db, &f, &task, RestartBy::Agent).unwrap();
}

/// The owner's approval is being written (their transaction is open) when
/// the lead's restart starts: the restart waits for it and is refused. A
/// read of the round taken before the restart's own transaction would have
/// seen "not approved" and thrown the approved work away.
#[test]
fn a_restart_started_during_an_uncommitted_approval_reads_the_round_after_it() {
    let (_dir, path, f) = file_db_with_factory();
    let owner = open(&path);
    let task = worked(&owner, &f, "t", "w1");
    let ask = awaiting(&owner, &f, &task);

    owner.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    owner
        .conn()
        .execute(
            "INSERT INTO factory_events (factory_id, task_id, kind, body, data_json, created_at)
             VALUES (?1, ?2, 'owner_action_done', 'ok', ?3, '2026-01-01T00:00:00Z')",
            rusqlite::params![
                f.id,
                task.id,
                serde_json::json!({ "action_id": ask }).to_string()
            ],
        )
        .unwrap();

    let (started, wait) = std::sync::mpsc::channel();
    let lead = {
        let (path, f, task) = (path.clone(), f.clone(), task.clone());
        std::thread::spawn(move || {
            let db = open(&path);
            // This connection still sees the request as open.
            started
                .send(task_approval(&db, &f.id, &task.id).unwrap())
                .unwrap();
            restart(&db, &f, &task, RestartBy::Agent)
        })
    };
    assert!(matches!(wait.recv().unwrap(), TaskApproval::Pending(_)));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!lead.is_finished(), "the restart waits for the owner");
    owner.conn().execute_batch("COMMIT").unwrap();

    assert_eq!(refusal(lead.join().unwrap()), RestartRefusal::Approved);
    let now = get_task(&owner, &task.id).unwrap();
    assert_eq!(now.stage, TaskStage::AwaitingApproval);
    assert_eq!(now.workspace_id.as_deref(), Some("w1"));
}

#[test]
fn an_archive_that_failed_is_recorded_on_the_task() {
    let (db, f) = db_with_factory();
    let task = worked(&db, &f, "t", "w1");
    let done = restart(&db, &f, &task, RestartBy::Agent).unwrap();
    let note = note_archive_failed(&db, &done, "worktree is locked").unwrap();
    // The owner is told where they look: an owner action, tied to no task
    // so it can never count as an approval.
    let asks = list_open_owner_actions(&db, &f.id).unwrap();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].task_id, None);
    assert!(
        asks[0]
            .body
            .contains("could not be archived and is still active: worktree is locked"),
        "{}",
        asks[0].body
    );
    assert_eq!(note.kind, FactoryEventKind::Note);
    assert_eq!(note.task_id.as_deref(), Some(task.id.as_str()));
    assert!(
        note.body
            .contains("could not be archived and stays active: worktree is locked"),
        "{}",
        note.body
    );
    let data = note.data.unwrap();
    assert_eq!(data["event"], TASK_RESTART_ARCHIVE_FAILED);
    assert_eq!(data["restart_event_id"], done.event.id);
    assert_eq!(data["workspace_id"], "w1");
}
