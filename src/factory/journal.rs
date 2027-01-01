//! The lead's journal in `factory_events`: numbered decisions, owner
//! actions (opened and completed exactly once) and lessons.

use crate::db::Database;
use crate::model::{FactoryEvent, FactoryEventKind};

use super::decided_by::DecidedBy;
use super::outcome::OwnerActionOutcome;

use super::{FactoryError, Result};

fn append(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
    kind: FactoryEventKind,
    body: &str,
) -> Result<FactoryEvent> {
    let body = body.trim();
    if body.is_empty() {
        return Err(FactoryError::Invalid(format!("{kind} text is empty")));
    }
    if db.get_factory(factory_id)?.is_none() {
        return Err(FactoryError::not_found("factory", factory_id));
    }
    if let Some(task_id) = task_id
        && db
            .get_factory_task(task_id)?
            .is_none_or(|t| t.factory_id != factory_id)
    {
        return Err(FactoryError::not_found("task", task_id));
    }
    Ok(db.insert_factory_event(factory_id, task_id, None, kind, body, None)?)
}

/// Record a decision. It gets the factory's next number (`seq`: D1, D2, ...),
/// allocated atomically.
pub fn record_decision(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
    text: &str,
) -> Result<FactoryEvent> {
    append(db, factory_id, task_id, FactoryEventKind::Decision, text)
}

/// Add something only the owner can do. It stays open until
/// [`complete_owner_action`].
pub fn add_owner_action(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
    text: &str,
) -> Result<FactoryEvent> {
    append(db, factory_id, task_id, FactoryEventKind::OwnerAction, text)
}

/// Close an owner action by its event id, exactly once: a second call
/// fails with `OwnerActionAlreadyDone` and writes nothing. A review loop's
/// ask is refused (`review_loop_ask_needs_answer`): it is answered. On a
/// task awaiting approval, completing (approving) closes the task's open
/// loop asks in the same transaction and records the loop accepted.
pub fn complete_owner_action(
    db: &Database,
    factory_id: &str,
    action_id: i64,
    note: &str,
) -> Result<FactoryEvent> {
    complete_owner_action_by(db, factory_id, action_id, note, None)
}

/// [`complete_owner_action`] for the remote caller `by`, recorded with it.
pub fn complete_owner_action_by(
    db: &Database,
    factory_id: &str,
    action_id: i64,
    note: &str,
    by: Option<&DecidedBy>,
) -> Result<FactoryEvent> {
    match db.complete_owner_action(factory_id, action_id, note.trim(), by)? {
        OwnerActionOutcome::Completed(event) => Ok(event),
        OwnerActionOutcome::AlreadyDone => Err(FactoryError::OwnerActionAlreadyDone { action_id }),
        OwnerActionOutcome::NotFound => Err(FactoryError::not_found(
            "owner action",
            &action_id.to_string(),
        )),
        OwnerActionOutcome::ReviewLoopAsk(task_id, offered) => {
            Err(FactoryError::ReviewLoopAskNeedsAnswer {
                factory_id: factory_id.to_string(),
                task_id: task_id.unwrap_or_default(),
                action_id,
                offered,
            })
        }
    }
}

/// Owner actions not yet completed, oldest first.
pub fn list_open_owner_actions(db: &Database, factory_id: &str) -> Result<Vec<FactoryEvent>> {
    Ok(db.list_open_factory_owner_actions(factory_id)?)
}

/// One page of the events on one task of `factory_id`, in append order:
/// its stage changes, decisions, owner actions, change requests and
/// review-group notes. The task filter applies before the limit, so the
/// page is the task's own newest `limit` events (or, with `after_id`, the
/// first `limit` after it) however long the factory's log is. A task of
/// another factory has no events here.
pub fn list_task_events_page(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    after_id: Option<i64>,
    limit: u32,
) -> Result<Vec<FactoryEvent>> {
    Ok(db.list_factory_task_events_page(factory_id, task_id, after_id, limit)?)
}

