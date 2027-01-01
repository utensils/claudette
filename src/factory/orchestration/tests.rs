use std::sync::{Arc, Barrier};

use super::*;
use crate::factory::runs::{mark_running, plan_run, settle_run};
use crate::factory::state::get_task;
use crate::factory::test_support::*;

fn worker_report(summary: &str, pr_url: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "prUrl": pr_url,
        "branch": "factory/t",
        "checks": [],
        "decisions": [],
        "unverified": [],
        "summary": summary,
    })
}

/// An implement run for `task`, running in its own worker workspace
/// (`w1`..`w3` by the task's position in the factory).
fn running(db: &Database, f: &Factory, task: &FactoryTask, kind: RoleKind) -> FactoryRun {
    let run = plan_ok(db, f, Some(task), kind);
    let position = db
        .list_factory_tasks(&f.id)
        .unwrap()
        .iter()
        .position(|t| t.id == task.id)
        .unwrap();
    let ws = format!("w{}", position + 1);
    mark_running(db, &run.id, &ws, &format!("s-{}", run.id)).unwrap()
}

fn events_of(db: &Database, f: &Factory, key: &str) -> usize {
    db.list_factory_events(&f.id)
        .unwrap()
        .iter()
        .filter(|e| note_key(e) == Some(key))
        .count()
}

// ----- turn ends -----

#[test]
fn a_turn_end_maps_to_one_action_per_case() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let queued = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    let run = mark_running(&db, &queued.id, "w1", "s1").unwrap();
    let lead = plan_ok(&db, &f, None, RoleKind::Lead);
    let ok = TurnEnd {
        completed_ok: true,
        ..Default::default()
    };
    let act = |r: Option<&FactoryRun>, end: TurnEnd| decide_turn_end(r, end);

    assert_eq!(act(None, ok).action, TurnEndAction::Ignore);
    assert_eq!(act(Some(&queued), ok).action, TurnEndAction::Ignore);
    // A lead run is never settled at a turn end, however it ended (D23).
    for end in [
        ok,
        TurnEnd::default(),
        TurnEnd {
            stopped_by_user: true,
            ..ok
        },
    ] {
        assert_eq!(act(Some(&lead), end).action, TurnEndAction::WakeLead);
    }
    assert_eq!(act(Some(&run), ok).action, TurnEndAction::RemindOrSettle);
    assert_eq!(
        act(Some(&run), TurnEnd::default()).action,
        TurnEndAction::SettleFailed
    );
    let stopped = TurnEnd {
        stopped_by_user: true,
        ..ok
    };
    assert_eq!(
        act(Some(&run), stopped).action,
        TurnEndAction::SettleStopped
    );
    let waiting = TurnEnd {
        needs_attention: true,
        ..ok
    };
    assert_eq!(
        act(Some(&run), waiting).action,
        TurnEndAction::MarkAttention
    );
    assert!(!act(Some(&run), ok).clear_attention);

    let flagged = set_attention(&db, &run.id, true).unwrap().unwrap();
    assert_eq!(act(Some(&flagged), waiting).action, TurnEndAction::Ignore);
    let resumed = act(Some(&flagged), ok);
    assert!(resumed.clear_attention);
    assert_eq!(resumed.action, TurnEndAction::RemindOrSettle);
}

#[test]
fn turn_end_outcomes_store_the_right_status() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    for (action, status, error) in [
        (
            TurnEndAction::SettleStopped,
            RunStatus::Stopped,
            Some(STOPPED_BY_USER),
        ),
        (
            TurnEndAction::SettleFailed,
            RunStatus::Failed,
            Some(TURN_ERROR),
        ),
        (
            TurnEndAction::RemindOrSettle,
            RunStatus::Failed,
            Some(runs::MISSING_REPORT),
        ),
    ] {
        let run = running(&db, &f, &t, RoleKind::Implement);
        let settled = settle_run(&db, &run.id, turn_end_outcome(action).unwrap()).unwrap();
        assert_eq!(settled.run.status, status);
        assert_eq!(settled.run.error.as_deref(), error);
    }
    assert_eq!(turn_end_outcome(TurnEndAction::WakeLead), None);
}

#[test]
fn the_reminder_is_claimed_once_per_run_even_after_a_restart() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    assert!(!reminder_sent(&db, &run.id).unwrap());
    assert!(claim_reminder(&db, &run).unwrap());
    assert!(!claim_reminder(&db, &run).unwrap());
    // A fresh connection (the app restarted) sees the claim.
    let after_restart = open(&path);
    assert!(reminder_sent(&after_restart, &run.id).unwrap());
    assert!(!claim_reminder(&after_restart, &run).unwrap());
    assert_eq!(events_of(&db, &f, REPORT_REMINDER), 1);
    // Another run gets its own reminder.
    let other = running(&db, &f, &add_task(&db, &f, "u"), RoleKind::Implement);
    assert!(claim_reminder(&db, &other).unwrap());
}

