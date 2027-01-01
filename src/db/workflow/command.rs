//! What a run keeps about the commands of its steps, in `extra_json.command`
//! of their actions: that one began, the process, and that nothing of it runs
//! any more (`over`). It stands beside the action's status, because a command
//! can outlive its action: a run that is stopped closes the action at once.
//!
//! What was checked out before it is in `extra_json.command_start`, and the
//! earliest such state the owner was told nothing about in `command_snapshot`.
//! Both stay when the claim is given back.

use rusqlite::{OptionalExtension, Row, params};
use serde_json::Value;

use crate::db::Database;

/// A command that began and is not known to be over.
pub(crate) struct CommandAtWork {
    pub run_id: String,
    pub action_id: String,
    pub workspace_id: String,
    pub step: String,
    pub claimed_by: Option<String>,
    /// The action is settled, or was withdrawn.
    pub closed: bool,
    /// It was seen to run after every try to stop it.
    pub left: bool,
    /// The process, as it was saved. `None` when it was not.
    pub started: Option<Value>,
    /// Which start of the machine it began in.
    pub boot_id: Option<String>,
}

const AT_WORK: &str = "SELECT a.run_id, a.action_id, r.workspace_id, a.step, a.claimed_by,
        a.status <> 'claimed', json_extract(a.extra_json, '$.command.started'),
        json_extract(a.extra_json, '$.command.left') IS NOT NULL,
        json_extract(a.extra_json, '$.command.boot_id')
     FROM workflow_actions a JOIN workflow_runs r ON r.id = a.run_id
     WHERE a.kind = 'run_command'
       AND CASE WHEN json_valid(a.extra_json)
                THEN json_type(a.extra_json, '$.command') = 'object'
                 AND json_extract(a.extra_json, '$.command.over') IS NULL END";

fn at_work(row: &Row<'_>) -> rusqlite::Result<CommandAtWork> {
    let started: Option<String> = row.get(6)?;
    Ok(CommandAtWork {
        run_id: row.get(0)?,
        action_id: row.get(1)?,
        workspace_id: row.get(2)?,
        step: row.get(3)?,
        claimed_by: row.get(4)?,
        closed: row.get(5)?,
        left: row.get(7)?,
        boot_id: row.get(8)?,
        started: started.and_then(|text| serde_json::from_str(&text).ok()),
    })
}

