//! 8(a): a stage move out of `awaiting_approval` closes the round's open
//! approval asks with a system note; the closure never approves and never
//! wakes the lead.

use super::*;
use crate::factory::approval::{TaskApproval, round_states, task_approval};
use crate::factory::journal::{add_owner_action, list_open_owner_actions};
use crate::factory::orchestration::pending_wake;
use crate::factory::state::move_task;
use crate::factory::test_support::*;
use crate::model::{FactoryEventKind, FactoryTask};

fn walk(db: &Database, t: &FactoryTask, stages: &[TaskStage]) {
    for &stage in stages {
        move_task(db, &t.id, stage, None).unwrap();
    }
}

fn closure_notes(db: &Database, factory_id: &str) -> Vec<crate::model::FactoryEvent> {
    db.list_factory_events(factory_id)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.kind == FactoryEventKind::Note
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some(APPROVAL_ACTIONS_CLOSED)
        })
        .collect()
}

#[test]
fn leaving_awaiting_approval_closes_the_rounds_open_asks_with_a_note() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let other = add_task(&db, &f, "other");
    walk(&db, &t, &[TaskStage::InFlight, TaskStage::InReview]);
    // An ask while the task is not yet awaiting approval is not part of a
    // round, and a stage move that does not leave awaiting_approval closes
    // nothing.
    let early = add_owner_action(&db, &f.id, Some(&t.id), "early").unwrap();
    walk(&db, &t, &[TaskStage::AwaitingApproval]);
    let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
    let elsewhere = add_owner_action(&db, &f.id, Some(&other.id), "other").unwrap();
    let untagged = add_owner_action(&db, &f.id, None, "decide").unwrap();
    assert!(closure_notes(&db, &f.id).is_empty());

    walk(&db, &t, &[TaskStage::InFlight]);
    let open: Vec<i64> = list_open_owner_actions(&db, &f.id)
        .unwrap()
        .iter()
        .map(|e| e.id)
        .collect();
    assert!(!open.contains(&ask.id), "the round's ask is closed");
    for kept in [early.id, elsewhere.id, untagged.id] {
        assert!(open.contains(&kept), "{kept} stays open");
    }
    let notes = closure_notes(&db, &f.id);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].task_id.as_deref(), Some(t.id.as_str()));
    assert_eq!(
        notes[0].data.as_ref().unwrap()["action_ids"],
        serde_json::json!([ask.id])
    );
    let done = db
        .list_factory_events(&f.id)
        .unwrap()
        .into_iter()
        .find(|e| {
            e.kind == FactoryEventKind::OwnerActionDone
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("action_id"))
                    .and_then(|v| v.as_i64())
                    == Some(ask.id)
        })
        .unwrap();
    assert_eq!(done.data.unwrap()["reason"], LEFT_AWAITING_APPROVAL_REASON);

    // Back in awaiting_approval: a new round with nothing asked.
    walk(&db, &t, &[TaskStage::InReview, TaskStage::AwaitingApproval]);
    assert_eq!(
        task_approval(&db, &f.id, &t.id).unwrap(),
        TaskApproval::NotRequested
    );
    // Leaving again with nothing open writes no note.
    walk(&db, &t, &[TaskStage::InFlight]);
    assert_eq!(closure_notes(&db, &f.id).len(), 1);
}

#[test]
fn a_closure_never_approves_and_never_wakes_the_lead_as_the_owner() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    walk(
        &db,
        &t,
        &[
            TaskStage::InFlight,
            TaskStage::InReview,
            TaskStage::AwaitingApproval,
        ],
    );
    let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
    // The owner moves it to done without approving (an owner surface).
    walk(&db, &t, &[TaskStage::Done]);
    let wake = pending_wake(&db, &f.id).unwrap();
    let lines = wake.map(|b| b.items).unwrap_or_default();
    assert!(
        lines.iter().all(|i| i.role != "owner"),
        "no owner line for a closure: {lines:?}"
    );
    // The approval read does not count the closure as a completion.
    let round = round_states(&db, &f.id).unwrap().remove(&t.id).unwrap();
    assert_eq!(round.actions, vec![ask.id]);
    assert_eq!(round.last_completion, None);
    assert!(is_system_closure(Some(LEFT_AWAITING_APPROVAL_REASON)));
    assert!(is_system_closure(Some(CHANGES_REQUESTED_REASON)));
    assert!(!is_system_closure(None));
}