#[test]
fn racing_reminder_claims_have_one_winner() {
    for _ in 0..5 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        let t = add_task(&db, &f, "t");
        let run = running(&db, &f, &t, RoleKind::Implement);
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, run, barrier) = (path.clone(), run.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    claim_reminder(&db, &run).unwrap()
                })
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|won| *won)
            .count();
        assert_eq!(wins, 1);
        assert_eq!(events_of(&db, &f, REPORT_REMINDER), 1);
    }
}

#[test]
fn the_reminder_names_the_kinds_report_shape() {
    assert!(reminder_prompt(RoleKind::Implement).contains("report_submit"));
    assert!(
        reminder_prompt(RoleKind::Implement)
            .contains(super::super::briefs::WORKER_REPORT_INSTRUCTIONS)
    );
    assert!(
        reminder_prompt(RoleKind::Review)
            .contains(super::super::briefs::REVIEWER_REPORT_INSTRUCTIONS)
    );
}

// ----- attention -----

#[test]
fn attention_changes_write_one_note_each() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    assert!(set_attention(&db, &run.id, true).unwrap().is_some());
    assert!(set_attention(&db, &run.id, true).unwrap().is_none());
    assert_eq!(events_of(&db, &f, RUN_NEEDS_ATTENTION), 1);
    assert!(set_attention(&db, &run.id, false).unwrap().is_some());
    assert!(set_attention(&db, &run.id, false).unwrap().is_none());
    assert_eq!(events_of(&db, &f, RUN_ATTENTION_CLEARED), 1);
    assert_eq!(
        runs::get_run(&db, &run.id).unwrap().status,
        RunStatus::Running
    );
}

fn prompt(req_id: &str, kind: &str, summary: &str) -> AttentionPrompt {
    AttentionPrompt {
        request_id: req_id.to_string(),
        kind: kind.to_string(),
        tool_name: match kind {
            "question" => "AskUserQuestion",
            "plan" => "ExitPlanMode",
            _ => "CodexCommandApproval",
        }
        .to_string(),
        summary: summary.to_string(),
    }
}

#[test]
fn prompt_attention_wakes_with_details_allows_multi_prompt_and_caps_at_five() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let run = running(
        &db,
        &f,
        &add_task(&db, &f, "Add export"),
        RoleKind::Implement,
    );

    // First prompt transitions Running -> NeedsAttention and wakes lead with details.
    let updated = set_attention_for_prompt(
        &db,
        &run.id,
        &prompt("req-1", "question", "Comma or semicolon delimiter?"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(updated.status, RunStatus::NeedsAttention);

    let items = deliver(&db, &f);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].run_id, run.id);
    assert!(
        items[0].outcome.contains("waiting on question")
            && items[0].outcome.contains("req-1")
            && items[0].outcome.contains("run_pending_requests")
            && items[0].outcome.contains("run_respond"),
        "{:?}",
        items[0]
    );
    assert_eq!(
        items[0].summary.as_deref(),
        Some("Comma or semicolon delimiter?")
    );

    // Lead answers req-1 (clears attention), then req-2 arrives -> wakes again.
    set_attention(&db, &run.id, false).unwrap().unwrap();
    set_attention_for_prompt(
        &db,
        &run.id,
        &prompt("req-2", "plan", "Approve migration plan"),
    )
    .unwrap()
    .unwrap();
    let items = deliver(&db, &f);
    assert_eq!(items.len(), 1);
    assert!(items[0].outcome.contains("req-2"), "{:?}", items[0]);
    assert_eq!(items[0].summary.as_deref(), Some("Approve migration plan"));

    // Two concurrent prompts while already in NeedsAttention both wake the lead.
    set_attention_for_prompt(
        &db,
        &run.id,
        &prompt("req-3", "approval", "Command: cargo test"),
    )
    .unwrap()
    .unwrap();
    set_attention_for_prompt(
        &db,
        &run.id,
        &prompt("req-4", "question", "Keep legacy flag?"),
    )
    .unwrap()
    .unwrap();
    let items = deliver(&db, &f);
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items[0].outcome.contains("req-3"));
    assert!(items[1].outcome.contains("req-4"));

    // Prompt cleared before delivery does not wake and does not consume the cap.
    set_attention(&db, &run.id, false).unwrap().unwrap();
    set_attention_for_prompt(&db, &run.id, &prompt("req-cancelled", "question", "Temp"))
        .unwrap()
        .unwrap();
    set_attention(&db, &run.id, false).unwrap().unwrap();
    assert!(deliver(&db, &f).is_empty());

    // 5th delivered prompt still wakes (even across a DB reopen / restart).
    let reopened = open(&path);
    set_attention_for_prompt(&reopened, &run.id, &prompt("req-5", "question", "Fifth"))
        .unwrap()
        .unwrap();
    let items = deliver(&reopened, &f);
    assert_eq!(items.len(), 1);
    assert!(items[0].outcome.contains("req-5"));

    // 6th prompt exceeds MAX_PROMPT_WAKES_PER_RUN (5) and is suppressed.
    set_attention(&reopened, &run.id, false).unwrap().unwrap();
    set_attention_for_prompt(&reopened, &run.id, &prompt("req-6", "question", "Sixth"))
        .unwrap()
        .unwrap();
    assert!(
        deliver(&reopened, &f).is_empty(),
        "per-run prompt wake cap must suppress runaway loops"
    );
}

