use std::collections::HashSet;

use chrono::Duration;
use serde_json::json;

use super::*;
use crate::factory::journal::add_owner_action;
use crate::factory::runs::{RunOutcome, mark_running, settle_run, touch_activity};
use crate::factory::state::{move_task, pause_factory};
use crate::factory::status::{factory_status_at, factory_status_with};
use crate::factory::test_support::*;
use crate::model::FactoryStatusSnapshot;

// ----- pure: fixtures -----

const T0: &str = "2026-12-01T00:00:00.000000Z";

fn t0() -> DateTime<Utc> {
    parse_time(T0).unwrap()
}

fn at(secs: i64) -> String {
    stamp(t0() + Duration::seconds(secs))
}

fn task(stage: TaskStage) -> FactoryTask {
    serde_json::from_value(json!({
        "id": "t1", "factory_id": "f1", "title": "t", "stage": stage, "risk": "routine",
        "workspace_id": "w1", "created_at": T0, "updated_at": at(5),
    }))
    .unwrap()
}

fn run(id: &str, kind: RoleKind, status: RunStatus) -> FactoryRun {
    serde_json::from_value(json!({
        "id": id, "factory_id": "f1", "task_id": "t1", "role": kind, "role_kind": kind,
        "status": status, "workspace_id": "w1", "chat_session_id": format!("s-{id}"),
        "created_at": T0, "started_at": at(1),
    }))
    .unwrap()
}

fn settled(id: &str, kind: RoleKind, status: RunStatus, finished: i64) -> FactoryRun {
    FactoryRun {
        finished_at: Some(at(finished)),
        ..run(id, kind, status)
    }
}

fn action(id: i64, created: i64) -> FactoryEvent {
    serde_json::from_value(json!({
        "id": id, "factory_id": "f1", "task_id": "t1", "kind": "owner_action",
        "body": "answer me", "created_at": at(created),
    }))
    .unwrap()
}

fn facts<'a>(task: &'a FactoryTask, runs: &'a [&'a FactoryRun]) -> TaskFacts<'a> {
    TaskFacts {
        task,
        runs,
        unmet_deps: false,
        review_in_progress: false,
        stage_moved_at: Some(T0),
        workspace_exists: true,
        open_actions: &[],
        approval_action_id: None,
        lease_wait: None,
        lead_busy: false,
    }
}

fn inputs() -> StallInputs {
    StallInputs::default()
}

fn ctx(inputs: &StallInputs, now_secs: i64) -> StallContext<'_> {
    StallContext {
        factory_status: FactoryStatus::Active,
        inputs,
        now: t0() + Duration::seconds(now_secs),
    }
}

use StallAction::*;

// ----- no_run -----

#[test]
fn no_run_after_a_failed_timed_out_or_reportless_run_offers_resume_reassign_restart() {
    let i = inputs();
    let t = task(TaskStage::InFlight);
    for (status, error, end) in [
        (RunStatus::Failed, Some("boom"), LastRunEnd::Failed),
        (
            RunStatus::Failed,
            Some(crate::factory::runs::MISSING_REPORT),
            LastRunEnd::MissingReport,
        ),
        (RunStatus::TimedOut, None, LastRunEnd::TimedOut),
    ] {
        let r = FactoryRun {
            error: error.map(Into::into),
            ..settled("r1", RoleKind::Implement, status, 100)
        };
        let runs = [&r];
        let s = task_stall(&facts(&t, &runs), &ctx(&i, 160)).unwrap();
        assert_eq!(s.cause, StallCause::NoRun);
        assert_eq!(s.actions, [Resume, Reassign, Restart], "{end:?}");
        assert_eq!(s.detail.last_run_end, Some(end));
        assert_eq!(s.detail.last_run_id.as_deref(), Some("r1"));
        assert_eq!(s.detail.resume_run_id.as_deref(), Some("r1"));
        // Since the run finished (after the stage move at T0).
        assert_eq!((s.since.as_str(), s.seconds), (at(100).as_str(), 60));
    }
}

