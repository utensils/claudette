//! Event-log writes and reads the run orchestrator needs on top of `ops`:
//! a `note` written at most once per key (the report reminder), the lead's
//! wake cursor, and the events a wake reports. Each write is one IMMEDIATE
//! transaction, so two callers racing on the same key write one event.

use rusqlite::{OptionalExtension, params};

use super::{EVENT_COLUMNS, RUN_COLUMNS, collect_known, insert_event_in, read_event, read_run};
use crate::db::{Database, retry_on_busy};
use crate::model::{FactoryEvent, FactoryEventKind, FactoryRun};

/// [`Database::factory_session_had_review_run`]. Both lookups are index
/// searches: `idx_factory_runs_session`, and for the abandoned-tab notes
/// the partial `idx_factory_events_abandoned_session`, whose predicate the
/// second `EXISTS` repeats word for word (SQLite uses a partial index only
/// then).
const HAD_REVIEW_RUN_SQL: &str = "SELECT EXISTS(SELECT 1 FROM factory_runs
               WHERE chat_session_id = ?1 AND role_kind IN ('review', 'merge_review'))
             OR EXISTS(SELECT 1 FROM factory_events
               WHERE kind = 'note'
                 AND json_valid(data_json)
                 AND json_extract(data_json, '$.event') = 'fallback_used'
                 AND json_extract(data_json, '$.abandoned_session') = ?1)";

impl Database {
    /// The SQL of [`Self::factory_session_had_review_run`], for plan tests.
    #[cfg(test)]
    pub(crate) const HAD_REVIEW_RUN_SQL: &'static str = HAD_REVIEW_RUN_SQL;

