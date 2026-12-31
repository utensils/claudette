//! SQL for workflow runs. The rules are in `crate::workflow::store`; nothing
//! else may write these tables' state, events or actions.
//!
//! No statement here updates `definition_json`, `bots_json`, `bot_json`,
//! `action_json` or an event: those are copies, fixed when they are written.

use std::ops::Deref;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::model::workflow::{
    WorkflowAgentStatus, WorkflowOriginKind, WorkflowRun, WorkflowRunAgent, WorkflowRunStatus,
};

use super::{Database, retry_on_busy};

const RUN_COLUMNS: &str = "id, workspace_id, origin_kind, origin_session_id, origin_message_id, message, quote, status, waiting_for, end_reason, error, created_at, updated_at, ended_at";
const AGENT_COLUMNS: &str = "run_id, action_id, step, visit, round, attempt, bot, bot_json, chat_session_id, commit_sha, result_commit_sha, status, deadline, outcome, report_json, error, created_at, started_at, finished_at";

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// Text as stored, or why it is not text. Kept apart from a database error:
/// damaged text ends the run, a busy database does not.
pub(crate) type StoredText = Result<String, String>;

fn stored_text(row: &Row<'_>, index: usize) -> rusqlite::Result<StoredText> {
    let value = row.get_ref(index)?;
    Ok(value
        .as_str()
        .map(str::to_string)
        .map_err(|e| e.to_string()))
}

/// Text that does not parse is an error, never a default.
fn parsed<T>(
    row: &Row<'_>,
    index: usize,
    parse: impl FnOnce(&str) -> Option<T>,
) -> rusqlite::Result<T> {
    let text: String = row.get(index)?;
    parse(&text).ok_or_else(|| conversion(index, format!("unknown value {text:?}")))
}

fn conversion(
    index: usize,
    error: impl Into<Box<dyn std::error::Error + Send + Sync>>,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
}

fn json(index: usize, text: &str) -> rusqlite::Result<serde_json::Value> {
    serde_json::from_str(text).map_err(|e| conversion(index, e))
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<WorkflowRun> {
    Ok(WorkflowRun {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        origin_kind: parsed(row, 2, WorkflowOriginKind::parse)?,
        origin_session_id: row.get(3)?,
        origin_message_id: row.get(4)?,
        message: row.get(5)?,
        quote: row.get(6)?,
        status: parsed(row, 7, WorkflowRunStatus::parse)?,
        waiting_for: row.get(8)?,
        end_reason: row.get(9)?,
        error: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        ended_at: row.get(13)?,
    })
}

fn read_agent(row: &Row<'_>) -> rusqlite::Result<WorkflowRunAgent> {
    let bot: String = row.get(7)?;
    let report: Option<String> = row.get(14)?;
    Ok(WorkflowRunAgent {
        run_id: row.get(0)?,
        action_id: row.get(1)?,
        step: row.get(2)?,
        visit: row.get(3)?,
        round: row.get(4)?,
        attempt: row.get(5)?,
        bot: row.get(6)?,
        bot_config: json(7, &bot)?,
        chat_session_id: row.get(8)?,
        commit: row.get(9)?,
        result_commit: row.get(10)?,
        status: parsed(row, 11, WorkflowAgentStatus::parse)?,
        deadline: row.get(12)?,
        outcome: row.get(13)?,
        report: report.map(|r| json(14, &r)).transpose()?,
        error: row.get(15)?,
        created_at: row.get(16)?,
        started_at: row.get(17)?,
        finished_at: row.get(18)?,
    })
}

/// What a run is made of, exactly as stored.
pub(crate) struct StoredRun {
    pub over: bool,
    pub definition: StoredText,
    pub bots: StoredText,
    /// `None` when it is not a number.
    pub state_version: Option<i64>,
    pub state: StoredText,
}

fn stored_run(conn: &Connection, run_id: &str) -> rusqlite::Result<Option<StoredRun>> {
    conn.query_row(
        "SELECT ended_at IS NOT NULL, definition_json, bots_json, state_version, state_json
         FROM workflow_runs WHERE id = ?1",
        [run_id],
        |row| {
            Ok(StoredRun {
                over: row.get(0)?,
                definition: stored_text(row, 1)?,
                bots: stored_text(row, 2)?,
                state_version: match row.get_ref(3)? {
                    ValueRef::Integer(version) => Some(version),
                    _ => None,
                },
                state: stored_text(row, 4)?,
            })
        },
    )
    .optional()
}

/// A stored action: `(run id, action id, action as JSON)`.
pub(crate) type StoredAction = (String, String, StoredText);

fn read_action(row: &Row<'_>) -> rusqlite::Result<StoredAction> {
    Ok((row.get(0)?, row.get(1)?, stored_text(row, 2)?))
}

/// An action that is not closed.
pub(crate) struct OpenActionRow {
    pub action: StoredAction,
    pub claimed: bool,
    pub claimed_by: Option<String>,
    /// For a `cancel`: who claimed the action it cancels, if anybody did.
    pub target_claimed_by: Option<String>,
}

pub(crate) struct NewRunRow<'a> {
    pub id: &'a str,
    pub workspace_id: &'a str,
    pub origin_kind: WorkflowOriginKind,
    pub origin_session_id: Option<&'a str>,
    pub origin_message_id: Option<&'a str>,
    pub message: Option<&'a str>,
    pub quote: Option<&'a str>,
    pub definition: &'a str,
    pub bots: &'a str,
    pub state_version: i64,
    pub state: &'a str,
    pub status: WorkflowRunStatus,
}