#[test]
fn no_run_after_a_completed_or_stopped_run_offers_resume_then_reassign() {
    let i = inputs();
    let t = task(TaskStage::InFlight);
    for (status, end) in [
        (RunStatus::Completed, LastRunEnd::Completed),
        (RunStatus::Stopped, LastRunEnd::Stopped),
    ] {
        let r = settled("r1", RoleKind::Implement, status, 100);
        let runs = [&r];
        // Moved to this stage after the run finished: since the move.
        let f = TaskFacts {
            stage_moved_at: Some(&at(200)),
            ..facts(&t, &runs)
        };
        let s = task_stall(&f, &ctx(&i, 260)).unwrap();
        assert_eq!(s.actions, [Resume, Reassign]);
        assert_eq!(s.detail.last_run_end, Some(end));
        assert_eq!((s.since.as_str(), s.seconds), (at(200).as_str(), 60));
    }
}

#[test]
fn no_run_with_the_workspace_gone_offers_only_restart() {
    let i = inputs();
    let t = task(TaskStage::InFlight);
    let r = settled("r1", RoleKind::Implement, RunStatus::Failed, 100);
    let runs = [&r];
    let f = TaskFacts {
        workspace_exists: false,
        ..facts(&t, &runs)
    };
    let s = task_stall(&f, &ctx(&i, 160)).unwrap();
    assert!(s.detail.workspace_gone);
    assert_eq!(s.actions, [Restart]);
}

#[test]
fn no_run_with_nothing_to_resume_leaves_resume_out_and_counts_from_the_move() {
    let i = inputs();
    let t = task(TaskStage::InReview);
    // Only a review ran: there is no implement or fix run to resume.
    let r = settled("r1", RoleKind::Review, RunStatus::Failed, 100);
    let runs = [&r];
    let s = task_stall(&facts(&t, &runs), &ctx(&i, 160)).unwrap();
    assert_eq!(s.actions, [Reassign, Restart]);
    assert_eq!(s.detail.resume_run_id, None);
    // No runs at all: since the stage move.
    let s = task_stall(&facts(&t, &[]), &ctx(&i, 160)).unwrap();
    assert_eq!((s.cause, s.since.as_str()), (StallCause::NoRun, T0));
    assert_eq!(s.actions, [Reassign]);
}

#[test]
fn an_in_review_task_whose_review_is_being_merged_is_not_stalled() {
    let i = inputs();
    let t = task(TaskStage::InReview);
    let f = TaskFacts {
        review_in_progress: true,
        ..facts(&t, &[])
    };
    assert_eq!(task_stall(&f, &ctx(&i, 160)), None);
}

// ----- run_silent -----

#[test]
fn a_running_run_turns_silent_at_the_threshold() {
    let mut i = inputs();
    i.silence_threshold_seconds = 600;
    let t = task(TaskStage::InFlight);
    let r = FactoryRun {
        last_activity_at: Some(at(1000)),
        deadline_at: Some(at(2000)),
        ..run("r1", RoleKind::Implement, RunStatus::Running)
    };
    let runs = [&r];
    assert_eq!(
        task_stall(&facts(&t, &runs), &ctx(&i, 1599)),
        None,
        "just under"
    );
    for now in [1600, 1601] {
        let s = task_stall(&facts(&t, &runs), &ctx(&i, now)).unwrap();
        assert_eq!(s.cause, StallCause::RunSilent, "at {now}");
        assert_eq!(
            (s.since.as_str(), s.seconds),
            (at(1000).as_str(), now - 1000)
        );
        assert_eq!(s.detail.silent_seconds, Some(now - 1000));
        assert_eq!(s.detail.deadline_in_seconds, Some(2000 - now));
        assert_eq!(
            (s.detail.run_id.as_deref(), s.detail.session_id.as_deref()),
            (Some("r1"), Some("s-r1"))
        );
        assert_eq!(s.actions, [OpenSession, Stop], "not steerable");
    }
    // A run with no activity stamp counts from its start.
    let old = run("r2", RoleKind::Implement, RunStatus::Running);
    let runs = [&old];
    let s = task_stall(&facts(&t, &runs), &ctx(&i, 601)).unwrap();
    assert_eq!(s.since, at(1));
}