    /// Whether a chat session has ever had a review or merge-review run,
    /// read from the raw `role_kind` column so a row this build cannot
    /// fully parse (an unknown status, say) still counts.
    pub(crate) fn factory_session_had_review_run(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<bool> {
        // Also a session a reviewer left when its send failed and it moved
        // to a fallback (D36): that tab was sent the review prompt.
        self.conn
            .query_row(HAD_REVIEW_RUN_SQL, [chat_session_id], |r| r.get(0))
    }

    /// What the app's in-memory factory membership is loaded from: whether
    /// any factory is active or paused, whether any run was ever written,
    /// and every chat session bound to an unsettled run. Three index reads.
    pub(crate) fn factory_membership_rows(&self) -> rusqlite::Result<(bool, bool, Vec<String>)> {
        let (open, any_run) = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM factories WHERE status IN ('active', 'paused')),
                    EXISTS(SELECT 1 FROM factory_runs)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT chat_session_id FROM factory_runs
              WHERE status IN ('queued', 'running', 'needs_attention')
                AND chat_session_id IS NOT NULL",
        )?;
        let sessions = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        Ok((open, any_run, sessions))
    }

    /// Every run bound to a chat session, newest first (one indexed read on
    /// `idx_factory_runs_session`).
    pub(crate) fn list_factory_runs_for_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Vec<FactoryRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM factory_runs WHERE chat_session_id = ?1
              ORDER BY created_at DESC, rowid DESC"
        ))?;
        collect_known("factory_runs", stmt.query_map([chat_session_id], read_run)?)
    }

    /// Whether a `note` with `data.event = event_key` exists for `run_id`.
    pub(crate) fn factory_run_note_exists(
        &self,
        run_id: &str,
        event_key: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM factory_events
               WHERE run_id = ?1 AND kind = 'note'
                 AND json_extract(data_json, '$.event') = ?2)",
            params![run_id, event_key],
            |r| r.get(0),
        )
    }

    /// Write a `note` tagged `data.event = event_key` for `run_id`, unless
    /// one already exists (checked in the same transaction). `data` gets the
    /// `event` and `run_id` keys added. Returns the new event, or `None` when
    /// an earlier writer won.
    pub(crate) fn insert_factory_run_note_once(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        run_id: &str,
        event_key: &str,
        body: &str,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM factory_events
                   WHERE run_id = ?1 AND kind = 'note'
                     AND json_extract(data_json, '$.event') = ?2)",
                params![run_id, event_key],
                |r| r.get(0),
            )?;
            if exists {
                return Ok(None);
            }
            let data = serde_json::json!({ "event": event_key, "run_id": run_id });
            let event = insert_event_in(
                &tx,
                factory_id,
                task_id,
                Some(run_id),
                FactoryEventKind::Note,
                body,
                Some(&data),
            )?;
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// The id of the newest event the lead has been told about: the largest
    /// `data.through_event_id` of the factory's notes tagged `cursor_key`,
    /// or 0.
    pub(crate) fn factory_wake_cursor(
        &self,
        factory_id: &str,
        cursor_key: &str,
    ) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COALESCE(MAX(CAST(json_extract(data_json, '$.through_event_id') AS INTEGER)), 0)
               FROM factory_events
              WHERE factory_id = ?1 AND kind = 'note'
                AND json_extract(data_json, '$.event') = ?2",
            params![factory_id, cursor_key],
            |r| r.get(0),
        )
    }

    /// Move the wake cursor to `through_event_id` by writing a note tagged
    /// `cursor_key`, unless the cursor is already there or past it (checked in the
    /// same transaction). Returns the note, or `None` when nothing moved.
    pub(crate) fn advance_factory_wake_cursor(
        &self,
        factory_id: &str,
        cursor_key: &str,
        through_event_id: i64,
        body: &str,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let current: i64 = tx.query_row(
                "SELECT COALESCE(MAX(CAST(json_extract(data_json, '$.through_event_id') AS INTEGER)), 0)
                   FROM factory_events
                  WHERE factory_id = ?1 AND kind = 'note'
                    AND json_extract(data_json, '$.event') = ?2",
                params![factory_id, cursor_key],
                |r| r.get(0),
            )?;
            if through_event_id <= current {
                return Ok(None);
            }
            let data = serde_json::json!({
                "event": cursor_key,
                "through_event_id": through_event_id,
            });
            let event = insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                body,
                Some(&data),
            )?;
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// Events after `after_id` that a wake reports: every `run_settled`
    /// event, every `owner_action_done` on a task (D37), and `note` events
    /// whose `data.event` is one of `note_keys`.
    /// Oldest first, at most `limit`.
    pub(crate) fn list_factory_wake_events(
        &self,
        factory_id: &str,
        after_id: i64,
        note_keys: &[&str],
        limit: u32,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let keys = serde_json::Value::from(note_keys.to_vec()).to_string();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events
              WHERE factory_id = ?1 AND id > ?2
                AND (kind = 'run_settled'
                     OR (kind = 'owner_action_done' AND task_id IS NOT NULL)
                     OR (kind = 'note' AND json_extract(data_json, '$.event')
                           IN (SELECT value FROM json_each(?3))))
              ORDER BY id LIMIT ?4"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, after_id, keys, limit], read_event)?,
        )
    }

    /// Write a `note` tagged `data.event = event_key` against `run_id` (a
    /// run or review-group id) with `data` merged in, unless a note tagged
    /// `event_key` or any of `blocked_by` exists for `run_id` (checked in the
    /// same transaction). Returns the new event, or `None`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_factory_note_once_with(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        run_id: &str,
        event_key: &str,
        blocked_by: &[&str],
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        let mut keys = vec![event_key];
        keys.extend_from_slice(blocked_by);
        let keys = serde_json::Value::from(keys).to_string();
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM factory_events
                   WHERE run_id = ?1 AND kind = 'note'
                     AND json_extract(data_json, '$.event') IN (SELECT value FROM json_each(?2)))",
                params![run_id, keys],
                |r| r.get(0),
            )?;
            if exists {
                return Ok(None);
            }
            let event = insert_event_in(
                &tx,
                factory_id,
                task_id,
                Some(run_id),
                FactoryEventKind::Note,
                body,
                Some(&with_event(data, event_key, run_id)),
            )?;
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// Insert a `note` on this connection with no transaction of its own:
    /// for a caller already inside one (a `plan_factory_run` closure), so
    /// the note commits or rolls back with it.
    pub(crate) fn insert_factory_note_in_open_tx(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        run_id: &str,
        event_key: &str,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<FactoryEvent> {
        insert_event_in(
            &self.conn,
            factory_id,
            task_id,
            Some(run_id),
            FactoryEventKind::Note,
            body,
            Some(&with_event(data, event_key, run_id)),
        )
    }

    /// A factory's `note` events tagged with any of `event_keys`, oldest
    /// first: one read.
    pub(crate) fn list_factory_notes_any(
        &self,
        factory_id: &str,
        event_keys: &[&str],
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let keys = serde_json::Value::from(event_keys.to_vec()).to_string();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events
              WHERE factory_id = ?1 AND kind = 'note'
                AND json_extract(data_json, '$.event') IN (SELECT value FROM json_each(?2))
              ORDER BY id"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, keys], read_event)?,
        )
    }

    /// Seal a review group with a `note` tagged `seal_key`, unless the task
    /// already has an open group: one sealed with no `resolved_key` note,
    /// and either no `merging_key` note or one whose merge run is still
    /// unsettled. One transaction. Returns `false` when refused.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn seal_review_group_checked(
        &self,
        factory_id: &str,
        task_id: &str,
        group_id: &str,
        keys: (&str, &str, &str),
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<bool> {
        let (seal_key, _, _) = keys;
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            if open_review_group_in(&tx, factory_id, task_id, keys)? {
                return Ok(false);
            }
            insert_event_in(
                &tx,
                factory_id,
                Some(task_id),
                Some(group_id),
                FactoryEventKind::Note,
                body,
                Some(&with_event(data, seal_key, group_id)),
            )?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Move an unsettled run to another session and agent (a reviewer
    /// retried on its fallback). Returns the run, or `None` if it settled.
    pub(crate) fn rebind_factory_run(
        &self,
        run_id: &str,
        chat_session_id: &str,
        backend_id: Option<&str>,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> rusqlite::Result<Option<FactoryRun>> {
        self.conn
            .query_row(
                &format!(
                    "UPDATE factory_runs
                        SET chat_session_id = ?2, backend_id = ?3, model = ?4, effort = ?5
                      WHERE id = ?1 AND status IN ('queued', 'running', 'needs_attention')
                      RETURNING {RUN_COLUMNS}"
                ),
                params![run_id, chat_session_id, backend_id, model, effort],
                read_run,
            )
            .optional()
    }

    /// The `data.event` key of a factory's newest `note` tagged with any of
    /// `event_keys`, or `None` when there is none.
    pub(crate) fn latest_factory_note_key(
        &self,
        factory_id: &str,
        event_keys: &[&str],
    ) -> rusqlite::Result<Option<String>> {
        latest_note_key(&self.conn, factory_id, event_keys)
    }

    /// Write a `note` tagged `event_key` against `run_id`, unless the
    /// factory's newest note among `event_keys` is already `event_key`, or
    /// (with `only_after`) is not `only_after`. Read and write are one
    /// transaction, so racing writers record one note. Returns the new
    /// event, or `None`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_factory_toggle_note(
        &self,
        factory_id: &str,
        run_id: &str,
        event_keys: &[&str],
        event_key: &str,
        only_after: Option<&str>,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let latest = latest_note_key(&tx, factory_id, event_keys)?;
            if latest.as_deref() == Some(event_key)
                || only_after.is_some_and(|k| latest.as_deref() != Some(k))
            {
                return Ok(None);
            }
            let event = insert_event_in(
                &tx,
                factory_id,
                None,
                Some(run_id),
                FactoryEventKind::Note,
                body,
                Some(&with_event(data, event_key, run_id)),
            )?;
            tx.commit()?;
            Ok(Some(event))
        })
    }

    /// A factory's `note` events tagged `event_key`, oldest first.
    pub(crate) fn list_factory_notes(
        &self,
        factory_id: &str,
        event_key: &str,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events
              WHERE factory_id = ?1 AND kind = 'note'
                AND json_extract(data_json, '$.event') = ?2
              ORDER BY id"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, event_key], read_event)?,
        )
    }
}

