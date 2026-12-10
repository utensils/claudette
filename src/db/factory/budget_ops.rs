//! Event-log writes behind the budget hold (D44): the note that a hold
//! began for a budget value (with its owner action), and the claim on the
//! one final lead wake. Each write is one IMMEDIATE transaction, so of two
//! racing callers exactly one begins the hold and one claims the wake.
//!
//! Notes are matched on `data.budget_key`, a fixed-point string of the
//! budget, never on the float.

use rusqlite::{Connection, OptionalExtension, params};

use super::insert_event_in;
use super::ops::{add_owner_action_once_in, get_factory_in, spawn_decision_in};
use crate::db::{Database, retry_on_busy};
use crate::model::{Factory, FactoryEventKind, SpawnDecision};

/// Complete every open owner action of the factory tagged `action_key`,
/// as Claudette (not the owner): an `owner_action_done` with `reason` as
/// its body and `data.reason`. On a connection inside a write transaction.
pub(super) fn close_owner_actions_in(
    conn: &Connection,
    factory_id: &str,
    action_key: &str,
    reason: &str,
) -> rusqlite::Result<usize> {
    let open: Vec<i64> = conn
        .prepare(
            "SELECT a.id FROM factory_events a
              WHERE a.factory_id = ?1 AND a.kind = 'owner_action'
                AND json_extract(a.data_json, '$.event') = ?2
                AND NOT EXISTS (
                  SELECT 1 FROM factory_events d
                   WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                     AND json_extract(d.data_json, '$.action_id') = a.id)
              ORDER BY a.id",
        )?
        .query_map(params![factory_id, action_key], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &open {
        insert_event_in(
            conn,
            factory_id,
            None,
            None,
            FactoryEventKind::OwnerActionDone,
            reason,
            Some(&serde_json::json!({ "action_id": id, "reason": reason })),
        )?;
    }
    Ok(open.len())
}

/// The `data.event` of the factory's newest note among `keys` whose
/// `data.budget_key` is `budget_key`.
fn latest_budget_note(
    conn: &Connection,
    factory_id: &str,
    keys: &[&str],
    budget_key: &str,
) -> rusqlite::Result<Option<String>> {
    let keys = serde_json::Value::from(keys.to_vec()).to_string();
    conn.query_row(
        "SELECT json_extract(data_json, '$.event') FROM factory_events
          WHERE factory_id = ?1 AND kind = 'note'
            AND json_extract(data_json, '$.event') IN (SELECT value FROM json_each(?2))
            AND json_extract(data_json, '$.budget_key') = ?3
          ORDER BY id DESC LIMIT 1",
        params![factory_id, keys, budget_key],
        |r| r.get(0),
    )
    .optional()
}

impl Database {
    /// Begin the budget hold for one budget value, all or none: write a
    /// `note` tagged `hold_key` carrying `data`, and open an owner action
    /// tagged `action_key` unless one is already open. Nothing is written
    /// when a `hold_key` note with this `budget_key` exists, so the owner
    /// action is opened once per budget value however often the hold is
    /// observed, also after the owner closed it. Returns whether this call
    /// began the hold.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_factory_budget_hold(
        &self,
        factory_id: &str,
        hold_key: &str,
        action_key: &str,
        budget_key: &str,
        note_body: &str,
        action_body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            if latest_budget_note(&tx, factory_id, &[hold_key], budget_key)?.is_some() {
                return Ok(false);
            }
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                note_body,
                Some(data),
            )?;
            add_owner_action_once_in(&tx, factory_id, action_key, action_body)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// How many of the factory's notes tagged `key` carry `budget_key`.
    pub(crate) fn count_factory_budget_notes(
        &self,
        factory_id: &str,
        key: &str,
        budget_key: &str,
    ) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM factory_events
              WHERE factory_id = ?1 AND kind = 'note'
                AND json_extract(data_json, '$.event') = ?2
                AND json_extract(data_json, '$.budget_key') = ?3",
            params![factory_id, key, budget_key],
            |r| r.get(0),
        )
    }

    /// Whether the factory's newest note among `claim_key` and `undo_key`
    /// for `budget_key` is the claim.
    pub(crate) fn factory_budget_note_stands(
        &self,
        factory_id: &str,
        claim_key: &str,
        undo_key: &str,
        budget_key: &str,
    ) -> rusqlite::Result<bool> {
        Ok(
            latest_budget_note(&self.conn, factory_id, &[claim_key, undo_key], budget_key)?
                .as_deref()
                == Some(claim_key),
        )
    }

    /// Claim the final wake for `budget_key`: [`Self::toggle_factory_budget_note`]
    /// with `claim_key` and `undo_key`, after reading the factory and its
    /// spend again INSIDE the transaction. `budget_key_now` gives the key
    /// the factory is held for as read there (`None`: not held). When that
    /// is not `budget_key` (the owner raised, cleared or changed the budget
    /// since the caller looked) nothing is written and `None` is returned.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn claim_factory_budget_note(
        &self,
        factory_id: &str,
        claim_key: &str,
        undo_key: &str,
        budget_key: &str,
        body: &str,
        data: &serde_json::Value,
        budget_key_now: impl Fn(&Factory, &SpawnDecision) -> Option<String>,
    ) -> rusqlite::Result<Option<bool>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let held_for = match get_factory_in(&tx, factory_id)? {
                Some(factory) => budget_key_now(&factory, &spawn_decision_in(&tx, &factory, true)?),
                None => None,
            };
            if held_for.as_deref() != Some(budget_key) {
                return Ok(None);
            }
            if latest_budget_note(&tx, factory_id, &[claim_key, undo_key], budget_key)?.as_deref()
                == Some(claim_key)
            {
                return Ok(Some(false));
            }
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                body,
                Some(data),
            )?;
            tx.commit()?;
            Ok(Some(true))
        })
    }

    /// Write a `note` tagged `key` carrying `data`, unless the factory's
    /// newest note among `key` and `other_key` for `budget_key` is already
    /// `key` (read and write are one transaction). Claiming and giving a
    /// claim back are the same toggle with the keys swapped. Returns
    /// whether this call wrote it.
    pub(crate) fn toggle_factory_budget_note(
        &self,
        factory_id: &str,
        key: &str,
        other_key: &str,
        budget_key: &str,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            if latest_budget_note(&tx, factory_id, &[key, other_key], budget_key)?.as_deref()
                == Some(key)
            {
                return Ok(false);
            }
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                body,
                Some(data),
            )?;
            tx.commit()?;
            Ok(true)
        })
    }
}
