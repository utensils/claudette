//! D32: an agent may not finish a task without the owner. The agent tool
//! path moves a task to `done` only when the owner has completed at least
//! one owner action linked to that task and none linked to it is still
//! open. The CLI and the UI are the owner's own surfaces and do not ask.

use crate::db::Database;
use crate::model::{FactoryEventKind, TaskStage};

use super::Result;

/// Events read per page.
const PAGE: u32 = 500;

/// The code an agent gets when it moves a task to `done` without approval.
pub const APPROVAL_REQUIRED: &str = "approval_required";

/// Where the owner's approval of a task stands, for its current round in
/// `awaiting_approval`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskApproval {
    /// At least one owner action linked to the task since it last entered
    /// `awaiting_approval`, all of them completed.
    Approved,
    /// These owner actions (event ids) of the current round are still open.
    Pending(Vec<i64>),
    /// No owner action linked to the task since it last entered
    /// `awaiting_approval` (or it never did).
    NotRequested,
}

/// The owner's approval of `task_id`. Only owner actions linked to the task
/// and created after its latest move into `awaiting_approval` count, so an
/// approval never outlives the round it approved: a task moved back and
/// brought to `awaiting_approval` again needs a new one, and an action
/// opened before the move does not pre-approve it. An action with no task,
/// or linked to another task, never counts.
pub fn task_approval(db: &Database, factory_id: &str, task_id: &str) -> Result<TaskApproval> {
    // Owner actions of the current round, in order; `None` until the task
    // first enters `awaiting_approval`.
    let mut round: Option<Vec<i64>> = None;
    let mut done = std::collections::HashSet::new();
    // Every page from the first: an old open action must never fall off.
    // (Without `after_id` the page call returns the newest events.)
    let mut after = Some(0);
    loop {
        let page = db.list_factory_events_page(factory_id, after, PAGE)?;
        for e in &page {
            let this_task = e.task_id.as_deref() == Some(task_id);
            match e.kind {
                FactoryEventKind::StageChanged
                    if this_task
                        && e.data
                            .as_ref()
                            .and_then(|d| d.get("to"))
                            .and_then(|v| v.as_str())
                            == Some(TaskStage::AwaitingApproval.as_str()) =>
                {
                    round = Some(Vec::new());
                }
                FactoryEventKind::OwnerAction if this_task => {
                    if let Some(round) = round.as_mut() {
                        round.push(e.id);
                    }
                }
                FactoryEventKind::OwnerActionDone => {
                    if let Some(id) = e
                        .data
                        .as_ref()
                        .and_then(|d| d.get("action_id"))
                        .and_then(serde_json::Value::as_i64)
                    {
                        done.insert(id);
                    }
                }
                _ => {}
            }
        }
        match page.last() {
            Some(last) if page.len() as u32 == PAGE => after = Some(last.id),
            _ => break,
        }
    }
    let round = round.unwrap_or_default();
    let open: Vec<i64> = round
        .iter()
        .copied()
        .filter(|id| !done.contains(id))
        .collect();
    Ok(if round.is_empty() {
        TaskApproval::NotRequested
    } else if open.is_empty() {
        TaskApproval::Approved
    } else {
        TaskApproval::Pending(open)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::journal::{add_owner_action, complete_owner_action, record_lesson};
    use crate::factory::state::move_task;
    use crate::factory::test_support::{add_task, db_with_factory};
    use crate::model::{Factory, FactoryTask};

    fn to_awaiting(db: &Database, t: &FactoryTask) {
        for stage in [
            TaskStage::InFlight,
            TaskStage::InReview,
            TaskStage::AwaitingApproval,
        ] {
            move_task(db, &t.id, stage, None).unwrap();
        }
    }

    fn approval(db: &Database, f: &Factory, t: &FactoryTask) -> TaskApproval {
        task_approval(db, &f.id, &t.id).unwrap()
    }

    #[test]
    fn approval_needs_a_completed_action_on_the_task_and_none_open() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let other = add_task(&db, &f, "other");
        to_awaiting(&db, &t);
        assert_eq!(approval(&db, &f, &t), TaskApproval::NotRequested);

        // Completed actions elsewhere do not count.
        let elsewhere = add_owner_action(&db, &f.id, Some(&other.id), "approve other").unwrap();
        complete_owner_action(&db, &f.id, elsewhere.id, "ok").unwrap();
        let untagged = add_owner_action(&db, &f.id, None, "approve something").unwrap();
        complete_owner_action(&db, &f.id, untagged.id, "ok").unwrap();
        record_lesson(&db, &f.id, Some(&t.id), "not an approval").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::NotRequested);

        let first = add_owner_action(&db, &f.id, Some(&t.id), "approve t").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Pending(vec![first.id]));
        complete_owner_action(&db, &f.id, first.id, "approved").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);

        // A newer open request on the task holds it again.
        let second = add_owner_action(&db, &f.id, Some(&t.id), "one more thing").unwrap();
        assert_eq!(
            approval(&db, &f, &t),
            TaskApproval::Pending(vec![second.id])
        );
        complete_owner_action(&db, &f.id, second.id, "done").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);
    }

    #[test]
    fn an_approval_does_not_outlive_its_round() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        // Asked and completed while the task was still in the backlog.
        let early = add_owner_action(&db, &f.id, Some(&t.id), "approve early").unwrap();
        complete_owner_action(&db, &f.id, early.id, "ok").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::NotRequested);
        to_awaiting(&db, &t);
        assert_eq!(approval(&db, &f, &t), TaskApproval::NotRequested);

        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&db, &f.id, ask.id, "ok").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);

        // Changes requested: back to work and up for approval again.
        move_task(&db, &t.id, TaskStage::InFlight, None).unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::NotRequested);
        let again = add_owner_action(&db, &f.id, Some(&t.id), "approve again").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Pending(vec![again.id]));
        complete_owner_action(&db, &f.id, again.id, "ok").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);
    }

    #[test]
    fn an_open_action_beyond_the_first_page_still_holds_the_task() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        to_awaiting(&db, &t);
        let approved = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&db, &f.id, approved.id, "ok").unwrap();
        for i in 0..PAGE {
            record_lesson(&db, &f.id, None, &format!("l{i}")).unwrap();
        }
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);
        let late = add_owner_action(&db, &f.id, Some(&t.id), "late").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Pending(vec![late.id]));
    }
}
