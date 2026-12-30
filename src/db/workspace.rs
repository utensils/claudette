//! Workspace and agent session CRUD methods on `Database`.
//!
//! Includes workspace lifecycle, agent session metrics, agent-commit metrics,
//! and the materialize-on-delete summary path.
//!
//! This file contributes a `impl Database { ... }` block to the type defined
//! in `super::Database`. Multiple `impl` blocks on the same type across files
//! are idiomatic Rust; the public method paths resolve identically to a
//! single-block layout.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use crate::model::{CodeTrust, EndReason, Workspace, WorkspaceStatus};

use super::{Database, PostDeleteHousekeeping, retry_on_busy};

/// `(ended_at, completed_ok, end_reason)` of one `agent_sessions` row.
pub type AgentSessionEnd = (Option<String>, bool, Option<String>);

pub const WORKSPACE_ORDER_MODE_PREFIX: &str = "workspace_order_mode:";

/// The body of [`Database::insert_workspace`], for a caller that writes more
/// rows in the same transaction.
pub(super) fn insert_workspace_in(
    tx: &rusqlite::Transaction<'_>,
    ws: &Workspace,
) -> Result<(), rusqlite::Error> {
    // Assign the next per-repo sort_order so a freshly created workspace
    // lands at the bottom of its repo group, matching how
    // `insert_chat_session` handles per-workspace session ordering.
    // Callers that hand the same `Workspace` back to the UI should
    // call `lookup_workspace_sort_order(&ws.id)` after this returns
    // and patch the value before optimistically updating the store —
    // otherwise the new row appears at sort_order=0 in the UI until
    // a full reload reads it back (Codex P2).
    let next_sort_order: i32 = tx.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM workspaces WHERE repository_id = ?1",
        params![ws.repository_id],
        |row| row.get(0),
    )?;
    // Every caller has just created `ws.branch_name`, so it is Claudette's to
    // delete. Imported worktrees go through `insert_workspaces_batch`, which
    // leaves `created_branch` NULL.
    tx.execute(
        "INSERT INTO workspaces (id, repository_id, name, branch_name, worktree_path, status, status_line, sort_order, code_trust, created_branch)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?4)",
        params![
            ws.id,
            ws.repository_id,
            ws.name,
            ws.branch_name,
            ws.worktree_path,
            ws.status.as_str(),
            ws.status_line,
            next_sort_order,
            ws.code_trust.as_str(),
        ],
    )?;
    // Every workspace starts with one active session so the multi-session
    // invariant (≥1 active session per workspace) holds from creation.
    tx.execute(
        "INSERT INTO chat_sessions
            (id, workspace_id, session_id, name, name_edited,
             turn_count, sort_order, status)
         VALUES (?1, ?2, NULL, 'New chat', 0, 0, 0, 'active')",
        params![uuid::Uuid::new_v4().to_string(), ws.id],
    )?;
    Ok(())
}

impl Database {
    // --- Workspaces ---