// ----- wake -----

#[test]
fn a_wake_batch_lists_settles_and_attention_since_the_cursor_and_skips_the_lead() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "Add login");
    let lead = plan_ok(&db, &f, None, RoleKind::Lead);
    let run = running(&db, &f, &t, RoleKind::Implement);
    set_attention(&db, &run.id, true).unwrap();
    let long = "word ".repeat(100);
    settle_run(
        &db,
        &run.id,
        RunOutcome::Completed {
            report: Some(worker_report(&long, None)),
        },
    )
    .unwrap();
    settle_run(&db, &lead.id, RunOutcome::Completed { report: None }).unwrap();

    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 2, "{batch:?}");
    assert_eq!(batch.items[0].outcome, "needs attention");
    assert_eq!(batch.items[1].outcome, "completed (completed)");
    assert_eq!(batch.items[1].task_title, "Add login");
    let summary = batch.items[1].summary.as_deref().unwrap();
    assert_eq!(summary.chars().count(), WAKE_SUMMARY_CHARS + 1);
    assert!(summary.ends_with('…'));
    // The cursor covers the lead's settle too, though it is not listed.
    let newest = db.list_factory_events(&f.id).unwrap().last().unwrap().id;
    assert_eq!(batch.through_event_id, newest);

    let message = format_wake_message(&batch);
    assert_eq!(message.lines().count(), 1 + 2 + 1 + 1);
    assert!(message.starts_with("<factory_update>\n"));
    assert!(message.contains(&format!("run {} · implement · Add login", run.id)));
    assert!(message.ends_with(&format!("{WAKE_FOOTER}\n</factory_update>")));

    assert!(advance_wake(&db, &batch).unwrap());
    assert!(!advance_wake(&db, &batch).unwrap(), "the cursor moves once");
    assert_eq!(pending_wake(&db, &f.id).unwrap(), None);

    // Something new after the cursor is pending again, alone.
    let next = running(&db, &f, &add_task(&db, &f, "u"), RoleKind::Implement);
    settle_run(&db, &next.id, RunOutcome::TimedOut).unwrap();
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 1);
    assert_eq!(batch.items[0].outcome, "timed out");
}

#[test]
fn an_older_cursor_never_moves_the_cursor_back() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &run.id, RunOutcome::TimedOut).unwrap();
    let old = pending_wake(&db, &f.id).unwrap().unwrap();
    let other = running(&db, &f, &add_task(&db, &f, "u"), RoleKind::Implement);
    settle_run(&db, &other.id, RunOutcome::TimedOut).unwrap();
    let new = pending_wake(&db, &f.id).unwrap().unwrap();
    assert!(advance_wake(&db, &new).unwrap());
    assert!(!advance_wake(&db, &old).unwrap());
    assert_eq!(pending_wake(&db, &f.id).unwrap(), None);
}

// ----- attention in the wake (T28) -----

/// Deliver whatever is pending, as the orchestrator does (an empty batch
/// only moves the cursor), and return its lines.
fn deliver(db: &Database, f: &Factory) -> Vec<WakeItem> {
    let Some(batch) = pending_wake(db, &f.id).unwrap() else {
        return Vec::new();
    };
    advance_wake(db, &batch).unwrap();
    batch.items
}

#[test]
fn a_flapping_run_is_reported_once_across_batches() {
    let (db, f) = db_with_factory();
    let run = running(&db, &f, &add_task(&db, &f, "t"), RoleKind::Implement);
    let mut lines = Vec::new();
    for needs in [true, false, true, false, true] {
        set_attention(&db, &run.id, needs).unwrap().unwrap();
        lines.extend(deliver(&db, &f));
    }
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].run_id, run.id);
    assert_eq!(lines[0].outcome, "needs attention");
}

#[test]
fn a_cleared_note_alone_is_no_line_and_no_turn() {
    let (db, f) = db_with_factory();
    let run = running(&db, &f, &add_task(&db, &f, "t"), RoleKind::Implement);
    set_attention(&db, &run.id, true).unwrap().unwrap();
    assert_eq!(deliver(&db, &f).len(), 1);
    set_attention(&db, &run.id, false).unwrap().unwrap();
    // Nothing to tell: an empty batch, which the orchestrator only uses to
    // move the cursor (it never sends one).
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert!(batch.items.is_empty(), "{batch:?}");
    assert!(advance_wake(&db, &batch).unwrap());
    assert_eq!(pending_wake(&db, &f.id).unwrap(), None);
}

