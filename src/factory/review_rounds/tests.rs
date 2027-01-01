//! Tests of the review loop engine: the ledger, PRIOR, growth, the gates,
//! the exactly-once writes and the owner's answers.

use std::path::Path;
use std::sync::{Arc, Barrier};

use super::resolve::{self, DroppedEntry, Measured};
use super::*;
use crate::factory::runs::{self, RunOutcome};
use crate::factory::test_support::{
    add_task, db_with_factory, file_db_with_factory, force_stage, open, plan_ok,
};
use crate::model::factory_review_loop::{FindingDissent, LoopScope, StopRule};
use crate::model::{Factory, TaskStage};

// ----- fixtures -----

fn with_loop(db: &Database, f: &Factory, l: Option<ReviewLoop>) -> Factory {
    let mut factory = db.get_factory(&f.id).unwrap().unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.review_loop = l.clone();
        }
    }
    db.update_factory(&factory).unwrap();
    factory
}

fn three_rounds() -> ReviewLoop {
    ReviewLoop {
        auto_rounds: 3,
        ..ReviewLoop::default()
    }
}

fn state(db: &Database, task: &FactoryTask) -> TaskLoop {
    let task = db.get_factory_task(&task.id).unwrap().unwrap();
    let f = db.get_factory(&task.factory_id).unwrap().unwrap();
    task_loop(db, &f.recipe, &task, None).unwrap()
}

/// Claim the next round and resolve it with `step` (`counts`), as the
/// engine writes them; an ask goes with an ask or stop step.
fn fake_round(db: &Database, task: &FactoryTask, step: Option<LoopStep>, counts: bool) -> String {
    let s = state(db, task);
    let opened = RoundOpened {
        round: s.next_round(),
        epoch: s.epoch,
        role_id: "review".into(),
        loop_on: s.is_on(),
        ..Default::default()
    };
    let key = claim_round(db, &task.factory_id, &task.id, &opened)
        .unwrap()
        .unwrap();
    let resolved = RoundResolved {
        record: ReviewRoundRecord {
            round: opened.round,
            counts,
            step: step.clone(),
            ..Default::default()
        },
        loop_on: s.is_on(),
        open_blocking: 1,
        ..Default::default()
    };
    let data = serde_json::to_value(&resolved).unwrap();
    let ask = serde_json::json!({ "event": REVIEW_LOOP_ASK, "round": opened.round });
    let extra: Vec<(FactoryEventKind, &str, serde_json::Value)> = match step {
        Some(LoopStep::AskOwner { .. } | LoopStep::Stop { .. }) => {
            vec![(FactoryEventKind::OwnerAction, "ask", ask)]
        }
        _ => Vec::new(),
    };
    db.resolve_review_round_once(
        &task.factory_id,
        &task.id,
        &key,
        REVIEW_ROUND_RESOLVED,
        "resolved",
        &data,
        &extra,
    )
    .unwrap()
    .unwrap();
    key
}

fn cap_ask(rounds: u32) -> Option<LoopStep> {
    Some(LoopStep::AskOwner {
        reason: LoopReason::RoundCap { rounds },
    })
}

fn finding(path: &str, line: i64, priority: FindingPriority) -> BlockingFinding {
    BlockingFinding {
        path: path.into(),
        line: Some(line),
        scenario: format!("breaks at {path}:{line}"),
        fix: "fix it".into(),
        priority: Some(priority),
        ..Default::default()
    }
}

fn entry(path: &str, line: i64, by: &str) -> LedgerFinding {
    LedgerFinding {
        path: path.into(),
        line: Some(line),
        priority: Some(FindingPriority::P1),
        scenario: format!("breaks at {path}:{line}"),
        raised_by: vec![by.into()],
        ..Default::default()
    }
}

/// A settled single-reviewer round on `task`: the review run with
/// `report`, and the round claimed with it as its member.
fn reviewed_round(
    db: &Database,
    f: &Factory,
    task: &FactoryTask,
    report: Option<serde_json::Value>,
) {
    let task = force_stage(db, task, TaskStage::InReview);
    let run = plan_ok(db, f, Some(&task), RoleKind::Review);
    let outcome = match report {
        Some(report) => RunOutcome::Completed {
            report: Some(report),
        },
        None => RunOutcome::Failed {
            error: "no report".into(),
        },
    };
    runs::settle_run(db, &run.id, outcome).unwrap();
    let s = state(db, &task);
    let opened = RoundOpened {
        round: s.next_round(),
        epoch: s.epoch,
        role_id: "review".into(),
        members: vec![run.id.clone()],
        labels: vec!["default/default".into()],
        loop_on: s.is_on(),
        ..Default::default()
    };
    claim_round(db, &f.id, &task.id, &opened).unwrap().unwrap();
}

fn report(findings: &[BlockingFinding]) -> serde_json::Value {
    serde_json::json!({
        "verdict": if findings.is_empty() { "approve" } else { "changes_requested" },
        "blocking": findings,
        "nits": ["a nit"],
        "risksChecked": [],
        "summary": "s",
    })
}

fn sweep_now(path: &Path, f: &Factory) -> Vec<resolve::ResolvedRound> {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(resolve::sweep(path, &f.id, chrono::Utc::now()))
        .unwrap()
}

fn tagged(db: &Database, f: &Factory, key: &str) -> Vec<FactoryEvent> {
    db.list_factory_tagged_events(&f.id, None, &[key]).unwrap()
}

// ----- pure rules -----

#[test]
fn tests_and_docs_are_told_apart_by_path() {
    for path in [
        "README.md",
        "docs/guide.txt",
        "site/src/content/docs/features/x.mdx",
        "src/factory/review_rounds/tests.rs",
        "src/thing_test.rs",
        "src/thing_tests.rs",
        "tests/grants_enforcement.rs",
        "src/ui/src/a.test.tsx",
        "src/ui/src/__tests__/b.ts",
        "pkg/x_test.go",
        "py/test_x.py",
        "app/FooTest.java",
        "CHANGELOG",
    ] {
        assert!(resolve::is_test_or_doc(path), "{path}");
    }
    for path in [
        "src/factory/review_rounds.rs",
        "src/ui/src/App.tsx",
        "src/testing.rs",
        "src/attestation.rs",
        "Makefile",
        "src/contest/mod.rs",
    ] {
        assert!(!resolve::is_test_or_doc(path), "{path}");
    }
}

#[test]
fn the_ledger_carries_ids_keeps_dissent_and_rejudges_each_round() {
    // Round 1: two findings and one the merge dropped.
    let dissent = FindingDissent {
        reviewer: "anthropic/default".into(),
        priority: Some(FindingPriority::P2),
        dropped: false,
        reason: None,
    };
    let mut a = entry("src/a.rs", 1, "codex/default");
    a.dissent.push(dissent.clone());
    let b = entry("src/b.rs", 2, "antigravity/default");
    let mut dropped = entry("src/c.rs", 3, "codex/default");
    dropped.dissent.push(FindingDissent {
        reviewer: "codex/default".into(),
        priority: Some(FindingPriority::P1),
        dropped: true,
        reason: Some("not reachable".into()),
    });
    let (l1, ids) = resolve::next_ledger(
        &[],
        1,
        vec![a.clone(), b.clone()],
        vec![DroppedEntry {
            finding: dropped,
            reason: "not reachable".into(),
        }],
    );
    assert_eq!(ids, ["F1-1", "F1-2"]);
    assert_eq!(l1.len(), 3);
    assert_eq!(l1[0].dissent, vec![dissent.clone()], "dissent is kept");
    assert_eq!(l1[2].id, "F1-3");
    assert_eq!(
        l1[2].outcome,
        FindingOutcome::Declined,
        "dropped is never open"
    );
    let blocking = ReviewLoop::default();
    assert_eq!(
        l1.iter().filter(|f| is_open_blocking(&blocking, f)).count(),
        2
    );

    // The fix reports: a fixed, b declined.
    let mut prev = l1.clone();
    apply_fix_reports(
        &mut prev,
        &[serde_json::from_value(serde_json::json!({
            "status": "completed", "prUrl": null, "branch": "b", "checks": [],
            "decisions": [], "unverified": [], "summary": "s",
            "findingsAddressed": [
                { "id": "F1-1", "outcome": "fixed" },
                { "id": "F1-2", "outcome": "declined", "reason": "by design" },
                { "id": "F9-9", "outcome": "fixed" }
            ]
        }))
        .unwrap()],
    );
    assert_eq!(prev[0].outcome, FindingOutcome::Fixed);
    assert_eq!(prev[1].outcome, FindingOutcome::Declined);
    assert_eq!(prev[1].reason.as_deref(), Some("by design"));

    // Round 2 raises a again (its fix did not hold) and a new one; b is not
    // raised again and stays declined.
    let mut again = entry("src/a.rs", 1, "anthropic/default");
    again.round_raised = 2;
    let (l2, ids) = resolve::next_ledger(
        &prev,
        2,
        vec![again, entry("src/d.rs", 4, "codex/default")],
        vec![],
    );
    assert_eq!(ids, ["F1-1", "F2-1"], "a keeps its id; new ids are unique");
    let by_id = |id: &str| l2.iter().find(|f| f.id == id).unwrap().clone();
    assert_eq!(by_id("F1-1").outcome, FindingOutcome::Carried);
    assert_eq!(by_id("F1-1").round_raised, 1);
    assert_eq!(
        by_id("F1-1").raised_by,
        ["codex/default", "anthropic/default"]
    );
    assert_eq!(by_id("F1-1").dissent, vec![dissent]);
    assert_eq!(by_id("F1-2").outcome, FindingOutcome::Declined);
    assert_eq!(by_id("F1-3").outcome, FindingOutcome::Declined);
    assert_eq!(by_id("F2-1").outcome, FindingOutcome::Open);

    // Round 3 raises nothing: every open one is fixed.
    let (l3, _) = resolve::next_ledger(&l2, 3, vec![], vec![]);
    assert!(
        l3.iter()
            .all(|f| matches!(f.outcome, FindingOutcome::Fixed | FindingOutcome::Declined))
    );
}

#[test]
fn prior_lists_the_ledger_and_is_capped() {
    assert_eq!(
        prior_section(1, &[entry("a", 1, "x")], &Rereview::Delta, None, None),
        ""
    );
    let mut ledger: Vec<LedgerFinding> = (0..80)
        .map(|i| LedgerFinding {
            id: format!("F1-{i}"),
            outcome: if i == 79 {
                FindingOutcome::Open
            } else {
                FindingOutcome::Fixed
            },
            scenario: "x".repeat(400),
            ..entry("src/a.rs", i, "codex")
        })
        .collect();
    ledger[0].priority = Some(FindingPriority::P3);
    let text = prior_section(2, &ledger, &Rereview::Delta, Some("abc"), Some("def"));
    assert!(text.contains("`git diff abc..def`"), "{text}");
    assert!(text.contains("delta review"));
    assert!(
        text.chars().count() <= PRIOR_MAX_CHARS + 200,
        "{}",
        text.len()
    );
    assert!(text.lines().filter(|l| l.starts_with("- `F")).count() <= PRIOR_MAX_FINDINGS);
    assert!(
        text.contains("- `F1-79` P1 `src/a.rs:79` (open)"),
        "open first: {text}"
    );
    assert!(text.contains("more not shown"));
    let full = prior_section(3, &ledger[..2], &Rereview::Full, Some("abc"), Some("def"));
    assert!(
        full.contains("whole branch") && !full.contains("git diff"),
        "{full}"
    );
}

