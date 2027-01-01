//! Event-log writes and reads behind the review loop engine
//! (`crate::factory::review_rounds`). A round's records are `factory_events`
//! keyed by a round key in `run_id`, so every exactly-once write here is one
//! IMMEDIATE transaction that checks the key and writes, and two callers
//! racing on the same round write once.

use rusqlite::{Transaction, TransactionBehavior, params};

use super::{EVENT_COLUMNS, collect_known, insert_event_in, read_event};
use crate::db::{Database, retry_on_busy};
use crate::factory::decided_by::{DecidedBy, with_author, with_author_of};
use crate::model::{FactoryEvent, FactoryEventKind};

/// An extra event written in the same transaction as a round's resolution:
/// its kind, body and data.
pub(crate) type ExtraEvent<'a> = (FactoryEventKind, &'a str, serde_json::Value);

/// What [`Database::answer_review_loop_once`] wrote.
pub(crate) struct LoopAnswerWritten {
    /// The answer note's event id.
    pub answer_id: i64,
    /// The open ask this answer closed, if one was open.
    pub closed_action: Option<i64>,
}

fn note_exists(
    conn: &rusqlite::Connection,
    run_id: &str,
    event_key: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM factory_events
           WHERE run_id = ?1 AND kind = 'note'
             AND json_extract(data_json, '$.event') = ?2)",
        params![run_id, event_key],
        |r| r.get(0),
    )
}

fn with_keys(data: &serde_json::Value, event_key: &str, run_id: &str) -> serde_json::Value {
    let mut out = match data {
        serde_json::Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    out.insert("event".into(), event_key.into());
    out.insert("run_id".into(), run_id.into());
    serde_json::Value::Object(out)
}

impl Database {
    /// The factory's events of any kind whose `data.event` is one of
    /// `event_keys`, on `task_id` when given, oldest first: one read.
    pub(crate) fn list_factory_tagged_events(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        event_keys: &[&str],
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let keys = serde_json::Value::from(event_keys.to_vec()).to_string();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events
              WHERE factory_id = ?1 AND (?2 IS NULL OR task_id = ?2)
                AND json_valid(data_json)
                AND json_extract(data_json, '$.event') IN (SELECT value FROM json_each(?3))
              ORDER BY id"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, task_id, keys], read_event)?,
        )
    }

    /// Resolve a review round once: unless a note tagged `resolved_key`
    /// already exists for `round_key`, write it (with `data`), and in the
    /// same transaction each of `extra` (the owner's ask, an automatic
    /// decision), all keyed by `round_key` and linked to `task_id`. Returns
    /// the resolution note, or `None` when an earlier writer won.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn resolve_review_round_once(
        &self,
        factory_id: &str,
        task_id: &str,
        round_key: &str,
        resolved_key: &str,
        body: &str,
        data: &serde_json::Value,
        extra: &[ExtraEvent<'_>],
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            if note_exists(&tx, round_key, resolved_key)? {
                return Ok(None);
            }
            let event = insert_event_in(
                &tx,
                factory_id,
                Some(task_id),
                Some(round_key),
                FactoryEventKind::Note,
                body,
                Some(&with_keys(data, resolved_key, round_key)),
            )?;
            for (kind, body, data) in extra {
                insert_event_in(
                    &tx,
                    factory_id,
                    Some(task_id),
                    Some(round_key),
                    *kind,
                    body,
                    Some(data),
                )?;
            }
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// Record the owner's answer to a round once: unless a note tagged
    /// `answer_key` exists for `round_key`, write it and, in the same
    /// transaction, complete the round's open owner action tagged `ask_key`
    /// (if it is still open) with `done_note`, and with `block_reason` set
    /// the task's blocked reason. Both events carry the remote caller `by`
    /// who answered. Returns `None` when the round was already
    /// answered.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn answer_review_loop_once(
        &self,
        factory_id: &str,
        task_id: &str,
        round_key: &str,
        answer_key: &str,
        ask_key: &str,
        body: &str,
        data: &serde_json::Value,
        done_note: &str,
        block_reason: Option<&str>,
        by: Option<&DecidedBy>,
    ) -> rusqlite::Result<Option<LoopAnswerWritten>> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            if note_exists(&tx, round_key, answer_key)? {
                return Ok(None);
            }
            let answer = insert_event_in(
                &tx,
                factory_id,
                Some(task_id),
                Some(round_key),
                FactoryEventKind::Note,
                body,
                Some(&with_author(with_keys(data, answer_key, round_key), by)),
            )?;
            let open = open_tagged_actions_in(&tx, factory_id, round_key, ask_key)?;
            let mut closed_action = None;
            for action_id in open {
                insert_event_in(
                    &tx,
                    factory_id,
                    Some(task_id),
                    None,
                    FactoryEventKind::OwnerActionDone,
                    done_note,
                    Some(&with_author(
                        serde_json::json!({ "action_id": action_id }),
                        by,
                    )),
                )?;
                closed_action.get_or_insert(action_id);
            }
            if let Some(reason) = block_reason {
                // `self.conn` is the transaction's own connection.
                self.set_factory_task_blocked(task_id, Some(reason))?;
            }
            tx.commit()?;
            Ok(Some(LoopAnswerWritten {
                answer_id: answer.id,
                closed_action,
            }))
        })
    }

    /// Ask the owner again about a round that waits on them: unless the
    /// round has an open owner action tagged `ask_key` or a note tagged
    /// `answer_key`, write the ask (`data` tagged `ask_key`, keyed by
    /// `round_key`). Returns the ask, or `None` when one is open or the
    /// round was answered: two sweeps racing write one.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ask_review_loop_once(
        &self,
        factory_id: &str,
        task_id: &str,
        round_key: &str,
        ask_key: &str,
        answer_key: &str,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            if note_exists(&tx, round_key, answer_key)?
                || !open_tagged_actions_in(&tx, factory_id, round_key, ask_key)?.is_empty()
            {
                return Ok(None);
            }
            let event = insert_event_in(
                &tx,
                factory_id,
                Some(task_id),
                Some(round_key),
                FactoryEventKind::OwnerAction,
                body,
                Some(&with_keys(data, ask_key, round_key)),
            )?;
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// Complete every open owner action tagged `ask_key` on `task_id` whose
    /// round key is not `keep_round_key`, as a system closure with
    /// `data.reason = reason`. Returns how many were closed.
    pub(crate) fn close_stale_review_loop_asks(
        &self,
        factory_id: &str,
        task_id: &str,
        ask_key: &str,
        keep_round_key: Option<&str>,
        reason: &str,
    ) -> rusqlite::Result<usize> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            let mut stmt = tx.prepare(
                "SELECT a.id, a.run_id FROM factory_events a
                  WHERE a.factory_id = ?1 AND a.task_id = ?2 AND a.kind = 'owner_action'
                    AND json_extract(a.data_json, '$.event') = ?3
                    AND NOT EXISTS (
                      SELECT 1 FROM factory_events d
                       WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                         AND json_extract(d.data_json, '$.action_id') = a.id)",
            )?;
            let open = stmt
                .query_map(params![factory_id, task_id, ask_key], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            let mut closed = 0;
            for (id, key) in open {
                if keep_round_key.is_some() && key.as_deref() == keep_round_key {
                    continue;
                }
                insert_event_in(
                    &tx,
                    factory_id,
                    Some(task_id),
                    None,
                    FactoryEventKind::OwnerActionDone,
                    reason,
                    Some(&serde_json::json!({ "action_id": id, "reason": reason })),
                )?;
                closed += 1;
            }
            if closed > 0 {
                tx.commit()?;
            }
            Ok(closed)
        })
    }
}