#[test]
fn a_steerable_silent_run_suggests_a_nudge() {
    let mut i = inputs();
    i.steerable_sessions.insert("s-r1".into());
    let t = task(TaskStage::InFlight);
    let r = run("r1", RoleKind::Implement, RunStatus::Running);
    let runs = [&r];
    let s = task_stall(&facts(&t, &runs), &ctx(&i, 10_000)).unwrap();
    assert_eq!(s.actions, [Nudge, OpenSession, Stop]);
}

#[test]
fn a_queued_run_is_never_silent_and_never_stalls_its_task() {
    let i = inputs();
    let t = task(TaskStage::InFlight);
    let r = FactoryRun {
        started_at: None,
        ..run("r1", RoleKind::Implement, RunStatus::Queued)
    };
    let runs = [&r];
    assert_eq!(task_stall(&facts(&t, &runs), &ctx(&i, 100_000)), None);
    assert_eq!(silent_seconds(&r, t0() + Duration::seconds(100_000)), None);
}

// ----- waiting_on_owner -----

#[test]
fn a_run_waiting_on_a_person_is_waiting_on_the_owner_not_silent() {
    let i = inputs();
    let t = task(TaskStage::InFlight);
    let r = FactoryRun {
        last_activity_at: Some(at(50)),
        ..run("r1", RoleKind::Implement, RunStatus::NeedsAttention)
    };
    let runs = [&r];
    let s = task_stall(&facts(&t, &runs), &ctx(&i, 100_000)).unwrap();
    assert_eq!(s.cause, StallCause::WaitingOnOwner);
    assert_eq!(s.actions, [AnswerOwnerAction]);
    assert_eq!(s.since, at(50));
    assert_eq!(s.detail.run_id.as_deref(), Some("r1"));
    assert!(!s.detail.approval && s.detail.owner_action_ids.is_empty());
}

#[test]
fn an_approval_ask_suggests_approve_and_counts_from_the_ask() {
    let i = inputs();
    let t = task(TaskStage::AwaitingApproval);
    let a = action(7, 30);
    let actions = [&a];
    let f = TaskFacts {
        open_actions: &actions,
        approval_action_id: Some(7),
        ..facts(&t, &[])
    };
    let s = task_stall(&f, &ctx(&i, 90)).unwrap();
    assert_eq!(s.cause, StallCause::WaitingOnOwner);
    assert_eq!(s.actions, [Approve]);
    assert!(s.detail.approval);
    assert_eq!(s.detail.owner_action_ids, [7]);
    assert_eq!((s.since.as_str(), s.seconds), (at(30).as_str(), 60));
    // Any other open action on the task: answer it.
    let f = TaskFacts {
        approval_action_id: None,
        ..f
    };
    assert_eq!(
        task_stall(&f, &ctx(&i, 90)).unwrap().actions,
        [AnswerOwnerAction]
    );
}

// ----- waiting_on_lease -----

fn lease(kind: LeaseKind, resource: &str) -> FactoryLease {
    FactoryLease {
        kind,
        resource: resource.into(),
        factory_id: "f1".into(),
        run_id: "h1".into(),
        acquired_at: at(40),
    }
}

fn holder() -> FactoryRun {
    FactoryRun {
        task_id: Some("t2".into()),
        ..run("h1", RoleKind::Implement, RunStatus::Running)
    }
}

#[test]
fn a_ready_backlog_task_waits_on_a_held_lease() {
    let i = inputs();
    let t = task(TaskStage::Backlog);
    let l = lease(LeaseKind::HotFile, "r1:src/lib.rs");
    let h = holder();
    let f = TaskFacts {
        lease_wait: Some(LeaseWait {
            lease: &l,
            holder: &h,
        }),
        ..facts(&t, &[])
    };
    let s = task_stall(&f, &ctx(&i, 100)).unwrap();
    assert_eq!(s.cause, StallCause::WaitingOnLease);
    assert_eq!(s.actions, [WaitForLease, OpenSession]);
    assert_eq!((s.since.as_str(), s.seconds), (at(40).as_str(), 60));
    let d = &s.detail;
    assert_eq!(d.lease_kind, Some(LeaseKind::HotFile));
    assert_eq!(d.lease_resource.as_deref(), Some("src/lib.rs"));
    assert_eq!(
        (
            d.holder_run_id.as_deref(),
            d.holder_task_id.as_deref(),
            d.holder_session_id.as_deref()
        ),
        (Some("h1"), Some("t2"), Some("s-h1"))
    );
    // Not ready: dependencies unmet, or blocked.
    let unmet = TaskFacts {
        unmet_deps: true,
        ..f
    };
    assert_eq!(task_stall(&unmet, &ctx(&i, 100)), None);
    let blocked_task = FactoryTask {
        blocked_reason: Some("x".into()),
        ..t.clone()
    };
    let blocked = TaskFacts {
        task: &blocked_task,
        ..f
    };
    assert_eq!(task_stall(&blocked, &ctx(&i, 100)), None);
}