#[test]
fn attention_cleared_before_delivery_is_no_line_and_a_later_need_still_is() {
    let (db, f) = db_with_factory();
    let run = running(&db, &f, &add_task(&db, &f, "t"), RoleKind::Implement);
    set_attention(&db, &run.id, true).unwrap().unwrap();
    set_attention(&db, &run.id, false).unwrap().unwrap();
    assert!(deliver(&db, &f).is_empty());
    // The lead was never told, so the run's next need is its one line.
    set_attention(&db, &run.id, true).unwrap().unwrap();
    let lines = deliver(&db, &f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].outcome, "needs attention");
    // And within one batch: needs, cleared, needs reports the last need.
    let other = running(&db, &f, &add_task(&db, &f, "u"), RoleKind::Implement);
    set_attention(&db, &other.id, true).unwrap().unwrap();
    set_attention(&db, &other.id, false).unwrap().unwrap();
    let last = set_attention(&db, &other.id, true).unwrap().unwrap();
    let lines = deliver(&db, &f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].run_id, last.id);
}

#[test]
fn two_runs_needing_attention_each_get_their_line() {
    let (db, f) = db_with_factory();
    let a = running(&db, &f, &add_task(&db, &f, "a"), RoleKind::Implement);
    let b = running(&db, &f, &add_task(&db, &f, "b"), RoleKind::Implement);
    set_attention(&db, &a.id, true).unwrap().unwrap();
    assert_eq!(deliver(&db, &f).len(), 1);
    // `a` flaps again in the same batch `b` first needs attention.
    set_attention(&db, &a.id, false).unwrap().unwrap();
    set_attention(&db, &b.id, true).unwrap().unwrap();
    set_attention(&db, &a.id, true).unwrap().unwrap();
    let lines = deliver(&db, &f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].run_id, b.id);
}

#[test]
fn a_run_that_needed_attention_still_reports_its_settle() {
    let (db, f) = db_with_factory();
    let run = running(&db, &f, &add_task(&db, &f, "t"), RoleKind::Implement);
    set_attention(&db, &run.id, true).unwrap().unwrap();
    assert_eq!(deliver(&db, &f).len(), 1);
    // The turn end clears the flag, then the run settles.
    set_attention(&db, &run.id, false).unwrap().unwrap();
    settle_run(&db, &run.id, RunOutcome::TimedOut).unwrap();
    let lines = deliver(&db, &f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].outcome, "timed out");

    // Unreported: a need cleared by the turn end before delivery, then the
    // settle, is the settle alone.
    let other = running(&db, &f, &add_task(&db, &f, "u"), RoleKind::Implement);
    set_attention(&db, &other.id, true).unwrap().unwrap();
    set_attention(&db, &other.id, false).unwrap().unwrap();
    settle_run(&db, &other.id, RunOutcome::TimedOut).unwrap();
    let lines = deliver(&db, &f);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0].outcome, "timed out");
}

#[test]
fn which_attention_is_reported_survives_a_restart() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let a = running(&db, &f, &add_task(&db, &f, "a"), RoleKind::Implement);
    let b = running(&db, &f, &add_task(&db, &f, "b"), RoleKind::Implement);
    set_attention(&db, &a.id, true).unwrap().unwrap();
    assert_eq!(deliver(&db, &f).len(), 1);
    set_attention(&db, &b.id, true).unwrap().unwrap();
    set_attention(&db, &b.id, false).unwrap().unwrap();
    assert!(deliver(&db, &f).is_empty());
    set_attention(&db, &a.id, false).unwrap().unwrap();
    set_attention(&db, &a.id, true).unwrap().unwrap();
    set_attention(&db, &b.id, true).unwrap().unwrap();
    let before = pending_wake(&db, &f.id).unwrap().unwrap();
    // A fresh connection (the app restarted) computes the same batch.
    let after_restart = open(&path);
    let after = pending_wake(&after_restart, &f.id).unwrap().unwrap();
    assert_eq!(before, after);
    assert_eq!(after.items.len(), 1, "{after:?}");
    assert_eq!(after.items[0].run_id, b.id);
    advance_wake(&after_restart, &after).unwrap();
    set_attention(&after_restart, &b.id, false)
        .unwrap()
        .unwrap();
    set_attention(&after_restart, &b.id, true).unwrap().unwrap();
    assert!(deliver(&open(&path), &f).is_empty());
}

#[test]
fn only_an_active_factory_with_a_lead_session_is_woken() {
    let (_db, mut f) = db_with_factory();
    f.lead_session_id = Some("lead-session".into());
    assert!(wake_allowed(&f));
    for status in [
        FactoryStatus::Paused,
        FactoryStatus::Completed,
        FactoryStatus::Archived,
    ] {
        f.status = status;
        assert!(!wake_allowed(&f));
    }
    f.status = FactoryStatus::Active;
    f.lead_session_id = None;
    assert!(!wake_allowed(&f));
}

// ----- reports -----