/// Open owner actions keyed by `round_key` and tagged `ask_key`.
fn open_tagged_actions_in(
    conn: &rusqlite::Connection,
    factory_id: &str,
    round_key: &str,
    ask_key: &str,
) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT a.id FROM factory_events a
          WHERE a.factory_id = ?1 AND a.run_id = ?2 AND a.kind = 'owner_action'
            AND json_extract(a.data_json, '$.event') = ?3
            AND NOT EXISTS (
              SELECT 1 FROM factory_events d
               WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                 AND json_extract(d.data_json, '$.action_id') = a.id)
          ORDER BY a.id",
    )?;
    stmt.query_map(params![factory_id, round_key, ask_key], |r| r.get(0))?
        .collect()
}

/// Close the open owner actions tagged `ask_key` on `task_id` as a system
/// closure (`reason`) and, for each round they ask about that has no note
/// tagged `answer_key`, write `answer` as that round's answer: the owner
/// settled the task another way (approved it), so the loop is accepted and
/// the sweep never asks again. The closures carry `answer`'s author. Inside
/// the caller's transaction. Returns how many asks were closed.
pub(crate) fn settle_asks_in(
    conn: &rusqlite::Connection,
    factory_id: &str,
    task_id: &str,
    ask_key: &str,
    answer_key: &str,
    reason: &str,
    answer: &serde_json::Value,
) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(
        "SELECT a.id, a.run_id FROM factory_events a
          WHERE a.factory_id = ?1 AND a.task_id = ?2 AND a.kind = 'owner_action'
            AND json_extract(a.data_json, '$.event') = ?3
            AND NOT EXISTS (
              SELECT 1 FROM factory_events d
               WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                 AND json_extract(d.data_json, '$.action_id') = a.id)
          ORDER BY a.id",
    )?;
    let open = stmt
        .query_map(params![factory_id, task_id, ask_key], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(stmt);
    for (id, key) in &open {
        insert_event_in(
            conn,
            factory_id,
            Some(task_id),
            None,
            FactoryEventKind::OwnerActionDone,
            reason,
            Some(&with_author_of(
                serde_json::json!({ "action_id": id, "reason": reason }),
                answer,
            )),
        )?;
        if let Some(key) = key
            && !note_exists(conn, key, answer_key)?
        {
            insert_event_in(
                conn,
                factory_id,
                Some(task_id),
                Some(key),
                FactoryEventKind::Note,
                reason,
                Some(&with_keys(answer, answer_key, key)),
            )?;
        }
    }
    Ok(open.len())
}