#[test]
fn a_task_loop_override_wins_and_is_normalized() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    let input: crate::factory::review_loop::LoopInput =
        serde_json::from_value(serde_json::json!({ "auto_rounds": 1, "then": "stop" })).unwrap();
    set_override(&db, &f.id, &t.id, Some(&input)).unwrap();
    let s = state(&db, &t);
    assert!(s.overridden);
    assert_eq!(s.review_loop.as_ref().unwrap().auto_rounds, 1);
    assert_eq!(s.review_loop.as_ref().unwrap().then, LoopThen::Stop);
    let bad: crate::factory::review_loop::LoopInput =
        serde_json::from_value(serde_json::json!({ "auto_rounds": 99 })).unwrap();
    assert!(matches!(
        set_override(&db, &f.id, &t.id, Some(&bad)),
        Err(FactoryError::Invalid(_))
    ));
    set_override(&db, &f.id, &t.id, None).unwrap();
    assert_eq!(
        state(&db, &t).review_loop.unwrap().auto_rounds,
        3,
        "cleared"
    );
}

#[test]
fn risky_only_leaves_routine_tasks_as_today() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            applies_to: LoopScope::RiskyOnly,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "routine");
    fake_round(&db, &t, None, true);
    let s = state(&db, &t);
    assert!(!s.is_on());
    assert_eq!(s.check_review(), Ok(()));
    assert_eq!(s.check_fix(), Ok(FixGate::Inert));
    assert_eq!(s.state(), None);
}

// ----- the gates -----

#[test]
fn without_a_loop_the_gates_are_inert() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    for _ in 0..4 {
        fake_round(&db, &t, None, true);
    }
    let s = state(&db, &t);
    assert_eq!(s.rounds.len(), 4);
    assert_eq!(s.check_review(), Ok(()));
    assert_eq!(s.check_fix(), Ok(FixGate::Inert));
    assert_eq!((s.state(), s.round_number()), (None, None));
    let fix = fix_findings(
        &db,
        &db.get_factory(&f.id).unwrap().unwrap().recipe,
        &t,
        &[finding("x", 1, FindingPriority::P3)],
    )
    .unwrap();
    assert_eq!(fix.findings.len(), 1, "the lead's findings as given");
    assert!(fix.ids.is_empty());
}

#[test]
fn the_cap_holds_until_the_owner_grants_exactly_one_round() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    assert_eq!(
        state(&db, &t).check_review(),
        Ok(()),
        "round 1 is always allowed"
    );
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    assert_eq!(state(&db, &t).check_fix(), Ok(FixGate::Loop));
    // A round that never got a report does not count, and is never
    // converged.
    fake_round(&db, &t, None, false);
    let s = state(&db, &t);
    assert_eq!(s.counted(), 1);
    assert_eq!(s.state(), Some(ReviewLoopState::Fixing));
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &t, cap_ask(3), true);
    let s = state(&db, &t);
    assert_eq!(s.counted(), 3);
    assert_eq!(s.state(), Some(ReviewLoopState::WaitingOnOwner));
    assert!(s.check_review().is_err());
    assert!(s.check_fix().is_err());
    let open = db.list_open_factory_owner_actions(&f.id).unwrap();
    assert_eq!(open.len(), 1);

    let out = answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    assert_eq!(out.closed_action_id, Some(open[0].id));
    assert!(
        db.list_open_factory_owner_actions(&f.id)
            .unwrap()
            .is_empty()
    );
    let s = state(&db, &t);
    assert_eq!((s.grants, s.allowed()), (1, 4));
    assert_eq!(s.check_review(), Ok(()));
    assert_eq!(s.check_fix(), Ok(FixGate::Loop));
    // A second answer to the same round is refused.
    assert!(matches!(
        answer(&db, &f.id, &t.id, LoopAnswer::Accept),
        Err(FactoryError::ReviewLoopNotWaiting { .. })
    ));
    fake_round(&db, &t, cap_ask(4), true);
    let s = state(&db, &t);
    assert!(s.check_review().is_err(), "round 5 needs another yes");
    assert_eq!(s.grants, 1);
}

/// Another account's Owner answers: both events say who, and the lead isn't
/// told that the owner did (D101).
#[test]
fn an_answer_from_another_account_keeps_its_author() {
    use crate::factory::orchestration::{advance_wake, format_wake_message, pending_wake};
    use crate::remote_access::{CallerContext, Role, scope::Scope};
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    with_loop(&db, &f, Some(three_rounds()));
    fake_round(&db, &t, cap_ask(3), true);
    let ask = waiting_ask(&db, &t);
    advance_wake(&db, &pending_wake(&db, &f.id).unwrap().unwrap()).unwrap();
    let scope = std::sync::Arc::new(Scope::Machine);
    let kim = CallerContext::relay_session("s", "laptop", Role::Owner, scope, "dev", "acct")
        .with_account_identity("FP-1", None, false);
    let by = crate::factory::decided_by::DecidedBy::from_caller(&kim);
    let out = answer_ask_by(&db, &f.id, &t.id, LoopAnswer::Accept, Some(ask), Some(&by)).unwrap();

    let events = db.list_factory_events(&f.id).unwrap();
    let answer = events.iter().find(|e| e.id == out.event_id).unwrap();
    let done = events
        .iter()
        .find(|e| e.kind == FactoryEventKind::OwnerActionDone)
        .unwrap();
    for event in [answer, done] {
        let stored = &event.data.as_ref().unwrap()["decided_by"];
        assert_eq!(*stored, serde_json::json!(by), "{event:?}");
    }
    let message = format_wake_message(&pending_wake(&db, &f.id).unwrap().unwrap());
    let line = format!("- Someone with the Owner role, not the owner, completed action {ask} on t");
    assert!(message.contains(&line), "{message}");
    assert!(!message.contains("- Owner "), "{message}");
}

/// An approval or a change request that also settles a waiting loop: every
/// event it writes keeps the author, the closed asks and the loop's answer
/// included.
#[test]
fn an_answer_that_settles_the_loop_keeps_its_author_on_every_event() {
    use crate::factory::journal::{add_owner_action, complete_owner_action_by};
    use crate::remote_access::{CallerContext, Role, scope::Scope};
    let scope = std::sync::Arc::new(Scope::Machine);
    let kim = CallerContext::relay_session("s", "laptop", Role::Owner, scope, "dev", "acct")
        .with_account_identity("FP-1", None, false);
    let by = crate::factory::decided_by::DecidedBy::from_caller(&kim);
    for approve in [true, false] {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        with_loop(&db, &f, Some(three_rounds()));
        fake_round(&db, &t, cap_ask(3), true);
        let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
        let before = db.list_factory_events(&f.id).unwrap().len();
        if approve {
            complete_owner_action_by(&db, &f.id, ask.id, "ok", Some(&by)).unwrap();
        } else {
            let request = crate::factory::owner_review::request_task_changes_by;
            request(&db, &f.id, &t.id, "again", Some(&by)).unwrap();
        }
        let events = db.list_factory_events(&f.id).unwrap();
        let written = &events[before..];
        // The loop's ask, its answer, and the approval; or those, the closed
        // approval ask and the request.
        assert_eq!(written.len(), if approve { 3 } else { 4 }, "{written:?}");
        for event in written {
            let stored = &event.data.as_ref().unwrap()["decided_by"];
            assert_eq!(*stored, serde_json::json!(by), "{event:?}");
        }
    }
}

/// The waiting round's ask id, as the drawer and a phone read it.
fn waiting_ask(db: &Database, t: &FactoryTask) -> i64 {
    state(db, t).waiting_round().unwrap().ask_action_id.unwrap()
}

/// Round 3 asked and was answered elsewhere; round 4 asks now. Returns
/// round 3's ask (the stale card) and round 4's.
fn a_later_round_waits(db: &Database, f: &Factory, t: &FactoryTask) -> (i64, i64) {
    with_loop(db, f, Some(three_rounds()));
    fake_round(db, t, Some(LoopStep::FixThenReview), true);
    fake_round(db, t, Some(LoopStep::FixThenReview), true);
    fake_round(db, t, cap_ask(3), true);
    let stale = waiting_ask(db, t);
    answer_ask(db, &f.id, &t.id, LoopAnswer::RunRound, Some(stale)).unwrap();
    fake_round(db, t, cap_ask(4), true);
    (stale, waiting_ask(db, t))
}

/// A stale card (or a retry after a reconnect) names the round it saw: it
/// never answers the round that asks now, and it writes nothing.
#[test]
fn an_answer_naming_an_earlier_round_is_already_answered_and_writes_nothing() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let (stale, _) = a_later_round_waits(&db, &f, &t);
    let before = (
        db.list_factory_events(&f.id).unwrap().len(),
        state(&db, &t).grants,
        db.list_open_factory_owner_actions(&f.id).unwrap().len(),
    );
    for answer in [
        LoopAnswer::RunRound,
        LoopAnswer::Accept,
        LoopAnswer::TakeOver,
    ] {
        let err = answer_ask(&db, &f.id, &t.id, answer, Some(stale)).unwrap_err();
        assert_eq!(err.code(), "review_loop_not_waiting", "{err}");
        assert_eq!(
            err.to_string(),
            format!(
                "the review loop of task {} is not waiting on you: that round was answered already",
                t.id
            )
        );
    }
    let after = (
        db.list_factory_events(&f.id).unwrap().len(),
        state(&db, &t).grants,
        db.list_open_factory_owner_actions(&f.id).unwrap().len(),
    );
    assert_eq!(
        after, before,
        "no event, no round bought, the ask still open"
    );
    assert!(state(&db, &t).waiting_round().is_some());
    assert_eq!(
        db.get_factory_task(&t.id).unwrap().unwrap().blocked_reason,
        None
    );
}

#[test]
fn an_answer_naming_the_waiting_round_is_applied() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let (_, current) = a_later_round_waits(&db, &f, &t);
    let out = answer_ask(&db, &f.id, &t.id, LoopAnswer::RunRound, Some(current)).unwrap();
    assert_eq!((out.round, out.closed_action_id), (4, Some(current)));
    assert_eq!(state(&db, &t).grants, 2);
}

/// Without an ask id (the desktop, the CLI, an older phone) the answer
/// goes to whatever round waits, as before.
#[test]
fn an_answer_naming_no_round_answers_the_waiting_one() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let (_, current) = a_later_round_waits(&db, &f, &t);
    let out = answer(&db, &f.id, &t.id, LoopAnswer::Accept).unwrap();
    assert_eq!((out.round, out.closed_action_id), (4, Some(current)));
}

/// Round numbers start again after a restart; ask ids do not. The old
/// round 1's card does not answer the new round 1.
#[test]
fn an_ask_from_before_a_restart_does_not_answer_the_new_round_of_the_same_number() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            ..ReviewLoop::default()
        }),
    );
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(1), true);
    let old = waiting_ask(&db, &t);
    crate::factory::task_restart::restart_task(
        &db,
        &f.id,
        &t.id,
        "start again",
        crate::factory::task_restart::RestartBy::Owner,
        None,
    )
    .unwrap();
    fake_round(&db, &t, cap_ask(1), true);
    let new = state(&db, &t).waiting_round().unwrap().clone();
    assert_eq!(new.opened.round, 1, "the number repeats");
    assert_ne!(new.ask_action_id, Some(old));
    let err = answer_ask(&db, &f.id, &t.id, LoopAnswer::Accept, Some(old)).unwrap_err();
    assert_eq!(err.code(), "review_loop_not_waiting", "{err}");
    assert!(state(&db, &t).waiting_round().is_some());
}

