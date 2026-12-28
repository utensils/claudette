//! Rows of `factory_waiting_sends` (`crate::factory::waiting_sends`).

use std::collections::HashSet;

use rusqlite::params;

use super::now;
use crate::db::{Database, retry_on_busy};

/// A prompt that waits, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitingSendRow {
    pub id: i64,
    pub run_id: String,
    pub chat_session_id: String,
    pub prompt: String,
    pub spec_json: String,
    pub standby_json: Option<String>,
}

/// The run of a row can still be sent to.
const RUN_IS_OPEN: &str = "EXISTS (SELECT 1 FROM factory_runs r
    WHERE r.id = run_id AND r.status IN ('running', 'needs_attention'))";

impl Database {
    /// Keep a prompt for later. `false`, and nothing kept, if the run is not
    /// open any more: a stop at the same moment wins.
    pub(crate) fn insert_factory_waiting_send(
        &self,
        run_id: &str,
        chat_session_id: &str,
        prompt: &str,
        spec_json: &str,
        standby_json: Option<&str>,
    ) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let added = self.conn.execute(
                "INSERT INTO factory_waiting_sends
                     (run_id, chat_session_id, prompt, spec_json, created_at, standby_json)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE EXISTS
                     (SELECT 1 FROM factory_runs
                      WHERE id = ?1 AND status IN ('running', 'needs_attention'))",
                params![
                    run_id,
                    chat_session_id,
                    prompt,
                    spec_json,
                    now(),
                    standby_json
                ],
            )?;
            Ok(added == 1)
        })
    }

    /// The next prompt of every open run that has one and none being sent,
    /// oldest first.
    pub(crate) fn due_factory_waiting_sends(&self) -> rusqlite::Result<Vec<WaitingSendRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, run_id, chat_session_id, prompt, spec_json, standby_json
               FROM factory_waiting_sends
              WHERE id IN (SELECT min(id) FROM factory_waiting_sends GROUP BY run_id)
                AND claimed_at IS NULL AND {RUN_IS_OPEN}
              ORDER BY id"
        ))?;
        let rows = stmt.query_map([], |row| {
            Ok(WaitingSendRow {
                id: row.get(0)?,
                run_id: row.get(1)?,
                chat_session_id: row.get(2)?,
                prompt: row.get(3)?,
                spec_json: row.get(4)?,
                standby_json: row.get(5)?,
            })
        })?;
        rows.collect()
    }

    /// Take a prompt to send it. Only one caller gets `true`, and none once the
    /// run is settled.
    pub(crate) fn claim_factory_waiting_send(&self, id: i64) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let taken = self.conn.execute(
                &format!(
                    "UPDATE factory_waiting_sends SET claimed_at = ?2
                      WHERE id = ?1 AND claimed_at IS NULL AND {RUN_IS_OPEN}"
                ),
                params![id, now()],
            )?;
            Ok(taken == 1)
        })
    }

    pub(crate) fn unclaim_factory_waiting_send(&self, id: i64) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                "UPDATE factory_waiting_sends SET claimed_at = NULL WHERE id = ?1",
                [id],
            )?;
            Ok(())
        })
    }

    /// Point a run's prompts at another session. Prompt `id` becomes `prompt`
    /// and waits again; one statement, so never half done.
    pub(crate) fn move_factory_waiting_sends(
        &self,
        id: i64,
        chat_session_id: &str,
        prompt: &str,
        spec_json: &str,
    ) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                "UPDATE factory_waiting_sends
                    SET chat_session_id = ?2, spec_json = ?4, standby_json = NULL,
                        prompt = CASE id WHEN ?1 THEN ?3 ELSE prompt END,
                        claimed_at = CASE id WHEN ?1 THEN NULL ELSE claimed_at END
                  WHERE run_id = (SELECT run_id FROM factory_waiting_sends WHERE id = ?1)",
                params![id, chat_session_id, prompt, spec_json],
            )?;
            Ok(())
        })
    }

    pub(crate) fn has_factory_waiting_send(&self, id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM factory_waiting_sends WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )
    }

    pub(crate) fn delete_factory_waiting_send(&self, id: i64) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn
                .execute("DELETE FROM factory_waiting_sends WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// The runs with a prompt that waits, and with `sending` also those whose
    /// prompt is being sent now.
    pub(crate) fn factory_runs_with_waiting_sends(
        &self,
        sending: bool,
    ) -> rusqlite::Result<HashSet<String>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT DISTINCT run_id FROM factory_waiting_sends
              WHERE (?1 OR claimed_at IS NULL) AND {RUN_IS_OPEN}"
        ))?;
        let rows = stmt.query_map([sending], |row| row.get(0))?;
        rows.collect()
    }

    /// Delete everything kept for a run with a prompt that was being sent, and
    /// for settled runs. Returns how many rows went.
    pub(crate) fn drop_interrupted_factory_sends(&self) -> rusqlite::Result<usize> {
        retry_on_busy(|| {
            self.conn.execute(
                &format!(
                    "DELETE FROM factory_waiting_sends
                      WHERE NOT {RUN_IS_OPEN}
                         OR run_id IN (SELECT run_id FROM factory_waiting_sends
                                        WHERE claimed_at IS NOT NULL)"
                ),
                [],
            )
        })
    }
}
