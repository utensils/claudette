//! Which runs are not over, and what sleep does to them.

use rusqlite::{Connection, OptionalExtension};

use super::WorkflowTx;
use crate::db::Database;

/// Whether the run `r` is a workflow's, and not one of bots called from a
/// chat. One that does not say what it is counts as a workflow's: it then
/// keeps others out instead of letting two in.
const OF_WORKFLOW: &str = "(r.extra_json IS NOT NULL
      AND CASE WHEN json_valid(r.extra_json)
               THEN json_extract(r.extra_json, '$.workflow') IS NOT NULL ELSE 1 END)";

/// Whether the run `r` of a workflow waits for the owner with nothing at work,
/// so that it can sleep with its workspace.
fn only_waits() -> String {
    format!(
        "({OF_WORKFLOW} AND r.status = 'needs_owner'
          AND NOT EXISTS (SELECT 1 FROM workflow_run_agents a
                          WHERE a.run_id = r.id AND a.finished_at IS NULL)
          AND NOT EXISTS (SELECT 1 FROM workflow_actions x
                          WHERE x.run_id = r.id AND x.status IN ('pending', 'claimed')
                            AND x.kind <> 'ask_owner'))"
    )
}

fn active_in(conn: &Connection, workspace_id: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        &format!(
            "SELECT r.id FROM workflow_runs r
             WHERE r.ended_at IS NULL AND r.workspace_id = ?1 AND {OF_WORKFLOW}
             ORDER BY r.created_at, r.id LIMIT 1"
        ),
        [workspace_id],
        |row| row.get(0),
    )
    .optional()
}

impl WorkflowTx<'_> {
    /// The workflow that runs in the workspace, as it is until this commits.
    pub fn active_workflow_in(&self, workspace_id: &str) -> rusqlite::Result<Option<String>> {
        active_in(self, workspace_id)
    }
}

impl Database {
    /// The run of a workflow in the workspace that is not over, if there is
    /// one.
    pub(crate) fn active_workflow_in(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        active_in(&self.conn, workspace_id)
    }

    /// The runs that are not over and end when their workspace is put to
    /// sleep.
    pub(crate) fn workflow_runs_sleep_ends(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT r.id FROM workflow_runs r
             WHERE r.ended_at IS NULL AND r.workspace_id = ?1 AND NOT {}
             ORDER BY r.created_at, r.id",
            only_waits()
        ))?;
        stmt.query_map([workspace_id], |row| row.get(0))?.collect()
    }

    /// Active runs whose workspace, whose chat, or the chat of an agent still
    /// at work was archived, or whose workspace is asleep, unless they only
    /// wait for the owner there.
    pub(crate) fn abandoned_workflow_runs(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT r.id FROM workflow_runs r WHERE r.ended_at IS NULL
               AND (EXISTS (SELECT 1 FROM workspaces w
                            WHERE w.id = r.workspace_id
                              AND (w.status = 'archived'
                                   OR (w.sleeping = 1 AND NOT {})))
                    OR EXISTS (SELECT 1 FROM chat_sessions s
                               WHERE s.id = r.origin_session_id AND s.status = 'archived')
                    OR EXISTS (SELECT 1 FROM workflow_run_agents a
                               JOIN chat_sessions s ON s.id = a.chat_session_id
                               WHERE a.run_id = r.id AND a.finished_at IS NULL
                                 AND s.status = 'archived'))
             ORDER BY r.created_at, r.id",
            only_waits()
        ))?;
        stmt.query_map([], |row| row.get(0))?.collect()
    }
}
