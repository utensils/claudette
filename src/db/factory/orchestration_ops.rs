//! Event-log writes and reads the run orchestrator needs on top of `ops`:
//! a `note` written at most once per key (the report reminder), the lead's
//! wake cursor, and the events a wake reports. Each write is one IMMEDIATE
//! transaction, so two callers racing on the same key write one event.

use rusqlite::params;

use super::{EVENT_COLUMNS, RUN_COLUMNS, collect_known, insert_event_in, read_event, read_run};
use crate::db::{Database, retry_on_busy};
use crate::model::{FactoryEvent, FactoryEventKind, FactoryRun};

impl Database {
    /// Whether a chat session has ever had a review or merge-review run,
    /// read from the raw `role_kind` column so a row this build cannot
    /// fully parse (an unknown status, say) still counts.
    pub(crate) fn factory_session_had_review_run(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM factory_runs
               WHERE chat_session_id = ?1 AND role_kind IN ('review', 'merge_review'))",
            [chat_session_id],
            |r| r.get(0),
        )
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
    /// event, and `note` events whose `data.event` is one of `note_keys`.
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
                     OR (kind = 'note' AND json_extract(data_json, '$.event')
                           IN (SELECT value FROM json_each(?3))))
              ORDER BY id LIMIT ?4"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, after_id, keys, limit], read_event)?,
        )
    }
}