#[test]
fn a_yes_to_a_growth_stop_below_the_cap_does_not_raise_it() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    fake_round(
        &db,
        &t,
        Some(LoopStep::AskOwner {
            reason: LoopReason::Growth {
                rules: vec![StopRule::PreexistingP0],
            },
        }),
        true,
    );
    assert!(
        state(&db, &t).check_review().is_err(),
        "a growth stop waits"
    );
    answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    let s = state(&db, &t);
    assert_eq!((s.grants, s.allowed()), (0, 3));
    assert_eq!(s.check_review(), Ok(()));
}

#[test]
fn accept_defers_the_open_findings_and_take_over_blocks_the_task() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "accepted");
    let key = fake_round(&db, &t, cap_ask(1), true);
    // Put a ledger on the round to see it deferred.
    let mut s = state(&db, &t);
    s.rounds[0].resolved.as_mut().unwrap().ledger = vec![LedgerFinding {
        id: "F1-1".into(),
        ..entry("a", 1, "x")
    }];
    answer(&db, &f.id, &t.id, LoopAnswer::Accept).unwrap();
    s.closed = state(&db, &t).closed;
    assert_eq!(s.closed, Some(LoopClosed::Accepted));
    assert_eq!(s.ledger(&[])[0].outcome, FindingOutcome::Deferred);
    let s = state(&db, &t);
    assert_eq!(s.state(), Some(ReviewLoopState::AcceptedOpen));
    assert_eq!(s.check_fix(), Ok(FixGate::Inert));
    assert!(!key.is_empty());

    let t2 = add_task(&db, &f, "taken");
    fake_round(&db, &t2, cap_ask(1), true);
    answer(&db, &f.id, &t2.id, LoopAnswer::TakeOver).unwrap();
    let s = state(&db, &t2);
    assert_eq!(s.state(), Some(ReviewLoopState::Stopped));
    assert!(s.check_review().is_err() && s.check_fix().is_err());
    let task = db.get_factory_task(&t2.id).unwrap().unwrap();
    assert_eq!(task.blocked_reason.as_deref(), Some(TAKEN_OVER));
}

/// `then: stop` offers "run one more round" once. The steps come from
/// `next_step`, as the sweep computes them: after the granted round, a
/// growth stop past the cap is not offered another round either.
#[test]
fn then_stop_offers_one_more_round_only_once() {
    use crate::factory::review_loop::next_step;
    let (db, f) = db_with_factory();
    let l = ReviewLoop {
        auto_rounds: 1,
        then: LoopThen::Stop,
        ..ReviewLoop::default()
    };
    with_loop(&db, &f, Some(l.clone()));
    let t = add_task(&db, &f, "t");
    let s = state(&db, &t);
    let step1 = next_step(&l, s.counted() + 1, 2, &[], s.grants);
    assert!(matches!(step1, LoopStep::Stop { .. }), "{step1:?}");
    fake_round(&db, &t, Some(step1), true);
    assert!(state(&db, &t).run_round_offered(), "offered once");
    answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    let s = state(&db, &t);
    assert_eq!((s.grants, s.allowed()), (1, 2));
    // Round 2 trips a growth stop past the cap: not offered again.
    let step2 = next_step(
        &l,
        s.counted() + 1,
        2,
        &[StopRule::FixOutgrowsChange],
        s.grants,
    );
    assert!(
        matches!(
            step2,
            LoopStep::AskOwner {
                reason: LoopReason::Growth { .. }
            }
        ),
        "{step2:?}"
    );
    fake_round(&db, &t, Some(step2), true);
    let s = state(&db, &t);
    assert!(s.waiting_round().is_some());
    assert!(!s.run_round_offered());
    assert!(!run_round_offered(&s));
    assert!(matches!(
        answer(&db, &f.id, &t.id, LoopAnswer::RunRound),
        Err(FactoryError::ReviewLoopNotWaiting { .. })
    ));
    answer(&db, &f.id, &t.id, LoopAnswer::Accept).unwrap();
}

// ----- resolving rounds -----

#[test]
fn a_settled_round_resolves_once_with_its_record_and_step() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 2,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
    );
    let resolved = sweep_now(&path, &f);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].step, Some(LoopStep::FixThenReview));
    assert!(sweep_now(&path, &f).is_empty(), "once");
    let s = state(&db, &t);
    let r = s.rounds[0].resolved.as_ref().unwrap();
    assert_eq!(r.record.reviewers.len(), 1);
    assert_eq!(r.record.merged.blocking, 1);
    assert_eq!(r.record.merged.nits, 1);
    assert_eq!(r.record.findings, ["F1-1"]);
    assert_eq!(r.findings[0].id, "F1-1");
    assert!(
        r.record.growth.is_none(),
        "no worktree: no growth, still recorded"
    );
    // The wake line gives the round and the step.
    let note = tagged(&db, &f, REVIEW_ROUND_RESOLVED).remove(0);
    let line = resolve::wake_item(&db, &note).unwrap().unwrap();
    assert!(
        line.outcome
            .starts_with("round 1 resolved, 1 blocking open: fix then review"),
        "{}",
        line.outcome
    );
}

#[test]
fn a_p2_only_round_converges_when_blocking_is_p0_and_p1() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P2)])),
    );
    sweep_now(&path, &f);
    let s = state(&db, &t);
    assert_eq!(s.state(), Some(ReviewLoopState::Converged));
    assert!(
        db.list_open_factory_owner_actions(&f.id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_round_with_no_report_does_not_count_and_has_no_step() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(&db, &f, &t, None);
    sweep_now(&path, &f);
    let s = state(&db, &t);
    let r = s.rounds[0].resolved.as_ref().unwrap();
    assert!(!r.record.counts && r.record.step.is_none());
    assert_eq!(s.counted(), 0);
    assert_ne!(s.state(), Some(ReviewLoopState::Converged));
    assert_eq!(s.check_review(), Ok(()));
}

#[test]
fn then_continue_accepts_with_a_numbered_decision() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            then: LoopThen::Continue,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P0)])),
    );
    sweep_now(&path, &f);
    let s = state(&db, &t);
    assert_eq!(s.state(), Some(ReviewLoopState::AcceptedOpen));
    let decisions = tagged(&db, &f, REVIEW_LOOP_AUTO_ACCEPT);
    assert_eq!(decisions.len(), 1);
    assert_eq!(decisions[0].kind, FactoryEventKind::Decision);
    assert!(decisions[0].seq.is_some());
    assert!(
        db.list_open_factory_owner_actions(&f.id)
            .unwrap()
            .is_empty()
    );
}

/// Two app instances (two connections, two threads) resolving the same
/// round write one resolution and one ask.
#[test]
fn concurrent_sweeps_resolve_a_round_and_ask_exactly_once() {
    for _ in 0..8 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        with_loop(
            &db,
            &f,
            Some(ReviewLoop {
                auto_rounds: 1,
                ..ReviewLoop::default()
            }),
        );
        let t = add_task(&db, &f, "t");
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
        );
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, f, barrier) = (path.clone(), f.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    sweep_now(&path, &f).len()
                })
            })
            .collect();
        let wrote: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert_eq!(wrote, 1);
        assert_eq!(tagged(&db, &f, REVIEW_ROUND_RESOLVED).len(), 1);
        let asks = tagged(&db, &f, REVIEW_LOOP_ASK);
        assert_eq!(asks.len(), 1);
        let data = asks[0].data.as_ref().unwrap();
        assert_eq!(data["rounds_done"], 1);
        assert_eq!(data["open_findings"][0]["id"], "F1-1");
        assert_eq!(
            data["options"],
            serde_json::json!(["run_round", "accept", "take_over"])
        );
    }
}

/// Two owners answering "run one more round" at once grant one round.
#[test]
fn concurrent_answers_grant_exactly_one_round() {
    for _ in 0..8 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        with_loop(
            &db,
            &f,
            Some(ReviewLoop {
                auto_rounds: 1,
                ..ReviewLoop::default()
            }),
        );
        let t = add_task(&db, &f, "t");
        fake_round(&db, &t, cap_ask(1), true);
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, fid, tid, barrier) =
                    (path.clone(), f.id.clone(), t.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    answer(&db, &fid, &tid, LoopAnswer::RunRound).is_ok()
                })
            })
            .collect();
        let oks = handles
            .into_iter()
            .filter(|_| true)
            .map(|h| h.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(oks, 1);
        assert_eq!(tagged(&db, &f, REVIEW_LOOP_ANSWER).len(), 1);
        assert_eq!(state(&db, &t).grants, 1);
        let done = db
            .list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == FactoryEventKind::OwnerActionDone)
            .count();
        assert_eq!(done, 1, "the ask is completed once");
    }
}

/// Two spawns (two connections, two threads) claiming the same round:
/// one claims it.
#[test]
fn a_round_is_claimed_once_under_concurrency() {
    for _ in 0..8 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        let t = add_task(&db, &f, "t");
        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, fid, tid, barrier) =
                    (path.clone(), f.id.clone(), t.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    let opened = RoundOpened {
                        round: 1,
                        role_id: "review".into(),
                        ..Default::default()
                    };
                    barrier.wait();
                    claim_round(&db, &fid, &tid, &opened).unwrap().is_some()
                })
            })
            .collect();
        let claimed = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|c| *c)
            .count();
        assert_eq!(claimed, 1);
        assert_eq!(tagged(&db, &f, REVIEW_ROUND).len(), 1);
    }
}

/// A round whose reviewers settled but that no sweep has resolved yet
/// holds both gates (the app resolves it first; see `resolve_rounds`).
#[test]
fn an_unresolved_round_holds_both_gates() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
    );
    let s = state(&db, &t);
    assert!(s.check_review().unwrap_err().contains("has not resolved"));
    assert!(s.check_fix().unwrap_err().contains("still out"));
    sweep_now(&path, &f);
    let s = state(&db, &t);
    assert_eq!(s.check_review(), Ok(()));
    assert_eq!(s.check_fix(), Ok(FixGate::Loop));
}

/// Accepting (the owner's, or `then: continue`) defers the open findings
/// in what the drawer and the next PRIOR read.
#[test]
fn an_accepted_loop_shows_its_open_findings_deferred() {
    for owner in [true, false] {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        with_loop(
            &db,
            &f,
            Some(ReviewLoop {
                auto_rounds: 1,
                then: if owner {
                    LoopThen::Ask
                } else {
                    LoopThen::Continue
                },
                ..ReviewLoop::default()
            }),
        );
        let t = add_task(&db, &f, "t");
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
        );
        sweep_now(&path, &f);
        let before = task_review_rounds(&db, &f.id, &t.id).unwrap();
        if owner {
            assert_eq!(before[0].ledger[0].outcome, FindingOutcome::Open);
            answer(&db, &f.id, &t.id, LoopAnswer::Accept).unwrap();
        }
        let rounds = task_review_rounds(&db, &f.id, &t.id).unwrap();
        assert_eq!(
            rounds[0].ledger[0].outcome,
            FindingOutcome::Deferred,
            "owner: {owner}"
        );
        let s = state(&db, &t);
        let prior = prior_for_round(&db, &s, 2, None).unwrap();
        assert!(prior.contains("(deferred)"), "{prior}");
    }
}