// ----- precedence and factory status -----

#[test]
fn the_owner_comes_before_silence_silence_before_no_run_and_no_run_before_a_lease() {
    let i = inputs();
    let a = action(7, 30);
    let actions = [&a];
    let silent = run("r1", RoleKind::Implement, RunStatus::Running);
    let silent_runs = [&silent];
    let in_flight = task(TaskStage::InFlight);
    // Owner over silence.
    let f = TaskFacts {
        open_actions: &actions,
        ..facts(&in_flight, &silent_runs)
    };
    assert_eq!(
        task_stall(&f, &ctx(&i, 10_000)).unwrap().cause,
        StallCause::WaitingOnOwner
    );
    // Silence on its own.
    assert_eq!(
        task_stall(&facts(&in_flight, &silent_runs), &ctx(&i, 10_000))
            .unwrap()
            .cause,
        StallCause::RunSilent
    );
    // Owner over no_run.
    let f = TaskFacts {
        open_actions: &actions,
        ..facts(&in_flight, &[])
    };
    assert_eq!(
        task_stall(&f, &ctx(&i, 100)).unwrap().cause,
        StallCause::WaitingOnOwner
    );
    // Owner over a lease.
    let backlog = task(TaskStage::Backlog);
    let l = lease(LeaseKind::Task, "t1");
    let h = holder();
    let f = TaskFacts {
        open_actions: &actions,
        lease_wait: Some(LeaseWait {
            lease: &l,
            holder: &h,
        }),
        ..facts(&backlog, &[])
    };
    assert_eq!(
        task_stall(&f, &ctx(&i, 100)).unwrap().cause,
        StallCause::WaitingOnOwner
    );
}

#[test]
fn a_paused_or_ended_factory_reports_only_the_owner() {
    let i = inputs();
    let in_flight = task(TaskStage::InFlight);
    let silent = run("r1", RoleKind::Implement, RunStatus::Running);
    let silent_runs = [&silent];
    let backlog = task(TaskStage::Backlog);
    let l = lease(LeaseKind::Task, "t1");
    let h = holder();
    let a = action(7, 30);
    let actions = [&a];
    for status in [
        FactoryStatus::Paused,
        FactoryStatus::Completed,
        FactoryStatus::Archived,
    ] {
        let c = StallContext {
            factory_status: status,
            ..ctx(&i, 10_000)
        };
        assert_eq!(task_stall(&facts(&in_flight, &[]), &c), None, "no_run");
        assert_eq!(task_stall(&facts(&in_flight, &silent_runs), &c), None);
        let lease_facts = TaskFacts {
            lease_wait: Some(LeaseWait {
                lease: &l,
                holder: &h,
            }),
            ..facts(&backlog, &[])
        };
        assert_eq!(task_stall(&lease_facts, &c), None, "lease");
        let owner = TaskFacts {
            open_actions: &actions,
            ..facts(&in_flight, &[])
        };
        assert_eq!(
            task_stall(&owner, &c).unwrap().cause,
            StallCause::WaitingOnOwner
        );
    }
}

#[test]
fn the_lead_is_silent_only_mid_turn_and_is_never_offered_stop() {
    let mut i = inputs();
    let lead = FactoryRun {
        task_id: None,
        ..run("lead", RoleKind::Lead, RunStatus::Running)
    };
    assert_eq!(
        lead_stall(&lead, &ctx(&i, 10_000)),
        None,
        "idle between wakes"
    );
    i.busy_sessions.insert("s-lead".into());
    let s = lead_stall(&lead, &ctx(&i, 10_000)).unwrap();
    assert_eq!(
        (s.cause, s.actions.as_slice()),
        (StallCause::RunSilent, &[OpenSession][..])
    );
    i.steerable_sessions.insert("s-lead".into());
    assert_eq!(
        lead_stall(&lead, &ctx(&i, 10_000)).unwrap().actions,
        [Nudge, OpenSession]
    );
}

