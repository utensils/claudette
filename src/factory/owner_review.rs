//! The owner's answer to a task waiting on their approval (D32, D38),
//! besides approving it (completing its owner action): asking for changes
//! with a note. A change request closes the round's open approval actions
//! (completed with the reason [`CHANGES_REQUESTED_REASON`], so a stale one
//! can never be clicked "done" by accident) and then writes a `note` event
//! on the task tagged [`OWNER_CHANGES_REQUESTED`]. That retracts an earlier
//! approval of the round; a new owner action completed afterwards approves
//! again (`approval::RoundState::approval`).

use crate::db::Database;
use crate::model::{FactoryEvent, TaskStage};

use super::decided_by::{self, DecidedBy};
use super::outcome::ChangeRequestOutcome;
use super::{FactoryError, Result};

/// `data.event` of the note "Request changes" writes.
pub const OWNER_CHANGES_REQUESTED: &str = "owner_changes_requested";
/// `data.reason` (and body) of an approval action a change request closed.
pub const CHANGES_REQUESTED_REASON: &str = "changes requested";
/// `data.reason` (and body) of an approval action closed because its task
/// left `awaiting_approval` by a stage move.
pub const LEFT_AWAITING_APPROVAL_REASON: &str = "task left awaiting approval";
/// `data.reason` (and body) of a `budget_reached` action closed because the
/// owner raised or cleared the budget (D44).
pub const BUDGET_RAISED_REASON: &str = "budget raised or cleared";
/// `data.reason` (and body) of a review loop's ask closed because its
/// round no longer stands (the task was started over).
pub const REVIEW_LOOP_CLOSED_REASON: &str = "review loop round closed";
/// `data.event` of the system note recording that closure.
pub const APPROVAL_ACTIONS_CLOSED: &str = "approval_actions_closed";

/// Whether an `owner_action_done` with this `data.reason` was written by
/// Claudette to close a request, not by the owner: it never approves and
/// never wakes the lead.
pub fn is_system_closure(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some(
            CHANGES_REQUESTED_REASON
                | LEFT_AWAITING_APPROVAL_REASON
                | BUDGET_RAISED_REASON
                | REVIEW_LOOP_CLOSED_REASON
        )
    )
}

/// Longest change-request note, in characters (the UI enforces it too).
pub const CHANGE_NOTE_MAX_CHARS: usize = 2_000;

/// Record that the owner wants changes to `task_id` before approving it.
/// Refused unless the note has text and fits [`CHANGE_NOTE_MAX_CHARS`],
/// the task belongs to `factory_id`, and it is `awaiting_approval`
/// (`not_awaiting_approval` otherwise). Returns the note event; the same
/// note again while the round already ends in it writes nothing and
/// returns the standing note.
pub fn request_task_changes(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    note: &str,
) -> Result<FactoryEvent> {
    request_task_changes_by(db, factory_id, task_id, note, None)
}