#[test]
fn an_invalid_report_is_refused_without_settling_and_a_valid_one_links_the_pr() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);

    let bad = serde_json::json!({ "status": "completed" });
    let err = submit_report(&db, &run, bad).unwrap_err();
    assert_eq!(err.code(), "invalid_report");
    let huge = worker_report(&"x".repeat(runs::MAX_REPORT_BYTES), None);
    assert_eq!(
        submit_report(&db, &run, huge).unwrap_err().code(),
        "invalid"
    );
    assert_eq!(
        runs::get_run(&db, &run.id).unwrap().status,
        RunStatus::Running
    );

    let url = "https://github.com/o/r/pull/42";
    let settled = submit_report(&db, &run, worker_report("done", Some(url))).unwrap();
    assert!(settled.newly_settled);
    assert_eq!(settled.run.status, RunStatus::Completed);
    let task = get_task(&db, &t.id).unwrap();
    assert_eq!(task.pr_url.as_deref(), Some(url));
    assert_eq!(task.pr_number, Some(42));

    // A second submission changes nothing.
    let again = submit_report(&db, &run, worker_report("again", None)).unwrap();
    assert!(!again.newly_settled);
    let settles = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == FactoryEventKind::RunSettled)
        .count();
    assert_eq!(settles, 1);
}

#[test]
fn racing_report_submissions_settle_once() {
    for _ in 0..5 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        let t = add_task(&db, &f, "t");
        let run = running(&db, &f, &t, RoleKind::Implement);
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|i| {
                let (path, run, barrier) = (path.clone(), run.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    submit_report(&db, &run, worker_report(&format!("r{i}"), None))
                        .unwrap()
                        .newly_settled
                })
            })
            .collect();
        let wins = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|w| *w)
            .count();
        assert_eq!(wins, 1);
        assert_eq!(pending_wake(&db, &f.id).unwrap().unwrap().items.len(), 1);
    }
}

#[test]
fn the_lead_submits_no_report() {
    let (db, f) = db_with_factory();
    let lead = plan_ok(&db, &f, None, RoleKind::Lead);
    let err = submit_report(&db, &lead, worker_report("x", None)).unwrap_err();
    assert_eq!(err.code(), "invalid");
}

// ----- guards -----

#[test]
fn a_review_waits_for_the_tasks_worker_run_to_settle() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    // The core alone would plan it.
    let mut req = plan(&f, Some(&t), RoleKind::Review);
    req.permission = Some("review".into());
    let err = plan_run_guarded(&db, req.clone()).unwrap_err();
    assert_eq!(err.code(), "task_has_active_run");
    settle_run(&db, &run.id, RunOutcome::TimedOut).unwrap();
    assert_eq!(
        plan_run_guarded(&db, req).unwrap().role_kind,
        RoleKind::Review
    );
}

#[test]
fn pr_numbers_come_from_pull_urls_only() {
    assert_eq!(pr_number_from_url("https://github.com/o/r/pull/7"), Some(7));
    assert_eq!(
        pr_number_from_url("https://github.com/o/r/pull/7/"),
        Some(7)
    );
    assert_eq!(
        pr_number_from_url("https://github.com/o/r/pull/7#x"),
        Some(7)
    );
    assert_eq!(pr_number_from_url("https://github.com/o/r/issues/7"), None);
    assert_eq!(pr_number_from_url("not a url"), None);
}

#[test]
fn the_session_lookup_a_turn_end_makes_uses_the_session_index() {
    let (db, _f) = db_with_factory();
    let plan: Vec<String> = db
        .conn()
        .prepare(
            "EXPLAIN QUERY PLAN SELECT id FROM factory_runs
             WHERE chat_session_id = ?1 AND status IN ('queued', 'running', 'needs_attention')
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
        )
        .unwrap()
        .query_map(["s"], |r| r.get::<_, String>(3))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(
        plan.iter().any(|l| l.contains("idx_factory_runs_session")),
        "{plan:?}"
    );
}

#[test]
fn the_reviewer_cap_read_every_send_makes_is_two_index_searches() {
    let (db, _f) = db_with_factory();
    let plan = |db: &Database| -> Vec<String> {
        db.conn()
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                Database::HAD_REVIEW_RUN_SQL
            ))
            .unwrap()
            .query_map(["s"], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    let with_index = plan(&db);
    assert!(
        !with_index
            .iter()
            .any(|l| l.starts_with("SCAN ") && l != "SCAN CONSTANT ROW"),
        "{with_index:?}"
    );
    assert!(
        with_index
            .iter()
            .any(|l| l.contains("idx_factory_events_abandoned_session")),
        "{with_index:?}"
    );
    // Without it, every send scans the factory event log.
    db.conn()
        .execute_batch("DROP INDEX idx_factory_events_abandoned_session")
        .unwrap();
    let without = plan(&db);
    assert!(
        without.iter().any(|l| l.starts_with("SCAN factory_events")),
        "{without:?}"
    );
}

#[test]
fn an_abandoned_review_tab_is_still_capped_through_the_index() {
    let (db, f) = db_with_factory();
    db.insert_factory_event(
        &f.id,
        None,
        None,
        crate::model::FactoryEventKind::Note,
        "fallback",
        Some(&serde_json::json!({
            "event": crate::factory::review_merge::FALLBACK_USED,
            "abandoned_session": "tab-1",
        })),
    )
    .unwrap();
    assert!(db.factory_session_had_review_run("tab-1").unwrap());
    assert!(!db.factory_session_had_review_run("tab-2").unwrap());
}