#[test]
fn the_threshold_setting_has_a_floor_and_falls_back_to_the_default() {
    assert_eq!(threshold_from(None), DEFAULT_SILENCE_THRESHOLD_SECONDS);
    assert_eq!(
        threshold_from(Some("abc")),
        DEFAULT_SILENCE_THRESHOLD_SECONDS
    );
    assert_eq!(threshold_from(Some(" 120 ")), 120);
    assert_eq!(threshold_from(Some("5")), MIN_SILENCE_THRESHOLD_SECONDS);
}

// ----- the snapshot, on a database -----

fn summary<'a>(s: &'a FactoryStatusSnapshot, id: &str) -> &'a crate::model::TaskSummary {
    s.stages
        .iter()
        .flat_map(|c| &c.tasks)
        .find(|t| t.id == id)
        .unwrap()
}

#[test]
fn the_snapshot_carries_stalls_silence_and_the_threshold_setting() {
    let (db, f) = db_with_factory();
    db.set_app_setting(SILENCE_THRESHOLD_SETTING, "120")
        .unwrap();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    let r = mark_running(&db, &r.id, "w1", "s1").unwrap();
    let started = parse_time(r.last_activity_at.as_deref().unwrap()).unwrap();

    let s = factory_status_at(&db, &f.id, started + Duration::seconds(119)).unwrap();
    assert_eq!(s.silence_threshold_seconds, 120);
    assert_eq!(summary(&s, &a.id).stall, None);
    assert!(!summary(&s, &a.id).stalled);
    let run = &s.active_runs[0];
    assert_eq!((run.silent, run.silent_seconds), (false, Some(119)));

    let later = started + Duration::seconds(121);
    let mut inputs = StallInputs::from_settings(&db).unwrap();
    inputs.steerable_sessions = HashSet::from(["s1".to_string()]);
    let s = factory_status_with(&db, &f.id, later, &inputs).unwrap();
    let t = summary(&s, &a.id);
    let stall = t.stall.as_ref().unwrap();
    assert_eq!(stall.cause, StallCause::RunSilent);
    assert_eq!(stall.actions[0], Nudge);
    // A silent run reads as stalled to older readers.
    assert!(t.stalled);
    assert!(s.active_runs[0].silent);

    // Paused: nothing is expected to move.
    pause_factory(&db, &f.id).unwrap();
    let s = factory_status_with(&db, &f.id, later, &inputs).unwrap();
    assert_eq!(summary(&s, &a.id).stall, None);
    assert!(!s.active_runs[0].silent);
}

#[test]
fn stalled_keeps_its_old_meaning_when_the_owner_outranks_no_run() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
    add_owner_action(&db, &f.id, Some(&a.id), "which db?").unwrap();
    let s = factory_status_at(&db, &f.id, Utc::now()).unwrap();
    let t = summary(&s, &a.id);
    assert_eq!(t.stall.as_ref().unwrap().cause, StallCause::WaitingOnOwner);
    assert!(t.stalled, "in flight with nothing running, as before");
}