/// The sweep measures the branch in the task's worktree: a P0 older than
/// the change stops the loop and asks the owner, with the numbers.
#[tokio::test]
async fn the_sweep_measures_growth_and_a_preexisting_p0_asks_the_owner() {
    let (_dir, path, f) = file_db_with_factory();
    let repo = tempfile::tempdir().unwrap();
    let d = repo.path();
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.email", "t@t"]);
    git(d, &["config", "user.name", "T"]);
    let base = commit(d, &[("src/old.rs", "a\nb\nc\n")], "base");
    let head = commit(d, &[("src/login.rs", "l1\nl2\n")], "change");
    {
        let db = open(&path);
        with_loop(&db, &f, Some(three_rounds()));
        db.insert_workspace(&crate::model::Workspace {
            id: "w-loop".into(),
            repository_id: "r1".into(),
            name: "w-loop".into(),
            branch_name: "claudette/w-loop".into(),
            worktree_path: Some(d.to_string_lossy().into_owned()),
            status: crate::model::WorkspaceStatus::Active,
            agent_status: crate::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: crate::model::CodeTrust::Trusted,
        })
        .unwrap();
        let t = add_task(&db, &f, "t");
        db.conn()
            .execute(
                "UPDATE factory_tasks SET workspace_id = 'w-loop' WHERE id = ?1",
                [t.id.as_str()],
            )
            .unwrap();
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("src/old.rs", 2, FindingPriority::P0)])),
        );
        // The spawn recorded these.
        let key = state(&db, &t).rounds[0].key.clone();
        db.conn()
            .execute(
                "UPDATE factory_events SET data_json = json_set(data_json, '$.head_sha', ?2, '$.base_sha', ?3)
                  WHERE run_id = ?1 AND json_extract(data_json, '$.event') = 'review_round'",
                [key.as_str(), head.as_str(), base.as_str()],
            )
            .unwrap();
    }
    let resolved = resolve::sweep(&path, &f.id, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(
        resolved[0].step,
        Some(LoopStep::AskOwner {
            reason: LoopReason::Growth {
                rules: vec![StopRule::PreexistingP0]
            }
        })
    );
    let db = open(&path);
    let r = task_review_rounds(&db, &f.id, &db.list_factory_tasks(&f.id).unwrap()[0].id).unwrap();
    let g = r[0].record.growth.unwrap();
    assert_eq!((g.original_lines, g.fix_lines, g.preexisting_p0), (2, 0, 1));
    let ask = tagged(&db, &f, REVIEW_LOOP_ASK).remove(0);
    assert_eq!(ask.data.as_ref().unwrap()["growth"]["preexisting_p0"], 1);
    assert!(
        ask.body.contains("a P0 finding predates the change"),
        "{}",
        ask.body
    );
}

/// A restart starts the count again, and the sweep closes the asks the
/// old rounds left open (what recovers an ask orphaned by a restart).
#[test]
fn a_restart_resets_the_rounds_and_the_sweep_closes_stale_asks() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            ..ReviewLoop::default()
        }),
    );
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(1), true);
    assert_eq!(db.list_open_factory_owner_actions(&f.id).unwrap().len(), 1);
    crate::factory::task_restart::restart_task(
        &db,
        &f.id,
        &t.id,
        "start again",
        crate::factory::task_restart::RestartBy::Owner,
        None,
    )
    .unwrap();
    let s = state(&db, &t);
    assert!(s.rounds.is_empty());
    assert_eq!(s.next_round(), 1);
    assert_eq!(s.check_review(), Ok(()));
    sweep_now(&path, &f);
    let open = db.list_open_factory_owner_actions(&f.id).unwrap();
    assert!(open.is_empty(), "{open:?}");
    let done = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == FactoryEventKind::OwnerActionDone)
        .unwrap();
    assert!(crate::factory::owner_review::is_system_closure(
        done.data
            .as_ref()
            .and_then(|d| d.get("reason"))
            .and_then(|v| v.as_str())
    ));
}

/// The app died after the last reviewer settled and before any sweep:
/// the next sweep (startup or tick) resolves the round.
#[test]
fn a_round_left_unresolved_by_a_crash_resolves_on_the_next_sweep() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
    );
    drop(db);
    // "Restart": a fresh connection, nothing in memory.
    assert_eq!(sweep_now(&path, &f).len(), 1);
    assert_eq!(
        state(&open(&path), &t).state(),
        Some(ReviewLoopState::Fixing)
    );
}

// ----- growth -----

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command(crate::git::resolve_git_path_blocking())
        .args(["-C", dir.to_str().unwrap()])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, files: &[(&str, &str)], msg: &str) -> String {
    for (path, body) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    git(dir, &["add", "-A"]);
    // Never signed: the test must not depend on the user's signing setup.
    git(
        dir,
        &["-c", "commit.gpgsign=false", "commit", "-q", "-m", msg],
    );
    git(dir, &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn growth_is_measured_on_the_branch_without_tests_and_docs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.email", "t@t"]);
    git(d, &["config", "user.name", "T"]);
    git(d, &["config", "core.autocrlf", "false"]);
    let base = commit(d, &[("src/old.rs", "a\nb\nc\nd\n")], "base");
    // The change: 4 code lines, plus a test and a doc that do not count.
    let round1 = commit(
        d,
        &[
            ("src/login.rs", "l1\nl2\nl3\nl4\n"),
            ("src/login_test.rs", "t\nt\nt\n"),
            ("README.md", "doc\n"),
        ],
        "change",
    );
    // The fixes: 6 lines added after line 4 of login.rs.
    let head = commit(
        d,
        &[("src/login.rs", "l1\nl2\nl3\nl4\nf5\nf6\nf7\nf8\nf9\nf10\n")],
        "fix",
    );
    let wt = d.to_str().unwrap();
    let (h, b) = resolve::branch_shas(wt, &base).await;
    assert_eq!(h.as_deref(), Some(head.as_str()));
    assert_eq!(b.as_deref(), Some(base.as_str()));
    let m = resolve::measure(wt, Some(&base), Some(&base), Some(&round1), Some(&head))
        .await
        .unwrap();
    assert_eq!(m.original_lines, 4);
    assert_eq!(m.fix_lines, 6);
    assert_eq!(m.fix_ranges["src/login.rs"], [(5, 6)]);

    let l = ReviewLoop::default();
    let findings = [
        finding("src/login.rs", 7, FindingPriority::P1), // on fix code
        finding("src/login.rs", 2, FindingPriority::P1), // on the change
        finding("src/old.rs", 2, FindingPriority::P0),   // predates the change
        finding("src/login.rs", 9, FindingPriority::P2), // not blocking
    ];
    let g = resolve::growth_numbers(&l, &m, &findings);
    assert_eq!((g.original_lines, g.fix_lines), (4, 6));
    assert_eq!(g.blocking, 3);
    assert_eq!(g.blocking_on_fix_code, 1);
    assert_eq!(g.preexisting_p0, 1);
    let stops = crate::factory::review_loop::growth_stops(&l, 2, &g);
    assert_eq!(
        stops,
        [StopRule::FixOutgrowsChange, StopRule::PreexistingP0]
    );

    // A git failure: no numbers, never an error.
    assert_eq!(
        resolve::branch_shas("/no/such/dir", "main").await,
        (None, None)
    );
    assert!(
        resolve::measure(wt, Some("nope"), Some("nope"), Some(&round1), Some(&head))
            .await
            .is_none()
    );
    assert_eq!(Measured::default().original_lines, 0);
}

#[test]
fn added_line_ranges_are_parsed_from_unified_zero_hunks() {
    let text = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,0 +2,3 @@\n+a\n@@ -9 +12 @@\n-b\n+c\n@@ -20,2 +22,0 @@\n-d\n+++ /dev/null\n";
    let ranges = crate::diff::parse_added_line_ranges(text);
    assert_eq!(ranges["x"], [(2, 3), (12, 1)]);
    assert_eq!(ranges.len(), 1);
}

// ----- the second review (T24 fix round) -----

/// [`fake_round`] with the review role, the head and the ledger given.
fn fake_round_as(
    db: &Database,
    task: &FactoryTask,
    role_id: &str,
    step: Option<LoopStep>,
    counts: bool,
    head: Option<&str>,
    ledger: Vec<LedgerFinding>,
) -> String {
    let f = db.get_factory(&task.factory_id).unwrap().unwrap();
    let task_now = db.get_factory_task(&task.id).unwrap().unwrap();
    let s = task_loop(db, &f.recipe, &task_now, Some(role_id)).unwrap();
    let opened = RoundOpened {
        round: s.next_round(),
        epoch: s.epoch,
        role_id: role_id.into(),
        loop_on: s.is_on(),
        head_sha: head.map(str::to_string),
        ..Default::default()
    };
    let key = claim_round(db, &task.factory_id, &task.id, &opened)
        .unwrap()
        .unwrap();
    let resolved = RoundResolved {
        record: ReviewRoundRecord {
            round: opened.round,
            head_sha: opened.head_sha.clone(),
            counts,
            step: step.clone(),
            ..Default::default()
        },
        loop_on: s.is_on(),
        open_blocking: 1,
        ledger,
        ..Default::default()
    };
    let data = serde_json::to_value(&resolved).unwrap();
    let ask = serde_json::json!({ "event": REVIEW_LOOP_ASK, "round": opened.round });
    let extra: Vec<(FactoryEventKind, &str, serde_json::Value)> = match step {
        Some(LoopStep::AskOwner { .. } | LoopStep::Stop { .. }) => {
            vec![(FactoryEventKind::OwnerAction, "ask", ask)]
        }
        _ => Vec::new(),
    };
    db.resolve_review_round_once(
        &task.factory_id,
        &task.id,
        &key,
        REVIEW_ROUND_RESOLVED,
        "resolved",
        &data,
        &extra,
    )
    .unwrap()
    .unwrap();
    key
}

/// Add a second review role, `review-b`, with no loop.
fn add_loopless_review_role(db: &Database, f: &Factory) -> Factory {
    let mut factory = db.get_factory(&f.id).unwrap().unwrap();
    let mut b = factory
        .recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Review)
        .unwrap()
        .clone();
    b.id = "review-b".into();
    b.review_loop = None;
    factory.recipe.roles.push(b);
    db.update_factory(&factory).unwrap();
    factory
}

fn open_asks(db: &Database, f: &Factory) -> Vec<FactoryEvent> {
    db.list_open_factory_owner_actions(&f.id)
        .unwrap()
        .into_iter()
        .filter(|e| note_key(e) == Some(REVIEW_LOOP_ASK))
        .collect()
}

/// Item 1: role A's round 3 asked the owner; spawning role B (no loop) is
/// refused, the ask stays open through a sweep, and B's view of the task
/// keeps A's loop.
#[test]
fn a_second_review_role_cannot_get_around_an_open_ask() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let factory = add_loopless_review_role(&db, &f);
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &t, cap_ask(3), true);
    assert_eq!(open_asks(&db, &f).len(), 1);

    let err = ensure_review_round_allowed(&db, &factory.recipe, &t, "review-b").unwrap_err();
    assert_eq!(err.code(), "review_round_cap", "{err}");
    let b_view = task_loop(&db, &factory.recipe, &t, Some("review-b")).unwrap();
    assert!(
        b_view.is_on(),
        "the loop the rounds ran under stays in force"
    );
    assert!(b_view.waiting_round().is_some());
    assert!(fix_findings(&db, &factory.recipe, &t, &[]).is_err());
    sweep_now(&path, &f);
    assert_eq!(open_asks(&db, &f).len(), 1, "the ask stays open");
    // Even a round B claimed anyway does not reset A's loop.
    let b_round = fake_round_as(&db, &t, "review-b", None, false, None, Vec::new());
    assert!(!b_round.is_empty());
    let s = state(&db, &t);
    assert!(s.is_on() && s.check_review().is_err());
}