impl Database {
    /// Note that `owner` is about to start the command it claimed. False when
    /// the claim is no longer its own.
    pub(crate) fn note_workflow_command(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
        boot_id: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(COALESCE(extra_json, '{}'), '$.command',
                                       json_object('boot_id', ?4))
             WHERE run_id = ?1 AND action_id = ?2 AND kind = 'run_command'
               AND status = 'claimed' AND claimed_by = ?3",
            params![run_id, action_id, owner, boot_id],
        )?;
        Ok(changed == 1)
    }

    /// Save what is checked out before the command begins (`start`), and the
    /// earliest such state that is untold, which can be the same.
    pub(crate) fn note_workflow_command_snapshot(
        &self,
        run_id: &str,
        action_id: &str,
        untold: &str,
        start: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.command_snapshot', json(?3),
                                       '$.command_start', json(?4))
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.command') IS NOT NULL",
            params![run_id, action_id, untold, start],
        )?;
        Ok(changed == 1)
    }

    /// Both, as [`Self::note_workflow_command_snapshot`] saved them.
    pub(crate) fn workflow_command_snapshots(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<[String; 2]>> {
        let snapshots = self.conn.query_row(
            "SELECT json_extract(extra_json, '$.command_snapshot'),
                    json_extract(extra_json, '$.command_start') FROM workflow_actions
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.command_snapshot') IS NOT NULL",
            params![run_id, action_id],
            |row| Ok([row.get(0)?, row.get(1)?]),
        );
        snapshots.optional()
    }

    /// The first snapshot of a run's commands that was compared with nothing the
    /// owner was told.
    pub(crate) fn untold_workflow_command_snapshot(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        let snapshot = self.conn.query_row(
            "SELECT json_extract(extra_json, '$.command_snapshot') FROM workflow_actions
             WHERE run_id = ?1 AND kind = 'run_command'
               AND json_extract(extra_json, '$.command_snapshot') IS NOT NULL
               AND json_extract(extra_json, '$.command_told') IS NULL
             ORDER BY seq LIMIT 1",
            [run_id],
            |row| row.get(0),
        );
        snapshot.optional()
    }

    /// The owner can see what differs from every snapshot of the run so far.
    pub(crate) fn note_workflow_command_snapshots_told(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.command_told', 1)
             WHERE run_id = ?1 AND kind = 'run_command'
               AND json_extract(extra_json, '$.command_snapshot') IS NOT NULL",
            [run_id],
        )?;
        Ok(())
    }

    /// Add the process of a command that was noted. Also when the action was
    /// withdrawn meanwhile: the process is there.
    pub(crate) fn note_workflow_command_process(
        &self,
        run_id: &str,
        action_id: &str,
        started: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.command.started', json(?3))
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.command') IS NOT NULL",
            params![run_id, action_id, started],
        )?;
        Ok(changed == 1)
    }

    /// Nothing of the command runs any more, as far as anybody can know.
    pub(crate) fn note_workflow_command_over(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.command.over', 1)
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.command') IS NOT NULL",
            params![run_id, action_id],
        )?;
        Ok(())
    }

    /// Every command that is not known to be over, in any workspace.
    pub(crate) fn workflow_commands_at_work(&self) -> rusqlite::Result<Vec<CommandAtWork>> {
        let mut stmt = self.conn.prepare(&format!("{AT_WORK} ORDER BY a.seq"))?;
        stmt.query_map([], at_work)?.collect()
    }

    /// The command of one action, if it is not known to be over.
    pub(crate) fn workflow_command_at_work(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<CommandAtWork>> {
        let sql = format!("{AT_WORK} AND a.run_id = ?1 AND a.action_id = ?2");
        self.conn
            .query_row(&sql, params![run_id, action_id], at_work)
            .optional()
    }

    /// Whether `owner` still has the claim on an action.
    pub(crate) fn holds_workflow_action(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM workflow_actions
                            WHERE run_id = ?1 AND action_id = ?2
                              AND status = 'claimed' AND claimed_by = ?3)",
            params![run_id, action_id, owner],
            |row| row.get(0),
        )
    }

    /// Something of the command runs and could not be stopped. `started` is its
    /// process, in case saving it did not work before.
    pub(crate) fn note_workflow_command_left(
        &self,
        run_id: &str,
        action_id: &str,
        started: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions
             SET extra_json = json_set(extra_json, '$.command.left', 1, '$.command.started',
                     json(COALESCE(?3, json_extract(extra_json, '$.command.started'), 'null')))
             WHERE run_id = ?1 AND action_id = ?2
               AND json_extract(extra_json, '$.command') IS NOT NULL",
            params![run_id, action_id, started],
        )?;
        Ok(())
    }

    /// Give up the claim on a command that was not started, so that it can be
    /// claimed anew. Its snapshot stays: entering a devshell to look up the
    /// program may have changed files.
    pub(crate) fn unclaim_workflow_command(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workflow_actions SET status = 'pending', claimed_by = NULL, claimed_at = NULL,
                 extra_json = json_remove(extra_json, '$.command')
             WHERE run_id = ?1 AND action_id = ?2 AND kind = 'run_command'
               AND status = 'claimed' AND claimed_by = ?3",
            params![run_id, action_id, owner],
        )?;
        Ok(())
    }

    /// Whether a run of the workspace that began before `run_id` has a command
    /// or a source control action that is not done.
    pub(crate) fn workflow_command_called_before(
        &self,
        workspace_id: &str,
        run_id: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM workflow_runs me
                 JOIN workflow_runs r ON r.workspace_id = ?1
                  AND (r.created_at, r.rowid) < (me.created_at, me.rowid)
                 JOIN workflow_actions a ON a.run_id = r.id
                 WHERE me.id = ?2 AND r.ended_at IS NULL
                   AND a.kind IN ('run_command', 'run_scm')
                   AND a.status IN ('pending', 'claimed'))",
            params![workspace_id, run_id],
            |row| row.get(0),
        )
    }
}
