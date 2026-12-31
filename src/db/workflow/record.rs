//! What a run keeps beside its state: a report whose changes are not committed
//! yet, the commit being made, what the owner answered, and what a command left.

use std::collections::HashMap;

use rusqlite::types::ValueRef;
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value};

use super::{AgentAtWork, conversion, json, stored_text};
use crate::db::Database;
use crate::model::workflow::OwnerAnswer;

type Notes = Result<Map<String, Value>, String>;

impl Database {
    /// Keep the report of an agent whose changes are to be committed before it
    /// counts. False when it has one, or is over. `visit` is the one the report
    /// is from, if a bot of an earlier one did the work.
    pub(crate) fn keep_workflow_report(
        &self,
        run_id: &str,
        action_id: &str,
        report: &str,
        visit: Option<u32>,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_run_agents
             SET extra_json = json_set(COALESCE(extra_json, '{}'), '$.reported', json(?3),
                                       '$.worked_at', ?4)
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL
               AND json_extract(COALESCE(extra_json, '{}'), '$.reported') IS NULL",
            params![run_id, action_id, report, visit],
        )?;
        Ok(changed == 1)
    }

    /// The report [`Self::keep_workflow_report`] kept, while its agent is open.
    pub(crate) fn kept_workflow_report(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<Value>> {
        let (open, notes) = self.agent_notes(run_id, action_id)?;
        let kept = notes.map_err(|e| conversion(0, e))?.remove("reported");
        Ok(kept.filter(|_| open))
    }

    /// The agents of a run that only committed what a bot of an earlier visit
    /// did, each with that visit.
    pub(crate) fn workflow_work_visits(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<HashMap<String, u32>> {
        let mut stmt = self.conn.prepare(
            "SELECT action_id, json_extract(extra_json, '$.worked_at') FROM workflow_run_agents
             WHERE run_id = ?1 AND CASE WHEN json_valid(extra_json)
                   THEN json_type(extra_json, '$.worked_at') = 'integer' END",
        )?;
        stmt.query_map([run_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// Note what is about to be committed for an agent, over what was noted.
    pub(crate) fn note_workflow_commit(
        &self,
        run_id: &str,
        action_id: &str,
        commit: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_run_agents
             SET extra_json = json_set(COALESCE(extra_json, '{}'), '$.committing', json(?3))
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL",
            params![run_id, action_id, commit],
        )?;
        Ok(changed == 1)
    }

    /// Add the process that makes the commit [`Self::note_workflow_commit`]
    /// noted.
    pub(crate) fn note_workflow_commit_process(
        &self,
        run_id: &str,
        action_id: &str,
        process: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_run_agents
             SET extra_json = json_set(extra_json, '$.committing.process', json(?3))
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL
               AND json_extract(extra_json, '$.committing') IS NOT NULL",
            params![run_id, action_id, process],
        )?;
        Ok(changed == 1)
    }

    /// What was noted last, also when the agent is over.
    pub(crate) fn noted_workflow_commit(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<Value>> {
        let (_, notes) = self.agent_notes(run_id, action_id)?;
        Ok(notes.map_err(|e| conversion(0, e))?.remove("committing"))
    }

    /// Why the notes of an agent cannot be read, if so. Nothing can be kept in
    /// them any more either.
    pub(crate) fn damaged_workflow_notes(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        Ok(self.agent_notes(run_id, action_id)?.1.err())
    }

    /// Whether the agent is still open, and its notes or what is wrong with
    /// them.
    fn agent_notes(&self, run_id: &str, action_id: &str) -> rusqlite::Result<(bool, Notes)> {
        let found = self.conn.query_row(
            "SELECT finished_at IS NULL, extra_json FROM workflow_run_agents
             WHERE run_id = ?1 AND action_id = ?2",
            params![run_id, action_id],
            |row| {
                let notes = match row.get_ref(1)? {
                    ValueRef::Null => Ok(Map::new()),
                    _ => stored_text(row, 1)?
                        .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string())),
                };
                Ok((row.get(0)?, notes))
            },
        );
        Ok(found.optional()?.unwrap_or((false, Ok(Map::new()))))
    }

    /// Whether `owner` still has the claim on an agent that is not over.
    pub(crate) fn holds_workflow_agent(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM workflow_run_agents a
                            JOIN workflow_actions x
                              ON x.run_id = a.run_id AND x.action_id = a.action_id
                            WHERE a.run_id = ?1 AND a.action_id = ?2 AND a.finished_at IS NULL
                              AND x.status = 'claimed' AND x.claimed_by = ?3)",
            params![run_id, action_id, owner],
            |row| row.get(0),
        )
    }

    /// The agents of a workspace that were given a session, or whose changes
    /// are being committed, and have not finished, except those whose run waits
    /// for something first.
    pub(crate) fn workflow_agents_at_work(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Vec<AgentAtWork>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.run_id, a.action_id, COALESCE(a.chat_session_id, ''), x.claimed_by,
                    CASE WHEN json_valid(a.bot_json)
                         THEN json_extract(a.bot_json, '$.bot.name') END,
                    a.bot, a.bot_json
             FROM workflow_runs r
             JOIN workflow_run_agents a ON a.run_id = r.id
             JOIN workflow_actions x ON x.run_id = a.run_id AND x.action_id = a.action_id
             WHERE r.workspace_id = ?1 AND r.ended_at IS NULL AND r.waiting_for IS NULL
               AND (a.chat_session_id IS NOT NULL
                    OR CASE WHEN json_valid(a.extra_json)
                            THEN json_extract(a.extra_json, '$.reported') IS NOT NULL END)
               AND a.finished_at IS NULL AND x.status = 'claimed'
             ORDER BY r.created_at, r.id",
        )?;
        stmt.query_map([workspace_id], |row| {
            let name: Option<String> = row.get::<_, Option<String>>(4).unwrap_or_default();
            Ok(AgentAtWork {
                run_id: row.get(0)?,
                action_id: row.get(1)?,
                session_id: row.get(2)?,
                claimed_by: row.get(3)?,
                bot: match name.filter(|n| !n.trim().is_empty()) {
                    Some(name) => name,
                    None => row.get(5)?,
                },
                bot_config: stored_text(row, 6)?,
            })
        })?
        .collect()
    }

    /// What the owner answered in a run, in order.
    pub fn list_workflow_answers(&self, run_id: &str) -> rusqlite::Result<Vec<OwnerAnswer>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.action_id, a.step, a.result_json, e.event_json, e.created_at
             FROM workflow_actions a
             JOIN workflow_events e ON e.run_id = a.run_id AND e.event_json LIKE '%\"answered\"%'
              AND CASE WHEN json_valid(e.event_json)
                       THEN json_extract(e.event_json, '$.type') = 'answered'
                        AND json_extract(e.event_json, '$.action') = a.action_id END
             WHERE a.run_id = ?1 AND a.kind = 'ask_owner' ORDER BY e.seq",
        )?;
        stmt.query_map([run_id], |row| {
            let result: Option<String> = row.get(2)?;
            let result = result.map(|r| json(2, &r)).transpose()?;
            let event = json(3, &row.get::<_, String>(3)?)?;
            let text = |value: &Value| value.as_str().map(str::to_string);
            Ok(OwnerAnswer {
                action_id: row.get(0)?,
                step: row.get(1)?,
                answer: text(&event["answer"])
                    .ok_or_else(|| conversion(3, "an answer without its text"))?,
                comment: result.and_then(|r| text(&r["comment"])),
                answered_at: row.get(4)?,
            })
        })?
        .collect()
    }

    /// What was saved with an action's result.
    pub(crate) fn workflow_action_result(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        let result = self.conn.query_row(
            "SELECT result_json FROM workflow_actions WHERE run_id = ?1 AND action_id = ?2",
            params![run_id, action_id],
            |row| row.get(0),
        );
        Ok(result.optional()?.flatten())
    }
}