fn temp_repo() -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    let d = repo.path();
    git(d, &["init", "-q", "-b", "main"]);
    git(d, &["config", "user.email", "t@t"]);
    git(d, &["config", "user.name", "T"]);
    git(d, &["config", "core.autocrlf", "false"]);
    repo
}

/// Item 2: a round with no report reviewed nothing, so the next round's
/// delta runs from the last round that counted, never `git diff B..B`.
#[test]
fn a_round_without_reports_is_not_the_next_rounds_delta_base() {
    let repo = temp_repo();
    let d = repo.path();
    commit(d, &[("src/a.rs", "a\n")], "base");
    let h1 = commit(d, &[("src/a.rs", "a\nb\n")], "change");
    let h2 = commit(d, &[("src/a.rs", "a\nb2\n")], "fix");
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    let ledger = vec![LedgerFinding {
        id: "F1-1".into(),
        ..entry("src/a.rs", 2, "codex")
    }];
    fake_round_as(
        &db,
        &t,
        "review",
        Some(LoopStep::FixThenReview),
        true,
        Some(&h1),
        ledger.clone(),
    );
    // Round 2 at the fixed head had no reviewer report.
    fake_round_as(&db, &t, "review", None, false, Some(&h2), ledger);
    let s = state(&db, &t);
    let prior = prior_for_round(&db, &s, 3, Some(&h2)).unwrap();
    assert!(prior.contains(&format!("`git diff {h1}..{h2}`")), "{prior}");
    assert!(!prior.contains(&format!("{h2}..{h2}")), "{prior}");
}

/// Item 3: the ask's command lines are the CLI's `review-loop <factory>
/// <task> --<answer>` (parsed by the CLI's clap in `src-cli`).
#[test]
fn the_ask_names_the_whole_answer_command() {
    assert_eq!(
        resolve::answer_commands("fac", "tsk", true),
        [
            "claudette factory review-loop fac tsk --run-round",
            "claudette factory review-loop fac tsk --accept",
            "claudette factory review-loop fac tsk --take-over",
        ]
    );
    assert_eq!(
        resolve::answer_command("fac", "tsk", false),
        "`claudette factory review-loop fac tsk --accept` or \
         `claudette factory review-loop fac tsk --take-over`"
    );
}

/// Item 3, end to end: the ask the sweep writes carries the commands for
/// its own factory and task.
#[test]
fn the_sweeps_ask_carries_the_factory_and_task() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
    );
    sweep_now(&path, &f);
    let ask = open_asks(&db, &f).remove(0);
    let want = format!(
        "claudette factory review-loop {} {} --run-round",
        f.id, t.id
    );
    assert!(ask.body.contains(&format!("`{want}`")), "{}", ask.body);
    assert_eq!(ask.data.unwrap()["commands"][0], want.as_str());
}

/// Item 4a: "Done" on a loop's ask is refused with a typed error that
/// names the answer; nothing is written.
#[test]
fn done_on_a_loop_ask_is_refused_and_points_to_the_answer() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, cap_ask(3), true);
    let ask = open_asks(&db, &f).remove(0);
    let err =
        crate::factory::journal::complete_owner_action(&db, &f.id, ask.id, "done").unwrap_err();
    assert_eq!(err.code(), "review_loop_ask_needs_answer", "{err}");
    assert!(err.to_string().contains("review-loop"), "{err}");
    assert_eq!(open_asks(&db, &f).len(), 1, "nothing was written");
    assert!(state(&db, &t).waiting_round().is_some());
}

/// Close a round's ask the way older builds let "Done" do: a plain
/// completion, no answer.
fn close_ask_by_hand(db: &Database, f: &Factory, action_id: i64) {
    db.conn()
        .execute(
            "INSERT INTO factory_events (factory_id, task_id, run_id, kind, body, data_json, created_at)
             SELECT factory_id, task_id, NULL, 'owner_action_done', 'done',
                    json_object('action_id', id), created_at
               FROM factory_events WHERE id = ?1",
            [action_id],
        )
        .unwrap();
    assert!(open_asks(db, f).is_empty());
}

/// Item 4b and 4c: an ask closed by hand leaves the loop waiting: the
/// stall still says the owner is waited on, and the sweep asks again,
/// exactly once across two connections.
#[test]
fn a_waiting_round_with_no_open_ask_is_asked_again_exactly_once() {
    for _ in 0..6 {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        with_loop(&db, &f, Some(three_rounds()));
        let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
        fake_round(&db, &t, cap_ask(3), true);
        let ask = open_asks(&db, &f).remove(0);
        close_ask_by_hand(&db, &f, ask.id);

        let snap = crate::factory::status::factory_status(&db, &f.id).unwrap();
        let summary = snap
            .stages
            .iter()
            .flat_map(|c| &c.tasks)
            .find(|x| x.id == t.id)
            .unwrap();
        assert_eq!(
            summary.stall.as_ref().map(|s| s.cause),
            Some(crate::model::StallCause::WaitingOnOwner),
            "derived from the loop, not from an open ask"
        );

        let barrier = Arc::new(Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let (path, f, barrier) = (path.clone(), f.clone(), barrier.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    sweep_now(&path, &f);
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(open_asks(&db, &f).len(), 1, "asked again, once");
        sweep_now(&path, &f);
        assert_eq!(open_asks(&db, &f).len(), 1, "and only once");
        let again = open_asks(&db, &f).remove(0);
        assert_eq!(again.run_id, ask.run_id, "about the same round");
        // Answering it settles the loop.
        answer(&db, &f.id, &t.id, LoopAnswer::Accept).unwrap();
        assert!(open_asks(&db, &f).is_empty());
    }
}

/// Item 5: lowering `auto_rounds` 3 -> 2 after round 2 resolved with
/// `fix_then_review` makes round 2 wait on the owner, and the sweep asks
/// once. Through the recipe and through the task's override.
#[test]
fn lowering_auto_rounds_mid_loop_asks_the_owner() {
    for via_override in [false, true] {
        let (_dir, path, f) = file_db_with_factory();
        let db = open(&path);
        with_loop(&db, &f, Some(three_rounds()));
        let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
        fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
        fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
        assert_eq!(state(&db, &t).check_fix(), Ok(FixGate::Loop));
        let two = ReviewLoop {
            auto_rounds: 2,
            ..ReviewLoop::default()
        };
        if via_override {
            let input: crate::factory::review_loop::LoopInput =
                serde_json::from_value(serde_json::json!({ "auto_rounds": 2 })).unwrap();
            set_override(&db, &f.id, &t.id, Some(&input)).unwrap();
        } else {
            with_loop(&db, &f, Some(two));
        }
        let s = state(&db, &t);
        assert_eq!(s.allowed(), 2);
        assert_eq!(s.waiting_round().map(|r| r.opened.round), Some(2));
        assert_eq!(s.state(), Some(ReviewLoopState::WaitingOnOwner));
        assert!(s.check_review().is_err() && s.check_fix().is_err());
        sweep_now(&path, &f);
        sweep_now(&path, &f);
        let asks = open_asks(&db, &f);
        assert_eq!(asks.len(), 1, "via_override={via_override}");
        let data = asks[0].data.clone().unwrap();
        assert_eq!(data["reason"]["kind"], "round_cap");
        assert_eq!(
            (
                data["rounds_done"].as_u64(),
                data["rounds_allowed"].as_u64()
            ),
            (Some(2), Some(2))
        );
        // The owner's yes grants exactly one round.
        answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
        let s = state(&db, &t);
        assert_eq!((s.grants, s.allowed()), (1, 3));
        assert_eq!(s.check_fix(), Ok(FixGate::Loop));
    }
}

/// A repository-backed task in `path`'s factory: the workspace points at
/// `repo`.
fn repo_task(db: &Database, f: &Factory, repo: &Path) -> FactoryTask {
    db.insert_workspace(&crate::model::Workspace {
        id: "w-loop".into(),
        repository_id: "r1".into(),
        name: "w-loop".into(),
        branch_name: "claudette/w-loop".into(),
        worktree_path: Some(repo.to_string_lossy().into_owned()),
        status: crate::model::WorkspaceStatus::Active,
        agent_status: crate::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: crate::model::CodeTrust::Trusted,
    })
    .unwrap();
    let t = add_task(db, f, "t");
    db.conn()
        .execute(
            "UPDATE factory_tasks SET workspace_id = 'w-loop' WHERE id = ?1",
            [t.id.as_str()],
        )
        .unwrap();
    t
}

/// Set the head and base the spawn would have recorded on the task's
/// newest round.
fn set_round_shas(db: &Database, t: &FactoryTask, head: &str, base: &str) {
    let key = state(db, t).rounds.last().unwrap().key.clone();
    db.conn()
        .execute(
            "UPDATE factory_events SET data_json = json_set(data_json, '$.head_sha', ?2, '$.base_sha', ?3)
              WHERE run_id = ?1 AND json_extract(data_json, '$.event') = 'review_round'",
            [key.as_str(), head, base],
        )
        .unwrap();
}

/// Item 6 (and 15): round 2 at a new head measures the fixes against round
/// 1's head and asks with round 2's numbers; a finding written `./src/..`
/// still lands on fix code.
#[tokio::test]
async fn round_two_measures_the_fixes_and_asks_with_its_numbers() {
    let (_dir, path, f) = file_db_with_factory();
    let repo = temp_repo();
    let d = repo.path();
    let base = commit(d, &[("src/old.rs", "a\nb\nc\n")], "base");
    let h1 = commit(d, &[("src/login.rs", "l1\nl2\n")], "change");
    let t = {
        let db = open(&path);
        with_loop(&db, &f, Some(three_rounds()));
        let t = repo_task(&db, &f, d);
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("src/login.rs", 2, FindingPriority::P1)])),
        );
        set_round_shas(&db, &t, &h1, &base);
        t
    };
    let r1 = resolve::sweep(&path, &f.id, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(r1[0].step, Some(LoopStep::FixThenReview));
    // The fix outgrows the change: 5 lines against 2.
    let h2 = commit(
        d,
        &[("src/login.rs", "l1\nl2\nf3\nf4\nf5\nf6\nf7\n")],
        "fix",
    );
    {
        let db = open(&path);
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("./src/login.rs", 4, FindingPriority::P1)])),
        );
        set_round_shas(&db, &t, &h2, &base);
    }
    let r2 = resolve::sweep(&path, &f.id, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(
        r2[0].step,
        Some(LoopStep::AskOwner {
            reason: LoopReason::Growth {
                rules: vec![StopRule::FixOutgrowsChange, StopRule::FindingsOnFixCode]
            }
        })
    );
    let db = open(&path);
    let ask = open_asks(&db, &f).remove(0);
    let data = ask.data.unwrap();
    assert_eq!(data["round"], 2);
    assert_eq!(data["rounds_done"], 2, "counted_before + 1");
    assert_eq!(
        data["growth"]["original_lines"], 2,
        "measured from round 1's head"
    );
    assert_eq!(data["growth"]["fix_lines"], 5);
    assert_eq!(data["growth"]["blocking_on_fix_code"], 1);
    assert_eq!(data["open_findings"][0]["path"], "src/login.rs");
}