#[test]
fn a_note_whose_data_is_not_json_still_inserts_and_is_not_indexed() {
    let (db, f) = db_with_factory();
    db.conn()
        .execute(
            "INSERT INTO factory_events (factory_id, kind, body, data_json, created_at)
             VALUES (?1, 'note', 'legacy', 'not json', '2026-01-01T00:00:00Z')",
            [&f.id],
        )
        .unwrap();
    // The reviewer-cap read skips it rather than failing (failing closed
    // would refuse every send).
    assert!(!db.factory_session_had_review_run("not json").unwrap());
}

// ----- fix round -----

#[test]
fn a_reviewer_session_is_capped_at_review_for_every_send() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let mut req = plan(&f, Some(&t), RoleKind::Review);
    req.permission = Some("full".into());
    let review = plan_run(&db, req).unwrap();
    mark_running(&db, &review.id, "w1", "review-session").unwrap();

    let info = session_info(&db, "review-session").unwrap();
    assert!(info.reviewer);
    assert_eq!(
        info.active_run.as_ref().map(|r| r.id.as_str()),
        Some(review.id.as_str())
    );
    for requested in [
        None,
        Some("full"),
        Some("standard"),
        Some("review"),
        Some("bogus"),
    ] {
        assert_eq!(info.level_cap(requested), Some("review"), "{requested:?}");
    }
    assert_eq!(info.level_cap(Some("readonly")), Some("readonly"));
    // Still capped after the review settles: the owner may keep typing there.
    settle_run(&db, &review.id, RunOutcome::TimedOut).unwrap();
    let settled = session_info(&db, "review-session").unwrap();
    assert!(settled.active_run.is_none());
    assert_eq!(settled.level_cap(Some("full")), Some("review"));

    // A worker session and an ordinary session are left alone.
    let worker_info = session_info(&db, &format!("s-{}", worker.id)).unwrap();
    assert!(!worker_info.reviewer);
    assert_eq!(worker_info.level_cap(Some("full")), None);
    assert_eq!(
        session_info(&db, "plain").unwrap(),
        SessionFactoryInfo::default()
    );
}

/// Every session of a workspace made to review a pull request is held to
/// `review` like a factory reviewer, but is not one: it may ask to post on its
/// pull request and is not refused as a factory session.
#[test]
fn a_review_workspace_pins_every_session_in_it() {
    let (db, f) = db_with_factory();
    let ws = crate::db::test_support::make_workspace("rw", "r1", "review-7");
    let link = crate::db::NewReviewLink {
        number: 7,
        url: "https://github.com/o/r/pull/7",
        title: "t",
        head_sha: "a",
    };
    assert_eq!(db.insert_review_workspace(&ws, link).unwrap(), None);
    let first = db.default_session_id_for_workspace("rw").unwrap().unwrap();
    let second = db.create_chat_session("rw").unwrap().id;
    for session in [&first, &second] {
        for requested in [None, Some("full"), Some("standard"), Some("bogus")] {
            assert_eq!(send_level(&db, session, requested).unwrap(), "review");
        }
        assert_eq!(
            send_level(&db, session, Some("readonly")).unwrap(),
            "readonly"
        );
        let info = session_info(&db, session).unwrap();
        assert!(!info.reviewer);
        assert_eq!(info.post_url(), Some(link.url));
        assert_eq!(review_approval_refusal(&db, session).unwrap(), None);
        assert_eq!(scheduling_refusal(&db, session).unwrap(), None);
        assert_eq!(
            document_write_refusal(&db, session).unwrap(),
            Some(PROJECT_REVIEW_DOCUMENT_WRITE_REFUSED)
        );
    }
    assert_eq!(document_write_refusal(&db, "plain").unwrap(), None);

    // A factory reviewer never gets the posting exception, not even in here.
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    db.conn()
        .execute("UPDATE factory_tasks SET workspace_id = 'rw'", [])
        .unwrap();
    mark_running(&db, &review.id, "rw", &second).unwrap();
    let info = session_info(&db, &second).unwrap();
    assert_eq!((info.reviewer, info.post_url()), (true, None));
    assert_eq!(
        review_approval_refusal(&db, &second).unwrap(),
        Some(REVIEW_APPROVAL_REFUSED)
    );
    assert_eq!(
        document_write_refusal(&db, &second).unwrap(),
        Some(DOCUMENT_WRITE_REFUSED)
    );
    // Nor does one in an ordinary workspace have a pull request.
    let plain = session_info(&db, "plain").unwrap();
    assert_eq!(
        (plain.post_url(), plain.level_cap(Some("full"))),
        (None, None)
    );
    // A stored URL that isn't this pull request's can't be posted on.
    for url in ["", "https://github.com/o/r/pull/1", "https://h.test/o/r"] {
        db.conn()
            .execute("UPDATE workspace_scm_links SET url = ?1", [url])
            .unwrap();
        let info = session_info(&db, &first).unwrap();
        assert!(info.project_review.is_some());
        assert_eq!(info.post_url(), None, "{url:?}");
    }
}