    pub fn insert_workspace(&self, ws: &Workspace) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        insert_workspace_in(&tx, ws)?;
        tx.commit()?;
        Ok(())
    }

    /// Read back the persisted `sort_order` for a workspace. Used by
    /// creation paths that need to patch the in-memory `Workspace` they
    /// just inserted (since `insert_workspace` assigns the value via SQL
    /// and the caller's struct still has the placeholder 0). See Codex
    /// P2 review of the sidebar drag-reorder PR.
    pub fn lookup_workspace_sort_order(
        &self,
        workspace_id: &str,
    ) -> Result<Option<i32>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT sort_order FROM workspaces WHERE id = ?1",
                params![workspace_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Insert multiple workspaces atomically. All succeed or none are committed.
    /// Each workspace is seeded with one active chat session.
    /// As with `insert_workspace`, callers that send the inserted rows back
    /// to the UI should call `lookup_workspace_sort_order` per-id afterwards.
    pub fn insert_workspaces_batch(&self, workspaces: &[Workspace]) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        {
            // Inline the per-repo MAX subquery so each row in the batch lands
            // at MAX+1 within its own repo even when multiple new workspaces
            // share a repo. This is monotonically increasing within the
            // transaction because subsequent rows see the just-inserted
            // values.
            let mut ws_stmt = tx.prepare(
                "INSERT INTO workspaces (id, repository_id, name, branch_name, worktree_path, status, status_line, sort_order, code_trust)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                    (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM workspaces WHERE repository_id = ?2), ?8)",
            )?;
            let mut session_stmt = tx.prepare(
                "INSERT INTO chat_sessions
                    (id, workspace_id, session_id, name, name_edited,
                     turn_count, sort_order, status)
                 VALUES (?1, ?2, NULL, 'New chat', 0, 0, 0, 'active')",
            )?;
            for ws in workspaces {
                ws_stmt.execute(params![
                    ws.id,
                    ws.repository_id,
                    ws.name,
                    ws.branch_name,
                    ws.worktree_path,
                    ws.status.as_str(),
                    ws.status_line,
                    ws.code_trust.as_str(),
                ])?;
                session_stmt.execute(params![uuid::Uuid::new_v4().to_string(), ws.id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The repository a workspace belongs to, or `None` for an unknown id.
    pub fn workspace_repository_id(
        &self,
        workspace_id: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row(
                "SELECT repository_id FROM workspaces WHERE id = ?1",
                [workspace_id],
                |r| r.get(0),
            )
            .optional()
    }

    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, repository_id, name, branch_name, worktree_path, status, status_line, created_at, sort_order, input_values, sleeping, code_trust
             FROM workspaces ORDER BY repository_id, sort_order, created_at",
        )?;
        let rows = stmt.query_map([], |row| {
            let status_str: String = row.get(5)?;
            let status: WorkspaceStatus = status_str.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    5,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            let agent_status = if status == WorkspaceStatus::Archived {
                crate::model::AgentStatus::Stopped
            } else {
                crate::model::AgentStatus::Idle
            };
            let input_values_raw: Option<String> = row.get(9)?;
            let input_values = input_values_raw.and_then(|s| {
                match serde_json::from_str::<std::collections::HashMap<String, String>>(&s) {
                    Ok(m) if !m.is_empty() => Some(m),
                    Ok(_) => None,
                    Err(e) => {
                        tracing::warn!(
                            target: "claudette::db",
                            error = %e,
                            "failed to parse workspaces.input_values JSON; treating as empty"
                        );
                        None
                    }
                }
            });
            Ok(Workspace {
                id: row.get(0)?,
                repository_id: row.get(1)?,
                name: row.get(2)?,
                branch_name: row.get(3)?,
                worktree_path: row.get(4)?,
                status,
                agent_status,
                status_line: row.get(6)?,
                created_at: row.get(7)?,
                sort_order: row.get(8)?,
                input_values,
                sleeping: row.get::<_, i64>(10)? != 0,
                // An unreadable value must not hide the row, only close the gate.
                code_trust: CodeTrust::from_stored(row.get_ref(11)?.as_str().ok()),
            })
        })?;
        rows.collect()
    }

    /// A workspace's stored [`CodeTrust`] and its worktree path, or `None`
    /// for an unknown id. Gates go through [`crate::code_trust`] instead.
    pub fn workspace_code_trust(
        &self,
        workspace_id: &str,
    ) -> Result<Option<(CodeTrust, Option<String>)>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT code_trust, worktree_path FROM workspaces WHERE id = ?1",
                params![workspace_id],
                |row| {
                    Ok((
                        CodeTrust::from_stored(row.get_ref(0)?.as_str().ok()),
                        row.get(1)?,
                    ))
                },
            )
            .optional()
    }

    /// Store a workspace's [`CodeTrust`]. Returns whether it changed. Only
    /// `ops::code_trust` calls this: it keeps the on-disk marker in step.
    pub(crate) fn set_workspace_code_trust(
        &self,
        workspace_id: &str,
        trust: CodeTrust,
    ) -> Result<bool, rusqlite::Error> {
        let changed = self.conn.execute(
            "UPDATE workspaces SET code_trust = ?1 WHERE id = ?2 AND code_trust != ?1",
            params![trust.as_str(), workspace_id],
        )?;
        Ok(changed > 0)
    }

    /// Set or clear a workspace's sleep flag. Returns `true` when the
    /// stored value actually changed, so callers can skip teardown and
    /// change events for a no-op (waking an awake workspace on every
    /// selection, for instance). Only `Active` rows can sleep: an archived
    /// workspace already runs nothing, and leaving its flag untouched keeps
    /// restore from bringing it back asleep.
    pub fn set_workspace_sleeping(
        &self,
        workspace_id: &str,
        sleeping: bool,
    ) -> Result<bool, rusqlite::Error> {
        let changed = self.conn.execute(
            "UPDATE workspaces SET sleeping = ?1
             WHERE id = ?2 AND status = 'active' AND sleeping != ?1",
            params![sleeping as i64, workspace_id],
        )?;
        Ok(changed > 0)
    }

    /// Persist the values a workspace was created with for its repo's
    /// declared `required_inputs`. Pass an empty map (or `None`) to clear.
    pub fn set_workspace_input_values(
        &self,
        workspace_id: &str,
        values: Option<&std::collections::HashMap<String, String>>,
    ) -> Result<(), rusqlite::Error> {
        let serialized = match values {
            Some(map) if !map.is_empty() => Some(
                serde_json::to_string(map)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?,
            ),
            _ => None,
        };
        self.conn.execute(
            "UPDATE workspaces SET input_values = ?1 WHERE id = ?2",
            params![serialized, workspace_id],
        )?;
        Ok(())
    }

    /// Read just the input values for a workspace without loading the full
    /// row. Used by env-injection helpers that only need the map.
    pub fn get_workspace_input_values(
        &self,
        workspace_id: &str,
    ) -> Result<Option<std::collections::HashMap<String, String>>, rusqlite::Error> {
        let raw: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT input_values FROM workspaces WHERE id = ?1",
                params![workspace_id],
                |row| row.get(0),
            )
            .optional()?;
        // Match `list_workspaces`'s warn-and-degrade behavior: a corrupt
        // JSON blob is logged at warn level and treated as empty, so the
        // env merge silently dropping input values can be diagnosed from
        // logs rather than guessed at. Empty maps round-trip to `None` so
        // callers can early-return without a contains-key check.
        Ok(raw.flatten().and_then(|s| {
            match serde_json::from_str::<std::collections::HashMap<String, String>>(&s) {
                Ok(m) if !m.is_empty() => Some(m),
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::db",
                        workspace_id,
                        error = %e,
                        "failed to parse workspaces.input_values JSON; treating as empty"
                    );
                    None
                }
            }
        }))
    }

    /// Reassign per-repository `sort_order` of workspaces in the supplied
    /// repo to match the supplied id sequence. Mirrors `reorder_repositories`
    /// but scoped to a single repo because workspace sort_order is per-repo
    /// (option 2A — within-repo reorder only). Ids that don't belong to
    /// `repository_id` are ignored — the WHERE clause defends against
    /// cross-repo edits.
    pub fn reorder_workspaces(
        &self,
        repository_id: &str,
        ids: &[String],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE workspaces SET sort_order = ?1 \
                 WHERE id = ?2 AND repository_id = ?3",
            )?;
            for (i, id) in ids.iter().enumerate() {
                stmt.execute(params![i as i32, id, repository_id])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, 'manual')",
            params![format!("{WORKSPACE_ORDER_MODE_PREFIX}{repository_id}")],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_workspace_status(
        &self,
        id: &str,
        status: &WorkspaceStatus,
        worktree_path: Option<&str>,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            // Any lifecycle transition clears the sleep flag: an archived
            // workspace runs nothing anyway, and a restored one should come
            // back awake rather than inheriting a sleep from before archive.
            // A workspace that has a worktree again has no kept one; a failed
            // restore puts the row back to archived and must not forget it.
            "UPDATE workspaces SET status = ?1, worktree_path = ?2, sleeping = 0,
                kept_worktree_path = CASE WHEN ?2 IS NULL THEN kept_worktree_path END
             WHERE id = ?3",
            params![status.as_str(), worktree_path, id],
        )?;
        Ok(())
    }

    // --- Metrics: agent session lifecycle ---

    /// Record the start of an agent session. Idempotent (INSERT OR IGNORE) so
    /// that a retried first-turn path doesn't double-insert.
    pub fn insert_agent_session(
        &self,
        session_id: &str,
        workspace_id: &str,
        repository_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR IGNORE INTO agent_sessions (id, workspace_id, repository_id)
             VALUES (?1, ?2, ?3)",
            params![session_id, workspace_id, repository_id],
        )?;
        Ok(())
    }

    /// Bump turn_count + last_message_at on an in-flight session. No-op if the
    /// session row does not exist (e.g. pre-v20 sessions resumed from state).
    pub fn update_agent_session_turn(
        &self,
        session_id: &str,
        turn_count: u32,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE agent_sessions
             SET turn_count = ?1, last_message_at = datetime('now')
             WHERE id = ?2 AND ended_at IS NULL",
            params![turn_count, session_id],
        )?;
        Ok(())
    }

    /// Return a session's `started_at` timestamp if the row exists.
    /// Used by post-turn commit scraping to bound `git log --since=`.
    pub fn get_agent_session_started_at(
        &self,
        session_id: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT started_at FROM agent_sessions WHERE id = ?1",
                params![session_id],
                |r| r.get::<_, String>(0),
            )
            .optional()
    }

    /// Mark a session as ended, recording why. `completed_ok` is derived
    /// from the reason (only [`EndReason::Completed`] is a success).
    /// Idempotent: only updates rows with null `ended_at`, so the first end
    /// call's `ended_at`, `completed_ok` and `end_reason` win and multiple
    /// teardown paths (init failure, rollback, clear_conversation, archive)
    /// can all call this safely. The guard lives in the single `UPDATE`, so
    /// concurrent callers cannot interleave a partial write.
    pub fn end_agent_session(
        &self,
        session_id: &str,
        reason: EndReason,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE agent_sessions
             SET ended_at = datetime('now'), completed_ok = ?1, end_reason = ?2
             WHERE id = ?3 AND ended_at IS NULL",
            params![
                if reason.completed_ok() { 1 } else { 0 },
                reason.as_str(),
                session_id
            ],
        )?;
        Ok(())
    }

    /// A session row's end state: `(ended_at, completed_ok, end_reason)`, or
    /// `None` when the row does not exist. `end_reason` is the stored text
    /// (see [`EndReason::parse`]); NULL for open rows and pre-release rows.
    pub fn get_agent_session_end(
        &self,
        session_id: &str,
    ) -> Result<Option<AgentSessionEnd>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT ended_at, completed_ok, end_reason FROM agent_sessions WHERE id = ?1",
                params![session_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?)),
            )
            .optional()
    }

    /// Re-open a previously ended session so that `update_agent_session_turn`
    /// can track resumed turns. Called on every turn dispatch, so a session
    /// stopped mid-turn is reopened when the user sends a new message. Clears
    /// `end_reason` with `ended_at` (an open row carries no reason) so the
    /// next end records its own reason; `completed_ok` is left as it was.
    pub fn reopen_agent_session(&self, session_id: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE agent_sessions
             SET ended_at = NULL, end_reason = NULL
             WHERE id = ?1 AND ended_at IS NOT NULL",
            params![session_id],
        )?;
        Ok(())
    }

    // --- Metrics: agent commits ---

    /// Insert commits observed during an agent session. Idempotent per
    /// `(workspace_id, commit_hash)` — re-scraping the same session is safe,
    /// and the same hash observed in a different workspace is recorded
    /// separately so per-workspace attribution is preserved.
    pub fn insert_agent_commits_batch(
        &self,
        workspace_id: &str,
        repository_id: &str,
        session_id: Option<&str>,
        commits: &[crate::model::AgentCommit],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT OR IGNORE INTO agent_commits
                 (commit_hash, workspace_id, repository_id, session_id,
                  additions, deletions, files_changed, committed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for c in commits {
                stmt.execute(params![
                    c.commit_hash,
                    workspace_id,
                    repository_id,
                    session_id,
                    c.additions,
                    c.deletions,
                    c.files_changed,
                    c.committed_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // --- Metrics: materialize-on-delete ---

    /// Compute aggregate stats for a workspace and insert a frozen summary row
    /// BEFORE the workspace is hard-deleted. Callers must invoke this in the
    /// same transaction as the delete (see `delete_workspace_with_summary`).
    ///
    /// Silently no-ops if the workspace row is missing — prevents a double-call
    /// from inserting a row with empty aggregates.
    fn materialize_workspace_summary_tx(
        tx: &rusqlite::Transaction<'_>,
        workspace_id: &str,
    ) -> Result<(), rusqlite::Error> {
        // Grab workspace identity fields; bail if already gone.
        let ws_row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT name, repository_id, created_at FROM workspaces WHERE id = ?1",
                params![workspace_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((ws_name, repo_id, ws_created_at)) = ws_row else {
            return Ok(());
        };

        // Session aggregates. duration_ms is computed from ISO timestamps.
        let (sessions_started, sessions_completed, total_turns, total_duration_ms): (
            i64,
            i64,
            i64,
            i64,
        ) = tx.query_row(
            "SELECT
                    COUNT(*),
                    COALESCE(SUM(completed_ok), 0),
                    COALESCE(SUM(turn_count), 0),
                    COALESCE(SUM(
                        CAST(
                            (julianday(COALESCE(ended_at, last_message_at)) - julianday(started_at))
                            * 86400000.0
                        AS INTEGER)
                    ), 0)
                 FROM agent_sessions WHERE workspace_id = ?1",
            params![workspace_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;

        // Commit aggregates.
        let (commits_made, total_additions, total_deletions, total_files_changed): (
            i64,
            i64,
            i64,
            i64,
        ) = tx.query_row(
            "SELECT
                    COUNT(*),
                    COALESCE(SUM(additions), 0),
                    COALESCE(SUM(deletions), 0),
                    COALESCE(SUM(files_changed), 0)
                 FROM agent_commits WHERE workspace_id = ?1",
            params![workspace_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;

        // Message aggregates by role + cost + date range + tokens.
        let (
            msgs_user,
            msgs_assistant,
            msgs_system,
            total_cost_usd,
            first_msg,
            last_msg,
            total_input_tokens,
            total_output_tokens,
        ): (i64, i64, i64, f64, Option<String>, Option<String>, i64, i64) = tx.query_row(
            "SELECT
                SUM(CASE WHEN role = 'user' THEN 1 ELSE 0 END),
                SUM(CASE WHEN role = 'assistant' THEN 1 ELSE 0 END),
                SUM(CASE WHEN role = 'system' THEN 1 ELSE 0 END),
                COALESCE(SUM(cost_usd), 0),
                MIN(created_at),
                MAX(created_at),
                COALESCE(SUM(COALESCE(input_tokens, 0)), 0),
                COALESCE(SUM(COALESCE(output_tokens, 0)), 0)
             FROM chat_messages WHERE workspace_id = ?1",
            params![workspace_id],
            |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )?;

        // Slash command aggregate.
        let slash_commands_used: i64 = tx.query_row(
            "SELECT COALESCE(SUM(use_count), 0) FROM slash_command_usage WHERE workspace_id = ?1",
            params![workspace_id],
            |r| r.get(0),
        )?;

        let id = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO deleted_workspace_summaries (
                id, workspace_id, workspace_name, repository_id, workspace_created_at,
                sessions_started, sessions_completed, total_turns, total_session_duration_ms,
                commits_made, total_additions, total_deletions, total_files_changed,
                messages_user, messages_assistant, messages_system, total_cost_usd,
                first_message_at, last_message_at, slash_commands_used,
                total_input_tokens, total_output_tokens
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17,
                ?18, ?19, ?20,
                ?21, ?22
             )",
            params![
                id,
                workspace_id,
                ws_name,
                repo_id,
                ws_created_at,
                sessions_started,
                sessions_completed,
                total_turns,
                total_duration_ms,
                commits_made,
                total_additions,
                total_deletions,
                total_files_changed,
                msgs_user,
                msgs_assistant,
                msgs_system,
                total_cost_usd,
                first_msg,
                last_msg,
                slash_commands_used,
                total_input_tokens,
                total_output_tokens,
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO deleted_agent_sessions (
                id, workspace_id, repository_id, started_at, last_message_at,
                ended_at, turn_count, completed_ok
             )
             SELECT id, workspace_id, repository_id, started_at, last_message_at,
                    ended_at, turn_count, completed_ok
             FROM agent_sessions
             WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO deleted_agent_commits (
                commit_hash, workspace_id, repository_id, session_id,
                additions, deletions, files_changed, committed_at
             )
             SELECT commit_hash, workspace_id, repository_id, session_id,
                    additions, deletions, files_changed, committed_at
             FROM agent_commits
             WHERE workspace_id = ?1",
            params![workspace_id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO deleted_slash_command_usage (
                workspace_id, repository_id, command_name, use_count, last_used_at
             )
             SELECT s.workspace_id, ?2, s.command_name, s.use_count, s.last_used_at
             FROM slash_command_usage s
             WHERE s.workspace_id = ?1",
            params![workspace_id, repo_id],
        )?;
        Ok(())
    }

    /// Hard-delete a workspace, materializing a frozen summary row first so
    /// lifetime dashboard stats survive the cascade.
    ///
    /// The FK chain cascades to `checkpoint_files`, but blob bytes in
    /// `checkpoint_blobs` are only reclaimed by an explicit orphan-GC
    /// pass. Without that pass the delete would leave bytes behind that
    /// `compute_storage_stats` already advertised as reclaimable — so we
    /// snapshot the cascade-row count inside the transaction and run GC
    /// once the rows are gone.
    pub fn delete_workspace_with_summary(&self, id: &str) -> Result<(), rusqlite::Error> {
        let work = self.delete_workspace_with_summary_deferring_housekeeping(id)?;
        self.run_post_delete_housekeeping(work);
        Ok(())
    }

    /// As [`Self::delete_workspace_with_summary`], but returns the owed
    /// post-delete housekeeping (orphan-blob GC, incremental vacuum, child-run
    /// log sweep) instead of running it inline. Interactive delete paths run
    /// [`Database::run_post_delete_housekeeping`] in the background so the
    /// command returns as soon as the workspace row is committed gone.
    pub fn delete_workspace_with_summary_deferring_housekeeping(
        &self,
        id: &str,
    ) -> Result<PostDeleteHousekeeping, rusqlite::Error> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            super::factory::refuse_if_running_lead(&tx, id)?;
            Self::materialize_workspace_summary_tx(&tx, id)?;
            let file_rows = self.count_workspace_checkpoint_files(id)?;
            let deleted = tx.execute("DELETE FROM workspaces WHERE id = ?1", params![id])?;
            tx.commit()?;
            Ok(PostDeleteHousekeeping { file_rows, deleted })
        })
    }

    /// Atomically transition a workspace from `Archived` to `Active`.
    /// Returns `Ok(true)` if the status flip happened (the row existed
    /// and was Archived); `Ok(false)` if the row was missing or already
    /// Active. `Err` only on a real DB error.
    ///
    /// Used by `restore_workspace` to claim a row out of Archived
    /// *before* the async git restore, so that a concurrent bulk-delete
    /// can't see the row as Archived during the git operation and
    /// hard-delete it out from under the restore. The
    /// `try_delete_archived_workspace_with_summary` guard then refuses
    /// the delete because the SQL precondition (`status =
    /// 'archived'`) is no longer satisfied.
    ///
    /// Also `Ok(false)` for a review workspace whose pull request has another
    /// active one: at most one may be active. Callers ask
    /// [`Database::other_active_review`] first, to say so.
    pub fn try_claim_archived_for_restore(&self, id: &str) -> Result<bool, rusqlite::Error> {
        let updated = self.conn.execute(
            &format!(
                "UPDATE workspaces SET status = 'active' WHERE id = ?1 AND status = 'archived'
                 AND NOT EXISTS (SELECT 1 {})",
                super::review_link::OTHER_ACTIVE_REVIEWS
            ),
            params![id],
        )?;
        Ok(updated > 0)
    }

    /// Atomic variant of [`delete_workspace_with_summary`] that runs the
    /// "is this row still Archived?" check inside the same transaction
    /// as the delete. Use this from bulk paths where the gap between
    /// pre-validation and the actual delete spans several `await`
    /// points — a concurrent `restore_workspace` could otherwise flip
    /// status to `Active` after the snapshot check and the row would
    /// still get hard-deleted.
    ///
    /// Returns `Ok(true)` if the row existed and was Archived (and so
    /// was deleted); `Ok(false)` if the row was missing or no longer
    /// Archived (no rows touched). `Err` only on a real DB error.
    pub fn try_delete_archived_workspace_with_summary(
        &self,
        id: &str,
    ) -> Result<bool, rusqlite::Error> {
        let Some(work) = self.try_delete_archived_workspace_deferring_housekeeping(id)? else {
            return Ok(false);
        };
        self.run_post_delete_housekeeping(work);
        Ok(true)
    }

    /// As [`Self::try_delete_archived_workspace_with_summary`], but returns
    /// the owed post-delete housekeeping instead of performing it.
    ///
    /// Bulk callers accumulate the returned counts and make a single
    /// [`Database::run_post_delete_housekeeping`] call after the batch. Run
    /// per row, the orphan-blob GC and incremental vacuum take the write
    /// lock two extra times *per workspace* — pure contention against the
    /// concurrent writers (agent streaming, metrics, terminal state) that
    /// this path is already racing, for housekeeping that coalesces
    /// perfectly well.
    ///
    /// `Ok(None)` means the row was missing or no longer Archived.
    pub fn try_delete_archived_workspace_deferring_housekeeping(
        &self,
        id: &str,
    ) -> Result<Option<PostDeleteHousekeeping>, rusqlite::Error> {
        // Retried as a unit: the closure opens and commits its own
        // transaction, so a busy failure replays the Archived guard as well
        // as the delete. Replaying the guard is required for correctness —
        // a `restore_workspace` that lands between attempts must still be
        // able to veto the delete.
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let status: Option<String> = tx
                .query_row(
                    "SELECT status FROM workspaces WHERE id = ?1",
                    params![id],
                    |row| row.get(0),
                )
                .optional()?;
            if status.as_deref() != Some("archived") {
                return Ok(None);
            }
            super::factory::refuse_if_running_lead(&tx, id)?;
            Self::materialize_workspace_summary_tx(&tx, id)?;
            let file_rows = self.count_workspace_checkpoint_files(id)?;
            let deleted = tx.execute("DELETE FROM workspaces WHERE id = ?1", params![id])?;
            tx.commit()?;
            Ok(Some(PostDeleteHousekeeping { file_rows, deleted }))
        })
    }

    /// Hard-delete a repository, materializing summaries for all its
    /// workspaces first. One atomic transaction — either every affected
    /// workspace produces a summary or none of the delete happens.
    pub fn delete_repository_with_summaries(&self, id: &str) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        super::factory::refuse_if_running_factory_in_repo(&tx, id)?;
        let ws_ids: Vec<String> = {
            let mut stmt = tx.prepare("SELECT id FROM workspaces WHERE repository_id = ?1")?;
            let rows = stmt.query_map(params![id], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for ws_id in &ws_ids {
            Self::materialize_workspace_summary_tx(&tx, ws_id)?;
        }
        let deleted = tx.execute("DELETE FROM repositories WHERE id = ?1", params![id])?;
        tx.commit()?;
        self.best_effort_incremental_vacuum_after_delete(deleted);
        self.sweep_child_run_logs_after_delete(deleted);
        Ok(())
    }

    /// Rename a workspace's name and branch. Relies on the
    /// `UNIQUE(repository_id, name)` constraint — callers should handle
    /// constraint-violation errors to retry with a suffix.
    pub fn rename_workspace(
        &self,
        id: &str,
        new_name: &str,
        new_branch_name: &str,
    ) -> Result<(), rusqlite::Error> {
        let rows_affected = self.conn.execute(
            "UPDATE workspaces SET name = ?1, branch_name = ?2,
                created_branch = CASE WHEN created_branch = branch_name
                                      THEN ?2 ELSE created_branch END
             WHERE id = ?3",
            params![new_name, new_branch_name, id],
        )?;
        if rows_affected != 1 {
            return Err(rusqlite::Error::StatementChangedRows(rows_affected));
        }
        Ok(())
    }

    /// Atomically claim the one-shot branch auto-rename for this workspace.
    /// Returns `true` iff this call set the flag from `0` to `1` (i.e. the
    /// caller should proceed with the rename); `false` if the flag was already
    /// set or the workspace doesn't exist. The conditional UPDATE is the
    /// race-safe primitive that prevents two concurrent turns from both firing
    /// a Haiku rename on the same workspace. The flag tracks the claim, not
    /// the outcome — a later rename failure intentionally does not "release"
    /// it, matching the product rule that rename is a first-prompt-only event.
    pub fn claim_branch_auto_rename(&self, id: &str) -> Result<bool, rusqlite::Error> {
        let rows = self.conn.execute(
            "UPDATE workspaces SET branch_auto_rename_claimed = 1
             WHERE id = ?1 AND branch_auto_rename_claimed = 0",
            params![id],
        )?;
        Ok(rows == 1)
    }

    /// Peek at whether the first-turn auto-rename slot has already been
    /// claimed for this workspace. Returns `false` for nonexistent workspaces
    /// so callers can treat missing rows as "nothing to do".
    pub fn is_branch_auto_rename_claimed(&self, id: &str) -> Result<bool, rusqlite::Error> {
        match self.conn.query_row(
            "SELECT branch_auto_rename_claimed FROM workspaces WHERE id = ?1",
            params![id],
            |row| {
                let v: i64 = row.get(0)?;
                Ok(v != 0)
            },
        ) {
            Ok(v) => Ok(v),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The branch Claudette created for this workspace, or `None` if it created
    /// none. Unlike `branch_name`, it does not follow what is checked out.
    pub fn workspace_created_branch(&self, id: &str) -> Result<Option<String>, rusqlite::Error> {
        let row = self.conn.query_row(
            "SELECT created_branch FROM workspaces WHERE id = ?1",
            params![id],
            |row| row.get(0),
        );
        Ok(row.optional()?.flatten())
    }

    /// Record where archive left this workspace's worktree, or that it left
    /// none (`None`). Cleared when the workspace gets a worktree again.
    pub fn set_kept_worktree(&self, id: &str, path: Option<&str>) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE workspaces SET kept_worktree_path = ?1 WHERE id = ?2",
            params![path, id],
        )?;
        Ok(())
    }

    /// The recorded kept worktrees, by workspace id. Not proof that the
    /// directory still exists or is still a worktree.
    pub fn kept_worktree_records(&self) -> Result<HashMap<String, String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kept_worktree_path FROM workspaces WHERE kept_worktree_path IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect()
    }

    /// Reconcile the stored branch name with the worktree's actual branch.
    /// Only touches `branch_name` — the workspace's user-facing `name` is a
    /// human label that shouldn't shift when the underlying branch is
    /// renamed externally.
    pub fn update_workspace_branch_name(
        &self,
        id: &str,
        new_branch_name: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE workspaces SET branch_name = ?1 WHERE id = ?2",
            params![new_branch_name, id],
        )?;
        Ok(())
    }

    pub fn update_workspace_name(&self, id: &str, new_name: &str) -> Result<(), rusqlite::Error> {
        let rows_affected = self.conn.execute(
            "UPDATE workspaces SET name = ?1 WHERE id = ?2",
            params![new_name, id],
        )?;
        if rows_affected != 1 {
            return Err(rusqlite::Error::StatementChangedRows(rows_affected));
        }
        Ok(())
    }

    pub fn delete_workspace(&self, id: &str) -> Result<(), rusqlite::Error> {
        super::factory::refuse_if_running_lead(&self.conn, id)?;
        let file_rows = self.count_workspace_checkpoint_files(id)?;
        let deleted = self
            .conn
            .execute("DELETE FROM workspaces WHERE id = ?1", params![id])?;
        self.gc_orphan_blobs_after_delete(file_rows);
        self.best_effort_incremental_vacuum_after_delete(file_rows + deleted);
        self.sweep_child_run_logs_after_delete(deleted);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::*;
    use crate::model::{ChatRole, WorkspaceStatus};

    fn count_rows(db: &Database, sql: &str) -> i64 {
        db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn test_insert_and_list_workspaces() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "add-feature"))
            .unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert_eq!(workspaces.len(), 2);
        assert_eq!(workspaces[0].name, "fix-bug");
        assert_eq!(workspaces[0].status, WorkspaceStatus::Active);
    }

    /// Rows from before the column existed keep running their scripts.
    #[test]
    fn rows_written_without_code_trust_are_trusted() {
        let db = setup_db_with_workspace();
        db.conn
            .execute(
                "INSERT INTO workspaces (id, repository_id, name, branch_name, status)
                 VALUES ('old', 'r1', 'old', 'old', 'active')",
                [],
            )
            .unwrap();
        let (trust, _) = db.workspace_code_trust("old").unwrap().unwrap();
        assert!(trust.is_trusted());
    }

    #[test]
    fn test_workspace_sleeping_round_trips_and_reports_changes() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        assert!(!db.list_workspaces().unwrap()[0].sleeping);

        assert!(db.set_workspace_sleeping("w1", true).unwrap());
        assert!(db.list_workspaces().unwrap()[0].sleeping);
        // A repeat is a no-op, so callers can skip teardown and events.
        assert!(!db.set_workspace_sleeping("w1", true).unwrap());

        assert!(db.set_workspace_sleeping("w1", false).unwrap());
        assert!(!db.list_workspaces().unwrap()[0].sleeping);
        assert!(!db.set_workspace_sleeping("w1", false).unwrap());
        assert!(!db.set_workspace_sleeping("missing", true).unwrap());
    }

    #[test]
    fn test_archive_clears_sleeping_and_archived_rows_cannot_sleep() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.set_workspace_sleeping("w1", true).unwrap();

        db.update_workspace_status("w1", &WorkspaceStatus::Archived, None)
            .unwrap();
        assert!(!db.list_workspaces().unwrap()[0].sleeping);
        assert!(!db.set_workspace_sleeping("w1", true).unwrap());
        assert!(!db.list_workspaces().unwrap()[0].sleeping);
    }

    #[test]
    fn test_reorder_workspaces_marks_repo_manual_in_same_write_path() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "add-feature"))
            .unwrap();

        db.reorder_workspaces("r1", &["w2".to_string(), "w1".to_string()])
            .unwrap();

        let mode = db
            .get_app_setting(&format!("{WORKSPACE_ORDER_MODE_PREFIX}r1"))
            .unwrap();
        assert_eq!(mode.as_deref(), Some("manual"));
    }

    #[test]
    fn test_workspace_manual_order_mode_migration_backfills_mismatched_sort_order() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "add-feature"))
            .unwrap();
        db.execute_batch(
            "
            UPDATE workspaces SET sort_order = CASE id
                WHEN 'w1' THEN 1
                WHEN 'w2' THEN 0
                ELSE sort_order
            END;
            DELETE FROM app_settings WHERE key = 'workspace_order_mode:r1';
            DELETE FROM schema_migrations
                WHERE id = '20260506220711_workspace_manual_order_modes';
            ",
        )
        .unwrap();

        db.run_migrations_for_test().unwrap();

        let mode = db
            .get_app_setting(&format!("{WORKSPACE_ORDER_MODE_PREFIX}r1"))
            .unwrap();
        assert_eq!(mode.as_deref(), Some("manual"));
    }

    #[test]
    fn test_update_workspace_status() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.update_workspace_status("w1", &WorkspaceStatus::Archived, None)
            .unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert_eq!(workspaces[0].status, WorkspaceStatus::Archived);
        assert!(workspaces[0].worktree_path.is_none());
    }

    #[test]
    fn test_rename_workspace() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "old-name"))
            .unwrap();
        db.rename_workspace("w1", "new-name", "claudette/new-name")
            .unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert_eq!(workspaces[0].name, "new-name");
        assert_eq!(workspaces[0].branch_name, "claudette/new-name");
    }

    #[test]
    fn test_update_workspace_branch_name() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "friendly-name"))
            .unwrap();
        db.update_workspace_branch_name("w1", "eben/renamed-branch")
            .unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert_eq!(workspaces[0].name, "friendly-name");
        assert_eq!(workspaces[0].branch_name, "eben/renamed-branch");
    }

    #[test]
    fn created_branch_ignores_checkouts_and_follows_our_renames() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        let ws = make_workspace("w1", "r1", "old");
        db.insert_workspace(&ws).unwrap();
        let created = || db.workspace_created_branch("w1").unwrap();
        assert_eq!(created().as_deref(), Some(ws.branch_name.as_str()));

        db.rename_workspace("w1", "new", "claudette/new").unwrap();
        assert_eq!(created().as_deref(), Some("claudette/new"));

        db.update_workspace_branch_name("w1", "feature").unwrap();
        assert_eq!(created().as_deref(), Some("claudette/new"));
        db.rename_workspace("w1", "newer", "claudette/newer")
            .unwrap();
        assert_eq!(created().as_deref(), Some("claudette/new"));

        let imported = make_workspace("w2", "r1", "imported");
        db.insert_workspaces_batch(&[imported]).unwrap();
        assert_eq!(db.workspace_created_branch("w2").unwrap(), None);
        assert_eq!(db.workspace_created_branch("nope").unwrap(), None);
    }

    #[test]
    fn created_branch_backfill_claims_only_names_claudette_gives() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        let ours = |leaf: &str| Some(format!("/base/repo1/{leaf}"));
        let rows = [
            ("a", "sean/a", ours("a"), true),
            ("b", "b", ours("b"), true),
            ("c", "main", ours("c"), false),
            ("d", "sean/feature-d", ours("d"), false),
            // Auto-renamed: the directory keeps the first name.
            ("e", "sean/e", ours("quiet-fern"), true),
            ("f", "sean/f", Some(r"C:\base\repo1\f".into()), true),
            // Imported from elsewhere.
            ("g", "feature/g", Some("/code/repo1-g".into()), false),
            ("h", "h", Some("/code/other/h".into()), false),
            // Archived.
            ("i", "sean/i", None, true),
        ];
        for (name, branch, path, _) in &rows {
            let mut ws = make_workspace(name, "r1", name);
            ws.branch_name = branch.to_string();
            ws.worktree_path = path.clone();
            db.insert_workspaces_batch(&[ws]).unwrap();
        }
        let sql = include_str!("../migrations/20261230021056_workspace_created_branch.sql");
        let backfill = &sql[sql.find("UPDATE").unwrap()..];
        db.conn.execute_batch(backfill).unwrap();
        for (name, branch, _, claimed) in &rows {
            let created = db.workspace_created_branch(name).unwrap();
            assert_eq!(created.as_deref(), claimed.then_some(*branch), "{name}");
        }
    }

    #[test]
    fn test_rename_workspace_unique_conflict() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "name-a"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "name-b"))
            .unwrap();
        // Renaming w1 to "name-b" should fail (unique constraint).
        let result = db.rename_workspace("w1", "name-b", "claudette/name-b");
        assert!(result.is_err());
    }

    #[test]
    fn test_rename_workspace_nonexistent_id() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        // Renaming a workspace that doesn't exist should fail.
        let result = db.rename_workspace("no-such-id", "new-name", "claudette/new-name");
        assert!(result.is_err());
    }

    #[test]
    fn test_update_workspace_name() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "old-name"))
            .unwrap();
        db.update_workspace_name("w1", "new-name").unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert_eq!(workspaces[0].name, "new-name");
        assert_eq!(workspaces[0].branch_name, "claudette/old-name");
    }

    #[test]
    fn test_update_workspace_name_unique_conflict() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "name-a"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "name-b"))
            .unwrap();
        let result = db.update_workspace_name("w1", "name-b");
        assert!(result.is_err());
    }

    #[test]
    fn test_update_workspace_name_nonexistent() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        let result = db.update_workspace_name("no-such-id", "new-name");
        assert!(result.is_err());
    }

    #[test]
    fn test_update_workspace_name_cross_repo_ok() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_repository(&make_repo("r2", "/tmp/repo2", "repo2"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "shared-name"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r2", "other-name"))
            .unwrap();
        db.update_workspace_name("w2", "shared-name").unwrap();
    }

    #[test]
    fn test_is_branch_auto_rename_claimed_defaults_false() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fresh"))
            .unwrap();
        assert!(!db.is_branch_auto_rename_claimed("w1").unwrap());
    }

    #[test]
    fn test_is_branch_auto_rename_claimed_missing_returns_false() {
        // Nonexistent workspaces should read as "not claimed" rather than
        // erroring so callers can treat the missing row as a no-op.
        let db = Database::open_in_memory().unwrap();
        assert!(!db.is_branch_auto_rename_claimed("no-such-id").unwrap());
    }

    #[test]
    fn test_claim_branch_auto_rename_is_one_shot() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fresh"))
            .unwrap();
        // First claim wins, flag flips to 1.
        assert!(db.claim_branch_auto_rename("w1").unwrap());
        assert!(db.is_branch_auto_rename_claimed("w1").unwrap());
        // Second claim is rejected — this is the property that prevents a
        // session restart from re-triggering rename.
        assert!(!db.claim_branch_auto_rename("w1").unwrap());
    }

    #[test]
    fn test_claim_branch_auto_rename_nonexistent_workspace() {
        let db = Database::open_in_memory().unwrap();
        // No row to update, so nothing is claimed. Must not error.
        assert!(!db.claim_branch_auto_rename("no-such-id").unwrap());
    }

    #[test]
    fn test_migration_23_backfill_sql_marks_workspaces_with_chat_history() {
        // Verifies the backfill UPDATE the migration runs: workspaces that
        // already have chat messages at upgrade time get
        // `branch_auto_rename_claimed = 1` so a later turn won't rename them,
        // while chatless workspaces stay at 0 so their first-prompt rename
        // still fires. We exercise the exact UPDATE statement embedded in the
        // version-23 migration against a seeded DB — `open_in_memory` runs
        // migrations on an empty schema, so the only way to observe the
        // backfill path is to re-run its statement after seeding.
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "talked"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "never-talked"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "hi"))
            .unwrap();
        db.conn
            .execute_batch(
                "UPDATE workspaces SET branch_auto_rename_claimed = 1
                   WHERE id IN (SELECT DISTINCT workspace_id FROM chat_messages);",
            )
            .unwrap();
        assert!(db.is_branch_auto_rename_claimed("w1").unwrap());
        assert!(!db.is_branch_auto_rename_claimed("w2").unwrap());
    }

    #[test]
    fn test_delete_workspace() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.delete_workspace("w1").unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert!(workspaces.is_empty());
    }

    #[test]
    fn test_delete_repository_cascades() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        db.insert_workspace(&make_workspace("w2", "r1", "feature"))
            .unwrap();
        db.delete_repository("r1").unwrap();
        let workspaces = db.list_workspaces().unwrap();
        assert!(workspaces.is_empty());
    }

    // --- Workspaces table no longer carries `session_id` / `turn_count`;
    // those columns moved to `chat_sessions` in 20260422000000 and were
    // dropped in 20260508142050. Per-session state tests live in
    // `chat.rs` (see `test_save_chat_session_state_persists_session_id`).

    // --- Metrics capture tests ---

    #[test]
    fn test_agent_session_lifecycle() {
        let db = setup_db_with_workspace();
        db.insert_agent_session("s1", "w1", "r1").unwrap();
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 1);

        // Idempotent insert.
        db.insert_agent_session("s1", "w1", "r1").unwrap();
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 1);

        db.update_agent_session_turn("s1", 3).unwrap();
        let tc: i64 = db
            .conn
            .query_row(
                "SELECT turn_count FROM agent_sessions WHERE id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tc, 3);

        db.end_agent_session("s1", EndReason::Completed).unwrap();
        let (ended_at, completed): (Option<String>, i64) = db
            .conn
            .query_row(
                "SELECT ended_at, completed_ok FROM agent_sessions WHERE id = 's1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(ended_at.is_some());
        assert_eq!(completed, 1);

        // Idempotent end: second call with completed_ok=false must NOT overwrite.
        db.end_agent_session("s1", EndReason::Error).unwrap();
        let completed_after: i64 = db
            .conn
            .query_row(
                "SELECT completed_ok FROM agent_sessions WHERE id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(completed_after, 1);

        // Turn bump on an ended session is a no-op.
        db.update_agent_session_turn("s1", 99).unwrap();
        let tc_after: i64 = db
            .conn
            .query_row(
                "SELECT turn_count FROM agent_sessions WHERE id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tc_after, 3);

        // Reopen clears ended_at so resumed turns can update metrics.
        db.reopen_agent_session("s1").unwrap();
        let ended_after_reopen: Option<String> = db
            .conn
            .query_row(
                "SELECT ended_at FROM agent_sessions WHERE id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(ended_after_reopen.is_none());

        // Turn bump works again after reopen.
        db.update_agent_session_turn("s1", 10).unwrap();
        let tc_reopened: i64 = db
            .conn
            .query_row(
                "SELECT turn_count FROM agent_sessions WHERE id = 's1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tc_reopened, 10);

        // Reopen on an already-open session is a no-op.
        db.reopen_agent_session("s1").unwrap();
    }

    const ALL_END_REASONS: [EndReason; 6] = [
        EndReason::Completed,
        EndReason::Error,
        EndReason::Stopped,
        EndReason::RolledBack,
        EndReason::Interrupted,
        EndReason::Limit,
    ];

    /// `(ended_at, completed_ok, end_reason)` for one `agent_sessions` row.
    fn session_end_state(db: &Database, id: &str) -> (Option<String>, i64, Option<String>) {
        let (ended_at, ok, reason) = db.get_agent_session_end(id).unwrap().unwrap();
        (ended_at, i64::from(ok), reason)
    }

    #[test]
    fn test_end_agent_session_writes_each_reason() {
        let db = setup_db_with_workspace();
        for reason in ALL_END_REASONS {
            let sid = format!("s-{}", reason.as_str());
            db.insert_agent_session(&sid, "w1", "r1").unwrap();
            assert_eq!(session_end_state(&db, &sid), (None, 0, None));

            db.end_agent_session(&sid, reason).unwrap();
            let (ended_at, completed_ok, end_reason) = session_end_state(&db, &sid);
            assert!(ended_at.is_some(), "{reason:?} must set ended_at");
            assert_eq!(end_reason.as_deref(), Some(reason.as_str()));
            assert_eq!(completed_ok == 1, reason == EndReason::Completed);
        }
    }

    #[test]
    fn test_end_agent_session_first_reason_wins() {
        let db = setup_db_with_workspace();
        for (first, second) in [
            (EndReason::Stopped, EndReason::Completed),
            (EndReason::Completed, EndReason::Error),
            (EndReason::Limit, EndReason::Error),
        ] {
            let sid = format!("s-{}-{}", first.as_str(), second.as_str());
            db.insert_agent_session(&sid, "w1", "r1").unwrap();
            db.end_agent_session(&sid, first).unwrap();
            // Pin ended_at to a past instant so an overwrite by the second
            // call (which would stamp `datetime('now')`) is detectable.
            db.conn
                .execute(
                    "UPDATE agent_sessions SET ended_at = '2000-01-01 00:00:00' WHERE id = ?1",
                    params![sid],
                )
                .unwrap();
            let before = session_end_state(&db, &sid);

            db.end_agent_session(&sid, second).unwrap();
            assert_eq!(session_end_state(&db, &sid), before);
            assert_eq!(before.2.as_deref(), Some(first.as_str()));
            assert_eq!(before.1 == 1, first.completed_ok());
        }
    }

    #[test]
    fn test_reopen_clears_end_reason_and_next_end_records_new_reason() {
        let db = setup_db_with_workspace();
        db.insert_agent_session("s1", "w1", "r1").unwrap();
        db.end_agent_session("s1", EndReason::Stopped).unwrap();

        db.reopen_agent_session("s1").unwrap();
        // An open row carries no reason; completed_ok is untouched by reopen.
        assert_eq!(session_end_state(&db, "s1"), (None, 0, None));

        db.end_agent_session("s1", EndReason::Completed).unwrap();
        let (ended_at, completed_ok, end_reason) = session_end_state(&db, "s1");
        assert!(ended_at.is_some());
        assert_eq!(completed_ok, 1);
        assert_eq!(end_reason.as_deref(), Some("completed"));

        // Reopen keeps a prior completed_ok, exactly as before end_reason.
        db.reopen_agent_session("s1").unwrap();
        assert_eq!(session_end_state(&db, "s1"), (None, 1, None));
    }

    #[test]
    fn test_end_agent_session_on_missing_row_is_noop() {
        let db = setup_db_with_workspace();
        db.end_agent_session("missing", EndReason::Error).unwrap();
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 0);
    }

    #[test]
    fn test_end_agent_session_concurrent_ends_leave_one_consistent_triple() {
        // Two teardown paths race on separate connections (as the Tauri
        // commands do). Exactly one end wins; its reason and completed_ok
        // must come from the same call.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("race.db");
        {
            let db = Database::open(&path).unwrap();
            db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
                .unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
                .unwrap();
        }
        for round in 0..20 {
            let sid = format!("race-{round}");
            Database::open(&path)
                .unwrap()
                .insert_agent_session(&sid, "w1", "r1")
                .unwrap();
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = [EndReason::Completed, EndReason::Stopped]
                .into_iter()
                .map(|reason| {
                    let path = path.clone();
                    let sid = sid.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        let db = Database::open(&path).unwrap();
                        barrier.wait();
                        db.end_agent_session(&sid, reason).unwrap();
                        db.conn.changes()
                    })
                })
                .collect();
            let rows_written: u64 = handles.into_iter().map(|h| h.join().unwrap()).sum();
            assert_eq!(rows_written, 1, "exactly one end call may write the row");
            let db = Database::open(&path).unwrap();
            let (ended_at, completed_ok, end_reason) = session_end_state(&db, &sid);
            assert!(ended_at.is_some());
            let reason = EndReason::parse(end_reason.as_deref().unwrap()).unwrap();
            assert!(matches!(reason, EndReason::Completed | EndReason::Stopped));
            assert_eq!(completed_ok == 1, reason.completed_ok());
        }
    }

    #[test]
    fn test_agent_commits_idempotent() {
        let db = setup_db_with_workspace();
        let commit = crate::model::AgentCommit {
            commit_hash: "abc123".into(),
            workspace_id: Some("w1".into()),
            repository_id: "r1".into(),
            session_id: Some("s1".into()),
            additions: 10,
            deletions: 2,
            files_changed: 3,
            committed_at: "2026-04-17T12:00:00Z".into(),
        };
        db.insert_agent_commits_batch("w1", "r1", Some("s1"), std::slice::from_ref(&commit))
            .unwrap();
        db.insert_agent_commits_batch("w1", "r1", Some("s1"), &[commit])
            .unwrap();
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_commits"), 1);
    }

    #[test]
    fn test_agent_commits_same_hash_across_workspaces() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();
        let shared_hash = "deadbeef".to_string();
        let commit_w1 = crate::model::AgentCommit {
            commit_hash: shared_hash.clone(),
            workspace_id: Some("w1".into()),
            repository_id: "r1".into(),
            session_id: Some("s1".into()),
            additions: 1,
            deletions: 0,
            files_changed: 1,
            committed_at: "2026-04-17T12:00:00Z".into(),
        };
        let commit_w2 = crate::model::AgentCommit {
            commit_hash: shared_hash,
            workspace_id: Some("w2".into()),
            repository_id: "r1".into(),
            session_id: Some("s2".into()),
            additions: 1,
            deletions: 0,
            files_changed: 1,
            committed_at: "2026-04-17T12:00:00Z".into(),
        };
        db.insert_agent_commits_batch("w1", "r1", Some("s1"), &[commit_w1])
            .unwrap();
        db.insert_agent_commits_batch("w2", "r1", Some("s2"), &[commit_w2])
            .unwrap();
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_commits"), 2);
    }

    #[test]
    fn test_materialize_summary_on_hard_delete() {
        let db = setup_db_with_workspace();
        // Seed: one session, one commit, a few messages, a slash command.
        db.insert_agent_session("s1", "w1", "r1").unwrap();
        db.update_agent_session_turn("s1", 5).unwrap();
        db.end_agent_session("s1", EndReason::Completed).unwrap();

        let commit = crate::model::AgentCommit {
            commit_hash: "h1".into(),
            workspace_id: Some("w1".into()),
            repository_id: "r1".into(),
            session_id: Some("s1".into()),
            additions: 50,
            deletions: 10,
            files_changed: 4,
            committed_at: "2026-04-17T12:00:00Z".into(),
        };
        db.insert_agent_commits_batch("w1", "r1", Some("s1"), &[commit])
            .unwrap();

        let sess_id = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        for (id, role) in [("m1", "user"), ("m3", "user"), ("m4", "system")] {
            db.conn
                .execute(
                    "INSERT INTO chat_messages (id, workspace_id, chat_session_id, role, content, cost_usd)
                     VALUES (?1, 'w1', ?2, ?3, 'x', 0.01)",
                    params![id, sess_id, role],
                )
                .unwrap();
        }
        db.conn
            .execute(
                "INSERT INTO chat_messages (id, workspace_id, chat_session_id, role, content, cost_usd, input_tokens, output_tokens)
                 VALUES ('m2', 'w1', ?1, 'assistant', 'x', 0.01, 12000, 3000)",
                params![sess_id],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO slash_command_usage (workspace_id, command_name, use_count)
                 VALUES ('w1', '/foo', 7)",
                [],
            )
            .unwrap();

        // Hard-delete with materialization.
        db.delete_workspace_with_summary("w1").unwrap();

        // Workspace and child rows gone; summary present.
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM workspaces WHERE id = 'w1'"),
            0
        );
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 0);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_commits"), 0);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM chat_messages"), 0);
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM slash_command_usage"),
            0
        );
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_workspace_summaries"),
            1
        );
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_agent_sessions"),
            1
        );
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_agent_commits"),
            1
        );
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_slash_command_usage"),
            1
        );

        let (sessions, turns, commits, adds, dels, msgs_u, msgs_a, msgs_s, slash_used): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = db
            .conn
            .query_row(
                "SELECT sessions_started, total_turns, commits_made, total_additions,
                        total_deletions, messages_user, messages_assistant, messages_system,
                        slash_commands_used
                 FROM deleted_workspace_summaries WHERE workspace_id = 'w1'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(sessions, 1);
        assert_eq!(turns, 5);
        assert_eq!(commits, 1);
        assert_eq!(adds, 50);
        assert_eq!(dels, 10);
        assert_eq!(msgs_u, 2);
        assert_eq!(msgs_a, 1);
        assert_eq!(msgs_s, 1);
        assert_eq!(slash_used, 7);

        let (total_in, total_out): (i64, i64) = db
            .conn
            .query_row(
                "SELECT total_input_tokens, total_output_tokens
                 FROM deleted_workspace_summaries WHERE workspace_id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(total_in, 12000);
        assert_eq!(total_out, 3000);

        let (turns, completed_ok): (i64, i64) = db
            .conn
            .query_row(
                "SELECT turn_count, completed_ok
                 FROM deleted_agent_sessions WHERE workspace_id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((turns, completed_ok), (5, 1));

        let (adds, dels): (i64, i64) = db
            .conn
            .query_row(
                "SELECT additions, deletions
                 FROM deleted_agent_commits WHERE workspace_id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((adds, dels), (50, 10));

        let (command_name, use_count): (String, i64) = db
            .conn
            .query_row(
                "SELECT command_name, use_count
                 FROM deleted_slash_command_usage WHERE workspace_id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((command_name, use_count), ("/foo".to_string(), 7));
    }

    #[test]
    fn test_delete_workspace_idempotent() {
        let db = setup_db_with_workspace();
        db.delete_workspace_with_summary("w1").unwrap();
        // Second delete of the same workspace must succeed (no-op).
        db.delete_workspace_with_summary("w1").unwrap();
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) FROM deleted_workspace_summaries WHERE workspace_id = 'w1'"
            ),
            1
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) FROM deleted_agent_sessions WHERE workspace_id = 'w1'"
            ),
            0
        );
    }

    #[test]
    fn test_delete_workspace_deferring_housekeeping_commits_and_returns_work() {
        let db = setup_db_with_workspace();
        let work = db
            .delete_workspace_with_summary_deferring_housekeeping("w1")
            .unwrap();
        assert!(!work.is_empty());
        assert!(db.list_workspaces().unwrap().is_empty());
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) FROM deleted_workspace_summaries WHERE workspace_id = 'w1'"
            ),
            1
        );
        // Running the deferred housekeeping afterwards succeeds and is safe
        // on an already-deleted row.
        db.run_post_delete_housekeeping(work);
        // Second call on missing row is an idempotent no-op with empty work.
        let again = db
            .delete_workspace_with_summary_deferring_housekeeping("w1")
            .unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn test_archive_leaves_metrics_untouched() {
        let db = setup_db_with_workspace();
        db.insert_agent_session("s1", "w1", "r1").unwrap();
        db.end_agent_session("s1", EndReason::Completed).unwrap();
        let commit = crate::model::AgentCommit {
            commit_hash: "h1".into(),
            workspace_id: Some("w1".into()),
            repository_id: "r1".into(),
            session_id: Some("s1".into()),
            additions: 1,
            deletions: 0,
            files_changed: 1,
            committed_at: "2026-04-17T12:00:00Z".into(),
        };
        db.insert_agent_commits_batch("w1", "r1", Some("s1"), &[commit])
            .unwrap();

        db.update_workspace_status("w1", &WorkspaceStatus::Archived, None)
            .unwrap();

        // Archive is soft-delete: metric rows stay put, no summary is written.
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 1);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_commits"), 1);
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_workspace_summaries"),
            0
        );
    }

    #[test]
    fn test_delete_repository_materializes_summary_for_each_workspace() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "feature"))
            .unwrap();

        // Seed both workspaces with a session + a commit so the per-workspace
        // aggregates are non-trivially distinct.
        for (sid, wid, turns, adds) in [("s1", "w1", 4, 12), ("s2", "w2", 9, 30)] {
            db.insert_agent_session(sid, wid, "r1").unwrap();
            db.update_agent_session_turn(sid, turns).unwrap();
            db.end_agent_session(sid, EndReason::Completed).unwrap();
            let commit = crate::model::AgentCommit {
                commit_hash: format!("hash-{wid}"),
                workspace_id: Some(wid.into()),
                repository_id: "r1".into(),
                session_id: Some(sid.into()),
                additions: adds,
                deletions: 1,
                files_changed: 1,
                committed_at: "2026-04-17T12:00:00Z".into(),
            };
            db.insert_agent_commits_batch(wid, "r1", Some(sid), &[commit])
                .unwrap();
        }

        db.delete_repository_with_summaries("r1").unwrap();

        // Repository + both workspaces gone, raw metric rows cascaded away.
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM repositories"), 0);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM workspaces"), 0);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_sessions"), 0);
        assert_eq!(count_rows(&db, "SELECT COUNT(*) FROM agent_commits"), 0);
        // One frozen summary per pre-existing workspace.
        assert_eq!(
            count_rows(&db, "SELECT COUNT(*) FROM deleted_workspace_summaries"),
            2
        );
        // Per-workspace aggregates are preserved distinctly (not co-mingled).
        let (turns_w1, adds_w1): (i64, i64) = db
            .conn
            .query_row(
                "SELECT total_turns, total_additions FROM deleted_workspace_summaries
                 WHERE workspace_id = 'w1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let (turns_w2, adds_w2): (i64, i64) = db
            .conn
            .query_row(
                "SELECT total_turns, total_additions FROM deleted_workspace_summaries
                 WHERE workspace_id = 'w2'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((turns_w1, adds_w1), (4, 12));
        assert_eq!((turns_w2, adds_w2), (9, 30));
    }

    /// Regression: an unknown `status` string in the `workspaces` table must
    /// surface as a `FromSqlConversionFailure`, not silently coerce to a
    /// default. See issue #485.
    #[test]
    fn test_list_workspaces_unknown_status_returns_error() {
        let db = setup_db_with_workspace();
        db.conn
            .execute(
                "UPDATE workspaces SET status = 'frozen' WHERE id = 'w1'",
                [],
            )
            .unwrap();
        let result = db.list_workspaces();
        match result {
            Err(rusqlite::Error::FromSqlConversionFailure(idx, ty, _)) => {
                assert_eq!(idx, 5, "expected workspaces.status column index 5");
                assert_eq!(
                    ty,
                    rusqlite::types::Type::Text,
                    "expected workspaces.status to be reported as TEXT"
                );
            }
            other => {
                panic!("expected FromSqlConversionFailure for unknown status, got: {other:?}",)
            }
        }
    }

    #[test]
    fn input_values_roundtrip() {
        let db = setup_db_with_workspace();
        // Default is None.
        let workspaces = db.list_workspaces().unwrap();
        let ws = workspaces.iter().find(|w| w.id == "w1").unwrap();
        assert!(ws.input_values.is_none());

        // Persist and read back.
        let mut values = std::collections::HashMap::new();
        values.insert("TICKET_ID".to_string(), "PROJ-42".to_string());
        values.insert("RETRIES".to_string(), "5".to_string());
        db.set_workspace_input_values("w1", Some(&values)).unwrap();

        let loaded = db.get_workspace_input_values("w1").unwrap();
        assert_eq!(
            loaded.as_ref().unwrap().get("TICKET_ID"),
            Some(&"PROJ-42".to_string())
        );
        assert_eq!(
            loaded.as_ref().unwrap().get("RETRIES"),
            Some(&"5".to_string())
        );

        // Empty map clears.
        db.set_workspace_input_values("w1", Some(&std::collections::HashMap::new()))
            .unwrap();
        assert!(db.get_workspace_input_values("w1").unwrap().is_none());
    }
}