/// Record a lesson learned.
pub fn record_lesson(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
    text: &str,
) -> Result<FactoryEvent> {
    append(db, factory_id, task_id, FactoryEventKind::Lesson, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::test_support::*;

    #[test]
    fn decisions_are_numbered_per_factory_and_lessons_are_not() {
        let (db, f) = db_with_factory();
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let t = add_task(&db, &f, "t");
        assert_eq!(
            record_decision(&db, &f.id, None, "one").unwrap().seq,
            Some(1)
        );
        assert_eq!(
            record_decision(&db, &other.id, None, "x").unwrap().seq,
            Some(1)
        );
        let d2 = record_decision(&db, &f.id, Some(&t.id), " two ").unwrap();
        assert_eq!(
            (d2.seq, d2.body.as_str(), d2.task_id.as_deref()),
            (Some(2), "two", Some(t.id.as_str()))
        );
        let lesson = record_lesson(&db, &f.id, None, "learned").unwrap();
        assert_eq!((lesson.kind, lesson.seq), (FactoryEventKind::Lesson, None));
    }

    #[test]
    fn journal_entries_need_text_a_factory_and_a_task_of_that_factory() {
        let (db, f) = db_with_factory();
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let foreign = add_task(&db, &other, "x");
        assert!(matches!(
            record_decision(&db, &f.id, None, " "),
            Err(FactoryError::Invalid(_))
        ));
        assert!(matches!(
            add_owner_action(&db, "nope", None, "x"),
            Err(FactoryError::NotFound { .. })
        ));
        assert!(matches!(
            record_lesson(&db, &f.id, Some(&foreign.id), "x"),
            Err(FactoryError::NotFound { .. })
        ));
        assert_eq!(db.get_factory(&f.id).unwrap().unwrap().next_decision_seq, 1);
    }

    /// The task drawer's read: a task's decision is still returned after
    /// 600 newer events on other tasks (the unfiltered page holds 500).
    #[test]
    fn a_tasks_events_are_filtered_before_the_page_limit() {
        let (db, f) = db_with_factory();
        let other_factory = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        let (mine, other) = (add_task(&db, &f, "mine"), add_task(&db, &f, "other"));
        let decision = record_decision(&db, &f.id, Some(&mine.id), "Use commas").unwrap();
        for i in 0..600 {
            record_lesson(&db, &f.id, Some(&other.id), &format!("l{i}")).unwrap();
        }
        let page = |task: &str, after, limit| {
            list_task_events_page(&db, &f.id, task, after, limit)
                .unwrap()
                .into_iter()
                .map(|e| e.id)
                .collect::<Vec<_>>()
        };
        let unfiltered = db.list_factory_events_page(&f.id, None, 500).unwrap();
        assert!(unfiltered.iter().all(|e| e.id != decision.id));
        assert_eq!(page(&mine.id, None, 500), [decision.id]);

        // Same cursor and limit semantics as the factory page.
        let later = record_lesson(&db, &f.id, Some(&mine.id), "later").unwrap();
        assert_eq!(page(&mine.id, None, 500), [decision.id, later.id]);
        assert_eq!(page(&mine.id, None, 1), [later.id], "the newest");
        assert_eq!(page(&mine.id, Some(decision.id), 500), [later.id]);
        assert_eq!(page(&mine.id, Some(0), 1), [decision.id], "the first after");
        assert_eq!(page(&other.id, None, 500).len(), 500);
        // Scoped to the factory named.
        assert!(
            list_task_events_page(&db, &other_factory.id, &mine.id, None, 500)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn owner_actions_stay_open_until_completed_exactly_once() {
        let (db, f) = db_with_factory();
        let a = add_owner_action(&db, &f.id, None, "approve PR").unwrap();
        let b = add_owner_action(&db, &f.id, None, "decide mirroring").unwrap();
        let open = |db: &Database| -> Vec<i64> {
            list_open_owner_actions(db, &f.id)
                .unwrap()
                .into_iter()
                .map(|e| e.id)
                .collect()
        };
        assert_eq!(open(&db), [a.id, b.id]);
        let done = complete_owner_action(&db, &f.id, a.id, "approved").unwrap();
        assert_eq!(done.kind, FactoryEventKind::OwnerActionDone);
        assert_eq!(done.data, Some(serde_json::json!({ "action_id": a.id })));
        assert_eq!(open(&db), [b.id]);
        assert!(matches!(
            complete_owner_action(&db, &f.id, a.id, "again"),
            Err(FactoryError::OwnerActionAlreadyDone { action_id }) if action_id == a.id
        ));
        // Only an owner_action event of this factory can be completed.
        let decision = record_decision(&db, &f.id, None, "d").unwrap();
        let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
        for (factory, id) in [(&f.id, decision.id), (&other.id, b.id), (&f.id, 9999)] {
            assert!(matches!(
                complete_owner_action(&db, factory, id, ""),
                Err(FactoryError::NotFound { .. })
            ));
        }
        assert_eq!(open(&db), [b.id]);
    }

    #[test]
    fn concurrent_completions_of_one_owner_action_write_one_event() {
        for _ in 0..5 {
            let (_dir, path, f) = file_db_with_factory();
            let action = add_owner_action(&open(&path), &f.id, None, "approve").unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (path, fid, barrier) = (path.clone(), f.id.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let db = open(&path);
                        barrier.wait();
                        complete_owner_action(&db, &fid, action.id, "done")
                    })
                })
                .collect();
            let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(
                results.iter().filter(|r| r.is_ok()).count(),
                1,
                "{results:?}"
            );
            let db = open(&path);
            let done = db
                .list_factory_events(&f.id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == FactoryEventKind::OwnerActionDone)
                .count();
            assert_eq!(done, 1);
        }
    }
}