/// [`request_task_changes`] for the remote caller `by`, recorded with it.
pub fn request_task_changes_by(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    note: &str,
    by: Option<&DecidedBy>,
) -> Result<FactoryEvent> {
    let note = note.trim();
    if note.is_empty() {
        return Err(FactoryError::Invalid("say what should change".into()));
    }
    if note.chars().count() > CHANGE_NOTE_MAX_CHARS {
        return Err(FactoryError::Invalid(format!(
            "the note is longer than {CHANGE_NOTE_MAX_CHARS} characters"
        )));
    }
    if db.get_factory(factory_id)?.is_none() {
        return Err(FactoryError::not_found("factory", factory_id));
    }
    let task = db
        .get_factory_task(task_id)?
        .filter(|t| t.factory_id == factory_id)
        .ok_or_else(|| FactoryError::not_found("task", task_id))?;
    let not_awaiting = |stage| FactoryError::NotAwaitingApproval {
        task_id: task_id.to_string(),
        stage,
    };
    if task.stage != TaskStage::AwaitingApproval {
        return Err(not_awaiting(task.stage));
    }
    // Which asks to close is read inside the write's transaction.
    match db.close_round_and_note(
        factory_id,
        task_id,
        CHANGES_REQUESTED_REASON,
        OWNER_CHANGES_REQUESTED,
        &format!("{} requested changes: {note}", decided_by::who(by)),
        &decided_by::with_author(
            serde_json::json!({ "event": OWNER_CHANGES_REQUESTED, "note": note }),
            by,
        ),
    )? {
        ChangeRequestOutcome::Written(note) | ChangeRequestOutcome::Existing(note) => Ok(note),
        ChangeRequestOutcome::WrongStage(stage) => match stage.and_then(|s| s.parse().ok()) {
            Some(stage) => Err(not_awaiting(stage)),
            None => Err(FactoryError::not_found("task", task_id)),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::approval::{TaskApproval, task_approval};
    use crate::factory::journal::{
        add_owner_action, complete_owner_action, list_open_owner_actions,
    };
    use crate::factory::orchestration::{advance_wake, format_wake_message, pending_wake};
    use crate::factory::state::move_task;
    use crate::factory::status::factory_status;
    use crate::factory::test_support::*;
    use crate::model::{Factory, FactoryEventKind, FactoryTask};

    /// Walk the task forward from wherever it is to awaiting approval.
    fn to_awaiting(db: &Database, t: &FactoryTask) {
        let order = [
            TaskStage::Backlog,
            TaskStage::InFlight,
            TaskStage::InReview,
            TaskStage::AwaitingApproval,
        ];
        let from = db.get_factory_task(&t.id).unwrap().unwrap().stage;
        let start = order.iter().position(|s| *s == from).unwrap();
        for &stage in &order[start + 1..] {
            move_task(db, &t.id, stage, None).unwrap();
        }
    }

    fn state(db: &Database, f: &Factory, t: &FactoryTask) -> TaskApproval {
        task_approval(db, &f.id, &t.id).unwrap()
    }

    #[test]
    fn a_change_request_closes_the_open_ask_and_records_the_full_note() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let err = request_task_changes(&db, &f.id, &t.id, "fix it").unwrap_err();
        assert_eq!(err.code(), "not_awaiting_approval", "{err}");
        to_awaiting(&db, &t);
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
        let unrelated = add_owner_action(&db, &f.id, None, "decide").unwrap();

        assert!(matches!(
            request_task_changes(&db, &f.id, &t.id, "  "),
            Err(FactoryError::Invalid(_))
        ));
        let long = "x".repeat(CHANGE_NOTE_MAX_CHARS + 1);
        assert!(matches!(
            request_task_changes(&db, &f.id, &t.id, &long),
            Err(FactoryError::Invalid(_))
        ));
        assert!(matches!(
            request_task_changes(&db, &other.id, &t.id, "x"),
            Err(FactoryError::NotFound { .. })
        ));
        assert_eq!(
            list_open_owner_actions(&db, &f.id).unwrap().len(),
            2,
            "refusals write nothing"
        );

        let full = format!("tests are missing\n{}", "y".repeat(500));
        let e = request_task_changes(&db, &f.id, &t.id, &format!(" {full} \n")).unwrap();
        assert_eq!(
            (e.kind, e.task_id.as_deref()),
            (FactoryEventKind::Note, Some(t.id.as_str()))
        );
        let data = e.data.unwrap();
        assert_eq!(data["event"], OWNER_CHANGES_REQUESTED);
        assert_eq!(data["note"], full.as_str());
        // The round's ask is closed; an action on no task is untouched.
        let open: Vec<i64> = list_open_owner_actions(&db, &f.id)
            .unwrap()
            .iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(open, vec![unrelated.id]);
        assert_eq!(
            complete_owner_action(&db, &f.id, ask.id, "late click")
                .unwrap_err()
                .code(),
            "owner_action_already_done",
            "a stale ask cannot approve by accident"
        );
        assert!(matches!(
            state(&db, &f, &t),
            TaskApproval::ChangesRequested { .. }
        ));
        let snap = factory_status(&db, &f.id).unwrap();
        let summary = snap
            .stages
            .iter()
            .flat_map(|c| &c.tasks)
            .find(|x| x.id == t.id)
            .unwrap();
        assert_eq!(
            summary.changes_requested.as_deref(),
            Some(full.as_str()),
            "the full note"
        );
        assert_eq!(summary.pending_approval_action_id, None);
    }

    #[test]
    fn approval_sequences_follow_d38() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        to_awaiting(&db, &t);

        // Approve.
        let a1 = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&db, &f.id, a1.id, "").unwrap();
        assert_eq!(state(&db, &f, &t), TaskApproval::Approved);
        // Approve, then request changes: retracted.
        request_task_changes(&db, &f.id, &t.id, "on second thought").unwrap();
        assert!(matches!(
            state(&db, &f, &t),
            TaskApproval::ChangesRequested { .. }
        ));
        // Request, then a new action completed: approved again.
        let a2 = add_owner_action(&db, &f.id, Some(&t.id), "approve again").unwrap();
        assert_eq!(state(&db, &f, &t), TaskApproval::Pending(vec![a2.id]));
        complete_owner_action(&db, &f.id, a2.id, "").unwrap();
        assert_eq!(state(&db, &f, &t), TaskApproval::Approved);

        // Request with nothing asked yet: changes requested, not approved.
        let u = add_task(&db, &f, "u");
        to_awaiting(&db, &u);
        request_task_changes(&db, &f.id, &u.id, "not yet").unwrap();
        assert!(matches!(
            state(&db, &f, &u),
            TaskApproval::ChangesRequested { .. }
        ));
        // A request belongs to its round: back to work and returned, it is gone.
        move_task(&db, &u.id, TaskStage::InFlight, None).unwrap();
        assert_eq!(
            request_task_changes(&db, &f.id, &u.id, "x")
                .unwrap_err()
                .code(),
            "not_awaiting_approval"
        );
        to_awaiting(&db, &u);
        assert_eq!(state(&db, &f, &u), TaskApproval::NotRequested);
    }

    fn lines(db: &Database, f: &Factory) -> Vec<String> {
        let batch = pending_wake(db, &f.id).unwrap().unwrap();
        let message = format_wake_message(&batch);
        assert!(advance_wake(db, &batch).unwrap());
        message
            .lines()
            .filter(|l| l.starts_with("- Owner"))
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_lead_is_told_approved_only_for_an_approval_of_the_current_round() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "Add login\nsecond line");
        to_awaiting(&db, &t);
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve login").unwrap();
        let untagged = add_owner_action(&db, &f.id, None, "something else").unwrap();
        assert_eq!(
            pending_wake(&db, &f.id).unwrap(),
            None,
            "opening actions wakes nobody"
        );

        // Reviewer's sequence: request changes, the lead moves the task back,
        // the owner then completes an action from the old round.
        let stale = add_owner_action(&db, &f.id, Some(&t.id), "also approve").unwrap();
        request_task_changes(&db, &f.id, &t.id, "add   tests\nplease").unwrap();
        complete_owner_action(&db, &f.id, untagged.id, "ok").unwrap();
        assert_eq!(
            lines(&db, &f),
            vec!["- Owner requested changes on Add login second line: add tests please"],
            "closing the ask and the untagged action stay silent"
        );
        move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
        let round1 = add_owner_action(&db, &f.id, Some(&t.id), "old-round question").unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
        complete_owner_action(&db, &f.id, round1.id, "done").unwrap();
        assert_eq!(
            lines(&db, &f),
            vec![format!(
                "- Owner completed action {} on Add login second line: done",
                round1.id
            )],
            "an action from before this round is not an approval"
        );
        assert!(ask.id < stale.id);

        // A real approval of the current round.
        let ask2 = add_owner_action(&db, &f.id, Some(&t.id), "approve login").unwrap();
        complete_owner_action(&db, &f.id, ask2.id, "ship it").unwrap();
        assert_eq!(
            lines(&db, &f),
            vec!["- Owner approved Add login second line: ship it"]
        );
    }

    #[test]
    fn a_change_request_closes_every_open_ask_and_a_repeat_writes_nothing() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "Two asks");
        to_awaiting(&db, &t);
        add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        add_owner_action(&db, &f.id, Some(&t.id), "and this").unwrap();
        let first = request_task_changes(&db, &f.id, &t.id, "add tests").unwrap();
        assert!(
            list_open_owner_actions(&db, &f.id)
                .unwrap()
                .iter()
                .all(|a| a.task_id.as_deref() != Some(t.id.as_str())),
            "both asks closed"
        );
        assert!(matches!(
            state(&db, &f, &t),
            TaskApproval::ChangesRequested { .. }
        ));

        // A double click: one note, one wake line.
        let events = db.list_factory_events(&f.id).unwrap().len();
        let second = request_task_changes(&db, &f.id, &t.id, "add tests").unwrap();
        assert_eq!(second.id, first.id, "the standing request is returned");
        assert_eq!(
            db.list_factory_events(&f.id).unwrap().len(),
            events,
            "nothing written"
        );
        assert_eq!(
            lines(&db, &f),
            vec!["- Owner requested changes on Two asks: add tests"]
        );
    }

    #[test]
    fn a_closure_by_a_change_request_never_approves_on_its_own() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        to_awaiting(&db, &t);
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        // The closure alone, as if its note were missing or came first.
        db.insert_factory_event(
            &f.id,
            Some(&t.id),
            None,
            FactoryEventKind::OwnerActionDone,
            CHANGES_REQUESTED_REASON,
            Some(&serde_json::json!({ "action_id": ask.id, "reason": CHANGES_REQUESTED_REASON })),
        )
        .unwrap();
        assert_eq!(state(&db, &f, &t), TaskApproval::NotRequested);
    }

    #[test]
    fn a_change_request_after_a_long_log_still_counts() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let other = add_task(&db, &f, "other");
        to_awaiting(&db, &t);
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&db, &f.id, ask.id, "").unwrap();
        // More task-linked owner events than a page, all of the kinds the
        // approval read keeps.
        for i in 0..600 {
            add_owner_action(&db, &f.id, Some(&other.id), &format!("q{i}")).unwrap();
        }
        assert_eq!(
            state(&db, &f, &t),
            TaskApproval::Approved,
            "an old approval"
        );
        request_task_changes(&db, &f.id, &t.id, "late").unwrap();
        assert!(
            matches!(state(&db, &f, &t), TaskApproval::ChangesRequested { .. }),
            "a recent request"
        );
    }

    #[test]
    fn approved_needs_a_standing_approval_of_the_current_round_in_awaiting_approval() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "T");
        to_awaiting(&db, &t);
        assert_eq!(pending_wake(&db, &f.id).unwrap(), None);

        // Approved, then changes requested before the lead reads its wake.
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&db, &f.id, ask.id, "").unwrap();
        request_task_changes(&db, &f.id, &t.id, "wait").unwrap();
        assert_eq!(
            lines(&db, &f),
            vec![
                format!("- Owner completed action {} on T", ask.id),
                "- Owner requested changes on T: wait".to_string(),
            ]
        );

        // Two open, one completed: not approved yet.
        let a = add_owner_action(&db, &f.id, Some(&t.id), "a").unwrap();
        add_owner_action(&db, &f.id, Some(&t.id), "b").unwrap();
        complete_owner_action(&db, &f.id, a.id, "").unwrap();
        assert_eq!(
            lines(&db, &f),
            vec![format!("- Owner completed action {} on T", a.id)]
        );

        // Stage: the lead moved the task back. Since T14a 8(a) that move
        // closes the open ask (no wake line), so the owner can no longer
        // complete it.
        let u = add_task(&db, &f, "U");
        to_awaiting(&db, &u);
        let ask_u = add_owner_action(&db, &f.id, Some(&u.id), "approve").unwrap();
        move_task(&db, &u.id, TaskStage::InFlight, None).unwrap();
        assert!(matches!(
            complete_owner_action(&db, &f.id, ask_u.id, ""),
            Err(FactoryError::OwnerActionAlreadyDone { .. })
        ));
        assert_eq!(lines(&db, &f), Vec::<String>::new());

        // Round membership: round 2 stands approved; the round-1 leftover
        // was closed by the move back and cannot be completed.
        let v = add_task(&db, &f, "V");
        to_awaiting(&db, &v);
        let old = add_owner_action(&db, &f.id, Some(&v.id), "round 1").unwrap();
        move_task(&db, &v.id, TaskStage::InFlight, None).unwrap();
        to_awaiting(&db, &v);
        let new = add_owner_action(&db, &f.id, Some(&v.id), "round 2").unwrap();
        complete_owner_action(&db, &f.id, new.id, "").unwrap();
        assert!(matches!(
            complete_owner_action(&db, &f.id, old.id, ""),
            Err(FactoryError::OwnerActionAlreadyDone { .. })
        ));
        assert_eq!(lines(&db, &f), vec!["- Owner approved V".to_string()]);
    }
}

#[cfg(test)]
mod leave_tests;