pub(crate) struct NewAgentRow<'a> {
    pub action_id: &'a str,
    pub step: &'a str,
    pub visit: u32,
    pub attempt: u32,
    pub bot: &'a str,
    pub bot_config: &'a str,
    pub commit: Option<&'a str>,
}

/// How one agent's try ended.
pub(crate) struct AgentEnd<'a> {
    pub status: WorkflowAgentStatus,
    pub outcome: Option<&'a str>,
    pub commit: Option<&'a str>,
    pub report: Option<&'a str>,
    pub error: Option<&'a str>,
}

/// One change to one run. It holds the write lock from the start, before
/// anything is read, so what it read is still true when it writes. Dropping it
/// without [`Self::commit`] undoes everything.
pub(crate) struct WorkflowTx<'a> {
    tx: Transaction<'a>,
    now: String,
}

impl Deref for WorkflowTx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.tx
    }
}

impl WorkflowTx<'_> {
    pub fn commit(self) -> rusqlite::Result<()> {
        self.tx.commit()
    }

    pub fn stored_run(&self, run_id: &str) -> rusqlite::Result<Option<StoredRun>> {
        stored_run(self, run_id)
    }

    /// Save the state that the event `seq` led to, after everything else that
    /// follows from it. A run that moved on no longer waits. One whose agent
    /// from before the event is still open does, for the same as before.
    pub fn save_state(
        &self,
        run_id: &str,
        seq: i64,
        state: &str,
        status: WorkflowRunStatus,
        over: bool,
    ) -> rusqlite::Result<()> {
        let changed = self.execute(
            "UPDATE workflow_runs SET state_json = ?2, status = ?3, updated_at = ?4,
                 ended_at = CASE WHEN ?5 THEN ?4 END,
                 waiting_for = CASE WHEN NOT ?5 AND EXISTS (
                     SELECT 1 FROM workflow_run_agents a
                     JOIN workflow_actions x ON x.run_id = a.run_id AND x.action_id = a.action_id
                     WHERE a.run_id = ?1 AND a.finished_at IS NULL AND x.event_seq < ?6
                 ) THEN waiting_for END
             WHERE id = ?1 AND ended_at IS NULL",
            params![run_id, state, status.as_str(), self.now, over, seq],
        )?;
        expect_one(changed)
    }

    /// End a run that cannot go on, leaving what is stored as it is. Does
    /// nothing to a run that is already over.
    pub fn fail_run(&self, run_id: &str, reason: &str, error: &str) -> rusqlite::Result<()> {
        self.execute(
            "UPDATE workflow_runs SET status = ?2, end_reason = ?3, error = ?4,
                 waiting_for = NULL, updated_at = ?5, ended_at = ?5
             WHERE id = ?1 AND ended_at IS NULL",
            params![
                run_id,
                WorkflowRunStatus::Failed.as_str(),
                reason,
                error,
                self.now
            ],
        )?;
        Ok(())
    }

    /// Add an event after the run's last one. Returns its number.
    pub fn append_event(&self, run_id: &str, event: &str) -> rusqlite::Result<i64> {
        self.query_row(
            "INSERT INTO workflow_events (run_id, seq, event_json, created_at)
             SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2, ?3 FROM workflow_events WHERE run_id = ?1
             RETURNING seq",
            params![run_id, event, self.now],
            |row| row.get(0),
        )
    }

    /// A plain insert: an id the run already used is an error.
    pub fn insert_action(
        &self,
        run_id: &str,
        event_seq: i64,
        (id, step, kind): (&str, &str, &str),
        action: &str,
    ) -> rusqlite::Result<()> {
        self.execute(
            "INSERT INTO workflow_actions
                 (run_id, action_id, event_seq, step, kind, action_json, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![run_id, id, event_seq, step, kind, action, self.now],
        )?;
        Ok(())
    }

    /// Close an open action. False when it is not open.
    pub fn settle_action(
        &self,
        run_id: &str,
        action_id: &str,
        status: &str,
        result: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = self.execute(
            "UPDATE workflow_actions SET status = ?3, result_json = ?4, settled_at = ?5
             WHERE run_id = ?1 AND action_id = ?2 AND status IN ('pending', 'claimed')",
            params![run_id, action_id, status, result, self.now],
        )?;
        Ok(changed == 1)
    }

    pub fn insert_agent(&self, run_id: &str, agent: &NewAgentRow<'_>) -> rusqlite::Result<()> {
        self.execute(
            "INSERT INTO workflow_run_agents
                 (run_id, action_id, step, visit, round, attempt, bot, bot_json, commit_sha,
                  status, created_at)
             SELECT ?1, ?2, ?3, ?4, COUNT(DISTINCT visit) + 1, ?5, ?6, ?7, ?8, 'pending', ?9
             FROM workflow_run_agents WHERE run_id = ?1 AND step = ?3 AND visit <> ?4",
            params![
                run_id,
                agent.action_id,
                agent.step,
                agent.visit,
                agent.attempt,
                agent.bot,
                agent.bot_config,
                agent.commit,
                self.now
            ],
        )?;
        Ok(())
    }

    /// Close an agent's try. False when the action runs no agent, or it is
    /// over.
    pub fn settle_agent(
        &self,
        run_id: &str,
        action_id: &str,
        end: &AgentEnd<'_>,
    ) -> rusqlite::Result<bool> {
        let changed = self.execute(
            "UPDATE workflow_run_agents SET status = ?3, outcome = ?4, result_commit_sha = ?5,
                 report_json = ?6, error = ?7, finished_at = ?8
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL",
            params![
                run_id,
                action_id,
                end.status.as_str(),
                end.outcome,
                end.commit,
                end.report,
                end.error,
                self.now
            ],
        )?;
        Ok(changed == 1)
    }

    /// The one way out of `pending` for an action that is to be carried out.
    /// `None` when somebody has it already, or it was withdrawn.
    pub fn claim_action(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<Option<StoredText>> {
        self.query_row(
            "UPDATE workflow_actions SET status = 'claimed', claimed_by = ?3, claimed_at = ?4
             WHERE run_id = ?1 AND action_id = ?2 AND status = 'pending'
             RETURNING action_json",
            params![run_id, action_id, owner, self.now],
            |row| stored_text(row, 0),
        )
        .optional()
    }

    /// Give `from`'s claims to `to`, in the order the actions were asked for.
    pub fn move_claims(&self, from: &str, to: &str) -> rusqlite::Result<Vec<StoredAction>> {
        // Listed first: RETURNING promises no order. Nobody can write between.
        let claims = self
            .prepare(
                "SELECT run_id, action_id, action_json FROM workflow_actions
                 WHERE status = 'claimed' AND claimed_by = ?1 ORDER BY seq",
            )?
            .query_map([from], read_action)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        self.execute(
            "UPDATE workflow_actions SET claimed_by = ?2, claimed_at = ?3
             WHERE status = 'claimed' AND claimed_by = ?1",
            params![from, to, self.now],
        )?;
        Ok(claims)
    }
}

fn expect_one(changed: usize) -> rusqlite::Result<()> {
    match changed {
        1 => Ok(()),
        n => Err(rusqlite::Error::StatementChangedRows(n)),
    }
}

/// An agent at work, for whoever needs to know whose turn it is.
pub(crate) struct AgentAtWork {
    pub run_id: String,
    pub action_id: String,
    pub session_id: String,
    pub claimed_by: Option<String>,
    /// The bot's name, or its handle without one.
    pub bot: String,
}

impl Database {
    pub(crate) fn workflow_tx(&self) -> rusqlite::Result<WorkflowTx<'_>> {
        let tx = retry_on_busy(|| {
            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
        })?;
        Ok(WorkflowTx { tx, now: now() })
    }

    pub(crate) fn stored_workflow_run(&self, run_id: &str) -> rusqlite::Result<Option<StoredRun>> {
        stored_run(&self.conn, run_id)
    }

    pub(crate) fn insert_workflow_run(&self, run: &NewRunRow<'_>) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO workflow_runs
                 (id, workspace_id, origin_kind, origin_session_id, origin_message_id, message,
                  quote, definition_json, bots_json, state_version, state_json, status,
                  created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13)",
            params![
                run.id,
                run.workspace_id,
                run.origin_kind.as_str(),
                run.origin_session_id,
                run.origin_message_id,
                run.message,
                run.quote,
                run.definition,
                run.bots,
                run.state_version,
                run.state,
                run.status.as_str(),
                now()
            ],
        )?;
        Ok(())
    }

    pub fn get_workflow_run(&self, run_id: &str) -> rusqlite::Result<Option<WorkflowRun>> {
        self.conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM workflow_runs WHERE id = ?1"),
                [run_id],
                read_run,
            )
            .optional()
    }

    /// A workspace's runs, oldest first.
    pub fn list_workflow_runs(&self, workspace_id: &str) -> rusqlite::Result<Vec<WorkflowRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM workflow_runs WHERE workspace_id = ?1
             ORDER BY created_at, id"
        ))?;
        stmt.query_map([workspace_id], read_run)?.collect()
    }

    /// Runs that are not over, oldest first. Only ids, so that one run that
    /// cannot be read does not hide the others.
    pub fn active_workflow_run_ids(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM workflow_runs WHERE ended_at IS NULL ORDER BY created_at, id",
        )?;
        stmt.query_map([], |row| row.get::<_, String>(0))?.collect()
    }

    /// The active workspaces with a run that waits for the owner, the longest
    /// waiting first. Cheap, because few runs are not over: the tray asks this
    /// on every change of an agent.
    pub fn workspaces_asking_owner(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT r.workspace_id FROM workflow_runs r
             JOIN workspaces w ON w.id = r.workspace_id AND w.status = 'active'
             WHERE r.ended_at IS NULL AND r.status = ?1
             GROUP BY r.workspace_id ORDER BY min(r.updated_at), r.workspace_id",
        )?;
        let asking = WorkflowRunStatus::NeedsOwner.as_str();
        stmt.query_map([asking], |row| row.get(0))?.collect()
    }

    /// Every try of every agent of a run, in the order they were asked for.
    pub fn list_workflow_run_agents(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<Vec<WorkflowRunAgent>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {AGENT_COLUMNS} FROM workflow_run_agents WHERE run_id = ?1
             ORDER BY (SELECT seq FROM workflow_actions a
                       WHERE a.run_id = workflow_run_agents.run_id
                         AND a.action_id = workflow_run_agents.action_id)"
        ))?;
        stmt.query_map([run_id], read_agent)?.collect()
    }

    /// Say what a run waits for before it can go on, or that it no longer
    /// waits. False when the run is over.
    pub fn set_workflow_run_waiting(
        &self,
        run_id: &str,
        waiting_for: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_runs SET waiting_for = ?2, updated_at = ?3
             WHERE id = ?1 AND ended_at IS NULL",
            params![run_id, waiting_for, now()],
        )?;
        Ok(changed == 1)
    }

    /// Record the chat session of the agent `owner` claimed, and when its time
    /// is up. Do this before the first message is sent: after a crash, a
    /// session here is how to tell that the agent may already be at work.
    /// False when the claim is no longer `owner`'s or the agent is over.
    pub(crate) fn set_workflow_agent_session(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
        chat_session_id: &str,
        deadline: Option<&str>,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_run_agents SET chat_session_id = ?4, deadline = ?5,
                 status = 'running', started_at = COALESCE(started_at, ?6)
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL
               AND EXISTS (SELECT 1 FROM workflow_actions
                           WHERE run_id = ?1 AND action_id = ?2
                             AND status = 'claimed' AND claimed_by = ?3)",
            params![run_id, action_id, owner, chat_session_id, deadline, now()],
        )?;
        Ok(changed == 1)
    }

    /// Close a `cancel` action `owner` claimed and carried out. Every other
    /// kind closes with the event that brings its result.
    pub(crate) fn finish_workflow_cancel(
        &self,
        run_id: &str,
        action_id: &str,
        owner: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_actions SET status = 'done', settled_at = ?4
             WHERE run_id = ?1 AND action_id = ?2 AND kind = 'cancel'
               AND status = 'claimed' AND claimed_by = ?3",
            params![run_id, action_id, owner, now()],
        )?;
        Ok(changed == 1)
    }

    pub(crate) fn pending_workflow_actions(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<Vec<StoredAction>> {
        let mut stmt = self.conn.prepare(
            "SELECT run_id, action_id, action_json FROM workflow_actions
             WHERE run_id = ?1 AND status = 'pending' ORDER BY seq",
        )?;
        stmt.query_map([run_id], read_action)?.collect()
    }

    /// The result of a run's newest question to a plugin about which agents to
    /// run. `None` when there was none, or it has no answer.
    pub(crate) fn last_workflow_choice(&self, run_id: &str) -> rusqlite::Result<Option<String>> {
        let newest = self.conn.query_row(
            "SELECT result_json FROM workflow_actions
             WHERE run_id = ?1 AND kind = 'choose_agents' ORDER BY seq DESC LIMIT 1",
            [run_id],
            |row| row.get(0),
        );
        Ok(newest.optional()?.flatten())
    }

    /// Every action of every run that is not closed, in the order they were
    /// asked for. Also of runs that are over: a `cancel` outlives its run.
    pub(crate) fn open_workflow_actions(&self) -> rusqlite::Result<Vec<OpenActionRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.run_id, a.action_id, a.action_json, a.status = 'claimed', a.claimed_by,
                    t.claimed_by
             FROM workflow_actions a
             LEFT JOIN workflow_actions t
                 ON a.kind = 'cancel' AND t.run_id = a.run_id
                AND a.action_id = 'cancel/' || t.action_id
             WHERE a.status IN ('pending', 'claimed') ORDER BY a.seq",
        )?;
        stmt.query_map([], |row| {
            Ok(OpenActionRow {
                action: read_action(row)?,
                claimed: row.get(3)?,
                claimed_by: row.get(4)?,
                target_claimed_by: row.get(5)?,
            })
        })?
        .collect()
    }

    /// The agent at work in a chat session, if one is.
    pub fn working_workflow_agent(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<WorkflowRunAgent>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {AGENT_COLUMNS} FROM workflow_run_agents
                     WHERE chat_session_id = ?1 AND finished_at IS NULL
                     ORDER BY created_at DESC LIMIT 1"
                ),
                [chat_session_id],
                read_agent,
            )
            .optional()
    }

    /// The agents of a workspace that were given a session and have not
    /// finished, except those whose run waits for something first.
    pub(crate) fn workflow_agents_at_work(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Vec<AgentAtWork>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.run_id, a.action_id, a.chat_session_id, x.claimed_by,
                    CASE WHEN json_valid(a.bot_json)
                         THEN json_extract(a.bot_json, '$.bot.name') END,
                    a.bot
             FROM workflow_runs r
             JOIN workflow_run_agents a ON a.run_id = r.id
             JOIN workflow_actions x ON x.run_id = a.run_id AND x.action_id = a.action_id
             WHERE r.workspace_id = ?1 AND r.ended_at IS NULL AND r.waiting_for IS NULL
               AND a.chat_session_id IS NOT NULL AND a.finished_at IS NULL
               AND x.status = 'claimed'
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
            })
        })?
        .collect()
    }

    /// The unfinished agents of a workspace whose run was called before
    /// `run_id`, in that order: the session each has, if any, and its copied
    /// configuration. The run's place counts and not the agent's, so a run
    /// keeps it when its agent is asked for again.
    pub(crate) fn workflow_agents_called_before(
        &self,
        workspace_id: &str,
        run_id: &str,
    ) -> rusqlite::Result<Vec<(Option<String>, StoredText)>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.chat_session_id, a.bot_json
             FROM workflow_runs me
             JOIN workflow_runs r ON r.workspace_id = ?1
              AND (r.created_at, r.rowid) < (me.created_at, me.rowid)
             JOIN workflow_run_agents a ON a.run_id = r.id
             WHERE me.id = ?2 AND r.ended_at IS NULL AND a.finished_at IS NULL
             ORDER BY r.created_at, r.rowid",
        )?;
        stmt.query_map([workspace_id, run_id], |row| {
            Ok((row.get(0)?, stored_text(row, 1)?))
        })?
        .collect()
    }

    /// One try of one agent.
    pub fn get_workflow_run_agent(
        &self,
        run_id: &str,
        action_id: &str,
    ) -> rusqlite::Result<Option<WorkflowRunAgent>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {AGENT_COLUMNS} FROM workflow_run_agents
                     WHERE run_id = ?1 AND action_id = ?2"
                ),
                [run_id, action_id],
                read_agent,
            )
            .optional()
    }

    /// The copied configuration of the last bot that worked in a chat session,
    /// exactly as stored. `None` for a session no bot worked in.
    pub(crate) fn workflow_session_bot(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<StoredText>> {
        self.conn
            .query_row(
                "SELECT bot_json FROM workflow_run_agents WHERE chat_session_id = ?1
                 ORDER BY created_at DESC LIMIT 1",
                [chat_session_id],
                |row| stored_text(row, 0),
            )
            .optional()
    }

    /// Whether a chat is a bot's, or may be one a bot is starting in: it was
    /// opened in the run's workspace since the run began, while an agent of
    /// the run has no chat on record yet. Reads raw columns, so a row this
    /// build cannot parse still counts. The two tables write their times in
    /// different formats, hence `datetime()`.
    pub(crate) fn is_workflow_bot_chat(&self, chat_session_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow_run_agents WHERE chat_session_id = ?1)
                 OR EXISTS(SELECT 1 FROM chat_sessions c
                             JOIN workflow_runs r ON r.workspace_id = c.workspace_id
                             JOIN workflow_run_agents a ON a.run_id = r.id
                            WHERE c.id = ?1
                              AND c.id IS NOT r.origin_session_id
                              AND datetime(c.created_at) >= datetime(r.created_at)
                              AND r.ended_at IS NULL
                              AND a.chat_session_id IS NULL AND a.finished_at IS NULL)",
            [chat_session_id],
            |row| row.get(0),
        )
    }

    /// Note, once per agent, that it was told `what`. True for the caller that
    /// may tell it; false when it was told before or is over.
    pub(crate) fn claim_workflow_agent_note(
        &self,
        run_id: &str,
        action_id: &str,
        what: &str,
    ) -> rusqlite::Result<bool> {
        let changed = self.conn.execute(
            "UPDATE workflow_run_agents
             SET extra_json = json_set(COALESCE(extra_json, '{}'), '$.' || ?3, 1)
             WHERE run_id = ?1 AND action_id = ?2 AND finished_at IS NULL
               AND json_extract(COALESCE(extra_json, '{}'), '$.' || ?3) IS NULL",
            params![run_id, action_id, what],
        )?;
        Ok(changed == 1)
    }

    /// Every chat session a bot ever worked in, and every chat an active run
    /// was started from.
    pub(crate) fn workflow_sessions(&self) -> rusqlite::Result<(Vec<String>, Vec<String>)> {
        let ids = |sql: &str| -> rusqlite::Result<Vec<String>> {
            let mut stmt = self.conn.prepare(sql)?;
            stmt.query_map([], |row| row.get(0))?.collect()
        };
        Ok((
            ids("SELECT DISTINCT chat_session_id FROM workflow_run_agents
                 WHERE chat_session_id IS NOT NULL")?,
            ids("SELECT DISTINCT origin_session_id FROM workflow_runs
                 WHERE ended_at IS NULL AND origin_session_id IS NOT NULL")?,
        ))
    }

    /// The active runs that need a chat session: the ones started from it, and
    /// the ones with an agent at work in it.
    pub(crate) fn active_workflow_runs_of_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM workflow_runs r WHERE ended_at IS NULL
               AND (origin_session_id = ?1
                    OR EXISTS (SELECT 1 FROM workflow_run_agents a
                               WHERE a.run_id = r.id AND a.chat_session_id = ?1
                                 AND a.finished_at IS NULL))
             ORDER BY created_at, id",
        )?;
        stmt.query_map([chat_session_id], |row| row.get(0))?
            .collect()
    }

    pub(crate) fn active_workflow_runs_of_workspace(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM workflow_runs WHERE ended_at IS NULL AND workspace_id = ?1
             ORDER BY created_at, id",
        )?;
        stmt.query_map([workspace_id], |row| row.get(0))?.collect()
    }

    /// Active runs whose workspace, whose chat, or the chat of an agent still
    /// at work was archived, or whose workspace is asleep.
    pub(crate) fn abandoned_workflow_runs(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM workflow_runs r WHERE ended_at IS NULL
               AND (EXISTS (SELECT 1 FROM workspaces w
                            WHERE w.id = r.workspace_id
                              AND (w.status = 'archived' OR w.sleeping = 1))
                    OR EXISTS (SELECT 1 FROM chat_sessions s
                               WHERE s.id = r.origin_session_id AND s.status = 'archived')
                    OR EXISTS (SELECT 1 FROM workflow_run_agents a
                               JOIN chat_sessions s ON s.id = a.chat_session_id
                               WHERE a.run_id = r.id AND a.finished_at IS NULL
                                 AND s.status = 'archived'))
             ORDER BY created_at, id",
        )?;
        stmt.query_map([], |row| row.get(0))?.collect()
    }

    /// Everyone who holds a claim.
    pub(crate) fn workflow_claim_owners(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT claimed_by FROM workflow_actions
             WHERE status = 'claimed' AND claimed_by IS NOT NULL ORDER BY claimed_by",
        )?;
        stmt.query_map([], |row| row.get(0))?.collect()
    }

    pub(crate) fn workflow_event_rows(&self, run_id: &str) -> rusqlite::Result<Vec<StoredText>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event_json FROM workflow_events WHERE run_id = ?1 ORDER BY seq")?;
        stmt.query_map([run_id], |row| stored_text(row, 0))?
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migrations::{MIGRATIONS, Migration};

    /// Added to `MIGRATIONS` since v0.30.0, the last release before the
    /// workflow tables, which has every other one.
    const AFTER_V0_30_0: [&str; 16] = [
        "20261125184433_turn_usage",
        "20261125184434_factories",
        "20261127224927_usage_and_factory_lookup_indexes",
        "20261208010855_subagent_model_attribution",
        "20261208143541_agent_session_end_reason",
        "20261209023826_agent_scheduled_tasks_new_workspace",
        "20261208013039_factory_run_last_activity",
        "20261208013139_factory_proposals",
        "20261208202547_factory_delivery_mode",
        "20261208162653_documents",
        "20261209231521_document_lifecycle",
        "20261210011606_document_decisions",
        "20261217020516_claude_accounts",
        "20261218194012_factory_task_roles",
        "20261230144200_remote_work",
        WORKFLOW_RUNS,
    ];
    const WORKFLOW_RUNS: &str = "20261222232738_workflow_runs";

    fn database_with(wanted: impl Fn(&str) -> bool) -> Database {
        let mut conn = Connection::open_in_memory().unwrap();
        Database::configure_connection(&mut conn, true).unwrap();
        let db = Database { conn };
        let some: Vec<Migration> = MIGRATIONS
            .iter()
            .filter(|m| wanted(m.id))
            .map(|m| Migration {
                id: m.id,
                sql: m.sql,
                legacy_version: m.legacy_version,
            })
            .collect();
        db.migrate_with(&some).unwrap();
        db.execute_batch(
            "INSERT INTO repositories (id, path, name) VALUES ('r1', '/tmp/r1', 'r1');
             INSERT INTO workspaces (id, repository_id, name, branch_name)
                 VALUES ('w1', 'r1', 'ws', 'b');
             INSERT INTO chat_sessions (id, workspace_id, name) VALUES ('s1', 'w1', 'Main');",
        )
        .unwrap();
        db
    }

    /// Everything in the schema but the workflow tables.
    fn schema(db: &Database) -> Vec<(String, Option<String>)> {
        db.conn
            .prepare(
                "SELECT type || ' ' || name, sql FROM sqlite_master
                 WHERE tbl_name NOT IN ('workflow_runs', 'workflow_run_agents',
                                        'workflow_events', 'workflow_actions')
                 ORDER BY 1",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn migrations_add_workflow_tables_to_the_last_release() {
        let db = database_with(|id| !AFTER_V0_30_0.contains(&id));
        db.migrate_with(MIGRATIONS).unwrap();
        db.conn
            .execute_batch(
                "INSERT INTO workflow_runs (id, workspace_id, origin_kind, origin_session_id,
                     definition_json, bots_json, state_version, state_json, status,
                     created_at, updated_at)
                 VALUES ('run', 'w1', 'chat_session', 's1', '{}', '{}', 1, '{}', 'pending',
                         't', 't');",
            )
            .unwrap();
        let runs = db.list_workflow_runs("w1").unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].origin_session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn migrations_for_workflow_tables_change_no_other_table() {
        let db = database_with(|id| id != WORKFLOW_RUNS);
        let before = schema(&db);
        db.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(schema(&db), before);
        let chats: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM chat_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(chats, 1);
    }
}
