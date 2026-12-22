//! D32 and D38: an agent may not finish a task without the owner. The
//! agent tool path moves a task to `done` only when the owner approved the
//! task's current round in `awaiting_approval`: at least one owner action
//! linked to the task was completed, none is open, and the owner has not
//! asked for changes since the last completion. The CLI and the UI are the
//! owner's own surfaces and do not ask.
//!
//! With `auto_approve_tasks` the owner's standing approval stands in for
//! the click, for a round the state machine saw pass review and marked
//! with its `auto_approved` note ([`round_auto_approved`]).

use std::collections::HashMap;

use crate::db::Database;
use crate::model::{Factory, FactoryEvent, FactoryEventKind, TaskStage};

use super::Result;
use super::owner_review::OWNER_CHANGES_REQUESTED;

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

impl TaskApproval {
    /// What an agent is told when it moves `task_id` to `done` in this
    /// state; `None` when the round is approved.
    pub fn refusal(&self, task_id: &str) -> Option<String> {
        match self {
            Self::Approved => None,
            Self::Pending(open) => {
                let ids: Vec<String> = open.iter().map(i64::to_string).collect();
                Some(format!(
                    "task {task_id} waits on the owner: owner action {} is still open. End your \
                     turn; move the task to done after the owner completes it",
                    ids.join(", ")
                ))
            }
            Self::ChangesRequested { .. } => Some(format!(
                "the owner requested changes on task {task_id} (the note is in factory_status): \
                 move the task back to in_flight, address the note, and ask for approval again"
            )),
            Self::NotRequested => Some(format!(
                "only the owner can approve task {task_id}: with the task in awaiting_approval, \
                 add an owner action with owner_action_add and task_id {task_id}, end your turn, \
                 and move the task to done after the owner completes it"
            )),
        }
    }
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

/// The note keys [`rounds_from_events`] needs among the timeline events.
pub(crate) const ROUND_NOTE_KEYS: &[&str] = &[OWNER_CHANGES_REQUESTED];

/// The current round of every task of `factory_id` that ever entered
/// `awaiting_approval`, in one pass over the factory's kind-filtered events
/// (unlimited, so an old open action never falls off); see
/// [`rounds_from_events`].
pub fn round_states(db: &Database, factory_id: &str) -> Result<HashMap<String, RoundState>> {
    Ok(rounds_from_events(&db.list_factory_timeline_events(
        factory_id,
        ROUND_NOTE_KEYS,
    )?))
}

/// The rounds in `events`: one factory's stage changes, owner actions,
/// their completions and change-request notes, oldest first. The one
/// definition of an approval round, shared by the reads and by the
/// agent's move to `done`, which evaluates it inside its write transaction.
/// Only owner actions and change requests linked to the task and created
/// after its latest move into `awaiting_approval` count, so an approval
/// never outlives the round it approved. An action with no task, or linked
/// to another task, never counts.
pub(crate) fn rounds_from_events(events: &[FactoryEvent]) -> HashMap<String, RoundState> {
    let mut rounds: HashMap<String, RoundState> = HashMap::new();
    // action id -> (its `owner_action_done` event id, whether that
    // completion approves: one written by a change request does not).
    let mut done: HashMap<i64, (i64, bool)> = HashMap::new();
    for e in events {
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
                    let closed_by_claudette = super::owner_review::is_system_closure(
                        data.and_then(|d| d.get("reason")).and_then(|v| v.as_str()),
                    );
                    done.insert(id, (e.id, !closed_by_claudette));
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
    rounds
}

/// `task_id`'s approval among `events`; see [`rounds_from_events`].
pub(crate) fn approval_from_events(events: &[FactoryEvent], task_id: &str) -> TaskApproval {
    rounds_from_events(events)
        .remove(task_id)
        .map_or(TaskApproval::NotRequested, |r| r.approval())
}

/// The owner's approval of `task_id`'s current round; see [`round_states`].
pub fn task_approval(db: &Database, factory_id: &str, task_id: &str) -> Result<TaskApproval> {
    Ok(round_states(db, factory_id)?
        .remove(task_id)
        .map_or(TaskApproval::NotRequested, |r| r.approval()))
}

/// Whether the state machine auto-approved `task_id`'s current round under
/// `auto_approve_tasks`: the permission is on and its `auto_approved` note
/// was written since the task last entered `awaiting_approval`. The
/// permission alone approves nothing, because an agent can move a task to
/// `awaiting_approval` itself, with no review.
pub fn round_auto_approved(db: &Database, factory: &Factory, task_id: &str) -> Result<bool> {
    Ok(factory.permissions.auto_approve_tasks
        && db.factory_task_round_has_note(
            &factory.id,
            task_id,
            super::state_machine::AUTO_APPROVED,
        )?)
}

/// Whether an agent may move a task to `done`: the owner approved its
/// current round, or the state machine auto-approved it
/// ([`round_auto_approved`]) and the owner has neither an open action nor
/// a change request on it. The one rule for the tool's early check and the
/// move's own transaction.
pub(crate) fn agent_may_finish(approval: &TaskApproval, round_auto_approved: bool) -> bool {
    match approval {
        TaskApproval::Approved => true,
        TaskApproval::NotRequested => round_auto_approved,
        TaskApproval::Pending(_) | TaskApproval::ChangesRequested { .. } => false,
    }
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

    // ----- the agent's move to done (D32), checked inside the move -----

    use crate::factory::FactoryError;
    use crate::factory::owner_review::request_task_changes;
    use crate::factory::state::move_task_for_agent;
    use crate::factory::test_support::{file_db_with_factory, open};

    fn stage(db: &Database, t: &FactoryTask) -> TaskStage {
        db.get_factory_task(&t.id).unwrap().unwrap().stage
    }

    /// The agent's move and its refusal, as `(code, approval)`.
    fn agent_done(db: &Database, t: &FactoryTask) -> std::result::Result<(), TaskApproval> {
        match move_task_for_agent(db, &t.id, TaskStage::Done, None) {
            Ok(_) => Ok(()),
            Err(e @ FactoryError::ApprovalRequired { .. }) => {
                assert_eq!(e.code(), APPROVAL_REQUIRED);
                let FactoryError::ApprovalRequired { approval, .. } = e else {
                    unreachable!()
                };
                Err(approval)
            }
            Err(other) => panic!("unexpected {other}"),
        }
    }

    #[test]
    fn an_agent_finishes_a_task_only_while_its_round_stands_approved() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        to_awaiting(&db, &t);
        let events = |db: &Database| db.list_factory_events(&f.id).unwrap().len();

        let before = events(&db);
        assert_eq!(agent_done(&db, &t), Err(TaskApproval::NotRequested));
        let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
        assert_eq!(
            agent_done(&db, &t),
            Err(TaskApproval::Pending(vec![ask.id]))
        );
        assert_eq!(stage(&db, &t), TaskStage::AwaitingApproval);
        assert_eq!(events(&db), before + 1, "a refusal writes nothing");

        // Approved, then withdrawn: the move reads the round as it is now.
        complete_owner_action(&db, &f.id, ask.id, "ok").unwrap();
        assert_eq!(approval(&db, &f, &t), TaskApproval::Approved);
        let cr = request_task_changes(&db, &f.id, &t.id, "add tests").unwrap();
        assert_eq!(
            agent_done(&db, &t),
            Err(TaskApproval::ChangesRequested { event_id: cr.id })
        );
        assert_eq!(stage(&db, &t), TaskStage::AwaitingApproval);

        // Approved again: done. Other agent moves are never gated.
        let again = add_owner_action(&db, &f.id, Some(&t.id), "approve again").unwrap();
        complete_owner_action(&db, &f.id, again.id, "ok").unwrap();
        assert_eq!(agent_done(&db, &t), Ok(()));
        assert_eq!(stage(&db, &t), TaskStage::Done);
        let other = add_task(&db, &f, "other");
        move_task_for_agent(&db, &other.id, TaskStage::InFlight, None).unwrap();

        // The owner's own move asks nobody (D32).
        let owners = add_task(&db, &f, "owners");
        to_awaiting(&db, &owners);
        move_task(&db, &owners.id, TaskStage::Done, None).unwrap();
    }

    /// Two connections, one after the other: the agent's connection read
    /// the round as approved (what `authorize` does), the owner's change
    /// request then committed, and only then did the move run. The move
    /// must not rely on the earlier read.
    #[test]
    fn a_change_request_committed_after_authorization_stops_the_move() {
        let (_dir, path, f) = file_db_with_factory();
        let (agent, owner) = (open(&path), open(&path));
        let t = add_task(&agent, &f, "t");
        to_awaiting(&agent, &t);
        let ask = add_owner_action(&agent, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&owner, &f.id, ask.id, "ok").unwrap();
        // What `authorize` reads on the agent's connection.
        assert_eq!(approval(&agent, &f, &t), TaskApproval::Approved);

        let cr = request_task_changes(&owner, &f.id, &t.id, "not yet").unwrap();
        assert_eq!(
            agent_done(&agent, &t),
            Err(TaskApproval::ChangesRequested { event_id: cr.id })
        );
        assert_eq!(stage(&owner, &t), TaskStage::AwaitingApproval);
    }

    /// The race itself, made deterministic: the owner's change request is
    /// written but not yet committed when the agent's move starts. The move
    /// has to wait for the owner's transaction and read the round after
    /// it; an approval read taken before the move's own transaction would
    /// still say "approved" and finish the task.
    #[test]
    fn a_move_started_during_an_uncommitted_change_request_reads_the_round_after_it() {
        let (_dir, path, f) = file_db_with_factory();
        let owner = open(&path);
        let t = add_task(&owner, &f, "t");
        to_awaiting(&owner, &t);
        let ask = add_owner_action(&owner, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&owner, &f.id, ask.id, "ok").unwrap();
        assert_eq!(approval(&owner, &f, &t), TaskApproval::Approved);

        // The owner's "Request changes", held open: the round is approved
        // with nothing open, so the request is its note alone.
        owner.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        owner
            .insert_factory_note_in_open_tx(
                &f.id,
                Some(&t.id),
                "",
                OWNER_CHANGES_REQUESTED,
                "Owner requested changes: not yet",
                &serde_json::json!({ "note": "not yet" }),
            )
            .unwrap();

        let (started, wait) = std::sync::mpsc::channel();
        let mover = {
            let (path, fid, tid) = (path.clone(), f.id.clone(), t.id.clone());
            std::thread::spawn(move || {
                let agent = open(&path);
                // Other connections still see the round as approved.
                let seen = task_approval(&agent, &fid, &tid).unwrap();
                started.send(seen).unwrap();
                move_task_for_agent(&agent, &tid, TaskStage::Done, None).map(|_| ())
            })
        };
        assert_eq!(wait.recv().unwrap(), TaskApproval::Approved);
        // Let the move reach its transaction and block on the write lock.
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!mover.is_finished(), "the move waits for the owner");
        owner.conn().execute_batch("COMMIT").unwrap();

        let err = mover.join().unwrap().unwrap_err();
        assert!(
            matches!(
                &err,
                FactoryError::ApprovalRequired {
                    approval: TaskApproval::ChangesRequested { .. },
                    ..
                }
            ),
            "{err}"
        );
        assert_eq!(stage(&owner, &t), TaskStage::AwaitingApproval);
    }