#[test]
fn a_backlog_task_whose_hot_file_another_run_holds_waits_on_the_lease() {
    let (db, f) = db_with_factory();
    let a = add_task_with(&db, &f, "a", &[], &["src/lib.rs"]);
    let b = add_task_with(&db, &f, "b", &[], &["src/lib.rs"]);
    let ra = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    mark_running(&db, &ra.id, "w1", "s1").unwrap();
    let inputs = StallInputs {
        case_insensitive_paths: false,
        ..StallInputs::from_settings(&db).unwrap()
    };
    let s = factory_status_with(&db, &f.id, Utc::now(), &inputs).unwrap();
    let stall = summary(&s, &b.id).stall.clone().unwrap();
    assert_eq!(stall.cause, StallCause::WaitingOnLease);
    assert_eq!(stall.detail.lease_resource.as_deref(), Some("src/lib.rs"));
    assert_eq!(stall.detail.holder_run_id.as_deref(), Some(ra.id.as_str()));
    assert_eq!(stall.detail.holder_task_id.as_deref(), Some(a.id.as_str()));
    // Once the holder settles, b is free to start.
    settle_run(&db, &ra.id, RunOutcome::TimedOut).unwrap();
    let s = factory_status_with(&db, &f.id, Utc::now(), &inputs).unwrap();
    assert_eq!(summary(&s, &b.id).stall, None);
    // And a, in flight with its run timed out, has no run.
    let stall = summary(&s, &a.id).stall.clone().unwrap();
    assert_eq!(stall.cause, StallCause::NoRun);
    assert_eq!(stall.detail.last_run_end, Some(LastRunEnd::TimedOut));
}

#[test]
fn an_old_snapshot_without_the_new_fields_still_reads() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    mark_running(&db, &r.id, "w1", "s1").unwrap();
    let mut v = serde_json::to_value(factory_status_at(&db, &f.id, Utc::now()).unwrap()).unwrap();
    let o = v.as_object_mut().unwrap();
    o.remove("lead_stall");
    o.remove("silence_threshold_seconds");
    for col in o["stages"].as_array_mut().unwrap() {
        for t in col["tasks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("stall");
        }
    }
    for run in o["active_runs"].as_array_mut().unwrap() {
        let run = run.as_object_mut().unwrap();
        for k in ["last_activity_at", "silent_seconds", "silent"] {
            run.remove(k);
        }
    }
    let old: FactoryStatusSnapshot = serde_json::from_value(v).unwrap();
    assert_eq!(old.active_runs[0].last_activity_at, None);
    assert!(!old.active_runs[0].silent);
    // A run row from before the column reads too.
    let mut run = serde_json::to_value(db.get_factory_run(&r.id).unwrap().unwrap()).unwrap();
    run.as_object_mut().unwrap().remove("last_activity_at");
    let old: FactoryRun = serde_json::from_value(run).unwrap();
    assert_eq!(old.last_activity_at, None);
}

// ----- activity -----

#[test]
fn touch_activity_only_moves_forward_and_ignores_settled_runs() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    // Queued runs count too (the stamp on start is a touch).
    assert!(touch_activity(&db, &r.id, t0()).unwrap());
    let r = mark_running(&db, &r.id, "w1", "s1").unwrap();
    let started = r.last_activity_at.clone().unwrap();
    assert!(started > stamp(t0()), "starting stamps the run");
    let ahead = parse_time(&started).unwrap() + Duration::seconds(30);
    assert!(touch_activity(&db, &r.id, ahead).unwrap());
    assert!(!touch_activity(&db, &r.id, ahead - Duration::seconds(10)).unwrap());
    assert!(!touch_activity(&db, &r.id, ahead).unwrap(), "same time");
    assert_eq!(
        db.get_factory_run(&r.id).unwrap().unwrap().last_activity_at,
        Some(stamp(ahead))
    );
    settle_run(&db, &r.id, RunOutcome::TimedOut).unwrap();
    assert!(!touch_activity(&db, &r.id, ahead + Duration::seconds(60)).unwrap());
    assert_eq!(
        db.get_factory_run(&r.id).unwrap().unwrap().last_activity_at,
        Some(stamp(ahead))
    );
}

#[test]
fn the_migration_applies_to_a_database_from_the_previous_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let id = "20261208013039_factory_run_last_activity";
    {
        let db = Database::open(&path).unwrap();
        seed(&db);
        let f = crate::factory::state::create_factory(&db, new_factory("lead")).unwrap();
        let t = add_task(&db, &f, "t");
        let r = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        db.conn()
            .execute_batch(&format!(
                "UPDATE factory_runs SET started_at = '{T0}' WHERE id = '{}';
                 ALTER TABLE factory_runs DROP COLUMN last_activity_at;
                 DELETE FROM schema_migrations WHERE id = '{id}';",
                r.id
            ))
            .unwrap();
    }
    let db = Database::open(&path).unwrap();
    let applied: bool = db
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE id = ?1)",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert!(applied);
    let runs: Vec<FactoryRun> = db
        .conn()
        .query_row("SELECT id FROM factory_runs", [], |r| r.get::<_, String>(0))
        .map(|id| vec![db.get_factory_run(&id).unwrap().unwrap()])
        .unwrap();
    assert_eq!(runs[0].last_activity_at, None);
    assert_eq!(runs[0].activity_at(), T0, "falls back to started_at");
}

