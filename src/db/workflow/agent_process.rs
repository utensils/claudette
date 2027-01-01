//! The processes of a run's agents, in `extra_json.processes` of their rows: a
//! list, as an agent can get a new process while it works. What is in an entry
//! belongs to `crate::workflow::agent_process`.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::{StoredText, stored_text};
use crate::db::Database;

/// The noted processes of one agent, whatever became of it.
pub(crate) struct NotedProcesses {
    pub run_id: String,
    pub action_id: String,
    pub workspace_id: String,
    /// Its name, for people.
    pub bot: String,
    /// Its name in the workflow.
    pub handle: String,
    pub bot_config: StoredText,
    pub run_over: bool,
    pub processes: Vec<Value>,
}

/// What is not a list counts as one entry, which nobody can read.
fn list(text: Option<String>) -> Vec<Value> {
    match text.map(|text| serde_json::from_str(&text).unwrap_or(Value::String(text))) {
        None => Vec::new(),
        Some(Value::Array(processes)) => processes,
        Some(other) => vec![other],
    }
}

impl Database {
    /// Every agent with noted processes, of one run or
    /// workspace, or of all. Notes that
    /// cannot be read are left out: see [`Self::damaged_workflow_notes`].
    pub(crate) fn noted_workflow_processes(
        &self,
        run_id: Option<&str>,
        workspace_id: Option<&str>,
    ) -> rusqlite::Result<Vec<NotedProcesses>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.run_id, a.action_id, r.workspace_id, a.bot, a.bot_json,
                    CASE WHEN json_valid(a.bot_json)
                         THEN json_extract(a.bot_json, '$.bot.name') END,
                    r.ended_at IS NOT NULL, a.extra_json -> '$.processes'
             FROM workflow_run_agents a JOIN workflow_runs r ON r.id = a.run_id
             WHERE (?1 IS NULL OR a.run_id = ?1)
               AND (?2 IS NULL OR r.workspace_id = ?2)
               AND CASE WHEN json_valid(a.extra_json)
                        THEN json_type(a.extra_json, '$.processes') IS NOT NULL END
             ORDER BY r.created_at, r.id, a.created_at",
        )?;
        stmt.query_map([run_id, workspace_id], |row| {
            let handle: String = row.get(3)?;
            let name: Option<String> = row.get::<_, Option<String>>(5).unwrap_or_default();
            Ok(NotedProcesses {
                run_id: row.get(0)?,
                action_id: row.get(1)?,
                workspace_id: row.get(2)?,
                bot: name
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| handle.clone()),
                handle,
                bot_config: stored_text(row, 4)?,
                run_over: row.get(6)?,
                processes: list(row.get(7)?),
            })
        })?
        .collect()
    }

    /// Change what is noted of an agent's processes, as it is now. Without any
    /// left, the note goes. Writes nothing when `edit` changed nothing. An
    /// error when the agent's notes cannot be read.
    pub(crate) fn edit_workflow_processes(
        &self,
        run_id: &str,
        action_id: &str,
        edit: impl FnOnce(&mut Vec<Value>),
    ) -> rusqlite::Result<()> {
        let tx = self.workflow_tx()?;
        let noted = tx
            .query_row(
                "SELECT COALESCE(extra_json, '{}') -> '$.processes'
                 FROM workflow_run_agents WHERE run_id = ?1 AND action_id = ?2",
                params![run_id, action_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(noted) = noted else { return Ok(()) };
        let before = list(noted);
        let mut processes = before.clone();
        edit(&mut processes);
        if processes == before {
            return Ok(());
        }
        let noted = (!processes.is_empty()).then(|| Value::from(processes).to_string());
        tx.execute(
            "UPDATE workflow_run_agents
             SET extra_json = CASE WHEN ?3 IS NULL
                     THEN json_remove(COALESCE(extra_json, '{}'), '$.processes')
                     ELSE json_set(COALESCE(extra_json, '{}'), '$.processes', json(?3)) END
             WHERE run_id = ?1 AND action_id = ?2",
            params![run_id, action_id, noted],
        )?;
        tx.commit()
    }
}
