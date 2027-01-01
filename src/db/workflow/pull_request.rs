//! What a run keeps about the pull request of a step, in
//! `extra_json.pull_request` of its action: that somebody began, how far it is
//! (`progress`), and that nothing of it is at work any more (`over`). As for a
//! [command](super::command) it can outlive the action's own status.

use rusqlite::{OptionalExtension, params};

use crate::db::Database;

/// A pull request that somebody began, and that is not known to be over.
pub(crate) struct PullRequestAtWork {
    pub run_id: String,
    pub action_id: String,
    pub workspace_id: String,
    pub step: String,
    pub claimed_by: Option<String>,
    /// The action is settled, or was withdrawn.
    pub closed: bool,
    /// As it was saved.
    pub progress: Option<String>,
}

impl Database {
    /// Note that `owner` is at work on the pull request it claimed. What is
    /// known of an earlier try stays. False when the claim is no longer its
    /// own.
    pub(crate) fn note_workflow_pull_request(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_remove(
                     json_insert(COALESCE(extra_json, '{}'), '$.pull_request', json('{}')),
                     '$.pull_request.over')
             WHERE run_id = ?1 AND action_id = ?2 AND kind = 'run_scm'
               AND status = 'claimed' AND claimed_by = ?3",
            params![run_id, action_id, owner],
        )?;
        Ok(changed == 1)
    }

    /// Save how far a pull request is. With an `owner` only while that one has
    /// the claim; without, whatever became of the action, for what is so
    /// already.
    pub(crate) fn save_workflow_pull_request(
        &self,
        run_id: &str,
        action_id: &str,
        progress: &str,
        owner: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.pull_request.progress', json(?3))
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.pull_request') IS NOT NULL
               AND (?4 IS NULL OR (status = 'claimed' AND claimed_by = ?4))",
            params![run_id, action_id, progress, owner],
        )?;
        Ok(changed == 1)
    }

    /// `None` when nobody began. Otherwise how far it is, as far as anything was
    /// saved.
    pub(crate) fn workflow_pull_request_noted(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<Option<String>>> {
        self.conn
            .query_row(
                "SELECT json_extract(extra_json, '$.pull_request.progress') FROM workflow_actions
                 WHERE run_id = ?1 AND action_id = ?2
                   AND json_extract(extra_json, '$.pull_request') IS NOT NULL",
                params![run_id, action_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// How far the pull request of an action is, if anything was saved.
    pub(crate) fn workflow_pull_request(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        Ok((self.workflow_pull_request_noted(run_id, action_id)?).flatten())
    }

    /// The same of the last source control action before `action_id` that saved
    /// anything, whatever step it was for. One that saved nothing did not get as
    /// far as to look.
    pub(crate) fn workflow_pull_request_before(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        let progress = self.conn.query_row(
            "SELECT json_extract(extra_json, '$.pull_request.progress') FROM workflow_actions
             WHERE run_id = ?1 AND kind = 'run_scm'
               AND json_extract(extra_json, '$.pull_request.progress') IS NOT NULL
               AND seq < (SELECT seq FROM workflow_actions WHERE run_id = ?1 AND action_id = ?2)
             ORDER BY seq DESC LIMIT 1",
            params![run_id, action_id],
            |row| row.get(0),
        );
        Ok(progress.optional()?.flatten())
    }

    /// Save how it ended, for an action that another event closed.
    pub(crate) fn save_workflow_pull_request_end(
        &self,
        run_id: &str,
        action_id: &str,
        end: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions SET result_json = ?3
             WHERE run_id = ?1 AND action_id = ?2 AND kind = 'run_scm'
               AND status NOT IN ('pending', 'claimed') AND result_json IS NULL",
            params![run_id, action_id, end],
        )?;
        Ok(())
    }

    /// Whether nobody is at work on it now: its action is closed and nothing of
    /// it is left, or its run waits for the workspace's turn.
    pub(crate) fn workflow_pull_request_rests(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM workflow_actions a JOIN workflow_runs r ON r.id = a.run_id
                 WHERE a.run_id = ?1 AND a.action_id = ?2
                   AND (r.waiting_for IS NOT NULL
                        OR (a.status NOT IN ('pending', 'claimed')
                            AND json_extract(a.extra_json, '$.pull_request.over') IS NOT NULL)))",
            params![run_id, action_id],
            |row| row.get(0),
        )
    }

    /// Nothing of `owner` is at work on it any more. Does nothing once somebody
    /// else has taken over the claim.
    pub(crate) fn note_workflow_pull_request_over(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.pull_request.over', 1)
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.pull_request') IS NOT NULL
               AND (status <> 'claimed' OR claimed_by = ?3)",
            params![run_id, action_id, owner],
        )?;
        Ok(())
    }

    /// Every pull request that is not known to be over, in any workspace.
    pub(crate) fn workflow_pull_requests_at_work(
        &self,
    ) -> rusqlite::Result<Vec<PullRequestAtWork>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.run_id, a.action_id, r.workspace_id, a.step, a.claimed_by,
                    a.status <> 'claimed', json_extract(a.extra_json, '$.pull_request.progress')
             FROM workflow_actions a JOIN workflow_runs r ON r.id = a.run_id
             WHERE a.kind = 'run_scm'
               AND CASE WHEN json_valid(a.extra_json)
                        THEN json_type(a.extra_json, '$.pull_request') = 'object'
                         AND json_extract(a.extra_json, '$.pull_request.over') IS NULL END
             ORDER BY a.seq",
        )?;
        let at_work = |row: &rusqlite::Row<'_>| {
            Ok(PullRequestAtWork {
                run_id: row.get(0)?,
                action_id: row.get(1)?,
                workspace_id: row.get(2)?,
                step: row.get(3)?,
                claimed_by: row.get(4)?,
                closed: row.get(5)?,
                progress: row.get(6)?,
            })
        };
        stmt.query_map([], at_work)?.collect()
    }
}