// ----- nudges and wake lines -----

#[test]
fn two_simultaneous_nudges_claim_one_and_a_new_episode_can_be_nudged_again() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    mark_running(&db, &r.id, "w1", "s1").unwrap();
    // Silent: well past the default threshold.
    let later = Utc::now() + Duration::hours(1);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (path, id, barrier) = (path.clone(), r.id.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = open(&path);
                barrier.wait();
                claim_nudge(&db, &id, &StallInputs::default(), later)
                    .unwrap()
                    .is_some()
            })
        })
        .collect();
    let won: usize = handles
        .into_iter()
        .map(|h| usize::from(h.join().unwrap()))
        .sum();
    assert_eq!(won, 1);
    let i = StallInputs::default();
    assert!(
        claim_nudge(&db, &r.id, &i, later).unwrap().is_none(),
        "same episode"
    );
    // New output starts a new episode, once it is silent again.
    touch_activity(&db, &r.id, Utc::now() + Duration::seconds(5)).unwrap();
    assert!(
        claim_nudge(&db, &r.id, &i, later + Duration::hours(1))
            .unwrap()
            .is_some()
    );
    // A run that is not running cannot be nudged.
    settle_run(&db, &r.id, RunOutcome::TimedOut).unwrap();
    assert!(matches!(
        claim_nudge(&db, &r.id, &i, later),
        Err(FactoryError::IllegalRunStatus { .. })
    ));
}

#[test]
fn a_run_that_is_not_silent_is_not_nudged_and_keeps_its_claim() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    let r = mark_running(&db, &r.id, "w1", "s1").unwrap();
    let started = parse_time(r.last_activity_at.as_deref().unwrap()).unwrap();
    let i = StallInputs::default();
    // Output 10 s ago: a working turn.
    let err = claim_nudge(&db, &r.id, &i, started + Duration::seconds(10)).unwrap_err();
    assert!(
        matches!(
            err,
            FactoryError::RunNotSilent {
                silent_seconds: 10,
                threshold_seconds: DEFAULT_SILENCE_THRESHOLD_SECONDS,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), "run_not_silent");
    // Waiting on its own background task: not silent either.
    let waiting = StallInputs {
        background_sessions: HashSet::from(["s1".to_string()]),
        ..StallInputs::default()
    };
    let late = started + Duration::hours(1);
    assert!(matches!(
        claim_nudge(&db, &r.id, &waiting, late),
        Err(FactoryError::RunNotSilent { .. })
    ));
    // Neither refusal spent the episode's nudge.
    assert!(claim_nudge(&db, &r.id, &i, late).unwrap().is_some());
}

#[test]
fn a_run_waiting_on_its_own_background_task_is_not_silent_or_stalled() {
    let mut i = inputs();
    i.background_sessions.insert("s-r1".into());
    let t = task(TaskStage::InFlight);
    let r = run("r1", RoleKind::Implement, RunStatus::Running);
    let runs = [&r];
    let c = ctx(&i, 100_000);
    assert_eq!(silence(&r, &c), None);
    assert_eq!(task_stall(&facts(&t, &runs), &c), None);
}