/// Item 15: a fix that merges the base branch in is measured by the
/// branch's own commits, not by what the merge brought.
#[tokio::test]
async fn a_merge_of_main_does_not_count_as_fix_lines() {
    let repo = temp_repo();
    let d = repo.path();
    let base = commit(d, &[("src/old.rs", "a\n")], "base");
    git(d, &["checkout", "-q", "-b", "feature"]);
    let h1 = commit(d, &[("src/login.rs", "l1\nl2\n")], "change");
    git(d, &["checkout", "-q", "main"]);
    let main2 = commit(
        d,
        &[(
            "src/main_work.rs",
            "m1\nm2\nm3\nm4\nm5\nm6\nm7\nm8\nm9\nm10\n",
        )],
        "main moves on",
    );
    git(d, &["checkout", "-q", "feature"]);
    git(
        d,
        &[
            "-c",
            "commit.gpgsign=false",
            "merge",
            "-q",
            "--no-edit",
            "main",
        ],
    );
    let head = commit(d, &[("src/login.rs", "l1\nl2\nf3\n")], "fix");
    let wt = d.to_str().unwrap();
    let plain = resolve::measure(wt, Some(&base), Some(&base), Some(&h1), Some(&head))
        .await
        .unwrap();
    assert_eq!(plain.fix_lines, 11, "the plain diff counts main's 10 lines");
    let m = resolve::measure(wt, Some(&base), Some(&main2), Some(&h1), Some(&head))
        .await
        .unwrap();
    assert_eq!((m.original_lines, m.fix_lines), (2, 1));
}

#[test]
fn paths_are_normalized_like_git_prints_them() {
    for (raw, want) in [
        ("./src/a.rs", "src/a.rs"),
        ("src//a.rs", "src/a.rs"),
        (" src\\a.rs ", "src/a.rs"),
        ("/src/./a.rs", "src/a.rs"),
    ] {
        assert_eq!(resolve::normalize_path(raw), want);
    }
    assert!(resolve::is_test_or_doc("./tests/x.rs"));
}

/// Item 8: `then: continue` accepts at the cap, and no further round runs
/// past it unless the owner asks for changes (one round per request).
#[test]
fn then_continue_has_a_ceiling_until_the_owner_asks() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            then: LoopThen::Continue,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    let s = state(&db, &t);
    assert_eq!(s.closed, Some(LoopClosed::Accepted));
    assert!(
        s.check_review().is_err(),
        "accepted at the cap: no more rounds"
    );
    let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &t.id, "one more look").unwrap();
    assert_eq!(
        state(&db, &t).check_review(),
        Ok(()),
        "the owner's request grants one"
    );
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    assert!(state(&db, &t).check_review().is_err(), "and only one");
}

/// Item 9: two rounds in a row with no reviewer report ask the owner
/// (`no_reports`); a "run one more round" resets the count.
#[test]
fn rounds_without_reports_ask_the_owner_after_two_in_a_row() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(&db, &f, &t, None);
    sweep_now(&path, &f);
    assert_eq!(state(&db, &t).check_review(), Ok(()), "one failure retries");
    reviewed_round(&db, &f, &t, None);
    let r = sweep_now(&path, &f);
    assert_eq!(
        r[0].step,
        Some(LoopStep::AskOwner {
            reason: LoopReason::NoReports { rounds: 2 }
        })
    );
    let s = state(&db, &t);
    assert_eq!(s.counted(), 0);
    assert_eq!(s.waiting_round().map(|r| r.opened.round), Some(2));
    assert_eq!(s.state(), Some(ReviewLoopState::WaitingOnOwner));
    assert!(s.check_review().is_err());
    assert_eq!(open_asks(&db, &f).len(), 1);
    assert_eq!(
        open_asks(&db, &f)[0].data.as_ref().unwrap()["reason"]["kind"],
        "no_reports"
    );
    answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    let s = state(&db, &t);
    assert_eq!(s.check_review(), Ok(()));
    assert_eq!(s.check_fix(), Ok(FixGate::Inert), "nothing to fix");
    reviewed_round(&db, &f, &t, None);
    let r = sweep_now(&path, &f);
    assert_eq!(r[0].step, None, "the count starts again after the answer");
}

/// Item 10: the lead may not restart a task while its loop asks the
/// owner; the owner may.
#[test]
fn the_lead_cannot_restart_a_task_while_its_loop_asks() {
    use crate::factory::task_restart::{RestartBy, restart_task};
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(3), true);
    let err = restart_task(&db, &f.id, &t.id, "again", RestartBy::Agent, None).unwrap_err();
    assert_eq!(err.code(), "task_restart_refused", "{err}");
    assert!(err.to_string().contains("waiting on the owner"), "{err}");
    restart_task(&db, &f.id, &t.id, "again", RestartBy::Owner, None).unwrap();
}

/// Item 10: after a round converged at the allowance, or the owner
/// accepted, a further round needs the owner's change request.
#[test]
fn after_converging_or_accepting_at_the_cap_more_rounds_need_the_owner() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 2,
            ..ReviewLoop::default()
        }),
    );
    // Converged below the cap: the lead may still review again.
    let t = add_task(&db, &f, "converged");
    fake_round(&db, &t, Some(LoopStep::Converged), true);
    assert_eq!(state(&db, &t).check_review(), Ok(()));
    fake_round(&db, &t, Some(LoopStep::Converged), true);
    assert!(
        state(&db, &t).check_review().is_err(),
        "converged at the cap"
    );

    let u = add_task(&db, &f, "accepted");
    fake_round(&db, &u, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &u, cap_ask(2), true);
    answer(&db, &f.id, &u.id, LoopAnswer::Accept).unwrap();
    assert!(
        state(&db, &u).check_review().is_err(),
        "accepted at the cap"
    );
    let u = force_stage(&db, &u, TaskStage::AwaitingApproval);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &u.id, "fix the edge").unwrap();
    assert_eq!(state(&db, &u).check_review(), Ok(()));
}

/// Item 11: "take it over" writes the answer and blocks the task in one
/// transaction: if blocking fails, no answer is recorded.
#[test]
fn take_over_answers_and_blocks_in_one_transaction() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, cap_ask(3), true);
    db.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER no_block BEFORE UPDATE OF blocked_reason ON factory_tasks
             BEGIN SELECT RAISE(ABORT, 'blocked refused'); END;",
        )
        .unwrap();
    assert!(answer(&db, &f.id, &t.id, LoopAnswer::TakeOver).is_err());
    assert!(
        tagged(&db, &f, REVIEW_LOOP_ANSWER).is_empty(),
        "rolled back"
    );
    assert_eq!(open_asks(&db, &f).len(), 1);
    db.conn().execute_batch("DROP TRIGGER no_block;").unwrap();
    answer(&db, &f.id, &t.id, LoopAnswer::TakeOver).unwrap();
    let task = db.get_factory_task(&t.id).unwrap().unwrap();
    assert_eq!(task.blocked_reason.as_deref(), Some(TAKEN_OVER));
}

/// Item 12: approving the task while its loop waits closes the ask as a
/// system closure, records the loop accepted, and the sweep never asks
/// again.
#[test]
fn approving_the_task_settles_a_waiting_loop() {
    use crate::factory::journal::{add_owner_action, complete_owner_action};
    use crate::factory::state::move_task;
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    for stage in [TaskStage::InFlight, TaskStage::InReview] {
        move_task(&db, &t.id, stage, None).unwrap();
    }
    fake_round(&db, &t, cap_ask(3), true);
    move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let approval = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
    complete_owner_action(&db, &f.id, approval.id, "ok").unwrap();
    assert!(
        open_asks(&db, &f).is_empty(),
        "the ask closed with the approval"
    );
    let s = state(&db, &t);
    assert_eq!(s.closed, Some(LoopClosed::Accepted));
    assert!(s.waiting_round().is_none());
    assert_eq!(
        crate::factory::approval::task_approval(&db, &f.id, &t.id).unwrap(),
        crate::factory::approval::TaskApproval::Approved
    );
    // Even back in review, the settled loop asks nothing.
    force_stage(&db, &t, TaskStage::InReview);
    sweep_now(&path, &f);
    assert!(open_asks(&db, &f).is_empty(), "never asked again");
}

/// Item 12: an ended factory waits on no one: the sweep closes its asks.
#[test]
fn an_ended_factory_closes_its_loop_asks() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(3), true);
    crate::factory::state::complete_factory(&db, &f.id).unwrap();
    sweep_now(&path, &f);
    assert!(open_asks(&db, &f).is_empty());
    sweep_now(&path, &f);
    assert!(open_asks(&db, &f).is_empty(), "and none is asked again");
}

/// Item 14: a factory with no loop behaves as before: rounds are recorded
/// and nothing else changes, however many run; the policy it follows is
/// the default loop object's.
#[test]
fn without_a_loop_many_rounds_change_nothing() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    for _ in 0..3 {
        reviewed_round(
            &db,
            &f,
            &t,
            Some(report(&[finding("src/a.rs", 3, FindingPriority::P0)])),
        );
        sweep_now(&path, &f);
        let s = state(&db, &t);
        assert!(!s.is_on());
        assert_eq!(s.check_review(), Ok(()));
        assert_eq!(s.check_fix(), Ok(FixGate::Inert));
        assert_eq!((s.state(), s.round_number()), (None, None));
        assert!(s.waiting_round().is_none());
    }
    assert!(
        db.list_open_factory_owner_actions(&f.id)
            .unwrap()
            .is_empty()
    );
    let p = no_loop_policy();
    assert_eq!((p.auto_rounds, p.then.clone()), (1, LoopThen::Stop));
    assert!(no_loop_line().starts_with("no loop: 1 review round(s), then 1 fix round(s)"));
}

/// Item 16: the drawer's round detail carries the owner's options, the
/// count, the loop in force, the round's own cost, each finding's fix
/// round, the reviewers' categories and the lead's take; the task story
/// carries the records.
#[test]
fn the_round_detail_has_what_the_drawer_needs() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 2,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    let mut sql = finding("src/a.rs", 3, FindingPriority::P1);
    sql.category = Some("sql".into());
    reviewed_round(&db, &f, &t, Some(report(&[sql])));
    sweep_now(&path, &f);
    // The fix after round 1 reports F1-1 fixed.
    let fix = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
    runs::settle_run(
        &db,
        &fix.id,
        RunOutcome::Completed {
            report: Some(serde_json::json!({
                "status": "completed", "prUrl": null, "branch": "b", "checks": [],
                "decisions": [], "unverified": [], "summary": "s",
                "findingsAddressed": [{"id": "F1-1", "outcome": "fixed", "note": "extra key"}],
            })),
        },
    )
    .unwrap();
    // Round 2 is at the cap and asks; the lead adds a take.
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/b.rs", 9, FindingPriority::P0)])),
    );
    let s = state(&db, &t);
    assert_eq!(s.check_review().ok(), None, "round 2 is out");
    set_override(
        &db,
        &f.id,
        &t.id,
        Some(&serde_json::from_value(serde_json::json!({ "auto_rounds": 2 })).unwrap()),
    )
    .unwrap();
    sweep_now(&path, &f);
    let take =
        crate::factory::journal::record_decision(&db, &f.id, Some(&t.id), "accept it").unwrap();

    let rounds = task_review_rounds(&db, &f.id, &t.id).unwrap();
    let (r1, r2) = (&rounds[0], &rounds[1]);
    assert!(!r1.waiting && r1.options.is_empty());
    assert!(r2.waiting && r2.run_round_offered);
    assert_eq!(
        r2.options,
        [
            LoopAnswer::RunRound,
            LoopAnswer::Accept,
            LoopAnswer::TakeOver
        ]
    );
    assert_eq!(
        (r1.rounds_counted, r2.rounds_counted, r2.rounds_allowed),
        (1, 2, Some(2))
    );
    assert!(r2.overridden && r2.review_loop.as_ref().is_some_and(|l| l.auto_rounds == 2));
    assert!(matches!(
        r2.waiting_reason,
        Some(LoopReason::RoundCap { .. })
    ));
    assert!(r2.round_cost_usd.is_some() && r2.cost_usd.is_some());
    assert_eq!(r1.record.reviewers[0].categories, ["sql"]);
    let f11 = r2.finding_details.iter().find(|d| d.id == "F1-1").unwrap();
    assert_eq!(f11.addressed_after_round, Some(1));
    assert_eq!(f11.priority, Some(FindingPriority::P1));
    assert_eq!(
        r2.lead_take,
        Some(LeadTake {
            event_id: take.id,
            text: "accept it".into()
        })
    );
    // The payload round-trips, and an older one (no new fields) still reads.
    let json = serde_json::to_value(r2).unwrap();
    let back: ReviewRoundDetail = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(&back, r2);
    let mut old = json;
    for k in [
        "waiting",
        "options",
        "run_round_offered",
        "waiting_reason",
        "rounds_counted",
        "rounds_allowed",
        "review_loop",
        "overridden",
        "round_cost_usd",
        "finding_details",
        "lead_take",
    ] {
        old.as_object_mut().unwrap().remove(k);
    }
    let old: ReviewRoundDetail = serde_json::from_value(old).unwrap();
    assert!(!old.waiting && old.finding_details.is_empty());

    let story = crate::factory::overview::task_story(&db, &t.id, chrono::Utc::now()).unwrap();
    assert_eq!(story.loop_rounds.len(), 2);
    assert_eq!(story.loop_rounds[1].round, 2);
}