/// Whether the task has an open review group: one sealed (`keys.0`) with
/// no resolved note (`keys.2`), and either no merging note (`keys.1`) or
/// one whose merge run is still unsettled.
pub(super) fn open_review_group_in(
    conn: &rusqlite::Connection,
    factory_id: &str,
    task_id: &str,
    keys: (&str, &str, &str),
) -> rusqlite::Result<bool> {
    let (seal_key, merging_key, resolved_key) = keys;
    conn.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM factory_events s
            WHERE s.factory_id = ?1 AND s.task_id = ?2 AND s.kind = 'note'
              AND json_extract(s.data_json, '$.event') = ?3
              AND NOT EXISTS (
                SELECT 1 FROM factory_events r
                 WHERE r.run_id = s.run_id AND r.kind = 'note'
                   AND json_extract(r.data_json, '$.event') = ?5)
              AND NOT EXISTS (
                SELECT 1 FROM factory_events m
                  JOIN factory_runs mr
                    ON mr.id = json_extract(m.data_json, '$.merge_run_id')
                 WHERE m.run_id = s.run_id AND m.kind = 'note'
                   AND json_extract(m.data_json, '$.event') = ?4
                   AND mr.status NOT IN ('queued', 'running', 'needs_attention')))",
        params![factory_id, task_id, seal_key, merging_key, resolved_key],
        |r| r.get(0),
    )
}

fn latest_note_key(
    conn: &rusqlite::Connection,
    factory_id: &str,
    event_keys: &[&str],
) -> rusqlite::Result<Option<String>> {
    let keys = serde_json::Value::from(event_keys.to_vec()).to_string();
    conn.query_row(
        "SELECT json_extract(data_json, '$.event') FROM factory_events
          WHERE factory_id = ?1 AND kind = 'note'
            AND json_extract(data_json, '$.event') IN (SELECT value FROM json_each(?2))
          ORDER BY id DESC LIMIT 1",
        params![factory_id, keys],
        |r| r.get(0),
    )
    .optional()
}

/// `data` (an object, or nothing) with `event` and `run_id` set.
fn with_event(data: &serde_json::Value, event_key: &str, run_id: &str) -> serde_json::Value {
    let mut out = match data {
        serde_json::Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    out.insert("event".into(), event_key.into());
    out.insert("run_id".into(), run_id.into());
    serde_json::Value::Object(out)
}
