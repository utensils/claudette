//! Reads behind the factory's Tracks view, dashboard and approval marker.
//! Each one filters by kind in SQL so that a long event log (thousands of
//! notes) never pushes the rows it needs out of a page.

use rusqlite::{Connection, OptionalExtension, params};

use super::{EVENT_COLUMNS, collect_known, insert_event_in, read_event};
use crate::db::{Database, retry_on_busy};
use crate::factory::outcome::ChangeRequestOutcome;
use crate::factory::owner_review::{APPROVAL_ACTIONS_CLOSED, LEFT_AWAITING_APPROVAL_REASON};
use crate::model::{FactoryEvent, FactoryEventKind};

impl Database {
    /// D38, all or none, in one transaction: while `task_id` is still
    /// `awaiting_approval`, complete every owner action on the task opened
    /// since its latest move into that stage and still open (an
    /// `owner_action_done` with `data.reason = reason`), then write the
    /// change-request `note` (`data.event = note_key`). If the round's
    /// newest owner event is already such a note with the same `data.note`
    /// (a double click), nothing is written and that note is returned.
    pub(crate) fn close_round_and_note(
        &self,
        factory_id: &str,
        task_id: &str,
        reason: &str,
        note_key: &str,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<ChangeRequestOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let stage: Option<String> = tx
                .query_row(
                    "SELECT stage FROM factory_tasks WHERE id = ?1 AND factory_id = ?2",
                    params![task_id, factory_id],
                    |r| r.get(0),
                )
                .optional()?;
            if stage.as_deref() != Some("awaiting_approval") {
                return Ok(ChangeRequestOutcome::WrongStage(stage));
            }
            let moved_at = round_start(&tx, factory_id, task_id)?;
            // The round's newest owner event: a change request already
            // standing means this call is a repeat.
            let newest: Option<i64> = tx
                .query_row(
                    "SELECT id FROM factory_events
                      WHERE factory_id = ?1 AND task_id = ?2 AND id > ?3
                        AND (kind IN ('owner_action', 'owner_action_done')
                             OR (kind = 'note' AND json_extract(data_json, '$.event') = ?4))
                      ORDER BY id DESC LIMIT 1",
                    params![factory_id, task_id, moved_at, note_key],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = newest {
                let existing = tx
                    .query_row(
                        &format!(
                            "SELECT {EVENT_COLUMNS} FROM factory_events
                              WHERE id = ?1 AND kind = 'note'"
                        ),
                        [id],
                        read_event,
                    )
                    .optional()?;
                // The same request again (a double click) changes nothing;
                // a different note is a new request.
                if let Some(note) = existing
                    && note.data.as_ref().and_then(|d| d.get("note")) == data.get("note")
                {
                    return Ok(ChangeRequestOutcome::Existing(note));
                }
            }
            // The change request is the owner's answer to a loop that
            // waits on them: one more round, so the loop does not ask
            // again.
            {
                use crate::factory::review_rounds::{REVIEW_LOOP_ANSWER, REVIEW_LOOP_ASK};
                super::review_loop_ops::settle_asks_in(
                    &tx,
                    factory_id,
                    task_id,
                    REVIEW_LOOP_ASK,
                    REVIEW_LOOP_ANSWER,
                    reason,
                    &serde_json::json!({ "answer": "run_round", "by": "change_request" }),
                )?;
            }
            close_actions_in(
                &tx,
                factory_id,
                task_id,
                &open_round_actions(&tx, factory_id, task_id, moved_at)?,
                reason,
            )?;
            let note = insert_event_in(
                &tx,
                factory_id,
                Some(task_id),
                None,
                FactoryEventKind::Note,
                body,
                Some(data),
            )?;
            tx.commit()?;
            Ok(ChangeRequestOutcome::Written(note))
        })
    }

    /// The events a timeline draws, oldest first and unlimited: stage
    /// changes, owner actions and their completions, and the notes whose
    /// `data.event` is one of `note_keys`.
    pub(crate) fn list_factory_timeline_events(
        &self,
        factory_id: &str,
        note_keys: &[&str],
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let keys = serde_json::Value::from(note_keys.to_vec()).to_string();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events
              WHERE factory_id = ?1
                AND (kind IN ('stage_changed', 'owner_action', 'owner_action_done')
                     OR (kind = 'note' AND json_extract(data_json, '$.event')
                           IN (SELECT value FROM json_each(?2))))
              ORDER BY id"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, keys], read_event)?,
        )
    }

    /// Whether a `note` with `data.event = note_key` was written on the
    /// task since its latest move into `awaiting_approval`: the state
    /// machine's auto-approval of the task's current round. `false` for a
    /// task that never entered `awaiting_approval`.
    pub(crate) fn factory_task_round_has_note(
        &self,
        factory_id: &str,
        task_id: &str,
        note_key: &str,
    ) -> rusqlite::Result<bool> {
        let start = round_start(&self.conn, factory_id, task_id)?;
        if start == 0 {
            return Ok(false);
        }
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM factory_events
               WHERE factory_id = ?1 AND task_id = ?2 AND kind = 'note' AND id > ?3
                 AND json_extract(data_json, '$.event') = ?4)",
            params![factory_id, task_id, start, note_key],
            |r| r.get(0),
        )
    }
}

