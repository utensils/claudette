//! D32 and D38: an agent may not finish a task without the owner. The
//! agent tool path moves a task to `done` only when the owner approved the
//! task's current round in `awaiting_approval`: at least one owner action
//! linked to the task was completed, none is open, and the owner has not
//! asked for changes since the last completion. The CLI and the UI are the
//! owner's own surfaces and do not ask.

use std::collections::HashMap;

use crate::db::Database;
use crate::model::{FactoryEventKind, TaskStage};

use super::Result;
use super::owner_review::{CHANGES_REQUESTED_REASON, OWNER_CHANGES_REQUESTED};

/// The old page size of the event read; the tests still write more events
/// than one page to show nothing falls off.
#[cfg(test)]
const PAGE: u32 = 500;

/// The code an agent gets when it moves a task to `done` without approval.
pub const APPROVAL_REQUIRED: &str = "approval_required";

/// Where the owner's approval of a task stands, for its current round in
/// `awaiting_approval`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskApproval {
    /// At least one owner action of the round completed, none open, and no
    /// change request after the last completion.
    Approved,
    /// These owner actions (event ids) of the current round are still open.
    Pending(Vec<i64>),
    /// The owner asked for changes (this note event) after the round's
    /// last completion, and nothing is open (D38).
    ChangesRequested { event_id: i64 },
    /// No owner action linked to the task since it last entered
    /// `awaiting_approval` (or it never did).
    NotRequested,
}

/// A task's current round in `awaiting_approval`, from one pass over the
/// event log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoundState {
    /// Owner actions linked to the task since its latest move into
    /// `awaiting_approval`, oldest first.
    pub actions: Vec<i64>,
    /// Those still open, oldest first.
    pub open: Vec<i64>,
    /// The round's newest change request: its event id and full note.
    pub change_request: Option<(i64, String)>,
    /// The newest approving `owner_action_done` event id among the round's
    /// actions; a completion written by a change request never counts.
    pub last_completion: Option<i64>,
}

impl RoundState {
    pub fn approval(&self) -> TaskApproval {
        if !self.open.is_empty() {
            return TaskApproval::Pending(self.open.clone());
        }
        match (self.last_completion, &self.change_request) {
            (Some(done), Some((cr, _))) if *cr > done => {
                TaskApproval::ChangesRequested { event_id: *cr }
            }
            (Some(_), _) => TaskApproval::Approved,
            (None, Some((cr, _))) => TaskApproval::ChangesRequested { event_id: *cr },
            (None, None) => TaskApproval::NotRequested,
        }
    }
}

/// The current round of every task of `factory_id` that ever entered
/// `awaiting_approval`, in one pass over the factory's kind-filtered events
/// (unlimited, so an old open action never falls off). Only owner actions and change requests
/// linked to the task and created after its latest move into
/// `awaiting_approval` count, so an approval never outlives the round it
/// approved. An action with no task, or linked to another task, never
/// counts.
pub fn round_states(db: &Database, factory_id: &str) -> Result<HashMap<String, RoundState>> {
    let mut rounds: HashMap<String, RoundState> = HashMap::new();
    // action id -> (its `owner_action_done` event id, whether that
    // completion approves: one written by a change request does not).
    let mut done: HashMap<i64, (i64, bool)> = HashMap::new();
    // One kind-filtered, unlimited read: stage changes, owner actions and
    // their completions, and change-request notes.
    for e in &db.list_factory_timeline_events(factory_id, &[OWNER_CHANGES_REQUESTED])? {
        let task = e.task_id.as_deref();
        let data = e.data.as_ref();
        match e.kind {
            FactoryEventKind::StageChanged
                if data.and_then(|d| d.get("to")).and_then(|v| v.as_str())
                    == Some(TaskStage::AwaitingApproval.as_str()) =>
            {
                if let Some(task) = task {
                    rounds.insert(task.to_string(), RoundState::default());
                }
            }
            FactoryEventKind::OwnerAction => {
                if let Some(round) = task.and_then(|t| rounds.get_mut(t)) {
                    round.actions.push(e.id);
                }
            }
            FactoryEventKind::OwnerActionDone => {
                if let Some(id) = data
                    .and_then(|d| d.get("action_id"))
                    .and_then(serde_json::Value::as_i64)
                {
                    let closed_by_request =
                        data.and_then(|d| d.get("reason")).and_then(|v| v.as_str())
                            == Some(CHANGES_REQUESTED_REASON);
                    done.insert(id, (e.id, !closed_by_request));
                }
            }
            FactoryEventKind::Note => {
                if let Some(round) = task.and_then(|t| rounds.get_mut(t)) {
                    let note = data
                        .and_then(|d| d.get("note"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(&e.body);
                    round.change_request = Some((e.id, note.to_string()));
                }
            }
            _ => {}
        }
    }
    for round in rounds.values_mut() {
        round.open = round
            .actions
            .iter()
            .copied()
            .filter(|id| !done.contains_key(id))
            .collect();
        round.last_completion = round
            .actions
            .iter()
            .filter_map(|id| done.get(id))
            .filter(|(_, approving)| *approving)
            .map(|(done_id, _)| *done_id)
            .max();
    }
    Ok(rounds)
}

/// The owner's approval of `task_id`'s current round; see [`round_states`].
pub fn task_approval(db: &Database, factory_id: &str, task_id: &str) -> Result<TaskApproval> {
    Ok(round_states(db, factory_id)?
        .remove(task_id)
        .map_or(TaskApproval::NotRequested, |r| r.approval()))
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
