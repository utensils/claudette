//! Raw reads and writes behind stall detection (`crate::factory::stall`):
//! a run's last activity, notes claimed once per silence episode, and the
//! facts the snapshot needs about stage moves and workspaces.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use super::insert_event_in;
use crate::db::{Database, retry_on_busy};
use crate::model::{FactoryEvent, FactoryEventKind};

impl Database {
    /// Move an unsettled run's `last_activity_at` forward to `at`. `at` must
    /// be in the format `db::factory::now()` writes (RFC 3339, microseconds,
    /// `Z`), so the text comparison orders by time. Returns whether the row
    /// changed: `false` for a settled or missing run, or when the stored
    /// time is not older.
    pub(crate) fn touch_factory_run_activity(
        &self,
        run_id: &str,
        at: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE factory_runs SET last_activity_at = ?2
              WHERE id = ?1
                AND status IN ('queued', 'running', 'needs_attention')
                AND (last_activity_at IS NULL OR last_activity_at < ?2)",
            params![run_id, at],
        )?;
        Ok(changed > 0)
    }

    /// Write a `note` tagged `data.event = event_key` and
    /// `data.episode = episode` for `run_id`, unless one with both already
    /// exists (checked in the same transaction). `data` gets `event`,
    /// `run_id` and `episode` added. Returns the new event, or `None` when
    /// an earlier writer won.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_factory_episode_note_once(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        run_id: &str,
        event_key: &str,
        episode: &str,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM factory_events
                   WHERE run_id = ?1 AND kind = 'note'
                     AND json_extract(data_json, '$.event') = ?2
                     AND json_extract(data_json, '$.episode') = ?3)",
                params![run_id, event_key, episode],
                |r| r.get(0),
            )?;
            if exists {
                return Ok(None);
            }
            let mut data = data.clone();
            if !data.is_object() {
                data = serde_json::json!({});
            }
            data["event"] = event_key.into();
            data["run_id"] = run_id.into();
            data["episode"] = episode.into();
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

    /// The time of each task's newest `stage_changed` event in a factory.
    pub(crate) fn factory_task_stage_moves(
        &self,
        factory_id: &str,
    ) -> rusqlite::Result<HashMap<String, String>> {
        let mut stmt = self.conn.prepare(
            "SELECT task_id, MAX(created_at) FROM factory_events
              WHERE factory_id = ?1 AND kind = 'stage_changed' AND task_id IS NOT NULL
              GROUP BY task_id",
        )?;
        stmt.query_map([factory_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Which of `ids` name a workspace row that still exists.
    pub(crate) fn existing_workspace_ids(&self, ids: &[&str]) -> rusqlite::Result<HashSet<String>> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let list = serde_json::Value::from(ids.to_vec()).to_string();
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM workspaces WHERE id IN (SELECT value FROM json_each(?1))")?;
        stmt.query_map([list], |r| r.get(0))?.collect()
    }
}