/// The lead narrows a fix by the path as the reviewer wrote it: a
/// `./src/a.rs` matches the ledger's normalized `src/a.rs`.
#[test]
fn narrowing_a_fix_matches_paths_as_git_prints_them() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    let factory = with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[
            finding("./src/a.rs", 3, FindingPriority::P1),
            finding("src/b.rs", 5, FindingPriority::P1),
        ])),
    );
    sweep_now(&path, &f);
    let t = db.get_factory_task(&t.id).unwrap().unwrap();
    let fix = fix_findings(
        &db,
        &factory.recipe,
        &t,
        &[finding("./src/a.rs", 3, FindingPriority::P1)],
    )
    .unwrap();
    assert_eq!(fix.ids, ["F1-1"]);
}

/// The owner's change request is not used up by a round that does not
/// count: after a round with no report, the next round may still run.
#[test]
fn a_change_request_outlasts_a_round_without_reports() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            then: LoopThen::Continue,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &t.id, "again").unwrap();
    assert_eq!(state(&db, &t).check_review(), Ok(()));
    reviewed_round(&db, &f, &t, None);
    sweep_now(&path, &f);
    assert_eq!(
        state(&db, &t).check_review(),
        Ok(()),
        "the failed round did not use the grant"
    );
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    assert!(
        state(&db, &t).check_review().is_err(),
        "a counted round did"
    );
}

/// B1: after the loop was accepted, the owner's change request does not
/// let failed rounds respawn without limit: the second failure in a row
/// asks the owner, that ask stays open through later sweeps, gates both
/// spawns, and can be answered.
#[test]
fn failed_rounds_after_an_accepted_loop_ask_the_owner_once() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            then: LoopThen::Continue,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &t.id, "again").unwrap();
    reviewed_round(&db, &f, &t, None);
    sweep_now(&path, &f);
    assert_eq!(state(&db, &t).check_review(), Ok(()), "one failure retries");
    reviewed_round(&db, &f, &t, None);
    sweep_now(&path, &f);
    sweep_now(&path, &f);
    let s = state(&db, &t);
    assert_eq!(s.waiting_round().map(|r| r.opened.round), Some(3));
    assert!(s.check_review().is_err(), "a third failed round is refused");
    assert!(s.check_fix().is_err());
    assert_eq!(open_asks(&db, &f).len(), 1, "exactly one ask, still open");
    answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    assert!(open_asks(&db, &f).is_empty());
    assert_eq!(state(&db, &t).check_review(), Ok(()));
}

/// G4: the owner's change request while the loop waits on them is their
/// answer ("one more round"): the ask closes, the sweep does not ask
/// again, and the request gives exactly one more round.
#[test]
fn a_change_request_while_the_loop_waits_answers_it_with_one_round() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &t, Some(LoopStep::FixThenReview), true);
    fake_round(&db, &t, cap_ask(3), true);
    let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
    assert_eq!(open_asks(&db, &f).len(), 1);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &t.id, "again").unwrap();
    assert!(
        open_asks(&db, &f).is_empty(),
        "the request answered the ask"
    );
    let s = state(&db, &t);
    assert!(s.waiting_round().is_none());
    assert_eq!(s.check_review(), Ok(()));
    force_stage(&db, &t, TaskStage::InReview);
    sweep_now(&path, &f);
    assert!(open_asks(&db, &f).is_empty(), "not asked again");
    fake_round(&db, &t, Some(LoopStep::Converged), true);
    assert!(
        state(&db, &t).check_review().is_err(),
        "one request, one round"
    );
}

/// G4: completing an owner action that is not the task's approval (one
/// from before it reached awaiting_approval, or one while another is still
/// open) does not settle a waiting loop.
#[test]
fn an_unrelated_owner_action_does_not_settle_the_loop() {
    use crate::factory::journal::{add_owner_action, complete_owner_action};
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    let earlier = add_owner_action(&db, &f.id, Some(&t.id), "check the flag").unwrap();
    fake_round(&db, &t, cap_ask(3), true);
    let t =
        crate::factory::state::move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    complete_owner_action(&db, &f.id, earlier.id, "ok").unwrap();
    assert_eq!(
        open_asks(&db, &f).len(),
        1,
        "an earlier action is not the approval"
    );
    let a = add_owner_action(&db, &f.id, Some(&t.id), "approve a").unwrap();
    let b = add_owner_action(&db, &f.id, Some(&t.id), "approve b").unwrap();
    complete_owner_action(&db, &f.id, a.id, "ok").unwrap();
    assert_eq!(open_asks(&db, &f).len(), 1, "b is still open: not approved");
    complete_owner_action(&db, &f.id, b.id, "ok").unwrap();
    assert!(open_asks(&db, &f).is_empty(), "approved now");
    assert_eq!(state(&db, &t).closed, Some(LoopClosed::Accepted));
}

/// G4: "Done" on an ask that does not offer "one more round" names only
/// the answers it offers.
#[test]
fn done_on_an_ask_names_only_the_offered_answers() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, cap_ask(3), true);
    let ask = open_asks(&db, &f).remove(0);
    let done = |db: &Database| {
        crate::factory::journal::complete_owner_action(db, &f.id, ask.id, "done")
            .unwrap_err()
            .to_string()
    };
    assert!(done(&db).contains("--run-round"), "older asks offer it");
    db.conn()
        .execute(
            "UPDATE factory_events SET data_json =
               json_set(data_json, '$.options', json('[\"accept\",\"take_over\"]'))
             WHERE id = ?1",
            [ask.id],
        )
        .unwrap();
    let msg = done(&db);
    assert!(!msg.contains("--run-round"), "{msg}");
    assert!(
        msg.contains("--accept") && msg.contains("--take-over"),
        "{msg}"
    );
}

/// G4: at the `then: continue` ceiling nothing asks the owner, so the
/// lead's refusal names only what can open a round: a change request.
#[test]
fn the_ceiling_refusal_names_only_a_change_request() {
    let (db, f) = db_with_factory();
    with_loop(
        &db,
        &f,
        Some(ReviewLoop {
            auto_rounds: 1,
            then: LoopThen::Continue,
            ..ReviewLoop::default()
        }),
    );
    let t = add_task(&db, &f, "t");
    fake_round(&db, &t, Some(LoopStep::AcceptOpen), true);
    let why = state(&db, &t).check_review().unwrap_err();
    assert!(why.contains("change request"), "{why}");
    assert!(!why.contains("one more round"), "{why}");
}

/// G4: the lead's restart is refused while the loop waits on the owner
/// even when no ask is open (closed by hand, before the sweep asks again).
#[test]
fn the_lead_cannot_restart_a_waiting_loop_with_no_open_ask() {
    use crate::factory::task_restart::{RestartBy, restart_task};
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(3), true);
    let ask = open_asks(&db, &f).remove(0);
    close_ask_by_hand(&db, &f, ask.id);
    assert!(state(&db, &t).waiting_round().is_some());
    let err = restart_task(&db, &f.id, &t.id, "again", RestartBy::Agent, None).unwrap_err();
    assert_eq!(err.code(), "task_restart_refused", "{err}");
}

/// G4: the owner's restart closes the old ask in its own transaction, as
/// a system closure, before any sweep.
#[test]
fn the_owners_restart_closes_the_old_ask_at_once() {
    use crate::factory::task_restart::{RestartBy, restart_task};
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(3), true);
    restart_task(&db, &f.id, &t.id, "again", RestartBy::Owner, None).unwrap();
    assert!(open_asks(&db, &f).is_empty(), "closed with the restart");
    let done = tagged_done(&db, &f);
    assert!(crate::factory::owner_review::is_system_closure(
        done.data
            .as_ref()
            .and_then(|d| d.get("reason"))
            .and_then(|v| v.as_str())
    ));
}

fn tagged_done(db: &Database, f: &Factory) -> FactoryEvent {
    db.list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .find(|e| e.kind == FactoryEventKind::OwnerActionDone)
        .unwrap()
}

/// G4: without a loop nothing caps the rounds, so the drawer gets no
/// "of m".
#[test]
fn a_task_without_a_loop_has_no_rounds_allowed() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, None);
    let t = add_task(&db, &f, "t");
    reviewed_round(&db, &f, &t, Some(report(&[])));
    sweep_now(&path, &f);
    let rounds = task_review_rounds(&db, &f.id, &t.id).unwrap();
    assert_eq!(rounds[0].rounds_allowed, None);
    let json = serde_json::to_value(&rounds[0]).unwrap();
    assert!(json.get("rounds_allowed").is_none(), "{json}");
}

/// G4: the test helper fails loudly when git does, rather than letting a
/// setup step fail silently.
#[test]
#[should_panic(expected = "failed")]
fn the_git_helper_asserts_gits_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["rev-parse", "--verify", "no-such-ref"]);
}

/// G2: the loop that governs a task comes from the recipe, not from the
/// review role the lead passes first: with a no-loop role used from round
/// 1, the recipe's loop still counts every round and caps them, and the
/// sweep asks the owner.
#[test]
fn a_no_loop_role_first_still_runs_under_the_recipes_loop() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let factory = add_loopless_review_role(&db, &f);
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    let b = task_loop(&db, &factory.recipe, &t, Some("review-b")).unwrap();
    assert!(b.is_on(), "the recipe's loop governs review-b's rounds");
    for _ in 0..3 {
        let s = task_loop(&db, &factory.recipe, &t, Some("review-b")).unwrap();
        assert_eq!(s.check_review(), Ok(()));
        fake_round_as(&db, &t, "review-b", None, true, None, Vec::new());
    }
    let s = task_loop(&db, &factory.recipe, &t, Some("review-b")).unwrap();
    assert_eq!(s.counted(), 3);
    assert!(s.check_review().is_err(), "capped at auto_rounds");
    assert!(s.waiting_round().is_some(), "the cap waits on the owner");
    sweep_now(&path, &f);
    assert_eq!(open_asks(&db, &f).len(), 1, "and the sweep asks");
    assert!(
        ensure_review_round_allowed(&db, &factory.recipe, &t, "review").is_err(),
        "the loop role is held by the same count"
    );
}