#[test]
fn a_silent_run_wakes_the_lead_once_per_episode() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    let r = mark_running(&db, &r.id, "w1", "s1").unwrap();
    let cursor_before = crate::factory::orchestration::pending_wake(&db, &f.id).unwrap();
    if let Some(b) = &cursor_before {
        crate::factory::orchestration::advance_wake(&db, b).unwrap();
    }
    let r = FactoryRun {
        deadline_at: Some(stamp(Utc::now() + Duration::minutes(20))),
        ..r
    };
    assert!(note_run_silent(&db, &r, 660).unwrap().is_some());
    assert!(
        note_run_silent(&db, &r, 720).unwrap().is_none(),
        "still silent"
    );
    let batch = crate::factory::orchestration::pending_wake(&db, &f.id)
        .unwrap()
        .unwrap();
    assert_eq!(batch.items.len(), 1);
    let outcome = &batch.items[0].outcome;
    assert!(
        outcome.starts_with("has had no output for 11 min; deadline in 1"),
        "{outcome}"
    );
    // After new output, a new silence is a new line.
    touch_activity(&db, &r.id, Utc::now() + Duration::seconds(5)).unwrap();
    let r = db.get_factory_run(&r.id).unwrap().unwrap();
    assert!(note_run_silent(&db, &r, 600).unwrap().is_some());
}

#[test]
fn no_run_waits_on_the_lead_while_it_is_mid_turn() {
    // A worker's run settled; the wake it sent has the lead mid-turn. The
    // task waits on the lead's next move, so it is not stalled.
    let i = inputs();
    let t = task(TaskStage::InReview);
    let r = settled("r1", RoleKind::Review, RunStatus::Completed, 100);
    let runs = [&r];
    let busy = TaskFacts {
        lead_busy: true,
        ..facts(&t, &runs)
    };
    assert_eq!(task_stall(&busy, &ctx(&i, 300)), None);
    // The lead ended its turn without moving the task: now it is stuck.
    assert_eq!(
        task_stall(&facts(&t, &runs), &ctx(&i, 300)).unwrap().cause,
        StallCause::NoRun
    );
}

#[test]
fn lead_mid_turn_needs_an_unsettled_lead_run_with_a_busy_session() {
    let mut i = inputs();
    let lead = FactoryRun {
        task_id: None,
        ..run("lead", RoleKind::Lead, RunStatus::Running)
    };
    let worker = run("w", RoleKind::Implement, RunStatus::Running);
    i.busy_sessions.insert("s-w".into());
    assert!(
        !lead_mid_turn(&[lead.clone(), worker.clone()], &i),
        "idle lead"
    );
    i.busy_sessions.insert("s-lead".into());
    assert!(lead_mid_turn(&[lead.clone(), worker], &i));
    let stopped = FactoryRun {
        status: RunStatus::Stopped,
        ..lead
    };
    assert!(!lead_mid_turn(&[stopped], &i), "settled lead run");
}

#[test]
fn in_memory_session_activity_supersedes_older_persisted_activity_and_never_moves_back() {
    let (db, f) = db_with_factory();
    db.set_app_setting(SILENCE_THRESHOLD_SETTING, "120")
        .unwrap();
    let a = add_task(&db, &f, "a");
    let r = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    let r = mark_running(&db, &r.id, "w1", "s1").unwrap();
    let started = parse_time(r.last_activity_at.as_deref().unwrap()).unwrap();

    // Newer in-memory activity prevents a false RunSilent even before DB flush.
    let recent = started + Duration::seconds(110);
    let mut inputs = StallInputs::from_settings(&db).unwrap();
    inputs.session_activity.insert("s1".into(), recent);
    let snap = factory_status_with(&db, &f.id, started + Duration::seconds(150), &inputs).unwrap();
    let task = summary(&snap, &a.id);
    assert_eq!(task.stall, None);
    assert!(!task.stalled);
    assert!(!snap.active_runs[0].silent);
    assert_eq!(snap.active_runs[0].silent_seconds, Some(40));
    assert_eq!(snap.active_runs[0].last_activity_at, Some(stamp(recent)));

    // Older in-memory activity (e.g. from an earlier run on the same session)
    // never moves the effective timestamp backwards past the run's persisted one.
    let mut stale = StallInputs::from_settings(&db).unwrap();
    stale
        .session_activity
        .insert("s1".into(), started - Duration::seconds(600));
    let snap = factory_status_with(&db, &f.id, started + Duration::seconds(30), &stale).unwrap();
    assert_eq!(summary(&snap, &a.id).stall, None);
    assert_eq!(snap.active_runs[0].silent_seconds, Some(30));
    assert_eq!(
        snap.active_runs[0].last_activity_at.as_deref(),
        r.last_activity_at.as_deref()
    );
}