    /// Run together, exactly one of the agent's move to done and the
    /// owner's change request takes effect.
    #[test]
    fn a_racing_change_request_and_agent_done_never_both_succeed() {
        for _ in 0..8 {
            let (_dir, path, f) = file_db_with_factory();
            let db = open(&path);
            let t = add_task(&db, &f, "t");
            to_awaiting(&db, &t);
            let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
            complete_owner_action(&db, &f.id, ask.id, "ok").unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let mover = {
                let (path, tid, barrier) = (path.clone(), t.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    move_task_for_agent(&db, &tid, TaskStage::Done, None).map(|_| ())
                })
            };
            let asker = {
                let (path, fid, tid) = (path.clone(), f.id.clone(), t.id.clone());
                std::thread::spawn(move || {
                    let db = open(&path);
                    barrier.wait();
                    request_task_changes(&db, &fid, &tid, "not yet").map(|_| ())
                })
            };
            let (moved, asked) = (mover.join().unwrap(), asker.join().unwrap());
            match (&moved, &asked) {
                (Ok(()), Err(e)) => {
                    assert_eq!(e.code(), "not_awaiting_approval", "{e}");
                    assert_eq!(stage(&db, &t), TaskStage::Done);
                }
                (Err(e), Ok(())) => {
                    assert_eq!(e.code(), APPROVAL_REQUIRED, "{e}");
                    assert_eq!(stage(&db, &t), TaskStage::AwaitingApproval);
                }
                other => panic!("exactly one must succeed: {other:?}"),
            }
        }
    }

    /// While another writer holds the database the move fails closed (a
    /// `db` error after the retries, nothing written); once that writer's
    /// change request is in, the move is refused for the right reason.
    #[test]
    fn a_busy_database_never_lets_the_agent_move_commit_done() {
        let (_dir, path, f) = file_db_with_factory();
        let (agent, owner) = (open(&path), open(&path));
        let t = add_task(&agent, &f, "t");
        to_awaiting(&agent, &t);
        let ask = add_owner_action(&agent, &f.id, Some(&t.id), "approve").unwrap();
        complete_owner_action(&agent, &f.id, ask.id, "ok").unwrap();
        agent.set_busy_timeout_for_test(std::time::Duration::from_millis(20));

        owner.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        let err = move_task_for_agent(&agent, &t.id, TaskStage::Done, None).unwrap_err();
        assert_eq!(err.code(), "db", "{err}");
        owner.conn().execute_batch("ROLLBACK").unwrap();
        assert_eq!(stage(&owner, &t), TaskStage::AwaitingApproval);

        request_task_changes(&owner, &f.id, &t.id, "not yet").unwrap();
        assert!(matches!(
            agent_done(&agent, &t),
            Err(TaskApproval::ChangesRequested { .. })
        ));
        assert_eq!(stage(&owner, &t), TaskStage::AwaitingApproval);
    }
}