/// The one decision every send path uses, the standalone server included.
#[test]
fn every_send_path_gets_the_capped_level_from_one_read() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    mark_running(&db, &review.id, "w1", "review-session").unwrap();

    for requested in [None, Some("full"), Some("standard")] {
        assert_eq!(
            send_level(&db, "review-session", requested).unwrap(),
            "review"
        );
    }
    assert_eq!(
        send_level(&db, "review-session", Some("readonly")).unwrap(),
        "readonly"
    );
    assert_eq!(send_level(&db, "plain", None).unwrap(), "full");
    assert_eq!(
        send_level(&db, "plain", Some("standard")).unwrap(),
        "standard"
    );
}

#[test]
fn a_reviewer_session_may_not_schedule_and_others_may() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    mark_running(&db, &review.id, "w1", "review-session").unwrap();
    assert_eq!(
        scheduling_refusal(&db, "review-session").unwrap(),
        Some(SCHEDULING_REFUSED)
    );
    // Still refused after the review settles, like the level cap.
    settle_run(&db, &review.id, RunOutcome::TimedOut).unwrap();
    assert!(scheduling_refusal(&db, "review-session").unwrap().is_some());
    assert_eq!(
        scheduling_refusal(&db, &format!("s-{}", worker.id)).unwrap(),
        None
    );
    assert_eq!(scheduling_refusal(&db, "plain").unwrap(), None);
}

/// The approval ceiling every entry point shares: review and merge-review
/// sessions are refused (also after the run settles); worker and ordinary
/// sessions are not.
#[test]
fn a_reviewer_session_may_not_grant_prompts_and_others_may() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    mark_running(&db, &review.id, "w1", "review-session").unwrap();
    assert_eq!(
        review_approval_refusal(&db, "review-session").unwrap(),
        Some(REVIEW_APPROVAL_REFUSED)
    );
    assert!(REVIEW_APPROVAL_REFUSED.starts_with("review_permission_ceiling:"));
    settle_run(&db, &review.id, RunOutcome::TimedOut).unwrap();
    assert!(
        review_approval_refusal(&db, "review-session")
            .unwrap()
            .is_some()
    );
    let merge = plan_run(&db, plan(&f, Some(&t), RoleKind::MergeReview)).unwrap();
    mark_running(&db, &merge.id, "w1", "merge-session").unwrap();
    assert!(
        review_approval_refusal(&db, "merge-session")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        review_approval_refusal(&db, &format!("s-{}", worker.id)).unwrap(),
        None
    );
    assert_eq!(review_approval_refusal(&db, "plain").unwrap(), None);
}

#[test]
fn review_roles_never_run_above_review() {
    for kind in [RoleKind::Review, RoleKind::MergeReview] {
        for level in ["full", "standard", "review", "", "nonsense"] {
            assert_eq!(clamp_role_level(kind, level), "review", "{kind} {level}");
        }
        assert_eq!(clamp_role_level(kind, "readonly"), "readonly");
    }
    assert_eq!(
        clamp_role_level(RoleKind::Implement, "standard"),
        "standard"
    );
    assert_eq!(clamp_role_level(RoleKind::Fix, ""), "full");
    // Bug #11: Lead runs always clamp to LEAD_PERMISSION ("full"), never lower.
    for level in ["", "readonly", "review", "standard", "full"] {
        assert_eq!(
            clamp_role_level(RoleKind::Lead, level),
            super::super::recipe::LEAD_PERMISSION,
            "lead {level}"
        );
    }
}

#[test]
fn wake_lines_are_one_line_and_short_and_batches_are_capped() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, &format!("Title\nwith a break {}", "t".repeat(300)));
    let run = running(&db, &f, &t, RoleKind::Implement);
    let error = format!("first line\nsecond line\n{}", "e".repeat(3000));
    settle_run(&db, &run.id, RunOutcome::Failed { error }).unwrap();
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    let item = &batch.items[0];
    assert!(!item.outcome.contains('\n') && !item.task_title.contains('\n'));
    assert!(item.outcome.starts_with("failed: first line second line"));
    assert_eq!(
        item.outcome.chars().count(),
        "failed: ".len() + WAKE_OUTCOME_CHARS + 1
    );
    assert_eq!(item.task_title.chars().count(), WAKE_TITLE_CHARS + 1);
    let message = format_wake_message(&batch);
    assert_eq!(message.lines().count(), 4);
    advance_wake(&db, &batch).unwrap();

    // 25 more events: the first message lists 20, the next 5.
    // Settled worker runs stand in for 25 reportable events. (Attention
    // flips of one run did before T28; a run's attention is now one line.)
    let task = add_task(&db, &f, "w");
    for _ in 0..25 {
        let w = running(&db, &f, &task, RoleKind::Implement);
        settle_run(&db, &w.id, RunOutcome::TimedOut).unwrap();
    }
    let first = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(first.items.len(), WAKE_BATCH_LIMIT as usize);
    advance_wake(&db, &first).unwrap();
    assert_eq!(pending_wake(&db, &f.id).unwrap().unwrap().items.len(), 5);
}