/// The id of the task's latest move into `awaiting_approval` (0 if none):
/// its approval round starts after it.
pub(super) fn round_start(
    conn: &Connection,
    factory_id: &str,
    task_id: &str,
) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COALESCE(MAX(id), 0) FROM factory_events
          WHERE factory_id = ?1 AND task_id = ?2 AND kind = 'stage_changed'
            AND json_extract(data_json, '$.to') = 'awaiting_approval'",
        params![factory_id, task_id],
        |r| r.get(0),
    )
}

/// Owner actions on the task created after `round_start` and still open,
/// oldest first.
pub(super) fn open_round_actions(
    conn: &Connection,
    factory_id: &str,
    task_id: &str,
    round_start: i64,
) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT a.id FROM factory_events a
          WHERE a.factory_id = ?1 AND a.task_id = ?2 AND a.kind = 'owner_action'
            AND a.id > ?3
            AND NOT EXISTS (
              SELECT 1 FROM factory_events d
               WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                 AND json_extract(d.data_json, '$.action_id') = a.id)
          ORDER BY a.id",
    )?;
    stmt.query_map(params![factory_id, task_id, round_start], |r| r.get(0))?
        .collect()
}

/// Complete `actions` without approving them: each `owner_action_done`
/// carries `data.reason = reason`, which the approval read never counts.
fn close_actions_in(
    conn: &Connection,
    factory_id: &str,
    task_id: &str,
    actions: &[i64],
    reason: &str,
) -> rusqlite::Result<()> {
    for action_id in actions {
        insert_event_in(
            conn,
            factory_id,
            Some(task_id),
            None,
            FactoryEventKind::OwnerActionDone,
            reason,
            Some(&serde_json::json!({ "action_id": action_id, "reason": reason })),
        )?;
    }
    Ok(())
}

/// Inside a stage move out of `awaiting_approval`: close the round's open
/// approval actions (they no longer count, D32) with
/// [`LEFT_AWAITING_APPROVAL_REASON`] and record one system `note` saying so,
/// so the owner strip keeps no stale requests. Nothing when none is open.
pub(super) fn close_round_on_leave_in(
    conn: &Connection,
    factory_id: &str,
    task_id: &str,
) -> rusqlite::Result<()> {
    let start = round_start(conn, factory_id, task_id)?;
    let open = open_round_actions(conn, factory_id, task_id, start)?;
    if open.is_empty() {
        return Ok(());
    }
    close_actions_in(
        conn,
        factory_id,
        task_id,
        &open,
        LEFT_AWAITING_APPROVAL_REASON,
    )?;
    let n = open.len();
    insert_event_in(
        conn,
        factory_id,
        Some(task_id),
        None,
        FactoryEventKind::Note,
        &format!(
            "Task left awaiting approval: closed {n} open approval request{}",
            if n == 1 { "" } else { "s" }
        ),
        Some(&serde_json::json!({ "event": APPROVAL_ACTIONS_CLOSED, "action_ids": open })),
    )?;
    Ok(())
}