/// G2: the lead's role menu says a no-loop role's rounds run under the
/// recipe's loop, and states the no-loop policy only when no role has one.
#[test]
fn the_role_menu_says_which_loop_a_no_loop_role_runs_under() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let factory = add_loopless_review_role(&db, &f);
    let lines = review_loop_lines(&factory.recipe);
    assert!(lines["review"].starts_with("3 round(s)"), "{lines:?}");
    assert!(
        lines["review-b"].contains("role `review`") && lines["review-b"].contains("3 round(s)"),
        "{lines:?}"
    );
    let mut two = factory.clone();
    for role in &mut two.recipe.roles {
        if role.id == "review-b" {
            role.review_loop = Some(ReviewLoop {
                auto_rounds: 5,
                ..ReviewLoop::default()
            });
        }
    }
    let lines = review_loop_lines(&two.recipe);
    assert!(
        lines["review-b"].contains("is not used") && lines["review-b"].contains("role `review`"),
        "{lines:?}"
    );
    let none = with_loop(&db, &f, None);
    assert_eq!(review_loop_lines(&none.recipe)["review"], no_loop_line());
}

/// G1: while the loop waits on the owner the lead may not send the task
/// back to in_flight (an unbounded fix that skips the loop's gate), nor
/// start an implement run; the owner's own move stays open.
#[test]
fn the_lead_cannot_leave_review_while_the_loop_waits() {
    use crate::factory::state::{move_task, move_task_for_agent};
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    fake_round(&db, &t, cap_ask(3), true);
    let factory = db.get_factory(&f.id).unwrap().unwrap();
    let err = ensure_no_owner_wait(&db, &factory.recipe, &t).unwrap_err();
    assert_eq!(err.code(), "review_round_cap", "{err}");
    let err = move_task_for_agent(&db, &t.id, TaskStage::InFlight, None, None).unwrap_err();
    assert_eq!(err.code(), "review_round_cap", "{err}");
    assert_eq!(
        db.get_factory_task(&t.id).unwrap().unwrap().stage,
        TaskStage::InReview
    );
    move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
    answer(&db, &f.id, &t.id, LoopAnswer::RunRound).unwrap();
    assert!(ensure_no_owner_wait(&db, &factory.recipe, &t).is_ok());
}

/// G2: with two review roles that both have a loop, the first in recipe
/// order governs the task, before and after round 1, whichever role the
/// lead passes first.
#[test]
fn with_two_loop_roles_the_first_in_the_recipe_governs() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let mut factory = add_loopless_review_role(&db, &f);
    for role in &mut factory.recipe.roles {
        if role.id == "review-b" {
            role.review_loop = Some(ReviewLoop {
                auto_rounds: 5,
                ..ReviewLoop::default()
            });
        }
    }
    db.update_factory(&factory).unwrap();
    let t = force_stage(&db, &add_task(&db, &f, "t"), TaskStage::InReview);
    let auto = |db: &Database| {
        task_loop(db, &factory.recipe, &t, Some("review-b"))
            .unwrap()
            .review_loop
            .map(|l| l.auto_rounds)
    };
    assert_eq!(auto(&db), Some(3), "before round 1");
    fake_round_as(
        &db,
        &t,
        "review-b",
        Some(LoopStep::FixThenReview),
        true,
        None,
        Vec::new(),
    );
    assert_eq!(auto(&db), Some(3), "after round 1 under review-b");
}

/// T29: a P2 under a P0/P1 loop stays `open` when the round converges,
/// marked not blocking; once the task is `done` (approved with it open)
/// it shows `deferred`, with no fix assumed.
#[test]
fn a_non_blocking_finding_is_marked_and_shows_deferred_once_done() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P2)])),
    );
    sweep_now(&path, &f);
    assert_eq!(state(&db, &t).state(), Some(ReviewLoopState::Converged));
    let detail = |db: &Database| {
        let rounds = task_review_rounds(db, &f.id, &t.id).unwrap();
        assert_eq!(rounds[0].ledger.len(), 1);
        (
            rounds[0].ledger[0].outcome,
            rounds[0].finding_details[0].clone(),
        )
    };
    let (outcome, d) = detail(&db);
    assert_eq!(
        (outcome, d.outcome, d.blocking, d.addressed_after_round),
        (
            FindingOutcome::Open,
            FindingOutcome::Open,
            Some(false),
            None
        )
    );
    force_stage(&db, &t, TaskStage::Done);
    let (outcome, d) = detail(&db);
    assert_eq!(
        (outcome, d.outcome, d.blocking, d.addressed_after_round),
        (
            FindingOutcome::Deferred,
            FindingOutcome::Deferred,
            Some(false),
            None
        )
    );
}

/// A blocking finding a fix report fixed stays `fixed` once the task is
/// done; without a loop, `blocking` is absent and an open finding shows
/// `deferred` at `done` as well.
#[test]
fn done_keeps_recorded_fixes_and_without_a_loop_blocking_is_absent() {
    let (_dir, path, f) = file_db_with_factory();
    let db = open(&path);
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    reviewed_round(
        &db,
        &f,
        &t,
        Some(report(&[finding("src/a.rs", 3, FindingPriority::P1)])),
    );
    sweep_now(&path, &f);
    let id = task_review_rounds(&db, &f.id, &t.id).unwrap()[0].finding_details[0]
        .id
        .clone();
    let fix = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
    runs::settle_run(
        &db,
        &fix.id,
        RunOutcome::Completed {
            report: Some(serde_json::json!({
                "status": "completed", "prUrl": null, "branch": "b", "checks": [],
                "decisions": [], "unverified": [], "summary": "fixed",
                "findingsAddressed": [{"id": id, "outcome": "fixed"}],
            })),
        },
    )
    .unwrap();
    force_stage(&db, &t, TaskStage::Done);
    let d = task_review_rounds(&db, &f.id, &t.id).unwrap()[0].finding_details[0].clone();
    assert_eq!((d.outcome, d.blocking), (FindingOutcome::Fixed, Some(true)));

    let t2 = add_task(&db, &f, "no loop");
    with_loop(&db, &f, None);
    reviewed_round(
        &db,
        &f,
        &t2,
        Some(report(&[finding("src/b.rs", 3, FindingPriority::P2)])),
    );
    sweep_now(&path, &f);
    let rounds = task_review_rounds(&db, &f.id, &t2.id).unwrap();
    assert_eq!(rounds[0].finding_details.len(), 1);
    let d = rounds[0].finding_details[0].clone();
    assert_eq!((d.outcome, d.blocking), (FindingOutcome::Open, None));
    // Approved to `done` with it open, without a loop too: deferred.
    force_stage(&db, &t2, TaskStage::Done);
    let rounds = task_review_rounds(&db, &f.id, &t2.id).unwrap();
    assert_eq!(rounds[0].ledger[0].outcome, FindingOutcome::Deferred);
    let d = rounds[0].finding_details[0].clone();
    assert_eq!((d.outcome, d.blocking), (FindingOutcome::Deferred, None));
}

/// T29 item 6: an owner change request after the loop used its rounds
/// lets a 4th round run; the round detail reports it as within the
/// allowance (4 of 4), and a 5th round still needs a new request.
#[test]
fn a_round_granted_by_a_change_request_is_reported_within_the_allowance() {
    let (db, f) = db_with_factory();
    with_loop(&db, &f, Some(three_rounds()));
    let t = add_task(&db, &f, "t");
    for _ in 0..3 {
        fake_round(&db, &t, Some(LoopStep::Converged), true);
    }
    assert!(state(&db, &t).check_review().is_err(), "at the cap");
    let t = force_stage(&db, &t, TaskStage::AwaitingApproval);
    crate::factory::owner_review::request_task_changes(&db, &f.id, &t.id, "again").unwrap();
    assert_eq!(state(&db, &t).check_review(), Ok(()));
    fake_round(&db, &t, Some(LoopStep::Converged), true);
    let rounds = task_review_rounds(&db, &f.id, &t.id).unwrap();
    let last = rounds.last().unwrap();
    assert_eq!((last.rounds_counted, last.rounds_allowed), (4, Some(4)));
    let s = state(&db, &t);
    assert_eq!(s.allowed(), 3, "the gate's allowance is unchanged");
    let task = db.get_factory_task(&t.id).unwrap().unwrap();
    let f = db.get_factory(&f.id).unwrap().unwrap();
    assert!(matches!(
        ensure_review_round_allowed(&db, &f.recipe, &task, "review"),
        Err(FactoryError::ReviewRoundCap { .. })
    ));
}

#[tokio::test]
async fn measure_excludes_lines_merged_in_from_integration_branch_from_fix_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    let run = |args: &[&str]| {
        let out = crate::process::std_command("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "t@t"]);
    run(&["config", "user.name", "T"]);
    run(&["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.join("shared.rs"), "fn base() {}\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "initial"]);

    // Integration branch starts here.
    run(&["checkout", "-b", "feat/integration"]);
    let round1_base = run(&["rev-parse", "HEAD"]);

    // Worker cuts branch from feat/integration and implements round 1.
    run(&["checkout", "-b", "worker/task-a"]);
    std::fs::write(repo.join("worker.rs"), "fn w1_a() {}\nfn w1_b() {}\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "task a round 1"]);
    let round1_head = run(&["rev-parse", "HEAD"]);

    // Meanwhile another task lands on feat/integration, adding other.rs and lines in shared.rs.
    run(&["checkout", "feat/integration"]);
    std::fs::write(
        repo.join("other.rs"),
        "fn other_1() {}\nfn other_2() {}\nfn other_3() {}\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("shared.rs"),
        "fn base() {}\nfn integrated_helper() {}\n",
    )
    .unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "other task landed on integration"]);
    let round2_base = run(&["rev-parse", "HEAD"]);

    // During fix round, worker merges feat/integration and adds one fix line in worker.rs.
    run(&["checkout", "worker/task-a"]);
    run(&["merge", "--no-edit", "feat/integration"]);
    std::fs::write(
        repo.join("worker.rs"),
        "fn w1_a() {}\nfn w1_b() {}\nfn w2_fix() {}\n",
    )
    .unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "task a fix round"]);
    let round2_head = run(&["rev-parse", "HEAD"]);

    let measured = resolve::measure(
        repo.to_str().unwrap(),
        Some(&round1_base),
        Some(&round2_base),
        Some(&round1_head),
        Some(&round2_head),
    )
    .await
    .expect("measured");

    // Only the worker's own fix line counts as fix_lines (not the 4 lines merged from integration).
    assert_eq!(measured.original_lines, 2);
    assert_eq!(measured.fix_lines, 1);

    // Findings on lines merged in from feat/integration must NOT count as blocking_on_fix_code,
    // while a finding on the worker's own fix line (worker.rs:3) MUST count.
    let loop_cfg = ReviewLoop::default();
    let findings_merged_only = vec![
        finding("other.rs", 2, FindingPriority::P1),
        finding("shared.rs", 2, FindingPriority::P1),
    ];
    let g_merged = resolve::growth_numbers(&loop_cfg, &measured, &findings_merged_only);
    assert_eq!(
        g_merged.blocking_on_fix_code, 0,
        "merged-in integration lines must not be flagged as fix-round code: {:?}",
        measured.fix_ranges
    );

    let findings_with_fix = vec![
        finding("other.rs", 2, FindingPriority::P1),
        finding("worker.rs", 1, FindingPriority::P1), // original round-1 line
        finding("worker.rs", 3, FindingPriority::P1), // actual round-2 fix line
    ];
    let g_fix = resolve::growth_numbers(&loop_cfg, &measured, &findings_with_fix);
    assert_eq!(g_fix.blocking_on_fix_code, 1);
}