#[test]
fn a_failed_pr_link_does_not_fail_the_submission() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let mut run = running(&db, &f, &t, RoleKind::Implement);
    run.task_id = Some("no-such-task".into());
    let settled = submit_report(
        &db,
        &run,
        worker_report("done", Some("https://github.com/o/r/pull/3")),
    )
    .unwrap();
    assert!(settled.newly_settled);
    assert_eq!(settled.run.status, RunStatus::Completed);
}

#[test]
fn an_unusable_workspace_is_released_only_when_nothing_runs() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    let err = release_unusable_workspace(&db, &t.id).unwrap_err();
    assert_eq!(err.code(), "task_has_active_run");
    settle_run(&db, &run.id, RunOutcome::TimedOut).unwrap();
    let task = release_unusable_workspace(&db, &t.id).unwrap();
    assert_eq!(task.workspace_id, None);
}

#[test]
fn a_missing_lead_session_opens_one_owner_action() {
    let (db, f) = db_with_factory();
    assert!(report_lead_session_missing(&db, &f).unwrap());
    assert!(!report_lead_session_missing(&db, &f).unwrap());
    assert_eq!(
        crate::factory::journal::list_open_owner_actions(&db, &f.id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_review_run_this_build_cannot_parse_still_caps_its_session() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let worker = running(&db, &f, &t, RoleKind::Implement);
    settle_run(&db, &worker.id, RunOutcome::TimedOut).unwrap();
    let review = plan_run(&db, plan(&f, Some(&t), RoleKind::Review)).unwrap();
    mark_running(&db, &review.id, "w1", "review-session").unwrap();
    // A newer build wrote a status this build does not know.
    db.conn()
        .execute(
            "UPDATE factory_runs SET status = 'paused_by_future' WHERE id = ?1",
            [review.id.as_str()],
        )
        .unwrap();
    let info = session_info(&db, "review-session").unwrap();
    assert!(info.active_run.is_none(), "the list read skips the row");
    assert_eq!(info.level_cap(Some("full")), Some("review"));
}

#[test]
fn only_a_bounded_https_pr_url_becomes_the_tasks_link() {
    assert!(is_acceptable_pr_url("https://github.com/o/r/pull/1"));
    for bad in [
        "http://github.com/o/r/pull/1",
        "javascript:alert(1)",
        "https://",
        "https:///etc/passwd",
        "https://github.com/o/r/pull/1 extra",
        "https://github.com/o/r/pull/1\n",
    ] {
        assert!(!is_acceptable_pr_url(bad), "{bad:?}");
    }
    let long = format!("https://github.com/{}", "a".repeat(MAX_PR_URL_CHARS));
    assert!(!is_acceptable_pr_url(&long));

    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = running(&db, &f, &t, RoleKind::Implement);
    let settled = submit_report(
        &db,
        &run,
        worker_report("done", Some("javascript:alert(1)")),
    )
    .unwrap();
    assert!(settled.newly_settled);
    assert_eq!(
        settled.run.report.as_ref().unwrap()["prUrl"],
        "javascript:alert(1)"
    );
    let task = get_task(&db, &t.id).unwrap();
    assert_eq!(task.pr_url, None);
    assert_eq!(events_of(&db, &f, PR_URL_REJECTED), 1);
}

// ----- owner-added tasks (D42) -----

#[test]
fn a_task_the_owner_adds_is_pending_for_the_lead_and_the_leads_own_is_not() {
    use crate::factory::state::{NewTask, create_task, create_task_by_owner};
    let (db, f) = db_with_factory();
    let new = |title: &str| NewTask {
        factory_id: f.id.clone(),
        title: title.into(),
        ..Default::default()
    };
    // What the lead's `task_create` tool calls.
    create_task(&db, new("the lead's own")).unwrap();
    assert_eq!(pending_wake(&db, &f.id).unwrap(), None);

    let one = create_task_by_owner(&db, new("Export orders as CSV"), None).unwrap();
    let two = create_task_by_owner(&db, new("Second"), None).unwrap();
    let batch = pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch.items.len(), 2, "one batch names both");
    let message = format_wake_message(&batch);
    assert!(
        message.contains(&format!(
            "- Owner added task {} to the backlog: Export orders as CSV\n",
            one.id
        )),
        "{message}"
    );
    assert!(message.contains(&two.id), "{message}");

    // The note is on the task, and told once.
    let note = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .find(|e| note_key(e) == Some(OWNER_TASK_ADDED))
        .unwrap();
    assert_eq!(note.task_id.as_deref(), Some(one.id.as_str()));
    assert!(advance_wake(&db, &batch).unwrap());
    assert_eq!(pending_wake(&db, &f.id).unwrap(), None);

    // A refused task writes no note.
    let events = db.list_factory_events(&f.id).unwrap().len();
    assert!(create_task_by_owner(&db, new("  "), None).is_err());
    assert_eq!(db.list_factory_events(&f.id).unwrap().len(), events);
}
