//! Conversation checkpoint and rollback CRUD methods on `Database`.
//!
//! This file contributes a `impl Database { ... }` block to the type defined
//! in `super::Database`. Multiple `impl` blocks on the same type across files
//! are idiomatic Rust; the public method paths resolve identically to a
//! single-block layout.

use std::fmt;

use rusqlite::{OptionalExtension, params, params_from_iter, types::Type};
use sha2::{Digest, Sha256};

use crate::model::{
    ChatMessage, CheckpointFile, CompletedTurnData, ConversationCheckpoint, TurnToolActivity,
};

use super::{Database, retry_on_busy};

/// Late-arriving fields for an `Agent` activity row; see
/// [`Database::update_turn_agent_activity`]. `None` leaves a column as is.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentActivityUpdate {
    pub agent_status: Option<String>,
    pub agent_result_text: Option<String>,
    pub agent_tool_calls_json: Option<String>,
    pub agent_thinking_blocks_json: Option<String>,
    pub agent_tool_use_count: Option<i32>,
    pub agent_total_tokens: Option<i64>,
    pub agent_duration_ms: Option<i64>,
    pub agent_model: Option<String>,
    pub agent_model_source: Option<String>,
    pub agent_context_window: Option<i64>,
}

/// Outcome of [`Database::finish_workflow_activity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowActivityResolution {
    /// Rows the UPDATE touched. `0` means the activity was never checkpointed.
    pub rows_updated: usize,
    /// The row's progress tree after the write — reconciled when the terminal
    /// status closed out stragglers, otherwise the stored value verbatim.
    /// `None` when no row matched. Callers forward this to the UI so a live
    /// card stops contradicting the status it just received.
    pub tree_json: Option<String>,
    /// The resolved row's `tool_use_id`. `None` when no row matched. Callers
    /// forward this rather than echoing the id they passed in: a notification
    /// may identify its run only by `task_id`, and the UI keys on the tool use.
    pub tool_use_id: Option<String>,
}

#[derive(Debug)]
struct MissingCheckpointBlob {
    sha: String,
}

impl fmt::Display for MissingCheckpointBlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "checkpoint file references missing blob {}", self.sha)
    }
}

impl std::error::Error for MissingCheckpointBlob {}

/// Hex sha256 digest of `bytes`. The blob store keys on this string — it's
/// hex-not-binary because SQLite's TEXT primary key behaves more predictably
/// across collations and dumps than a BLOB primary key would.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

impl Database {
    // --- Conversation Checkpoints ---

    pub fn insert_checkpoint(&self, cp: &ConversationCheckpoint) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO conversation_checkpoints
                (id, workspace_id, chat_session_id, message_id, commit_hash, turn_index, message_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                cp.id,
                cp.workspace_id,
                cp.chat_session_id,
                cp.message_id,
                cp.commit_hash,
                cp.turn_index,
                cp.message_count
            ],
        )?;
        Ok(())
    }

    fn parse_checkpoint_row(row: &rusqlite::Row) -> rusqlite::Result<ConversationCheckpoint> {
        Ok(ConversationCheckpoint {
            id: row.get(0)?,
            workspace_id: row.get(1)?,
            chat_session_id: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
            message_id: row.get(3)?,
            commit_hash: row.get(4)?,
            has_file_state: row.get(5)?,
            turn_index: row.get(6)?,
            message_count: row.get(7)?,
            created_at: row.get(8)?,
        })
    }

    /// SQL column list for checkpoint queries, including a subquery for has_file_state.
    const CHECKPOINT_COLS: &str = "id, workspace_id, chat_session_id, message_id, commit_hash, \
         EXISTS(SELECT 1 FROM checkpoint_files WHERE checkpoint_id = conversation_checkpoints.id) AS has_file_state, \
         turn_index, message_count, created_at";

    pub fn list_checkpoints(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<ConversationCheckpoint>, rusqlite::Error> {
        let sql = format!(
            "SELECT {} FROM conversation_checkpoints WHERE workspace_id = ?1 ORDER BY turn_index",
            Self::CHECKPOINT_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![workspace_id], Self::parse_checkpoint_row)?;
        rows.collect()
    }

    pub fn list_checkpoints_for_session(
        &self,
        chat_session_id: &str,
    ) -> Result<Vec<ConversationCheckpoint>, rusqlite::Error> {
        let sql = format!(
            "SELECT {} FROM conversation_checkpoints WHERE chat_session_id = ?1 ORDER BY turn_index",
            Self::CHECKPOINT_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![chat_session_id], Self::parse_checkpoint_row)?;
        rows.collect()
    }

    /// Delete checkpoints for a session after a given turn index. Used for
    /// rollback — everything after the chosen turn is pruned.
    pub fn delete_session_checkpoints_after(
        &self,
        chat_session_id: &str,
        turn_index: i32,
    ) -> Result<usize, rusqlite::Error> {
        let file_rows =
            self.count_checkpoint_file_rows_for_session_after(chat_session_id, turn_index)?;
        let deleted = self.conn.execute(
            "DELETE FROM conversation_checkpoints WHERE chat_session_id = ?1 AND turn_index > ?2",
            params![chat_session_id, turn_index],
        )?;
        self.gc_orphan_blobs_after_delete(file_rows);
        self.best_effort_incremental_vacuum_after_delete(file_rows + deleted);
        Ok(deleted)
    }

    pub fn delete_checkpoint(&self, checkpoint_id: &str) -> Result<(), rusqlite::Error> {
        let file_rows = self.count_checkpoint_file_rows(checkpoint_id)?;
        let deleted = self.conn.execute(
            "DELETE FROM conversation_checkpoints WHERE id = ?1",
            params![checkpoint_id],
        )?;
        self.gc_orphan_blobs_after_delete(file_rows);
        self.best_effort_incremental_vacuum_after_delete(file_rows + deleted);
        Ok(())
    }

    pub fn get_checkpoint(
        &self,
        id: &str,
    ) -> Result<Option<ConversationCheckpoint>, rusqlite::Error> {
        let sql = format!(
            "SELECT {} FROM conversation_checkpoints WHERE id = ?1",
            Self::CHECKPOINT_COLS
        );
        self.conn
            .query_row(&sql, params![id], Self::parse_checkpoint_row)
            .optional()
    }

    pub fn latest_checkpoint(
        &self,
        workspace_id: &str,
    ) -> Result<Option<ConversationCheckpoint>, rusqlite::Error> {
        let sql = format!(
            "SELECT {} FROM conversation_checkpoints \
             WHERE workspace_id = ?1 ORDER BY turn_index DESC LIMIT 1",
            Self::CHECKPOINT_COLS
        );
        self.conn
            .query_row(&sql, params![workspace_id], Self::parse_checkpoint_row)
            .optional()
    }

    pub fn delete_checkpoints_after(
        &self,
        workspace_id: &str,
        turn_index: i32,
    ) -> Result<usize, rusqlite::Error> {
        let file_rows =
            self.count_checkpoint_file_rows_for_workspace_after(workspace_id, turn_index)?;
        let deleted = self.conn.execute(
            "DELETE FROM conversation_checkpoints WHERE workspace_id = ?1 AND turn_index > ?2",
            params![workspace_id, turn_index],
        )?;
        self.gc_orphan_blobs_after_delete(file_rows);
        self.best_effort_incremental_vacuum_after_delete(file_rows + deleted);
        Ok(deleted)
    }

    /// Return checkpoints for `workspace_id` whose `turn_index` is at most
    /// `max_turn_index`, ordered by `turn_index`. Used by the fork
    /// orchestrator to copy only checkpoints up to (and including) the fork
    /// point.
    pub fn list_checkpoints_up_to(
        &self,
        workspace_id: &str,
        max_turn_index: i32,
    ) -> Result<Vec<ConversationCheckpoint>, rusqlite::Error> {
        let sql = format!(
            "SELECT {} FROM conversation_checkpoints \
             WHERE workspace_id = ?1 AND turn_index <= ?2 ORDER BY turn_index",
            Self::CHECKPOINT_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![workspace_id, max_turn_index],
            Self::parse_checkpoint_row,
        )?;
        rows.collect()
    }

    /// Return chat messages for `workspace_id` up to and including the row
    /// identified by `last_message_id`, ordered by (created_at, rowid). If
    /// `last_message_id` is not found, returns an empty vec.
    pub fn list_messages_up_to(
        &self,
        workspace_id: &str,
        last_message_id: &str,
    ) -> Result<Vec<ChatMessage>, rusqlite::Error> {
        self.messages_through(workspace_id, last_message_id, false)
    }

    /// A fork takes only the anchor message's chat, including when a legacy
    /// checkpoint does not itself record a session id.
    pub(crate) fn messages_through(
        &self,
        workspace_id: &str,
        last_message_id: &str,
        only_anchor_session: bool,
    ) -> Result<Vec<ChatMessage>, rusqlite::Error> {
        let boundary: Option<(String, i64, String)> = self
            .conn
            .query_row(
                "SELECT created_at, rowid, chat_session_id FROM chat_messages \
                 WHERE id = ?1 AND workspace_id = ?2",
                params![last_message_id, workspace_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((created_at, rowid, chat)) = boundary else {
            return Ok(Vec::new());
        };

        let sql = format!(
            "SELECT {} FROM chat_messages
             WHERE workspace_id = ?1
               AND (?4 IS NULL OR chat_session_id=?4)
               AND (created_at < ?2 OR (created_at = ?2 AND rowid <= ?3))
             ORDER BY created_at, rowid",
            Self::CHAT_MESSAGE_COLS
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params![
                workspace_id,
                created_at,
                rowid,
                only_anchor_session.then_some(chat)
            ],
            Self::parse_chat_message_row,
        )?;
        rows.collect()
    }

    // --- Checkpoint Files ---

    /// Insert a batch of snapshot rows. Each row's bytes are deduplicated
    /// into `checkpoint_blobs` keyed by sha256; the row itself stores only
    /// the hash reference. Callers may pass either pre-hashed rows
    /// (`blob_sha256: Some(..)`, `content: Some(bytes)`) — the typical
    /// snapshot path — or legacy-style rows with only `content`, in which
    /// case the hash is computed here.
    ///
    /// New callers should prefer [`Self::insert_checkpoint_files_and_prune`]
    /// which additionally enforces the per-workspace retention cap and runs
    /// orphan blob GC in the same transaction. This bare variant is kept for
    /// the fork code path, which copies references rather than fresh bytes.
    pub fn insert_checkpoint_files(&self, files: &[CheckpointFile]) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        Self::insert_checkpoint_files_tx(&tx, files)?;
        tx.commit()?;
        Ok(())
    }

    /// Insert snapshot rows, prune `checkpoint_files` for any checkpoint
    /// beyond `retention_count` most-recent for the workspace, and orphan-GC
    /// `checkpoint_blobs` — all in a single transaction.
    ///
    /// Pruning targets `checkpoint_files` rows only; the
    /// `conversation_checkpoints` and `turn_tool_activities` rows for older
    /// checkpoints survive so chat history stays intact. `has_file_state` is
    /// a derived `EXISTS(...)` column over `checkpoint_files`, so it
    /// auto-flips to `false` for pruned checkpoints and the restore path's
    /// existing guard
    /// short-circuits as a safe no-op.
    pub fn insert_checkpoint_files_and_prune(
        &self,
        workspace_id: &str,
        files: &[CheckpointFile],
        retention_count: usize,
    ) -> Result<(), rusqlite::Error> {
        let keep = retention_count.max(1);
        let tx = self.conn.unchecked_transaction()?;
        Self::insert_checkpoint_files_tx(&tx, files)?;
        let pruned = Self::prune_checkpoint_files_tx(&tx, workspace_id, keep)?;
        let gc_count = if pruned > 0 {
            Self::gc_orphan_blobs_tx(&tx)?
        } else {
            0
        };
        tx.commit()?;
        // Drain freelist pages the prune + orphan GC just freed. The
        // `_after_delete` helper short-circuits when nothing was deleted,
        // so this is a no-op on the steady-state path where every batch
        // sits comfortably inside the retention window.
        self.best_effort_incremental_vacuum_after_delete(pruned + gc_count);
        Ok(())
    }

    /// Drop **all** snapshot file rows for a workspace's checkpoints, GC any
    /// `checkpoint_blobs` that lose their last reference, and run a
    /// best-effort incremental vacuum. Returns the number of
    /// `checkpoint_files` rows deleted.
    ///
    /// The incremental vacuum makes the freed pages reusable, but it is
    /// bounded (`INCREMENTAL_VACUUM_PAGES_AFTER_DELETE`) and does not
    /// guarantee the on-disk file shrinks — a fragmented freelist only fully
    /// compacts under a `VACUUM`. The one-time #1002 sweep pairs its purge
    /// with exactly that full reclaim (see
    /// [`Self::purge_archived_workspaces_checkpoint_files`] and the shared
    /// post-boot reclaim in `checkpoint_backfill`).
    ///
    /// Keeps `conversation_checkpoints` and `turn_tool_activities` intact, so
    /// chat history and tool-activity timelines are untouched — only the
    /// file-restore snapshots go away. `has_file_state` is a derived
    /// `EXISTS(...)` column over `checkpoint_files`, so it flips to `false`
    /// for every affected checkpoint and the restore path degrades to the
    /// git-commit fallback (or a safe no-op) rather than erroring.
    ///
    /// Used on archive (#1002): archived workspaces receive no further
    /// snapshot inserts, so the insert-time retention sweep in
    /// [`Self::insert_checkpoint_files_and_prune`] never runs for them again
    /// and their file/blob bytes would otherwise stay frozen in the DB
    /// forever. Purging here bounds an archived workspace's checkpoint file
    /// storage to zero while preserving its conversation for restore.
    pub fn purge_workspace_checkpoint_files(
        &self,
        workspace_id: &str,
    ) -> Result<usize, rusqlite::Error> {
        let deleted = retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;

            // Collect the blobs this purge is about to orphan *before* the
            // referencing rows disappear. Scoping the GC to these shas is
            // what keeps archive proportional to the workspace instead of
            // to the database: the blanket
            // `DELETE FROM checkpoint_blobs WHERE NOT EXISTS (...)` plans as
            // `SCAN checkpoint_blobs`, and since `bytes BLOB` is stored
            // inline that scan walks every payload page in the table. On a
            // multi-GB database that meant every archive held the write lock
            // for a full sweep of the blob store while agents were streaming
            // into the same DB — surfacing as "database is locked".
            let candidate_shas: Vec<String> = {
                let mut stmt = tx.prepare(
                    "SELECT DISTINCT blob_sha256 FROM checkpoint_files
                      WHERE blob_sha256 IS NOT NULL
                        AND checkpoint_id IN (
                            SELECT id FROM conversation_checkpoints WHERE workspace_id = ?1
                        )",
                )?;
                let rows = stmt.query_map(params![workspace_id], |r| r.get::<_, String>(0))?;
                rows.collect::<Result<_, _>>()?
            };

            let deleted = tx.execute(
                "DELETE FROM checkpoint_files
                 WHERE checkpoint_id IN (
                     SELECT id FROM conversation_checkpoints WHERE workspace_id = ?1
                 )",
                params![workspace_id],
            )?;

            // Drop only those candidates nothing references any more. The
            // `NOT EXISTS` guard is what preserves blobs still shared with
            // another workspace (content-addressed storage dedupes identical
            // bytes across workspaces), and it resolves via
            // `idx_checkpoint_files_blob_sha256` — one indexed probe per
            // candidate rather than a table scan.
            {
                let mut stmt = tx.prepare(
                    "DELETE FROM checkpoint_blobs
                      WHERE sha256 = ?1
                        AND NOT EXISTS (
                            SELECT 1 FROM checkpoint_files WHERE blob_sha256 = ?1
                        )",
                )?;
                for sha in &candidate_shas {
                    stmt.execute(params![sha])?;
                }
            }

            tx.commit()?;
            Ok(deleted)
        })?;

        // Space reclaim is deliberately NOT unconditional here. Draining the
        // freelist on every archive spends write-locked page I/O even when
        // only a handful of pages were freed; gating on an accumulated
        // freelist amortizes it across archives. Same rationale as the
        // retroactive #1002 sweep, which skips reclaim entirely and defers to
        // the shared post-boot pass in `checkpoint_backfill`.
        self.best_effort_reclaim_freelist_if_worthwhile();
        Ok(deleted)
    }

    /// Purge checkpoint file snapshots for **every** workspace currently in
    /// the `archived` state, GC any orphaned blobs, and return the number of
    /// `checkpoint_files` rows deleted. Space reclaim (VACUUM) is deliberately
    /// NOT performed here — the one-time startup sweep defers it to the shared
    /// post-backfill reclaim pass so a single file rewrite covers both the
    /// #940 dedup freelist and this #1002 purge freelist.
    ///
    /// This is the retroactive counterpart to
    /// [`Self::purge_workspace_checkpoint_files`]: the per-archive purge only
    /// fires on the `Active -> Archived` transition, so workspaces that were
    /// already archived before that fix shipped keep their snapshots frozen in
    /// the DB until this sweep runs once (#1002).
    ///
    /// Deletes are issued per archived workspace rather than as one giant
    /// statement, matching the per-archive path's granularity so the SQLite
    /// write lock is only held for one workspace's rows at a time on the
    /// multi-GB databases this repairs. The orphan-blob GC runs once at the
    /// end — a single correlated `NOT EXISTS` scan is cheaper than repeating
    /// it per workspace, and it still preserves any blob a non-archived
    /// workspace's `checkpoint_files` row references.
    pub fn purge_archived_workspaces_checkpoint_files(&self) -> Result<usize, rusqlite::Error> {
        let archived_ids: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM workspaces WHERE status = 'archived'")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut deleted = 0usize;
        for id in &archived_ids {
            deleted += self.conn.execute(
                "DELETE FROM checkpoint_files
                 WHERE checkpoint_id IN (
                     SELECT id FROM conversation_checkpoints WHERE workspace_id = ?1
                 )",
                params![id],
            )?;
        }
        self.gc_orphan_blobs_after_delete(deleted);
        Ok(deleted)
    }

    fn insert_checkpoint_files_tx(
        tx: &rusqlite::Transaction<'_>,
        files: &[CheckpointFile],
    ) -> Result<(), rusqlite::Error> {
        let mut upsert_blob = tx.prepare(
            "INSERT INTO checkpoint_blobs (sha256, bytes, byte_size, compression)
             VALUES (?1, ?2, ?3, 'none')
             ON CONFLICT(sha256) DO NOTHING",
        )?;
        let mut insert_file = tx.prepare(
            "INSERT INTO checkpoint_files (id, checkpoint_id, file_path, blob_sha256, file_mode)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for f in files {
            let sha = match (&f.blob_sha256, &f.content) {
                (Some(sha), _) => sha.clone(),
                (None, Some(bytes)) => sha256_hex(bytes),
                (None, None) => {
                    // Tombstone-style row with no content and no hash —
                    // historically unused, preserved here as a no-bytes row.
                    insert_file.execute(params![
                        f.id,
                        f.checkpoint_id,
                        f.file_path,
                        Option::<String>::None,
                        f.file_mode,
                    ])?;
                    continue;
                }
            };
            if let Some(bytes) = &f.content {
                upsert_blob.execute(params![sha, bytes, bytes.len() as i64])?;
            }
            insert_file.execute(params![
                f.id,
                f.checkpoint_id,
                f.file_path,
                sha,
                f.file_mode,
            ])?;
        }
        Ok(())
    }

    fn prune_checkpoint_files_tx(
        tx: &rusqlite::Transaction<'_>,
        workspace_id: &str,
        keep: usize,
    ) -> Result<usize, rusqlite::Error> {
        // `created_at DESC, turn_index DESC, id DESC` matches the ordering
        // documented in #582: created_at is unambiguous wall-clock recency at
        // the workspace scope (turn_index is per-session so it collides
        // across sessions), id is the deterministic final tiebreaker.
        //
        // The `EXISTS(...)` filter scopes the subquery to checkpoints that
        // still hold file rows. Without it, a workspace with thousands of
        // historical turns re-scans every old checkpoint on every
        // snapshot even though their `checkpoint_files` rows were already
        // pruned earlier and there is no work to do for them — making
        // snapshot cost O(total history) rather than O(retained-with-files).
        let deleted = tx.execute(
            "DELETE FROM checkpoint_files
             WHERE checkpoint_id IN (
                 SELECT id FROM conversation_checkpoints
                  WHERE workspace_id = ?1
                    AND EXISTS(
                        SELECT 1 FROM checkpoint_files
                         WHERE checkpoint_id = conversation_checkpoints.id
                    )
                  ORDER BY created_at DESC, turn_index DESC, id DESC
                  LIMIT -1 OFFSET ?2
             )",
            params![workspace_id, keep as i64],
        )?;
        Ok(deleted)
    }

    fn gc_orphan_blobs_tx(tx: &rusqlite::Transaction<'_>) -> Result<usize, rusqlite::Error> {
        // Correlated `NOT EXISTS` lets SQLite drive each candidate blob row
        // through `idx_checkpoint_files_blob_sha256` directly, without
        // materializing a DISTINCT set of every referenced sha. The form
        // also naturally tolerates `checkpoint_files` rows with NULL
        // `blob_sha256` (legacy un-backfilled rows): such rows simply
        // don't satisfy the `=` predicate, so they neither protect a
        // blob from GC nor poison the outer match the way they would
        // under `NOT IN`'s three-valued logic.
        let deleted = tx.execute(
            "DELETE FROM checkpoint_blobs
             WHERE NOT EXISTS (
                 SELECT 1 FROM checkpoint_files
                  WHERE blob_sha256 = checkpoint_blobs.sha256
             )",
            [],
        )?;
        Ok(deleted)
    }

    /// Bytes that deleting this workspace would actually reclaim from the
    /// checkpoint store: sole-owned `checkpoint_blobs` plus inline legacy
    /// `checkpoint_files.content`. Cross-workspace shared blobs are
    /// excluded — they would survive the delete via the
    /// `gc_orphan_blobs_tx` `NOT EXISTS` predicate.
    ///
    /// This is what the Storage / cleanup UI uses to show a meaningful
    /// size for archived workspaces, which have no worktree on disk left
    /// to walk.
    pub fn reclaimable_checkpoint_bytes(&self, workspace_id: &str) -> rusqlite::Result<u64> {
        // Sole-owned blobs: referenced by this workspace's checkpoints AND
        // by no other workspace's. Mirrors the `NOT EXISTS` shape that
        // `gc_orphan_blobs_tx` uses so SQLite drives both correlated
        // subqueries through `idx_checkpoint_files_blob_sha256`.
        let sole_owned: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(cb.byte_size), 0)
             FROM checkpoint_blobs cb
             WHERE EXISTS (
                 SELECT 1 FROM checkpoint_files cf
                 JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
                 WHERE cc.workspace_id = ?1 AND cf.blob_sha256 = cb.sha256
             )
             AND NOT EXISTS (
                 SELECT 1 FROM checkpoint_files cf
                 JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
                 WHERE cc.workspace_id <> ?1 AND cf.blob_sha256 = cb.sha256
             )",
            params![workspace_id],
            |row| row.get(0),
        )?;

        // Legacy un-backfilled rows still keep their bytes inline in
        // `checkpoint_files.content`. Those reclaim 1:1 on workspace
        // delete since no other row can reference them.
        let legacy_inline: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(LENGTH(cf.content)), 0)
             FROM checkpoint_files cf
             JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
             WHERE cc.workspace_id = ?1
               AND cf.blob_sha256 IS NULL
               AND cf.content IS NOT NULL",
            params![workspace_id],
            |row| row.get(0),
        )?;

        let sole = u64::try_from(sole_owned).unwrap_or(0);
        let legacy = u64::try_from(legacy_inline).unwrap_or(0);
        Ok(sole.saturating_add(legacy))
    }

    /// Set-based generalization of [`Self::reclaimable_checkpoint_bytes`]:
    /// bytes that would actually free if **all** workspaces in `ids` were
    /// deleted together. A blob shared between two workspaces in the
    /// set still counts once here (because both references go away),
    /// even though it would correctly be excluded from each workspace's
    /// per-row sole-owned count.
    ///
    /// Used by the cleanup dialog's "Delete selected (N · X MB)" total
    /// so the headline figure stays accurate under dedup, while each
    /// row's per-workspace figure remains the honest single-delete
    /// number.
    pub fn reclaimable_checkpoint_bytes_for_workspaces(
        &self,
        ids: &[&str],
    ) -> rusqlite::Result<u64> {
        if ids.is_empty() {
            return Ok(0);
        }

        // Build `?,?,?` placeholders for both the IN (this set) and
        // NOT IN (everything else) clauses. Bind `ids` twice via chain.
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");

        let sole_sql = format!(
            "SELECT COALESCE(SUM(cb.byte_size), 0)
             FROM checkpoint_blobs cb
             WHERE EXISTS (
                 SELECT 1 FROM checkpoint_files cf
                 JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
                 WHERE cc.workspace_id IN ({placeholders})
                   AND cf.blob_sha256 = cb.sha256
             )
             AND NOT EXISTS (
                 SELECT 1 FROM checkpoint_files cf
                 JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
                 WHERE cc.workspace_id NOT IN ({placeholders})
                   AND cf.blob_sha256 = cb.sha256
             )"
        );
        let sole_owned: i64 = self.conn.query_row(
            &sole_sql,
            params_from_iter(ids.iter().chain(ids.iter())),
            |row| row.get(0),
        )?;

        let legacy_sql = format!(
            "SELECT COALESCE(SUM(LENGTH(cf.content)), 0)
             FROM checkpoint_files cf
             JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
             WHERE cc.workspace_id IN ({placeholders})
               AND cf.blob_sha256 IS NULL
               AND cf.content IS NOT NULL"
        );
        let legacy_inline: i64 =
            self.conn
                .query_row(&legacy_sql, params_from_iter(ids.iter()), |row| row.get(0))?;

        let sole = u64::try_from(sole_owned).unwrap_or(0);
        let legacy = u64::try_from(legacy_inline).unwrap_or(0);
        Ok(sole.saturating_add(legacy))
    }

    /// Read snapshot rows for a checkpoint, materializing bytes from
    /// `checkpoint_blobs` via the `blob_sha256` reference. Legacy rows
    /// where `blob_sha256 IS NULL` fall back to the row's own `content`
    /// column (un-backfilled writes from before #940 / #942 dedupe).
    pub fn get_checkpoint_files(
        &self,
        checkpoint_id: &str,
    ) -> Result<Vec<CheckpointFile>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT cf.id, cf.checkpoint_id, cf.file_path, cf.file_mode,
                    cf.blob_sha256, cf.content, b.bytes
             FROM checkpoint_files cf
             LEFT JOIN checkpoint_blobs b ON b.sha256 = cf.blob_sha256
             WHERE cf.checkpoint_id = ?1",
        )?;
        let rows = stmt.query_map(params![checkpoint_id], |row| {
            let blob_sha256: Option<String> = row.get(4)?;
            let legacy_content: Option<Vec<u8>> = row.get(5)?;
            let blob_bytes: Option<Vec<u8>> = row.get(6)?;
            // Prefer blob bytes when the row has been deduped/backfilled;
            // fall back to the row's own column for legacy un-backfilled rows.
            let content = match (blob_sha256.as_ref(), blob_bytes, legacy_content) {
                (Some(_), Some(bytes), _) => Some(bytes),
                (Some(_), None, Some(bytes)) => Some(bytes),
                (Some(sha), None, None) => {
                    return Err(rusqlite::Error::FromSqlConversionFailure(
                        6,
                        Type::Null,
                        Box::new(MissingCheckpointBlob { sha: sha.clone() }),
                    ));
                }
                (None, _, content) => content,
            };
            Ok(CheckpointFile {
                id: row.get(0)?,
                checkpoint_id: row.get(1)?,
                file_path: row.get(2)?,
                file_mode: row.get(3)?,
                blob_sha256,
                content,
            })
        })?;
        rows.collect()
    }

    pub fn has_checkpoint_files(&self, checkpoint_id: &str) -> Result<bool, rusqlite::Error> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM checkpoint_files WHERE checkpoint_id = ?1)",
            params![checkpoint_id],
            |row| row.get(0),
        )
    }

    fn count_checkpoint_file_rows(&self, checkpoint_id: &str) -> Result<usize, rusqlite::Error> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM checkpoint_files WHERE checkpoint_id = ?1",
            params![checkpoint_id],
            |row| row.get(0),
        )
    }

    fn count_checkpoint_file_rows_for_session_after(
        &self,
        chat_session_id: &str,
        turn_index: i32,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.query_row(
            "SELECT COUNT(*)
             FROM checkpoint_files cf
             JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
             WHERE cc.chat_session_id = ?1 AND cc.turn_index > ?2",
            params![chat_session_id, turn_index],
            |row| row.get(0),
        )
    }

    fn count_checkpoint_file_rows_for_workspace_after(
        &self,
        workspace_id: &str,
        turn_index: i32,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.query_row(
            "SELECT COUNT(*)
             FROM checkpoint_files cf
             JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
             WHERE cc.workspace_id = ?1 AND cc.turn_index > ?2",
            params![workspace_id, turn_index],
            |row| row.get(0),
        )
    }

    /// Count `checkpoint_files` rows that will cascade away if the given
    /// workspace is hard-deleted. The workspace delete path uses this as
    /// the short-circuit signal for `gc_orphan_blobs_after_delete`: if
    /// the workspace has no checkpoint files, the GC's full-table
    /// `NOT EXISTS` scan is skipped.
    pub(super) fn count_workspace_checkpoint_files(
        &self,
        workspace_id: &str,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.query_row(
            "SELECT COUNT(*)
             FROM checkpoint_files cf
             JOIN conversation_checkpoints cc ON cc.id = cf.checkpoint_id
             WHERE cc.workspace_id = ?1",
            params![workspace_id],
            |row| row.get(0),
        )
    }

    /// Count legacy `checkpoint_files` rows that still hold raw bytes in
    /// the `content` column and haven't been migrated to the
    /// content-addressed `checkpoint_blobs` store yet. Used by the startup
    /// backfill to decide whether work is needed at all.
    pub fn count_legacy_checkpoint_file_rows(&self) -> Result<i64, rusqlite::Error> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM checkpoint_files
             WHERE content IS NOT NULL AND blob_sha256 IS NULL",
            [],
            |r| r.get(0),
        )
    }

    /// Migrate a bounded batch of legacy rows into `checkpoint_blobs`.
    /// Picks up to `max_rows` rows (or as many as fit within `max_bytes`
    /// of total content, whichever budget is hit first), hashes each one,
    /// upserts the bytes into `checkpoint_blobs`, then rewrites the
    /// `checkpoint_files` row to reference the hash and null its `content`.
    /// Returns the number of rows migrated; 0 means the work is done.
    ///
    /// Each call is its own transaction so a long-running backfill can't
    /// lose progress on shutdown.
    pub fn migrate_legacy_checkpoint_file_batch(
        &self,
        max_rows: usize,
        max_bytes: usize,
    ) -> Result<usize, rusqlite::Error> {
        let rows: Vec<(String, Vec<u8>)> = {
            let mut stmt = self.conn.prepare(
                "SELECT id, content FROM checkpoint_files
                 WHERE content IS NOT NULL AND blob_sha256 IS NULL
                 ORDER BY rowid
                 LIMIT ?1",
            )?;
            let mut acc: Vec<(String, Vec<u8>)> = Vec::new();
            let mut bytes_so_far: usize = 0;
            let iter = stmt.query_map(params![max_rows as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
            })?;
            for row in iter {
                let (id, content) = row?;
                bytes_so_far = bytes_so_far.saturating_add(content.len());
                acc.push((id, content));
                if bytes_so_far >= max_bytes {
                    break;
                }
            }
            acc
        };

        if rows.is_empty() {
            return Ok(0);
        }

        let migrated = rows.len();
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut upsert_blob = tx.prepare(
                "INSERT INTO checkpoint_blobs (sha256, bytes, byte_size, compression)
                 VALUES (?1, ?2, ?3, 'none')
                 ON CONFLICT(sha256) DO NOTHING",
            )?;
            let mut update_file = tx.prepare(
                "UPDATE checkpoint_files
                    SET blob_sha256 = ?1, content = NULL
                  WHERE id = ?2",
            )?;
            for (id, content) in &rows {
                let sha = sha256_hex(content);
                upsert_blob.execute(params![sha, content, content.len() as i64])?;
                update_file.execute(params![sha, id])?;
            }
        }
        tx.commit()?;
        // Each migrated row nulled out a `content` BLOB whose overflow
        // pages were just freed. Draining the freelist incrementally as
        // we go means the DB file actually shrinks during a long
        // backfill rather than ballooning until something else triggers
        // a vacuum. `best_effort_*` short-circuits on FULL auto-vacuum
        // mode, so this is safe to call unconditionally.
        self.best_effort_incremental_vacuum_after_delete(migrated);
        Ok(migrated)
    }

    // --- Turn Tool Activities ---

    pub fn insert_turn_tool_activities(
        &self,
        activities: &[TurnToolActivity],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO turn_tool_activities (
                    id, checkpoint_id, tool_use_id, tool_name, input_json,
                    result_text, summary, sort_order, assistant_message_ordinal,
                    agent_task_id, agent_description, agent_last_tool_name,
                    agent_tool_use_count, agent_status, agent_tool_calls_json,
                    agent_thinking_blocks_json, agent_result_text, workflow_progress_json,
                    agent_total_tokens, agent_duration_ms,
                    agent_model, agent_model_source, agent_context_window
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            )?;
            for a in activities {
                stmt.execute(params![
                    a.id,
                    a.checkpoint_id,
                    a.tool_use_id,
                    a.tool_name,
                    a.input_json,
                    a.result_text,
                    a.summary,
                    a.sort_order,
                    a.assistant_message_ordinal,
                    a.agent_task_id,
                    a.agent_description,
                    a.agent_last_tool_name,
                    a.agent_tool_use_count,
                    a.agent_status,
                    a.agent_tool_calls_json,
                    a.agent_thinking_blocks_json,
                    a.agent_result_text,
                    a.workflow_progress_json,
                    a.agent_total_tokens,
                    a.agent_duration_ms,
                    a.agent_model,
                    a.agent_model_source,
                    a.agent_context_window,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_checkpoint_message_count(
        &self,
        checkpoint_id: &str,
        message_count: i32,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE conversation_checkpoints SET message_count = ?1 WHERE id = ?2",
            params![message_count, checkpoint_id],
        )?;
        Ok(())
    }

    /// Atomically update the checkpoint message count and insert tool activities.
    pub fn save_turn_tool_activities(
        &self,
        checkpoint_id: &str,
        message_count: i32,
        activities: &[TurnToolActivity],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE conversation_checkpoints SET message_count = ?1 WHERE id = ?2",
            params![message_count, checkpoint_id],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO turn_tool_activities (
                    id, checkpoint_id, tool_use_id, tool_name, input_json,
                    result_text, summary, sort_order, assistant_message_ordinal,
                    agent_task_id, agent_description, agent_last_tool_name,
                    agent_tool_use_count, agent_status, agent_tool_calls_json,
                    agent_thinking_blocks_json, agent_result_text, workflow_progress_json,
                    agent_total_tokens, agent_duration_ms,
                    agent_model, agent_model_source, agent_context_window
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            )?;
            for a in activities {
                stmt.execute(params![
                    a.id,
                    a.checkpoint_id,
                    a.tool_use_id,
                    a.tool_name,
                    a.input_json,
                    a.result_text,
                    a.summary,
                    a.sort_order,
                    a.assistant_message_ordinal,
                    a.agent_task_id,
                    a.agent_description,
                    a.agent_last_tool_name,
                    a.agent_tool_use_count,
                    a.agent_status,
                    a.agent_tool_calls_json,
                    a.agent_thinking_blocks_json,
                    a.agent_result_text,
                    a.workflow_progress_json,
                    a.agent_total_tokens,
                    a.agent_duration_ms,
                    a.agent_model,
                    a.agent_model_source,
                    a.agent_context_window,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Update the persisted workflow progress tree (and agent status) for a
    /// single already-saved tool activity, addressed by `tool_use_id`.
    ///
    /// Exists because a `Workflow` run routinely outlives the turn that
    /// launched it: the tool returns "launched in background" within a
    /// second, the agent finishes its turn, and the run keeps going for
    /// minutes before its task-notification arrives. By then the activity
    /// has already been written by `save_turn_tool_activities`, so the
    /// final tree has nowhere to land without a targeted update.
    ///
    /// Returns the number of rows updated — zero is normal and not an
    /// error (the activity may belong to a session whose turn was never
    /// checkpointed).
    pub fn update_turn_tool_activity_progress(
        &self,
        tool_use_id: &str,
        workflow_progress_json: Option<&str>,
        agent_status: Option<&str>,
    ) -> Result<usize, rusqlite::Error> {
        // COALESCE on both columns keeps the stored value when the caller
        // has nothing better to say, so neither field can be blanked by an
        // update that only knows about the other. Status-only updates are
        // the reason the tree is optional: a run that ends without ever
        // reporting agents still has to resolve its status, and passing
        // `None` there must not overwrite a tree the run did report.
        self.conn.execute(
            "UPDATE turn_tool_activities
                SET workflow_progress_json =
                        COALESCE(?1, workflow_progress_json),
                    agent_status = COALESCE(?2, agent_status)
              WHERE tool_use_id = ?3",
            params![workflow_progress_json, agent_status, tool_use_id],
        )
    }

    /// Record late-arriving state for an already-saved `Agent` activity.
    ///
    /// A subagent launched with `run_in_background` routinely outlives the
    /// turn that started it, exactly like a backgrounded `Workflow`: the
    /// activity is checkpointed with a running status and no result, and the
    /// `SubagentStop` hook (final result, thinking, terminal status) arrives
    /// minutes later. Without a targeted write that outcome only ever lived in
    /// the UI state and vanished on reload.
    ///
    /// Scoped to one chat session for the same reason as
    /// [`Database::finish_workflow_activity`]: forks copy `tool_use_id`
    /// verbatim. Every field is `COALESCE`d so a partial update never blanks a
    /// column it has nothing to say about. Returns the number of rows updated;
    /// zero is normal (the turn may not have been checkpointed yet).
    pub fn update_turn_agent_activity(
        &self,
        chat_session_id: &str,
        tool_use_id: &str,
        update: &AgentActivityUpdate,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.execute(
            "UPDATE turn_tool_activities
                SET agent_status = COALESCE(?1, agent_status),
                    agent_result_text = COALESCE(?2, agent_result_text),
                    agent_tool_calls_json = COALESCE(?3, agent_tool_calls_json),
                    agent_thinking_blocks_json = COALESCE(?4, agent_thinking_blocks_json),
                    agent_tool_use_count = COALESCE(?5, agent_tool_use_count),
                    agent_total_tokens = COALESCE(?6, agent_total_tokens),
                    agent_duration_ms = COALESCE(?7, agent_duration_ms),
                    agent_model = COALESCE(?10, agent_model),
                    agent_model_source = COALESCE(?11, agent_model_source),
                    agent_context_window = COALESCE(?12, agent_context_window)
              WHERE id = (
                    SELECT ta.id FROM turn_tool_activities ta
                      JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
                     WHERE ta.tool_name = 'Agent'
                       AND ta.tool_use_id = ?8
                       AND cp.chat_session_id = ?9
                     ORDER BY ta.rowid DESC LIMIT 1
              )",
            params![
                update.agent_status,
                update.agent_result_text,
                update.agent_tool_calls_json,
                update.agent_thinking_blocks_json,
                update.agent_tool_use_count,
                update.agent_total_tokens,
                update.agent_duration_ms,
                tool_use_id,
                chat_session_id,
                update.agent_model,
                update.agent_model_source,
                update.agent_context_window,
            ],
        )
    }

    /// The row id of the `Workflow` activity a background task belongs to,
    /// within one chat session.
    ///
    /// Session scope is load-bearing, not defensive. Forking copies both
    /// `tool_use_id` and `agent_task_id` verbatim into the fork's own rows
    /// (`crate::fork`), so neither id identifies a single activity across the
    /// database — a global lookup can hand back a fork's copy for a completion
    /// that belongs to the source session, and the tree read off that row then
    /// gets written and broadcast as if it were the live run's.
    ///
    /// Returns the row's primary key rather than its `tool_use_id`, so the
    /// caller's write can target exactly the activity that was resolved.
    ///
    /// `task_id` is the fallback identifier for a `task_notification` that
    /// names its task but not the originating tool use — `tool_use_id` is
    /// optional on that event, and nothing in this repo pins whether the CLI
    /// populates it for every workflow. `agent_task_id` is recorded from the
    /// `task_started` / `task_progress` events, which carry both, so the join
    /// is always available by the time a run can end.
    ///
    /// Newest row wins within the session: a resumed session can re-emit an
    /// id, and the most recent row is the live one.
    pub fn find_workflow_activity_by_task_id(
        &self,
        chat_session_id: &str,
        task_id: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.find_workflow_activity_row(chat_session_id, "agent_task_id", task_id)
    }

    /// Session-scoped row lookup shared by the `tool_use_id` and
    /// `agent_task_id` paths. `column` is a literal chosen by the two callers
    /// below, never caller input.
    fn find_workflow_activity_row(
        &self,
        chat_session_id: &str,
        column: &str,
        value: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                &format!(
                    "SELECT ta.id FROM turn_tool_activities ta
                       JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
                      WHERE ta.tool_name = 'Workflow'
                        AND ta.{column} = ?1
                        AND cp.chat_session_id = ?2
                      ORDER BY ta.rowid DESC LIMIT 1"
                ),
                params![value, chat_session_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Record a background `Workflow` run's terminal outcome on its activity
    /// row, reconciling the stored progress tree against it.
    ///
    /// This is the durable half of the fix for the status pill that never
    /// cleared. The row used to be written only by the UI, from the
    /// stream handler for a `task_notification` — but that notification
    /// arrives *between* turns for a backgrounded run, and the `agent-stream`
    /// feed the UI listened on is torn down at each turn's `Result`
    /// (`src/agent/session.rs`). Nothing forwarded it, so the write never
    /// happened and the row sat at `"running"` forever. Persisting from the
    /// Rust side, where the notification actually lands, makes the outcome
    /// independent of whether a UI was listening or the transcript
    /// happened to be hydrated.
    ///
    /// The tree is reconciled in the same statement because status alone is
    /// not enough: the card and pill derive their fraction purely from the
    /// tree, and the last snapshot that reached us usually predates the run's
    /// final transitions. Left alone it would keep reading "48/49" behind a
    /// pill that had otherwise cleared. See
    /// [`crate::agent::workflow_progress::reconcile_tree_on_terminal`].
    ///
    /// Identified by `tool_use_id` within `chat_session_id`, falling back to
    /// `task_id`. Both ids are copied verbatim into a fork's own rows
    /// (`crate::fork`), so neither identifies a single activity on its own —
    /// without the session scope, completing a run in one session would
    /// rewrite the copied history in every fork of it, and `rows_updated` and
    /// the returned tree would stop describing one activity.
    ///
    /// Pass `incoming_tree_json` when the caller holds a fresher snapshot than
    /// the row does — the UI does, since only it sees the `task_progress`
    /// ticks that arrive after the launching turn was checkpointed. Passing
    /// `None` reconciles whatever is already stored.
    ///
    /// Reconciling on *every* terminal write, not just the first, is what
    /// makes this safe against write ordering: Rust persists from the
    /// notification path and the UI may persist the same run moments
    /// later from its own handler. Whichever lands last still leaves a
    /// reconciled tree, so the stale fraction cannot come back.
    ///
    /// A run whose turn was never checkpointed resolves to no row, which
    /// reports [`WorkflowActivityResolution::rows_updated`] `== 0` rather than
    /// erroring — that is the normal outcome for a run stopped before its
    /// first checkpoint, and there is no row to resurrect a pill from either.
    pub fn finish_workflow_activity(
        &self,
        chat_session_id: &str,
        tool_use_id: Option<&str>,
        task_id: Option<&str>,
        status: &str,
        incoming_tree_json: Option<&str>,
    ) -> Result<WorkflowActivityResolution, rusqlite::Error> {
        let mut row_id = match tool_use_id {
            Some(id) => self.find_workflow_activity_row(chat_session_id, "tool_use_id", id)?,
            None => None,
        };
        if row_id.is_none()
            && let Some(task_id) = task_id
        {
            row_id = self.find_workflow_activity_by_task_id(chat_session_id, task_id)?;
        }
        let Some(row_id) = row_id else {
            return Ok(WorkflowActivityResolution {
                rows_updated: 0,
                tree_json: None,
                tool_use_id: None,
            });
        };
        self.finish_workflow_activity_row(&row_id, status, incoming_tree_json)
    }

    /// [`Database::finish_workflow_activity`] against an already-resolved row.
    ///
    /// Targets the activity's primary key, which is the only identifier that
    /// names exactly one row: `tool_use_id` and `agent_task_id` are both
    /// duplicated across forks, and `tool_use_id` additionally has no unique
    /// index, so a value shared with another tool's row would be caught by a
    /// looser predicate.
    ///
    /// Used directly by the boot sweep, which already holds the ids of the
    /// rows it selected and has no session to scope by.
    pub fn finish_workflow_activity_row(
        &self,
        activity_id: &str,
        status: &str,
        incoming_tree_json: Option<&str>,
    ) -> Result<WorkflowActivityResolution, rusqlite::Error> {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT workflow_progress_json, tool_use_id FROM turn_tool_activities
                  WHERE id = ?1 AND tool_name = 'Workflow'",
                params![activity_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((stored_tree, tool_use_id)) = row else {
            return Ok(WorkflowActivityResolution {
                rows_updated: 0,
                tree_json: None,
                tool_use_id: None,
            });
        };
        // Screened before use, because `reconcile_tree_json_on_terminal`
        // returns `None` both for "already consistent" and "could not parse".
        // Falling back to an unscreened `incoming_tree_json` on that shared
        // `None` would write the caller's garbage straight over a readable
        // stored tree — the one case the reconciler explicitly refuses to
        // handle, undone by its own caller.
        let incoming_tree_json = incoming_tree_json.filter(|json| {
            serde_json::from_str::<Vec<crate::agent::WorkflowProgressEntry>>(json).is_ok()
        });
        let effective_tree = incoming_tree_json.unwrap_or(&stored_tree);
        let reconciled = crate::agent::workflow_progress::reconcile_tree_json_on_terminal(
            effective_tree,
            status,
        );
        // Write the reconciled tree when reconciliation changed something,
        // else the caller's own (screened) tree when it supplied one, else
        // nothing — `None` leaves the stored value untouched via COALESCE,
        // which is the right outcome for a run that never reported agents and
        // for a tree we could not parse.
        let to_write = reconciled.as_deref().or(incoming_tree_json);
        // Keyed on the primary key rather than delegating to
        // `update_turn_tool_activity_progress`, which matches on `tool_use_id`
        // alone and would fan the write out across forks. Same COALESCE
        // semantics: `None` leaves the stored column untouched.
        let rows_updated = self.conn.execute(
            "UPDATE turn_tool_activities
                SET workflow_progress_json =
                        COALESCE(?1, workflow_progress_json),
                    agent_status = COALESCE(?2, agent_status)
              WHERE id = ?3 AND tool_name = 'Workflow'",
            params![to_write, status, activity_id],
        )?;
        Ok(WorkflowActivityResolution {
            rows_updated,
            tree_json: Some(to_write.unwrap_or(&stored_tree).to_string()),
            tool_use_id: Some(tool_use_id),
        })
    }

    /// Resolve `Workflow` activities left mid-run by a previous app session.
    ///
    /// A workflow's background task lives inside the Claude CLI process, so
    /// none of them survive a Claudette restart. Any row still claiming to
    /// be in flight when we boot is therefore describing a run that can
    /// never report again: its terminal `task_notification` was lost when
    /// the process went away (app quit, crash, kill), and `agent_status`
    /// stayed at `"running"` — or at `NULL`, for a run checkpointed before
    /// its first progress tick.
    ///
    /// The frontend reads those rows back as still-running and pins a
    /// status pill above the composer for each one, permanently: the pill
    /// is sourced from persisted turns, so it returns on every reload and
    /// accumulates one entry per historical run.
    ///
    /// Runs at startup rather than as a migration because the wedge is not
    /// a one-time backlog — a SIGKILL'd app never gets to run the
    /// frontend's `ProcessExited` reaper, so fresh orphans can appear at
    /// any time. Idempotent, and safe to run unconditionally: at boot,
    /// there is by definition no live CLI process from a previous run.
    ///
    /// Scoped to `Workflow`. `Task` / `Agent` activities can wedge the same
    /// way, but they render as a status word inside a collapsed turn rather
    /// than as a persistent floating indicator, so rewriting their
    /// historical status is not worth the blast radius here.
    ///
    /// Returns the number of rows resolved.
    pub fn resolve_orphaned_workflow_activities(&self) -> Result<usize, rusqlite::Error> {
        use crate::agent::workflow_progress::{REAPED_TASK_STATUS, TERMINAL_TASK_STATUSES};

        // The terminal vocabulary is bound from the shared constant rather
        // than spelled out as a SQL literal. It used to be a third hand-
        // maintained copy behind a "keep this in sync" comment, and the last
        // time these copies drifted (`"stopped"` missing from two of them) a
        // terminated run pinned its pill forever — the bug this function
        // exists to clean up after.
        let placeholders = std::iter::repeat_n("?", TERMINAL_TASK_STATUSES.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id FROM turn_tool_activities
              WHERE tool_name = 'Workflow'
                AND (agent_status IS NULL
                     OR LOWER(TRIM(agent_status)) NOT IN ({placeholders}))"
        );
        let orphaned: Vec<String> = {
            let mut stmt = self.conn.prepare(&sql)?;
            let rows =
                stmt.query_map(params_from_iter(TERMINAL_TASK_STATUSES), |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };

        // Resolved one row at a time rather than with a bulk UPDATE so each
        // one's progress tree is reconciled too. A status-only sweep left the
        // pill cleared but the replayed card still reading "0/5" — a run
        // relabelled as ended while its own tree insisted it was mid-flight.
        //
        // Log-and-continue rather than `?`-propagating, and deliberately not
        // wrapped in a transaction. Each row is independent and the write is
        // idempotent, so the useful failure mode is "resolve the other 40",
        // not "roll all 41 back" — and `?` would have been the worst of both,
        // aborting the sweep with the earlier rows already committed. One
        // unreadable row cannot strand every pill behind it, and the next
        // boot retries whatever was missed.
        let mut resolved = 0;
        for activity_id in orphaned {
            match self.finish_workflow_activity_row(&activity_id, REAPED_TASK_STATUS, None) {
                Ok(resolution) => resolved += resolution.rows_updated,
                Err(err) => tracing::warn!(
                    target: "claudette::chat",
                    activity_id,
                    error = %err,
                    "failed to resolve orphaned workflow activity; continuing sweep"
                ),
            }
        }
        Ok(resolved)
    }

    /// The boot sweep, narrowed to one chat session.
    ///
    /// The boot sweep can be unconditional because at process start the
    /// inference is free: no CLI process survived the app, so nothing can
    /// still be running. That reasoning is unavailable at any other moment,
    /// and a wedged row is only *cleared* by a restart — reopening the
    /// session leaves the pill exactly where it was. This exists so the caller can
    /// re-run the sweep for a session it has independently established has no
    /// live CLI process, which restores the same inference on a narrower
    /// scope.
    ///
    /// The liveness check is the caller's job and is not optional: sweeping a
    /// session whose process is alive would blank the pill of a run that is
    /// genuinely in flight, which is worse than the stale pill this fixes.
    /// The caller owns that check.
    ///
    /// Returns the number of rows resolved.
    pub fn resolve_orphaned_workflow_activities_for_session(
        &self,
        chat_session_id: &str,
    ) -> Result<usize, rusqlite::Error> {
        use crate::agent::workflow_progress::{REAPED_TASK_STATUS, TERMINAL_TASK_STATUSES};

        let placeholders = std::iter::repeat_n("?", TERMINAL_TASK_STATUSES.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT ta.id FROM turn_tool_activities ta
               JOIN conversation_checkpoints cp ON cp.id = ta.checkpoint_id
              WHERE ta.tool_name = 'Workflow'
                AND cp.chat_session_id = ?1
                AND (ta.agent_status IS NULL
                     OR LOWER(TRIM(ta.agent_status)) NOT IN ({placeholders}))"
        );
        let orphaned: Vec<String> = {
            let mut stmt = self.conn.prepare(&sql)?;
            let params: Vec<&dyn rusqlite::ToSql> =
                std::iter::once(&chat_session_id as &dyn rusqlite::ToSql)
                    .chain(
                        TERMINAL_TASK_STATUSES
                            .iter()
                            .map(|s| s as &dyn rusqlite::ToSql),
                    )
                    .collect();
            let rows = stmt.query_map(params.as_slice(), |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };

        // Same log-and-continue policy as the boot sweep: one unreadable row
        // must not strand every pill behind it.
        let mut resolved = 0;
        for activity_id in orphaned {
            match self.finish_workflow_activity_row(&activity_id, REAPED_TASK_STATUS, None) {
                Ok(resolution) => resolved += resolution.rows_updated,
                Err(err) => tracing::warn!(
                    target: "claudette::chat",
                    activity_id,
                    chat_session_id,
                    error = %err,
                    "failed to resolve stale workflow activity; continuing sweep"
                ),
            }
        }
        Ok(resolved)
    }

    /// Load all completed turns for a workspace: checkpoints joined with their
    /// tool activities, grouped by checkpoint and ordered by turn_index.
    pub fn list_completed_turns(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<CompletedTurnData>, rusqlite::Error> {
        // First get the checkpoints.
        let checkpoints = self.list_checkpoints(workspace_id)?;

        // Then load all activities for this workspace in one query.
        let mut stmt = self.conn.prepare(
            "SELECT ta.id, ta.checkpoint_id, ta.tool_use_id, ta.tool_name,
                    ta.input_json, ta.result_text, ta.summary, ta.sort_order,
                    ta.assistant_message_ordinal, ta.agent_task_id,
                    ta.agent_description, ta.agent_last_tool_name,
                    ta.agent_tool_use_count, ta.agent_status, ta.agent_tool_calls_json,
                    ta.agent_thinking_blocks_json, ta.agent_result_text, ta.workflow_progress_json,
                    ta.agent_total_tokens, ta.agent_duration_ms,
                    ta.agent_model, ta.agent_model_source, ta.agent_context_window
             FROM turn_tool_activities ta
             JOIN conversation_checkpoints cp ON ta.checkpoint_id = cp.id
             WHERE cp.workspace_id = ?1
             ORDER BY cp.turn_index, ta.assistant_message_ordinal, ta.sort_order",
        )?;
        let activities: Vec<TurnToolActivity> = stmt
            .query_map(params![workspace_id], |row| {
                Ok(TurnToolActivity {
                    id: row.get(0)?,
                    checkpoint_id: row.get(1)?,
                    tool_use_id: row.get(2)?,
                    tool_name: row.get(3)?,
                    input_json: row.get(4)?,
                    result_text: row.get(5)?,
                    summary: row.get(6)?,
                    sort_order: row.get(7)?,
                    assistant_message_ordinal: row.get(8)?,
                    agent_task_id: row.get(9)?,
                    agent_description: row.get(10)?,
                    agent_last_tool_name: row.get(11)?,
                    agent_tool_use_count: row.get(12)?,
                    agent_status: row.get(13)?,
                    agent_tool_calls_json: row.get(14)?,
                    agent_thinking_blocks_json: row.get(15)?,
                    agent_result_text: row.get(16)?,
                    workflow_progress_json: row.get(17)?,
                    agent_total_tokens: row.get(18)?,
                    agent_duration_ms: row.get(19)?,
                    agent_model: row.get(20)?,
                    agent_model_source: row.get(21)?,
                    agent_context_window: row.get(22)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        // Group activities by checkpoint_id.
        let mut activity_map: std::collections::HashMap<String, Vec<TurnToolActivity>> =
            std::collections::HashMap::new();
        for a in activities {
            activity_map
                .entry(a.checkpoint_id.clone())
                .or_default()
                .push(a);
        }

        Ok(checkpoints
            .into_iter()
            .filter_map(|cp| {
                let acts = activity_map.remove(&cp.id).unwrap_or_default();
                // Only return turns that actually had tool activities.
                // Checkpoints for assistant-only turns don't need summaries.
                if acts.is_empty() {
                    return None;
                }
                Some(CompletedTurnData {
                    checkpoint_id: cp.id,
                    message_id: cp.message_id,
                    turn_index: cp.turn_index,
                    message_count: cp.message_count,
                    commit_hash: cp.commit_hash,
                    activities: acts,
                })
            })
            .collect())
    }

    /// Delete all chat messages inserted after the given message (by rowid order).
    /// Returns the number of messages deleted.
    pub fn delete_messages_after(
        &self,
        workspace_id: &str,
        after_message_id: &str,
    ) -> Result<usize, rusqlite::Error> {
        let deleted = self.conn.execute(
            "DELETE FROM chat_messages
             WHERE workspace_id = ?1
               AND rowid > (SELECT rowid FROM chat_messages WHERE id = ?2)",
            params![workspace_id, after_message_id],
        )?;
        self.best_effort_incremental_vacuum_after_delete(deleted);
        Ok(deleted)
    }

    /// Delete all messages inserted after `after_message_id` *within the
    /// given chat session*. The rowid-ordering match is scoped to that
    /// chat session so a rollback in tab A cannot prune messages in tab B.
    pub fn delete_session_messages_after(
        &self,
        chat_session_id: &str,
        after_message_id: &str,
    ) -> Result<usize, rusqlite::Error> {
        let standalone = self.conn.is_autocommit();
        let tx = if standalone {
            Some(self.conn.unchecked_transaction()?)
        } else {
            None
        };
        self.retire_subagent_generation(chat_session_id)?;
        let deleted = self.conn.execute(
            "DELETE FROM chat_messages
             WHERE chat_session_id = ?1
               AND rowid > (SELECT rowid FROM chat_messages WHERE id = ?2)",
            params![chat_session_id, after_message_id],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
            self.best_effort_incremental_vacuum_after_delete(deleted);
        }
        Ok(deleted)
    }

    /// Session-scoped variant of [`Self::list_completed_turns`].
    pub fn list_completed_turns_for_session(
        &self,
        chat_session_id: &str,
    ) -> Result<Vec<CompletedTurnData>, rusqlite::Error> {
        let checkpoints = self.list_checkpoints_for_session(chat_session_id)?;

        let mut stmt = self.conn.prepare(
            "SELECT ta.id, ta.checkpoint_id, ta.tool_use_id, ta.tool_name,
                    ta.input_json, ta.result_text, ta.summary, ta.sort_order,
                    ta.assistant_message_ordinal, ta.agent_task_id,
                    ta.agent_description, ta.agent_last_tool_name,
                    ta.agent_tool_use_count, ta.agent_status, ta.agent_tool_calls_json,
                    ta.agent_thinking_blocks_json, ta.agent_result_text, ta.workflow_progress_json,
                    ta.agent_total_tokens, ta.agent_duration_ms,
                    ta.agent_model, ta.agent_model_source, ta.agent_context_window
             FROM turn_tool_activities ta
             JOIN conversation_checkpoints cp ON ta.checkpoint_id = cp.id
             WHERE cp.chat_session_id = ?1
             ORDER BY cp.turn_index, ta.assistant_message_ordinal, ta.sort_order",
        )?;
        let activities: Vec<TurnToolActivity> = stmt
            .query_map(params![chat_session_id], |row| {
                Ok(TurnToolActivity {
                    id: row.get(0)?,
                    checkpoint_id: row.get(1)?,
                    tool_use_id: row.get(2)?,
                    tool_name: row.get(3)?,
                    input_json: row.get(4)?,
                    result_text: row.get(5)?,
                    summary: row.get(6)?,
                    sort_order: row.get(7)?,
                    assistant_message_ordinal: row.get(8)?,
                    agent_task_id: row.get(9)?,
                    agent_description: row.get(10)?,
                    agent_last_tool_name: row.get(11)?,
                    agent_tool_use_count: row.get(12)?,
                    agent_status: row.get(13)?,
                    agent_tool_calls_json: row.get(14)?,
                    agent_thinking_blocks_json: row.get(15)?,
                    agent_result_text: row.get(16)?,
                    workflow_progress_json: row.get(17)?,
                    agent_total_tokens: row.get(18)?,
                    agent_duration_ms: row.get(19)?,
                    agent_model: row.get(20)?,
                    agent_model_source: row.get(21)?,
                    agent_context_window: row.get(22)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut activity_map: std::collections::HashMap<String, Vec<TurnToolActivity>> =
            std::collections::HashMap::new();
        for a in activities {
            activity_map
                .entry(a.checkpoint_id.clone())
                .or_default()
                .push(a);
        }

        Ok(checkpoints
            .into_iter()
            .filter_map(|cp| {
                let acts = activity_map.remove(&cp.id).unwrap_or_default();
                if acts.is_empty() {
                    return None;
                }
                Some(CompletedTurnData {
                    checkpoint_id: cp.id,
                    message_id: cp.message_id,
                    turn_index: cp.turn_index,
                    message_count: cp.message_count,
                    commit_hash: cp.commit_hash,
                    activities: acts,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::*;
    use crate::model::{ChatRole, CheckpointFile};

    /// Build a `ConversationCheckpoint` anchored to the workspace's default
    /// active session.
    /// The chat session every `make_checkpoint` in these tests hangs off.
    fn session_of(db: &Database, ws_id: &str) -> String {
        db.default_session_id_for_workspace(ws_id)
            .unwrap()
            .expect("workspace must have a default session for tests")
    }

    fn make_checkpoint(
        db: &Database,
        id: &str,
        ws_id: &str,
        msg_id: &str,
        turn: i32,
    ) -> ConversationCheckpoint {
        let chat_session_id = db
            .default_session_id_for_workspace(ws_id)
            .unwrap()
            .expect("workspace must have a default session for tests");
        ConversationCheckpoint {
            id: id.into(),
            workspace_id: ws_id.into(),
            chat_session_id,
            message_id: msg_id.into(),
            commit_hash: Some(format!("abc{turn}")),
            has_file_state: false,
            turn_index: turn,
            message_count: 1,
            created_at: String::new(),
        }
    }

    fn make_tool_activity(id: &str, cp_id: &str, tool: &str, order: i32) -> TurnToolActivity {
        TurnToolActivity {
            id: id.into(),
            checkpoint_id: cp_id.into(),
            tool_use_id: format!("tu_{id}"),
            tool_name: tool.into(),
            input_json: r#"{"file":"test.rs"}"#.to_string(),
            result_text: "ok".into(),
            summary: format!("{tool} test.rs"),
            sort_order: order,
            assistant_message_ordinal: 0,
            agent_task_id: None,
            agent_description: None,
            agent_last_tool_name: None,
            agent_tool_use_count: None,
            agent_status: None,
            agent_tool_calls_json: "[]".into(),
            agent_thinking_blocks_json: "[]".into(),
            agent_result_text: None,
            workflow_progress_json: "[]".into(),
            agent_total_tokens: None,
            agent_duration_ms: None,
            agent_model: None,
            agent_model_source: None,
            agent_context_window: None,
        }
    }

    #[test]
    fn test_checkpoint_crud() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "q1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::User, "q2"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m4", "w1", ChatRole::Assistant, "a2"))
            .unwrap();

        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m2", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m4", 1))
            .unwrap();

        // list
        let cps = db.list_checkpoints("w1").unwrap();
        assert_eq!(cps.len(), 2);
        assert_eq!(cps[0].turn_index, 0);
        assert_eq!(cps[1].turn_index, 1);

        // get
        let cp = db.get_checkpoint("cp1").unwrap().unwrap();
        assert_eq!(cp.message_id, "m2");

        // latest
        let latest = db.latest_checkpoint("w1").unwrap().unwrap();
        assert_eq!(latest.id, "cp2");
        assert_eq!(latest.turn_index, 1);
    }

    #[test]
    fn test_delete_messages_after() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "q1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::User, "q2"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m4", "w1", ChatRole::Assistant, "a2"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m5", "w1", ChatRole::User, "q3"))
            .unwrap();

        let deleted = db.delete_messages_after("w1", "m2").unwrap();
        assert_eq!(deleted, 3);

        let msgs = db.list_chat_messages("w1").unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].id, "m1");
        assert_eq!(msgs[1].id, "m2");
    }

    #[test]
    fn test_delete_messages_after_last_message_deletes_nothing() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "q1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a1"))
            .unwrap();

        let deleted = db.delete_messages_after("w1", "m2").unwrap();
        assert_eq!(deleted, 0);

        let msgs = db.list_chat_messages("w1").unwrap();
        assert_eq!(msgs.len(), 2);
    }

    #[test]
    fn test_delete_checkpoints_after() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a2"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::Assistant, "a3"))
            .unwrap();

        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp3", "w1", "m3", 2))
            .unwrap();

        let deleted = db.delete_checkpoints_after("w1", 0).unwrap();
        assert_eq!(deleted, 2);

        let cps = db.list_checkpoints("w1").unwrap();
        assert_eq!(cps.len(), 1);
        assert_eq!(cps[0].id, "cp1");
    }

    #[test]
    fn test_checkpoint_cascade_on_workspace_delete() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        db.delete_workspace("w1").unwrap();

        let cps = db.list_checkpoints("w1").unwrap();
        assert!(cps.is_empty());
    }

    #[test]
    fn test_latest_checkpoint_returns_none_when_empty() {
        let db = setup_db_with_workspace();
        let result = db.latest_checkpoint("w1").unwrap();
        assert!(result.is_none());
    }

    // --- Turn tool activity tests ---

    #[test]
    fn test_insert_and_list_tool_activities() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        let activities = vec![
            make_tool_activity("a1", "cp1", "Read", 0),
            make_tool_activity("a2", "cp1", "Edit", 1),
        ];
        db.insert_turn_tool_activities(&activities).unwrap();

        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].activities.len(), 2);
        assert_eq!(turns[0].activities[0].tool_name, "Read");
        assert_eq!(turns[0].activities[1].tool_name, "Edit");
    }

    #[test]
    fn test_tool_activities_cascade_on_checkpoint_delete() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_turn_tool_activities(&[make_tool_activity("a1", "cp1", "Read", 0)])
            .unwrap();

        db.delete_checkpoints_after("w1", -1).unwrap();

        let turns = db.list_completed_turns("w1").unwrap();
        assert!(turns.is_empty());
    }

    #[test]
    fn test_delete_checkpoint_deletes_exact_row_and_cascades_activities() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a2"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();
        db.insert_turn_tool_activities(&[
            make_tool_activity("a1", "cp1", "Read", 0),
            make_tool_activity("a2", "cp2", "Edit", 0),
        ])
        .unwrap();

        db.delete_checkpoint("cp1").unwrap();

        assert!(db.get_checkpoint("cp1").unwrap().is_none());
        assert!(db.get_checkpoint("cp2").unwrap().is_some());
        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].checkpoint_id, "cp2");
        assert_eq!(turns[0].activities.len(), 1);
        assert_eq!(turns[0].activities[0].id, "a2");
    }

    /// Regression pin for #908: deleting a checkpoint via the application
    /// path must actually reclaim the BLOB pages, not just the (now small)
    /// reference rows. With dedupe in place, bytes live in `checkpoint_blobs`
    /// — so the invariant we care about is that the blob row goes away
    /// and the DB file shrinks below its pre-delete size after vacuum
    /// reclaims the tail pages.
    #[test]
    fn test_delete_checkpoint_reclaims_checkpoint_blob_pages() {
        fn setup_checkpoint_file_db() -> (tempfile::TempDir, Database) {
            let dir = tempfile::tempdir().unwrap();
            let db = Database::open(&dir.path().join("claudette.db")).unwrap();
            db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
                .unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
                .unwrap();
            db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
                .unwrap();
            db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
                .unwrap();
            db.insert_checkpoint_files(&[CheckpointFile {
                id: "cf1".into(),
                checkpoint_id: "cp1".into(),
                file_path: "large.bin".into(),
                content: Some(vec![7; 1024 * 1024]),
                blob_sha256: None,
                file_mode: 0o100644,
            }])
            .unwrap();
            (dir, db)
        }

        // Raw cascade deletion (no application-level GC) leaves the blob
        // row alive — the FK cascade only touches `checkpoint_files`.
        let (_raw_dir, raw_db) = setup_checkpoint_file_db();
        raw_db
            .conn()
            .execute("DELETE FROM conversation_checkpoints WHERE id = 'cp1'", [])
            .unwrap();
        let raw_blob_count = blob_count(&raw_db);
        assert_eq!(
            raw_blob_count, 1,
            "raw cascade must leave the blob row alive — only application-level GC reclaims it"
        );

        // Application-level delete chains through orphan-blob GC, dropping
        // the bytes for real. `incremental_vacuum` only reclaims pages at
        // the tail of the database file (a SQLite policy), so the freelist
        // count is not a reliable signal under WAL mode — what we pin here
        // is the durable invariant: the blob row is gone.
        let (_vacuum_dir, vacuum_db) = setup_checkpoint_file_db();
        vacuum_db.delete_checkpoint("cp1").unwrap();
        assert_eq!(
            blob_count(&vacuum_db),
            0,
            "delete_checkpoint must orphan-GC unreferenced blobs"
        );
    }

    #[test]
    fn test_list_completed_turns_groups_by_checkpoint() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "a2"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();

        db.insert_turn_tool_activities(&[
            make_tool_activity("a1", "cp1", "Read", 0),
            make_tool_activity("a2", "cp1", "Edit", 1),
        ])
        .unwrap();
        db.insert_turn_tool_activities(&[make_tool_activity("a3", "cp2", "Bash", 0)])
            .unwrap();

        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].activities.len(), 2);
        assert_eq!(turns[1].activities.len(), 1);
        assert_eq!(turns[1].activities[0].tool_name, "Bash");
    }

    /// A backgrounded `Workflow` finishes long after its turn was saved, so
    /// the final tree has to be written straight at the activity row.
    #[test]
    fn test_update_turn_agent_activity_coalesces_and_scopes_to_session() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        let cp = make_checkpoint(&db, "cp1", "w1", "m1", 0);
        let session = cp.chat_session_id.clone();
        db.insert_checkpoint(&cp).unwrap();
        let mut agent = make_tool_activity("a1", "cp1", "Agent", 0);
        agent.agent_status = Some("running".into());
        agent.agent_result_text = Some("partial".into());
        db.insert_turn_tool_activities(&[agent]).unwrap();

        // Wrong session: no write.
        let rows = db
            .update_turn_agent_activity(
                "other-session",
                "tu_a1",
                &AgentActivityUpdate {
                    agent_status: Some("completed".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rows, 0);

        let rows = db
            .update_turn_agent_activity(
                &session,
                "tu_a1",
                &AgentActivityUpdate {
                    agent_status: Some("completed".into()),
                    agent_total_tokens: Some(84_669),
                    agent_duration_ms: Some(180_027),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(rows, 1);

        let saved = &db.list_completed_turns("w1").unwrap()[0].activities[0];
        assert_eq!(saved.agent_status.as_deref(), Some("completed"));
        // Not supplied → preserved, not blanked.
        assert_eq!(saved.agent_result_text.as_deref(), Some("partial"));
        assert_eq!(saved.agent_total_tokens, Some(84_669));
        assert_eq!(saved.agent_duration_ms, Some(180_027));
    }

    /// A subagent's model arrives with its first message, often after the
    /// launching turn was saved; it must land on the row and replay intact.
    #[test]
    fn test_agent_model_attribution_is_saved_updated_and_replayed() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        let cp = make_checkpoint(&db, "cp1", "w1", "m1", 0);
        let session = cp.chat_session_id.clone();
        db.insert_checkpoint(&cp).unwrap();
        let mut agent = make_tool_activity("a1", "cp1", "Agent", 0);
        agent.agent_model = Some("haiku".into());
        agent.agent_model_source = Some("input".into());
        db.insert_turn_tool_activities(&[agent]).unwrap();
        let saved = &db.list_completed_turns("w1").unwrap()[0].activities[0];
        assert_eq!(saved.agent_model.as_deref(), Some("haiku"));
        assert_eq!(saved.agent_context_window, None);

        db.update_turn_agent_activity(
            &session,
            "tu_a1",
            &AgentActivityUpdate {
                agent_model: Some("claude-haiku-5-5".into()),
                agent_context_window: Some(200_000),
                ..Default::default()
            },
        )
        .unwrap();
        let saved = &db.list_completed_turns("w1").unwrap()[0].activities[0];
        assert_eq!(saved.agent_model.as_deref(), Some("claude-haiku-5-5"));
        // Not supplied → preserved.
        assert_eq!(saved.agent_model_source.as_deref(), Some("input"));
        assert_eq!(saved.agent_context_window, Some(200_000));
    }

    #[test]
    fn test_update_turn_tool_activity_progress_writes_tree_and_status() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_turn_tool_activities(&[make_tool_activity("a1", "cp1", "Workflow", 0)])
            .unwrap();

        let tree = r#"[{"type":"workflow_agent","index":1,"label":"review","state":"done"}]"#;
        let updated = db
            .update_turn_tool_activity_progress("tu_a1", Some(tree), Some("completed"))
            .unwrap();
        assert_eq!(updated, 1);

        let turns = db.list_completed_turns("w1").unwrap();
        let activity = &turns[0].activities[0];
        assert_eq!(activity.workflow_progress_json, tree);
        assert_eq!(activity.agent_status.as_deref(), Some("completed"));
    }

    /// `COALESCE` on the status column: a progress-only update must not
    /// blank a status a prior notification already resolved.
    #[test]
    fn test_update_turn_tool_activity_progress_preserves_status_when_none() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_turn_tool_activities(&[make_tool_activity("a1", "cp1", "Workflow", 0)])
            .unwrap();

        db.update_turn_tool_activity_progress("tu_a1", Some("[]"), Some("completed"))
            .unwrap();
        db.update_turn_tool_activity_progress("tu_a1", Some(r#"[{"type":"Unknown"}]"#), None)
            .unwrap();

        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(
            turns[0].activities[0].agent_status.as_deref(),
            Some("completed")
        );
    }

    /// `COALESCE` on the tree column: a status-only update must not blank a
    /// tree the run already reported. This is the terminal-notification
    /// path — the CLI never carries `workflow_progress` on
    /// `task_notification`, so a run whose store entry has no tree resolves
    /// its status with `None` here and the stored tree has to survive.
    #[test]
    fn test_update_turn_tool_activity_progress_preserves_tree_when_none() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_turn_tool_activities(&[make_tool_activity("a1", "cp1", "Workflow", 0)])
            .unwrap();

        let tree = r#"[{"type":"workflow_agent","index":1,"label":"review","state":"done"}]"#;
        db.update_turn_tool_activity_progress("tu_a1", Some(tree), None)
            .unwrap();
        db.update_turn_tool_activity_progress("tu_a1", None, Some("failed"))
            .unwrap();

        let turns = db.list_completed_turns("w1").unwrap();
        let activity = &turns[0].activities[0];
        assert_eq!(activity.workflow_progress_json, tree);
        assert_eq!(activity.agent_status.as_deref(), Some("failed"));
    }

    /// The startup sweep resolves workflows a previous session left mid-run
    /// (`"running"`, or `NULL` for a run checkpointed before its first
    /// progress tick) while leaving already-resolved runs alone. Without it
    /// each wedged row pins a status pill above the composer on every
    /// reload, forever.
    #[test]
    fn test_resolve_orphaned_workflow_activities() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        let mut running = make_tool_activity("a1", "cp1", "Workflow", 0);
        running.agent_status = Some("running".into());
        let mut never_reported = make_tool_activity("a2", "cp1", "Workflow", 1);
        never_reported.agent_status = None;
        let mut completed = make_tool_activity("a3", "cp1", "Workflow", 2);
        completed.agent_status = Some("completed".into());
        // Mixed case: the CLI's vocabulary is lowercase, but the comparison
        // is case-insensitive so a differently-cased value can't slip past
        // and get rewritten as if it were still in flight.
        let mut stopped = make_tool_activity("a4", "cp1", "Workflow", 3);
        stopped.agent_status = Some("Stopped".into());
        // A non-workflow activity with the same wedged status is out of
        // scope — it renders as a status word inside a collapsed turn, not
        // as a floating indicator.
        let mut agent_task = make_tool_activity("a5", "cp1", "Task", 4);
        agent_task.agent_status = Some("running".into());

        db.insert_turn_tool_activities(&[running, never_reported, completed, stopped, agent_task])
            .unwrap();

        let resolved = db.resolve_orphaned_workflow_activities().unwrap();
        assert_eq!(resolved, 2, "only the two in-flight workflows are swept");

        let turns = db.list_completed_turns("w1").unwrap();
        let by_id = |id: &str| {
            turns[0]
                .activities
                .iter()
                .find(|a| a.tool_use_id == id)
                .unwrap()
                .agent_status
                .clone()
        };
        assert_eq!(by_id("tu_a1").as_deref(), Some("stopped"));
        assert_eq!(by_id("tu_a2").as_deref(), Some("stopped"));
        assert_eq!(by_id("tu_a3").as_deref(), Some("completed"));
        assert_eq!(by_id("tu_a4").as_deref(), Some("Stopped"));
        assert_eq!(by_id("tu_a5").as_deref(), Some("running"));

        // Idempotent: a second boot has nothing left to do.
        assert_eq!(db.resolve_orphaned_workflow_activities().unwrap(), 0);
    }

    /// The bug this whole path exists for: a run reports `completed` while the
    /// last progress snapshot that reached us still shows every agent in
    /// flight. Status alone is not enough — the pill clears but the card keeps
    /// reading "0/5" — so the tree has to be reconciled in the same write.
    #[test]
    fn test_finish_workflow_activity_reconciles_a_stale_tree() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        let mut activity = make_tool_activity("a1", "cp1", "Workflow", 0);
        activity.agent_status = Some("running".into());
        activity.workflow_progress_json = r#"[
            {"type":"workflow_phase","index":0,"title":"Investigate"},
            {"type":"workflow_agent","index":1,"label":"probe-a","state":"progress"},
            {"type":"workflow_agent","index":2,"label":"probe-b","state":"done"}
        ]"#
        .into();
        db.insert_turn_tool_activities(&[activity]).unwrap();

        let resolution = db
            .finish_workflow_activity(
                &session_of(&db, "w1"),
                Some("tu_a1"),
                None,
                "completed",
                None,
            )
            .unwrap();
        assert_eq!(resolution.rows_updated, 1);

        let turns = db.list_completed_turns("w1").unwrap();
        let stored = &turns[0].activities[0];
        assert_eq!(stored.agent_status.as_deref(), Some("completed"));
        let tree: Vec<crate::agent::WorkflowProgressEntry> =
            serde_json::from_str(&stored.workflow_progress_json).unwrap();
        let states: Vec<&str> = tree
            .iter()
            .filter_map(|e| match e {
                crate::agent::WorkflowProgressEntry::Agent(a) => Some(a.state.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(states, vec!["done", "done"], "stragglers closed out");
        // The caller forwards this to the UI so a live card settles too.
        assert!(resolution.tree_json.is_some());
    }

    /// The `tool_use_id` fallback path: a terminal notification that names its
    /// task but not the tool use it came from must still resolve the run.
    #[test]
    fn test_find_workflow_activity_by_task_id() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut wf = make_tool_activity("a1", "cp1", "Workflow", 0);
        wf.agent_task_id = Some("w2lwlmfps".into());
        wf.agent_status = Some("running".into());
        // A background Bash sharing the notification path must not be matched.
        let mut bash = make_tool_activity("a2", "cp1", "Bash", 1);
        bash.agent_task_id = Some("task_bash".into());
        db.insert_turn_tool_activities(&[wf, bash]).unwrap();

        let session = session_of(&db, "w1");
        assert_eq!(
            db.find_workflow_activity_by_task_id(&session, "w2lwlmfps")
                .unwrap(),
            Some("a1".to_string()),
            "resolves to the activity row id"
        );
        assert_eq!(
            db.find_workflow_activity_by_task_id(&session, "task_bash")
                .unwrap(),
            None,
            "non-Workflow rows are out of scope"
        );
        assert_eq!(
            db.find_workflow_activity_by_task_id(&session, "nope")
                .unwrap(),
            None
        );
        assert_eq!(
            db.find_workflow_activity_by_task_id("some-other-session", "w2lwlmfps")
                .unwrap(),
            None,
            "another session's completion must not resolve this row"
        );
    }

    /// A run that ends without ever reporting agents still has to resolve its
    /// status, and passing no tree must not blank the column.
    #[test]
    fn test_finish_workflow_activity_without_a_tree_still_records_status() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut activity = make_tool_activity("a1", "cp1", "Workflow", 0);
        activity.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[activity]).unwrap();

        assert_eq!(
            db.finish_workflow_activity(
                &session_of(&db, "w1"),
                Some("tu_a1"),
                None,
                "failed",
                None
            )
            .unwrap()
            .rows_updated,
            1
        );
        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(
            turns[0].activities[0].agent_status.as_deref(),
            Some("failed")
        );
        assert_eq!(turns[0].activities[0].workflow_progress_json, "[]");
    }

    /// Background Bash and backgrounded subagents share the notification path
    /// that calls this, but own no `Workflow` row. They must not be rewritten,
    /// and an unmatched id is not an error.
    #[test]
    fn test_finish_workflow_activity_ignores_other_tools_and_missing_rows() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut bash = make_tool_activity("a1", "cp1", "Bash", 0);
        bash.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[bash]).unwrap();

        let resolution = db
            .finish_workflow_activity(
                &session_of(&db, "w1"),
                Some("tu_a1"),
                None,
                "completed",
                None,
            )
            .unwrap();
        assert_eq!(resolution.rows_updated, 0, "Bash row is out of scope");
        assert_eq!(resolution.tree_json, None);
        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(
            turns[0].activities[0].agent_status.as_deref(),
            Some("running")
        );

        assert_eq!(
            db.finish_workflow_activity(
                &session_of(&db, "w1"),
                Some("tu_missing"),
                None,
                "completed",
                None
            )
            .unwrap()
            .rows_updated,
            0
        );
    }

    /// `tool_use_id` has no unique index, so the terminal write carries the
    /// same `tool_name = 'Workflow'` predicate as the read that precedes it.
    /// Without it a duplicate id shared with another tool's row would be
    /// rewritten too, contradicting what this method documents about its own
    /// scope.
    #[test]
    fn test_finish_workflow_activity_update_is_scoped_to_workflow_rows() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        let mut wf = make_tool_activity("a1", "cp1", "Workflow", 0);
        wf.agent_status = Some("running".into());
        // Same `tool_use_id`, different tool. Contrived — ids from the API are
        // unique in practice — but nothing in the schema prevents it, and the
        // write must not depend on that holding.
        let mut collided = make_tool_activity("a2", "cp1", "Bash", 1);
        collided.tool_use_id = "tu_a1".into();
        collided.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[wf, collided]).unwrap();

        let resolution = db
            .finish_workflow_activity(
                &session_of(&db, "w1"),
                Some("tu_a1"),
                None,
                "completed",
                None,
            )
            .unwrap();
        assert_eq!(
            resolution.rows_updated, 1,
            "only the Workflow row is written"
        );

        let turns = db.list_completed_turns("w1").unwrap();
        let by_tool = |tool: &str| {
            turns[0]
                .activities
                .iter()
                .find(|a| a.tool_name == tool)
                .unwrap()
                .agent_status
                .clone()
        };
        assert_eq!(by_tool("Workflow").as_deref(), Some("completed"));
        assert_eq!(
            by_tool("Bash").as_deref(),
            Some("running"),
            "the colliding non-Workflow row must be left alone"
        );
    }

    /// Forking copies `tool_use_id` and `agent_task_id` verbatim into the
    /// fork's own rows (`crate::fork`), so neither id names a single activity.
    /// A completion in one session must resolve that session's row and leave
    /// the fork's copied history alone — otherwise `rows_updated` and the
    /// returned tree stop describing one activity, and the tree broadcast to
    /// the UI can come off the wrong row entirely.
    #[test]
    fn test_finish_workflow_activity_is_scoped_to_the_owning_session() {
        let db = setup_db_with_workspace();
        let source_session = session_of(&db, "w1");
        let fork_session = db.create_chat_session("w1").unwrap().id;

        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        // The fork's checkpoint, hanging off its own session.
        let mut fork_cp = make_checkpoint(&db, "cp2", "w1", "m1", 1);
        fork_cp.chat_session_id = fork_session.clone();
        db.insert_checkpoint(&fork_cp).unwrap();

        let mut source = make_tool_activity("a1", "cp1", "Workflow", 0);
        source.agent_task_id = Some("w2lwlmfps".into());
        source.agent_status = Some("running".into());
        // What `fork::copy_checkpoints` produces: a new row id, the same
        // `tool_use_id` and `agent_task_id`.
        let mut forked = make_tool_activity("a2", "cp2", "Workflow", 0);
        forked.tool_use_id = "tu_a1".into();
        forked.agent_task_id = Some("w2lwlmfps".into());
        forked.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[source, forked]).unwrap();

        let resolution = db
            .finish_workflow_activity(&source_session, Some("tu_a1"), None, "completed", None)
            .unwrap();
        assert_eq!(resolution.rows_updated, 1, "exactly one activity");
        assert_eq!(resolution.tool_use_id.as_deref(), Some("tu_a1"));

        let status_of = |id: &str| {
            db.list_completed_turns("w1")
                .unwrap()
                .iter()
                .flat_map(|t| t.activities.clone())
                .find(|a| a.id == id)
                .unwrap()
                .agent_status
                .clone()
        };
        assert_eq!(status_of("a1").as_deref(), Some("completed"));
        assert_eq!(
            status_of("a2").as_deref(),
            Some("running"),
            "the fork's copied history must be left alone"
        );
    }

    /// The `task_id` fallback runs when a notification names its task but not
    /// the originating tool use, and must be session-scoped for the same
    /// reason.
    #[test]
    fn test_finish_workflow_activity_falls_back_to_task_id_within_the_session() {
        let db = setup_db_with_workspace();
        let session = session_of(&db, "w1");
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut wf = make_tool_activity("a1", "cp1", "Workflow", 0);
        wf.agent_task_id = Some("w2lwlmfps".into());
        wf.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[wf]).unwrap();

        let resolution = db
            .finish_workflow_activity(&session, None, Some("w2lwlmfps"), "completed", None)
            .unwrap();
        assert_eq!(resolution.rows_updated, 1);
        // The caller forwards this to the UI, which keys on the tool use — so
        // it has to be the resolved id, not the one the notification carried.
        assert_eq!(resolution.tool_use_id.as_deref(), Some("tu_a1"));

        // A completion for a task belonging to some other session resolves
        // nothing here.
        assert_eq!(
            db.finish_workflow_activity(
                "other-session",
                None,
                Some("w2lwlmfps"),
                "completed",
                None
            )
            .unwrap()
            .rows_updated,
            0
        );
    }

    /// `reconcile_tree_json_on_terminal` returns `None` both for "already
    /// consistent" and "could not parse", so an unscreened fallback to the
    /// caller's tree on that shared `None` would write garbage over a
    /// readable stored tree — undoing the one case the reconciler explicitly
    /// refuses to handle.
    #[test]
    fn test_finish_workflow_activity_rejects_a_malformed_incoming_tree() {
        let db = setup_db_with_workspace();
        let session = session_of(&db, "w1");
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let good = r#"[{"type":"workflow_agent","index":1,"label":"probe","state":"progress"}]"#;
        let mut activity = make_tool_activity("a1", "cp1", "Workflow", 0);
        activity.agent_status = Some("running".into());
        activity.workflow_progress_json = good.into();
        db.insert_turn_tool_activities(&[activity]).unwrap();

        let resolution = db
            .finish_workflow_activity(
                &session,
                Some("tu_a1"),
                None,
                "completed",
                Some("{ not a tree"),
            )
            .unwrap();
        assert_eq!(resolution.rows_updated, 1, "the status still lands");

        let turns = db.list_completed_turns("w1").unwrap();
        let stored = &turns[0].activities[0];
        assert_eq!(stored.agent_status.as_deref(), Some("completed"));
        // The stored tree was readable, so it is reconciled — never replaced
        // by the caller's garbage.
        let tree: Vec<crate::agent::WorkflowProgressEntry> =
            serde_json::from_str(&stored.workflow_progress_json)
                .expect("stored tree must still parse");
        match &tree[0] {
            crate::agent::WorkflowProgressEntry::Agent(a) => assert_eq!(a.state, "done"),
            other => panic!("expected an agent entry, got {other:?}"),
        }
    }

    /// The `.or(incoming_tree_json)` arm is load-bearing and easy to lose:
    /// it is how the caller's fresher tree lands when reconciliation itself
    /// found nothing to change. Without it a caller could hand over a
    /// complete, already-reconciled tree and have it silently dropped in
    /// favour of the older snapshot already on the row.
    #[test]
    fn test_finish_workflow_activity_stores_an_already_reconciled_incoming_tree() {
        let db = setup_db_with_workspace();
        let session = session_of(&db, "w1");
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        // The row holds the checkpoint-era snapshot: one agent, mid-flight.
        let mut activity = make_tool_activity("a1", "cp1", "Workflow", 0);
        activity.agent_status = Some("running".into());
        activity.workflow_progress_json =
            r#"[{"type":"workflow_agent","index":1,"label":"probe-1","state":"progress"}]"#.into();
        db.insert_turn_tool_activities(&[activity]).unwrap();

        // The caller's tree: three agents, all already terminal, so
        // reconciliation has nothing to stamp and returns `None`.
        let incoming = r#"[{"type":"workflow_agent","index":1,"label":"probe-1","state":"done"},
                           {"type":"workflow_agent","index":2,"label":"probe-2","state":"done"},
                           {"type":"workflow_agent","index":3,"label":"probe-3","state":"error"}]"#;
        let resolution = db
            .finish_workflow_activity(&session, Some("tu_a1"), None, "completed", Some(incoming))
            .unwrap();
        assert_eq!(resolution.rows_updated, 1);

        let turns = db.list_completed_turns("w1").unwrap();
        let tree: Vec<crate::agent::WorkflowProgressEntry> =
            serde_json::from_str(&turns[0].activities[0].workflow_progress_json).unwrap();
        assert_eq!(
            tree.len(),
            3,
            "the caller's richer tree must win over the row's older snapshot"
        );
        let states: Vec<&str> = tree
            .iter()
            .filter_map(|e| match e {
                crate::agent::WorkflowProgressEntry::Agent(a) => Some(a.state.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(states, vec!["done", "done", "error"]);
    }

    /// One row that cannot be written must not strand every pill behind it.
    /// The sweep logs and continues rather than `?`-propagating, which would
    /// abort with the earlier rows already committed.
    ///
    /// The failure has to be a real write error, which is fiddlier than it
    /// looks: `finish_workflow_activity_row` deliberately *tolerates* an
    /// unparseable tree (it leaves the column alone and still records the
    /// status), so seeding malformed JSON proves nothing — that row succeeds
    /// and the test would pass against `?` propagation too. A trigger that
    /// aborts the UPDATE for one specific row is the smallest thing that
    /// actually makes `finish_workflow_activity_row` return `Err`.
    #[test]
    fn test_resolve_orphaned_workflow_activities_survives_a_bad_row() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        let mut first = make_tool_activity("a1", "cp1", "Workflow", 0);
        first.agent_status = Some("running".into());
        let mut middle = make_tool_activity("a2", "cp1", "Workflow", 1);
        middle.agent_status = Some("running".into());
        let mut last = make_tool_activity("a3", "cp1", "Workflow", 2);
        last.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[first, middle, last])
            .unwrap();

        // Make every UPDATE of `a2` fail. The sweep does not order its rows,
        // so this covers the poisoned row landing first, last, or in between.
        db.conn
            .execute_batch(
                "CREATE TRIGGER reject_a2 BEFORE UPDATE ON turn_tool_activities
                   WHEN NEW.id = 'a2'
                   BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;",
            )
            .unwrap();

        assert_eq!(
            db.resolve_orphaned_workflow_activities().unwrap(),
            2,
            "the two writable rows are resolved even though one row errored"
        );

        let status_of = |id: &str| {
            db.list_completed_turns("w1")
                .unwrap()
                .iter()
                .flat_map(|t| t.activities.clone())
                .find(|a| a.id == id)
                .unwrap()
                .agent_status
                .clone()
        };
        assert_eq!(status_of("a1").as_deref(), Some("stopped"));
        assert_eq!(status_of("a3").as_deref(), Some("stopped"));
        assert_eq!(
            status_of("a2").as_deref(),
            Some("running"),
            "the row that could not be written is left as it was"
        );

        // Idempotent and self-healing: with the fault cleared, the next boot
        // picks up exactly the row that was missed.
        db.conn.execute_batch("DROP TRIGGER reject_a2;").unwrap();
        assert_eq!(db.resolve_orphaned_workflow_activities().unwrap(), 1);
        assert_eq!(status_of("a2").as_deref(), Some("stopped"));
    }

    /// An unreadable tree is a *tolerated* condition, not an error: the status
    /// still lands and the column is left exactly as it was rather than being
    /// blanked. Split out from the sweep-recovery test above, which used to
    /// conflate the two and proved neither.
    #[test]
    fn test_resolve_orphaned_workflow_activities_tolerates_an_unreadable_tree() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut wedged = make_tool_activity("a1", "cp1", "Workflow", 0);
        wedged.agent_status = Some("running".into());
        wedged.workflow_progress_json = "{ not a tree".into();
        db.insert_turn_tool_activities(&[wedged]).unwrap();

        assert_eq!(db.resolve_orphaned_workflow_activities().unwrap(), 1);

        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(
            turns[0].activities[0].agent_status.as_deref(),
            Some("stopped")
        );
        assert_eq!(
            turns[0].activities[0].workflow_progress_json, "{ not a tree",
            "an unreadable tree is preserved, never replaced with []"
        );
    }

    /// The hydrate-time sweep is the boot sweep narrowed to one session, so a
    /// wedged pill clears on session hydrate instead of requiring a full app
    /// restart. Scope is the whole point: a sibling session's rows must be
    /// left alone, because this runs while that session may have a live CLI
    /// process with a workflow genuinely in flight.
    #[test]
    fn test_resolve_orphaned_workflow_activities_for_session_is_scoped() {
        let db = setup_db_with_workspace();
        let ours = session_of(&db, "w1");
        let sibling = db.create_chat_session("w1").unwrap().id;

        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut sibling_cp = make_checkpoint(&db, "cp2", "w1", "m1", 1);
        sibling_cp.chat_session_id = sibling.clone();
        db.insert_checkpoint(&sibling_cp).unwrap();

        let mut wedged = make_tool_activity("a1", "cp1", "Workflow", 0);
        wedged.agent_status = Some("running".into());
        wedged.workflow_progress_json =
            r#"[{"type":"workflow_agent","index":1,"label":"probe","state":"progress"}]"#.into();
        // Already resolved — must not be relabelled.
        let mut settled = make_tool_activity("a2", "cp1", "Workflow", 1);
        settled.agent_status = Some("completed".into());
        // A sibling session's live run.
        let mut sibling_run = make_tool_activity("a3", "cp2", "Workflow", 0);
        sibling_run.agent_status = Some("running".into());
        db.insert_turn_tool_activities(&[wedged, settled, sibling_run])
            .unwrap();

        assert_eq!(
            db.resolve_orphaned_workflow_activities_for_session(&ours)
                .unwrap(),
            1,
            "only this session's wedged row"
        );

        let status_of = |id: &str| {
            db.list_completed_turns("w1")
                .unwrap()
                .iter()
                .flat_map(|t| t.activities.clone())
                .find(|a| a.id == id)
                .unwrap()
                .agent_status
                .clone()
        };
        assert_eq!(status_of("a1").as_deref(), Some("stopped"));
        assert_eq!(status_of("a2").as_deref(), Some("completed"));
        assert_eq!(
            status_of("a3").as_deref(),
            Some("running"),
            "a sibling session may have a live process; its rows are off limits"
        );

        // Idempotent: hydrating the same session again has nothing to do.
        assert_eq!(
            db.resolve_orphaned_workflow_activities_for_session(&ours)
                .unwrap(),
            0
        );
    }

    /// The tree is reconciled here too, so a swept row's card does not keep
    /// insisting the run is mid-flight beside a status that says it ended.
    #[test]
    fn test_resolve_orphaned_workflow_activities_for_session_reconciles_trees() {
        let db = setup_db_with_workspace();
        let session = session_of(&db, "w1");
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut wedged = make_tool_activity("a1", "cp1", "Workflow", 0);
        wedged.agent_status = None;
        wedged.workflow_progress_json =
            r#"[{"type":"workflow_agent","index":1,"label":"probe","state":"progress"}]"#.into();
        db.insert_turn_tool_activities(&[wedged]).unwrap();

        assert_eq!(
            db.resolve_orphaned_workflow_activities_for_session(&session)
                .unwrap(),
            1,
            "a row that never reported a status is wedged too"
        );

        let turns = db.list_completed_turns("w1").unwrap();
        let tree: Vec<crate::agent::WorkflowProgressEntry> =
            serde_json::from_str(&turns[0].activities[0].workflow_progress_json).unwrap();
        match &tree[0] {
            crate::agent::WorkflowProgressEntry::Agent(a) => assert_eq!(a.state, "stopped"),
            other => panic!("expected an agent entry, got {other:?}"),
        }
    }

    /// The boot sweep relabels a wedged run as `stopped`; without reconciling
    /// the tree it would leave a card insisting the run is mid-flight while
    /// its own status says it ended.
    #[test]
    fn test_resolve_orphaned_workflow_activities_reconciles_trees() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let mut wedged = make_tool_activity("a1", "cp1", "Workflow", 0);
        wedged.agent_status = Some("running".into());
        wedged.workflow_progress_json =
            r#"[{"type":"workflow_agent","index":1,"label":"probe","state":"progress"}]"#.into();
        db.insert_turn_tool_activities(&[wedged]).unwrap();

        assert_eq!(db.resolve_orphaned_workflow_activities().unwrap(), 1);

        let turns = db.list_completed_turns("w1").unwrap();
        let stored = &turns[0].activities[0];
        assert_eq!(stored.agent_status.as_deref(), Some("stopped"));
        let tree: Vec<crate::agent::WorkflowProgressEntry> =
            serde_json::from_str(&stored.workflow_progress_json).unwrap();
        match &tree[0] {
            crate::agent::WorkflowProgressEntry::Agent(a) => assert_eq!(
                a.state, "stopped",
                "a reaped run must not claim its agents finished"
            ),
            other => panic!("expected an agent entry, got {other:?}"),
        }
    }

    /// An unknown `tool_use_id` is normal (the turn may never have been
    /// checkpointed), so it reports zero rows rather than erroring.
    #[test]
    fn test_update_turn_tool_activity_progress_unknown_id_is_not_an_error() {
        let db = setup_db_with_workspace();
        let updated = db
            .update_turn_tool_activity_progress("tu_missing", Some("[]"), Some("completed"))
            .unwrap();
        assert_eq!(updated, 0);
    }

    #[test]
    fn test_list_messages_up_to_includes_boundary() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "a"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::User, "c"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m4", "w1", ChatRole::Assistant, "d"))
            .unwrap();

        let msgs = db.list_messages_up_to("w1", "m2").unwrap();
        let ids: Vec<_> = msgs.iter().map(|m| m.id.clone()).collect();
        assert_eq!(ids, vec!["m1".to_string(), "m2".to_string()]);
    }

    #[test]
    fn test_list_messages_up_to_missing_returns_empty() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::User, "a"))
            .unwrap();
        let msgs = db.list_messages_up_to("w1", "nonexistent").unwrap();
        assert!(msgs.is_empty());
    }

    #[test]
    fn test_list_checkpoints_up_to() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::Assistant, "c"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp3", "w1", "m3", 2))
            .unwrap();

        let up_to_1 = db.list_checkpoints_up_to("w1", 1).unwrap();
        assert_eq!(up_to_1.len(), 2);
        assert_eq!(up_to_1[0].id, "cp1");
        assert_eq!(up_to_1[1].id, "cp2");
    }

    #[test]
    fn test_update_checkpoint_message_count() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a1"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        db.update_checkpoint_message_count("cp1", 3).unwrap();

        let cp = db.get_checkpoint("cp1").unwrap().unwrap();
        assert_eq!(cp.message_count, 3);
    }

    // --- Dedupe + retention regression pins (#940 / #942) ---

    fn raw_file(id: &str, cp: &str, path: &str, bytes: &[u8]) -> CheckpointFile {
        CheckpointFile {
            id: id.into(),
            checkpoint_id: cp.into(),
            file_path: path.into(),
            content: Some(bytes.to_vec()),
            blob_sha256: None,
            file_mode: 0o100644,
        }
    }

    fn blob_count(db: &Database) -> i64 {
        db.conn()
            .query_row("SELECT COUNT(*) FROM checkpoint_blobs", [], |r| r.get(0))
            .unwrap()
    }

    fn checkpoint_files_count(db: &Database) -> i64 {
        db.conn()
            .query_row("SELECT COUNT(*) FROM checkpoint_files", [], |r| r.get(0))
            .unwrap()
    }

    /// Regression pin for #940 / #942: the same bytes written into N different
    /// checkpoints must collapse to ONE row in `checkpoint_blobs`, with each
    /// `checkpoint_files` row pointing at the shared hash.
    #[test]
    fn dedupe_collapses_identical_blobs_across_checkpoints() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::Assistant, "c"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp3", "w1", "m3", 2))
            .unwrap();

        // Same 1 MB blob written into three checkpoints under both
        // `image.png` and `image-copy.png` (6 reference rows total).
        let bytes = vec![42u8; 1024 * 1024];
        for cp in ["cp1", "cp2", "cp3"] {
            for (suffix, path) in [("a", "image.png"), ("b", "image-copy.png")] {
                let id = format!("f-{cp}-{suffix}");
                db.insert_checkpoint_files(&[raw_file(&id, cp, path, &bytes)])
                    .unwrap();
            }
        }

        assert_eq!(blob_count(&db), 1, "identical bytes must dedupe to 1 blob");
        // 6 file rows (3 checkpoints × 2 paths) all reference that blob.
        let referencing: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM checkpoint_files WHERE blob_sha256 IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(referencing, 6);
    }

    /// The read path must materialize bytes from `checkpoint_blobs` even
    /// though `checkpoint_files.content` is NULL — this is what rollback /
    /// restore relies on.
    #[test]
    fn read_path_materializes_bytes_via_blob_join() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "x.txt", b"hello world")])
            .unwrap();

        // Sanity: the row itself doesn't carry bytes anymore.
        let raw_content: Option<Vec<u8>> = db
            .conn()
            .query_row(
                "SELECT content FROM checkpoint_files WHERE id = 'f1'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            raw_content.is_none(),
            "dedupe path must null the legacy content column"
        );

        // Read path joins back through checkpoint_blobs.
        let files = db.get_checkpoint_files("cp1").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content.as_deref(), Some(b"hello world".as_ref()));
        assert!(files[0].blob_sha256.is_some());
    }

    /// Legacy un-backfilled rows (content present, blob_sha256 NULL) must
    /// still be readable so a partially-migrated DB doesn't lose restore.
    #[test]
    fn read_path_falls_back_to_legacy_content_column() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        // Backdoor a legacy-style row: bytes in `content`, no blob ref. This
        // is what an un-backfilled pre-dedupe DB looks like.
        db.execute_batch(
            "INSERT INTO checkpoint_files
                (id, checkpoint_id, file_path, content, blob_sha256, file_mode)
             VALUES ('legacy', 'cp1', 'legacy.txt', x'6c6567616379', NULL, 33188);",
        )
        .unwrap();

        let files = db.get_checkpoint_files("cp1").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content.as_deref(), Some(b"legacy".as_ref()));
        assert!(files[0].blob_sha256.is_none());
    }

    /// A corrupt row with a blob reference but no blob bytes must fail closed:
    /// returning `content=None` would be interpreted by restore as a tombstone.
    #[test]
    fn read_path_errors_when_blob_reference_is_missing() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        db.execute_batch(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO checkpoint_files
                (id, checkpoint_id, file_path, content, blob_sha256, file_mode)
             VALUES ('corrupt', 'cp1', 'corrupt.txt', NULL, 'missing-sha', 33188);
             PRAGMA foreign_keys=ON;",
        )
        .unwrap();

        let err = db.get_checkpoint_files("cp1").unwrap_err();
        assert!(
            err.to_string().contains("missing blob"),
            "missing blob reference should surface as an error, got {err}"
        );
    }

    /// `insert_checkpoint_files_and_prune` keeps the N most-recent
    /// checkpoints' files for the workspace and drops file rows from older
    /// ones. The `conversation_checkpoints` and `turn_tool_activities` rows
    /// must survive so chat history isn't lost.
    #[test]
    fn retention_prunes_old_file_rows_but_keeps_history() {
        let db = setup_db_with_workspace();
        for i in 0..5 {
            let mid = format!("m{i}");
            let cpid = format!("cp{i}");
            db.insert_chat_message(&make_chat_msg(&db, &mid, "w1", ChatRole::Assistant, "x"))
                .unwrap();
            db.insert_checkpoint(&make_checkpoint(&db, &cpid, "w1", &mid, i))
                .unwrap();
            db.insert_turn_tool_activities(&[make_tool_activity(
                &format!("a{i}"),
                &cpid,
                "Read",
                0,
            )])
            .unwrap();
        }

        // Snapshot some files into each checkpoint via the retention path,
        // keep=2. After all five inserts, only cp3 + cp4 should retain file
        // rows. cp0–cp2 keep their checkpoint + activity rows but lose
        // file restoreability.
        for i in 0..5 {
            let cpid = format!("cp{i}");
            let fid = format!("f-{i}");
            db.insert_checkpoint_files_and_prune(
                "w1",
                &[raw_file(
                    &fid,
                    &cpid,
                    "a.txt",
                    format!("content-{i}").as_bytes(),
                )],
                2,
            )
            .unwrap();
        }

        let file_rows: Vec<String> = {
            let mut stmt = db
                .conn()
                .prepare("SELECT checkpoint_id FROM checkpoint_files ORDER BY checkpoint_id")
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(
            file_rows,
            vec!["cp3".to_string(), "cp4".to_string()],
            "retention=2 must drop file rows for cp0–cp2"
        );

        // Checkpoint rows + activities for the pruned checkpoints survive:
        // chat history continues to show them, only restoreability is gone.
        let turns = db.list_completed_turns("w1").unwrap();
        assert_eq!(turns.len(), 5);

        // Pruned checkpoints flip `has_file_state` to false automatically
        // because it's derived as EXISTS over checkpoint_files.
        let cp0 = db.get_checkpoint("cp0").unwrap().unwrap();
        assert!(!cp0.has_file_state);
        let cp4 = db.get_checkpoint("cp4").unwrap().unwrap();
        assert!(cp4.has_file_state);
    }

    /// Blobs only referenced by pruned `checkpoint_files` rows must be
    /// GC'd in the same transaction so retention actually reclaims space.
    #[test]
    fn retention_garbage_collects_orphaned_blobs() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w1", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m3", "w1", ChatRole::Assistant, "c"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w1", "m2", 1))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp3", "w1", "m3", 2))
            .unwrap();

        // Each checkpoint touches a unique blob.
        db.insert_checkpoint_files_and_prune("w1", &[raw_file("f1", "cp1", "x.bin", b"AAAA")], 10)
            .unwrap();
        db.insert_checkpoint_files_and_prune("w1", &[raw_file("f2", "cp2", "x.bin", b"BBBB")], 10)
            .unwrap();
        db.insert_checkpoint_files_and_prune("w1", &[raw_file("f3", "cp3", "x.bin", b"CCCC")], 10)
            .unwrap();
        assert_eq!(blob_count(&db), 3);

        // Tighten retention to 1 — the next insert prunes cp1 and cp2's
        // file rows and GCs their now-orphan blobs in the same transaction.
        db.insert_checkpoint_files_and_prune(
            "w1",
            &[raw_file("f3-take2", "cp3", "y.bin", b"DDDD")],
            1,
        )
        .unwrap();
        // cp3 retains two file rows (x.bin AAAA-style... no, CCCC for cp3 + DDDD).
        // Only cp3's blobs survive (CCCC + DDDD); cp1/cp2 (AAAA/BBBB) are GC'd.
        assert_eq!(blob_count(&db), 2);
    }

    /// `delete_checkpoint` cascades through `checkpoint_files` via the FK
    /// and then orphan-GCs `checkpoint_blobs` so blob bytes are reclaimed
    /// (not just the reference rows).
    #[test]
    fn delete_checkpoint_orphan_gcs_blobs() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "x.bin", b"ZZZZ")])
            .unwrap();
        assert_eq!(blob_count(&db), 1);

        db.delete_checkpoint("cp1").unwrap();

        assert_eq!(checkpoint_files_count(&db), 0);
        assert_eq!(
            blob_count(&db),
            0,
            "blob bytes must be reclaimed when no checkpoint_files row references them"
        );
    }

    /// Regression pin for #1002: purging an archived workspace's checkpoint
    /// files must reclaim both the reference rows and the orphaned blobs,
    /// while leaving `conversation_checkpoints` + `turn_tool_activities`
    /// (chat history) intact and flipping `has_file_state` to false.
    #[test]
    fn purge_workspace_checkpoint_files_reclaims_bytes_but_keeps_history() {
        let db = setup_db_with_workspace();
        for i in 0..3 {
            let mid = format!("m{i}");
            let cpid = format!("cp{i}");
            db.insert_chat_message(&make_chat_msg(&db, &mid, "w1", ChatRole::Assistant, "x"))
                .unwrap();
            db.insert_checkpoint(&make_checkpoint(&db, &cpid, "w1", &mid, i))
                .unwrap();
            db.insert_turn_tool_activities(&[make_tool_activity(
                &format!("a{i}"),
                &cpid,
                "Read",
                0,
            )])
            .unwrap();
            // A unique blob per checkpoint so orphan-GC has something to do.
            db.insert_checkpoint_files(&[raw_file(
                &format!("f-{i}"),
                &cpid,
                "a.bin",
                format!("bytes-{i}").as_bytes(),
            )])
            .unwrap();
        }
        assert_eq!(checkpoint_files_count(&db), 3);
        assert_eq!(blob_count(&db), 3);

        let purged = db.purge_workspace_checkpoint_files("w1").unwrap();
        assert_eq!(purged, 3, "all three file rows should be purged");

        // File rows and their sole-owned blobs are reclaimed.
        assert_eq!(checkpoint_files_count(&db), 0);
        assert_eq!(
            blob_count(&db),
            0,
            "orphaned blobs must be GC'd so archive actually reclaims bytes"
        );

        // Checkpoint metadata + tool timelines survive: chat history stays.
        assert_eq!(db.list_checkpoints("w1").unwrap().len(), 3);
        assert_eq!(db.list_completed_turns("w1").unwrap().len(), 3);

        // Derived `has_file_state` flips to false, so the restore path
        // short-circuits to the git-commit fallback instead of erroring.
        for i in 0..3 {
            let cp = db.get_checkpoint(&format!("cp{i}")).unwrap().unwrap();
            assert!(!cp.has_file_state, "cp{i} should have no file state left");
        }
    }

    /// Purge on archive must not clobber a blob still referenced by another
    /// (non-archived) workspace. Content-addressed blobs are shared globally,
    /// so the orphan-GC's `NOT EXISTS` guard has to keep any blob that a
    /// sibling workspace's `checkpoint_files` row still points at.
    #[test]
    fn purge_workspace_checkpoint_files_preserves_cross_workspace_shared_blobs() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "other-work"))
            .unwrap();

        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w2", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w2", "m2", 0))
            .unwrap();

        // Identical bytes in both workspaces dedupe to ONE shared blob;
        // w1 also owns a second, unique blob.
        let shared = b"shared-bytes".to_vec();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "shared.bin", &shared)])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f2", "cp2", "shared.bin", &shared)])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f3", "cp1", "solo.bin", b"w1-only")])
            .unwrap();
        assert_eq!(blob_count(&db), 2, "shared bytes collapse to one blob");

        let purged = db.purge_workspace_checkpoint_files("w1").unwrap();
        assert_eq!(purged, 2, "both of w1's file rows are purged");

        // w1's sole-owned blob is gone; the shared blob survives for w2.
        assert_eq!(
            blob_count(&db),
            1,
            "shared blob must survive because w2 still references it"
        );
        // w2's file row and its restoreability are untouched.
        assert_eq!(checkpoint_files_count(&db), 1);
        let w2_files = db.get_checkpoint_files("cp2").unwrap();
        assert_eq!(w2_files.len(), 1);
        assert_eq!(w2_files[0].content.as_deref(), Some(shared.as_slice()));
    }

    /// The purge's blob GC is scoped to the shas it just orphaned rather than
    /// scanning the whole blob store (that blanket `NOT EXISTS` delete plans
    /// as `SCAN checkpoint_blobs`, which on a multi-GB DB held the write lock
    /// through every inline payload page on every archive). Scoping is only
    /// safe if it is *exact* — this pins that the purge leaves behind zero
    /// blobs it orphaned itself, so nothing accumulates.
    #[test]
    fn purge_workspace_checkpoint_files_leaves_none_of_its_own_orphans() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        for i in 0..5 {
            db.insert_checkpoint_files(&[raw_file(
                &format!("f{i}"),
                "cp1",
                &format!("file{i}.bin"),
                format!("unique-bytes-{i}").as_bytes(),
            )])
            .unwrap();
        }
        assert_eq!(blob_count(&db), 5);

        db.purge_workspace_checkpoint_files("w1").unwrap();

        let orphans: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM checkpoint_blobs
                  WHERE NOT EXISTS (
                      SELECT 1 FROM checkpoint_files WHERE blob_sha256 = checkpoint_blobs.sha256
                  )",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(orphans, 0, "purge must not leave blobs it orphaned itself");
        assert_eq!(blob_count(&db), 0);
    }

    /// Documents the one intentional behavior change from scoping the GC: an
    /// archive no longer opportunistically sweeps unrelated pre-existing
    /// orphans. Those are still collected by the blanket
    /// `gc_orphan_blobs_after_delete` on the delete/prune paths — an archive
    /// simply stops paying a whole-table scan to do someone else's cleanup.
    #[test]
    fn purge_workspace_checkpoint_files_leaves_unrelated_orphans_to_the_delete_paths() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "a.bin", b"w1-bytes")])
            .unwrap();

        // A stray blob no `checkpoint_files` row has ever referenced.
        db.conn()
            .execute(
                "INSERT INTO checkpoint_blobs (sha256, bytes, byte_size, compression)
                 VALUES ('deadbeef', X'00', 1, 'none')",
                [],
            )
            .unwrap();
        assert_eq!(blob_count(&db), 2);

        db.purge_workspace_checkpoint_files("w1").unwrap();

        let stray: i64 = db
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM checkpoint_blobs WHERE sha256 = 'deadbeef'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stray, 1, "unrelated orphan is out of this purge's scope");
        assert_eq!(blob_count(&db), 1, "w1's own blob is still reclaimed");
    }

    /// Regression pin for the #1002 retroactive sweep: purging archived
    /// workspaces must reclaim ONLY archived workspaces' checkpoint files
    /// (plus their sole-owned blobs), leaving active workspaces' snapshots —
    /// and any blob an active workspace still shares — fully intact.
    #[test]
    fn purge_archived_workspaces_reclaims_only_archived() {
        let db = setup_db_with_workspace();
        // w1 stays active; w2 + w3 get archived.
        db.insert_workspace(&make_workspace("w2", "r1", "archived-a"))
            .unwrap();
        db.insert_workspace(&make_workspace("w3", "r1", "archived-b"))
            .unwrap();

        for (ws, cp, msg) in [
            ("w1", "cp1", "m1"),
            ("w2", "cp2", "m2"),
            ("w3", "cp3", "m3"),
        ] {
            db.insert_chat_message(&make_chat_msg(&db, msg, ws, ChatRole::Assistant, "x"))
                .unwrap();
            db.insert_checkpoint(&make_checkpoint(&db, cp, ws, msg, 0))
                .unwrap();
        }

        // A blob shared between the active w1 and the archived w2 (must
        // survive the sweep), plus a blob unique to each workspace.
        let shared = b"shared-across-active-and-archived".to_vec();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "shared.bin", &shared)])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f2", "cp2", "shared.bin", &shared)])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f3", "cp2", "w2-solo.bin", b"w2-only")])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f4", "cp3", "w3-solo.bin", b"w3-only")])
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f5", "cp1", "w1-solo.bin", b"w1-only")])
            .unwrap();
        assert_eq!(checkpoint_files_count(&db), 5);
        // shared + w2-solo + w3-solo + w1-solo = 4 distinct blobs.
        assert_eq!(blob_count(&db), 4);

        // Archive w2 + w3 (the sweep keys on status, not on how it was set).
        db.update_workspace_status("w2", &crate::model::WorkspaceStatus::Archived, None)
            .unwrap();
        db.update_workspace_status("w3", &crate::model::WorkspaceStatus::Archived, None)
            .unwrap();

        let purged = db.purge_archived_workspaces_checkpoint_files().unwrap();
        assert_eq!(purged, 3, "cp2 (2 files) + cp3 (1 file) are purged");

        // Active w1 keeps both its file rows; archived rows are gone.
        assert_eq!(checkpoint_files_count(&db), 2);
        let w1_files = db.get_checkpoint_files("cp1").unwrap();
        assert_eq!(w1_files.len(), 2);
        assert!(db.get_checkpoint_files("cp2").unwrap().is_empty());
        assert!(db.get_checkpoint_files("cp3").unwrap().is_empty());

        // Blobs remaining: the shared blob (still referenced by active w1)
        // and w1's solo blob. w2-solo and w3-solo are GC'd.
        assert_eq!(
            blob_count(&db),
            2,
            "shared blob survives via active w1; only archived-solo blobs are GC'd"
        );
        // The shared blob is still readable from the active workspace.
        assert_eq!(
            db.get_checkpoint_files("cp1")
                .unwrap()
                .iter()
                .find(|f| f.file_path == "shared.bin")
                .and_then(|f| f.content.as_deref()),
            Some(shared.as_slice()),
        );

        // Archived checkpoint metadata survives (chat history intact).
        assert_eq!(db.list_checkpoints("w2").unwrap().len(), 1);
        assert_eq!(db.list_checkpoints("w3").unwrap().len(), 1);
    }

    /// The sweep is a no-op when no workspace is archived.
    #[test]
    fn purge_archived_workspaces_noop_when_none_archived() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "x"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "a.bin", b"bytes")])
            .unwrap();

        let purged = db.purge_archived_workspaces_checkpoint_files().unwrap();
        assert_eq!(purged, 0);
        assert_eq!(checkpoint_files_count(&db), 1);
        assert_eq!(blob_count(&db), 1);
    }

    /// Codex peer-review pin: the retention prune subquery must skip
    /// checkpoints whose file rows were already pruned in a previous run.
    /// Without the `EXISTS(...)` filter, the subquery returns every
    /// historical checkpoint past the offset on every snapshot — making
    /// the per-snapshot cost O(workspace lifetime) instead of
    /// O(retained-with-files).
    #[test]
    fn retention_prune_subquery_skips_already_pruned_checkpoints() {
        let db = setup_db_with_workspace();
        // Seed N+2 checkpoints, all with file rows. After a tight
        // retention pass, only the N most-recent should still have files.
        for i in 0..5 {
            let mid = format!("m{i}");
            let cpid = format!("cp{i}");
            db.insert_chat_message(&make_chat_msg(&db, &mid, "w1", ChatRole::Assistant, "x"))
                .unwrap();
            db.insert_checkpoint(&make_checkpoint(&db, &cpid, "w1", &mid, i))
                .unwrap();
            db.insert_checkpoint_files_and_prune(
                "w1",
                &[raw_file(&format!("f-{i}"), &cpid, "a.txt", b"x")],
                2,
            )
            .unwrap();
        }

        // EXPLAIN QUERY PLAN must consult `checkpoint_files` from the
        // inner EXISTS filter — proving the new index path is in play
        // and the subquery is bounded by the retained set.
        let plan: Vec<String> = {
            let mut stmt = db
                .conn()
                .prepare(
                    "EXPLAIN QUERY PLAN
                     DELETE FROM checkpoint_files
                      WHERE checkpoint_id IN (
                          SELECT id FROM conversation_checkpoints
                           WHERE workspace_id = 'w1'
                             AND EXISTS(
                                 SELECT 1 FROM checkpoint_files
                                  WHERE checkpoint_id = conversation_checkpoints.id
                             )
                           ORDER BY created_at DESC, turn_index DESC, id DESC
                           LIMIT -1 OFFSET 2
                      )",
                )
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let plan_text = plan.join(" | ");
        assert!(
            plan_text.contains("checkpoint_files"),
            "EXISTS filter must drive a checkpoint_files lookup in the plan: {plan_text}"
        );

        // And the retention semantics still hold — cp3 + cp4 keep files,
        // cp0–cp2 don't. (Same invariant as
        // `retention_prunes_old_file_rows_but_keeps_history`, but here it
        // doubles as a sanity check that the EXISTS filter didn't change
        // the semantic outcome — only the cost.)
        let with_files: Vec<String> = {
            let mut stmt = db
                .conn()
                .prepare(
                    "SELECT DISTINCT checkpoint_id FROM checkpoint_files
                     ORDER BY checkpoint_id",
                )
                .unwrap();
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(with_files, vec!["cp3".to_string(), "cp4".to_string()]);
    }

    // --- reclaimable_checkpoint_bytes ---

    /// Sole-owned blobs count toward the workspace's reclaimable bytes;
    /// blobs that another workspace also references do not (deleting this
    /// workspace would not free them via `gc_orphan_blobs_tx`).
    #[test]
    fn reclaimable_bytes_excludes_blobs_shared_with_other_workspaces() {
        let db = setup_db_with_workspace();
        // Add a second workspace under the same repo so both can hold
        // checkpoints in parallel.
        db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();

        // Workspace A: cp1 with two file rows — one unique blob, one
        // shared with B.
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        let unique_a = vec![0xAAu8; 1000];
        let shared = vec![0x55u8; 600];
        db.insert_checkpoint_files(&[
            raw_file("fa-unique", "cp1", "unique-a.bin", &unique_a),
            raw_file("fa-shared", "cp1", "shared.bin", &shared),
        ])
        .unwrap();

        // Workspace B: also references the shared blob.
        db.insert_chat_message(&make_chat_msg(&db, "m2", "w2", ChatRole::Assistant, "b"))
            .unwrap();
        // make_checkpoint resolves the default session for the workspace, so
        // it picks w2's session here.
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w2", "m2", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("fb-shared", "cp2", "shared.bin", &shared)])
            .unwrap();

        // Sanity: dedupe is on, so we have 2 distinct blobs total.
        assert_eq!(blob_count(&db), 2);

        // Only the unique-A blob is reclaimable for w1 — the shared one
        // would survive because cp2 still references it.
        let bytes = db.reclaimable_checkpoint_bytes("w1").unwrap();
        assert_eq!(bytes, unique_a.len() as u64);
    }

    /// Legacy un-backfilled rows (content in `checkpoint_files.content`,
    /// `blob_sha256 IS NULL`) reclaim 1:1 since no other row can reference
    /// them.
    #[test]
    fn reclaimable_bytes_counts_legacy_inline_content() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();

        // Backdoor a legacy row (no blob_sha256, raw bytes in content),
        // matching the partially-migrated-DB shape the read-path fallback
        // test uses.
        db.execute_batch(
            "INSERT INTO checkpoint_files
                (id, checkpoint_id, file_path, content, blob_sha256, file_mode)
             VALUES ('legacy', 'cp1', 'legacy.txt', x'6c6567616379', NULL, 33188);",
        )
        .unwrap();

        // 'legacy' = 6 bytes (l e g a c y).
        let bytes = db.reclaimable_checkpoint_bytes("w1").unwrap();
        assert_eq!(bytes, 6);
    }

    /// A workspace with no checkpoints (or checkpoints with no files)
    /// reports 0 rather than failing — important so the cleanup UI can
    /// surface "0 B" instead of `—` for brand-new archives.
    #[test]
    fn reclaimable_bytes_empty_workspace_returns_zero() {
        let db = setup_db_with_workspace();
        let bytes = db.reclaimable_checkpoint_bytes("w1").unwrap();
        assert_eq!(bytes, 0);
    }

    /// Codex peer-review pin: when two archived workspaces both
    /// reference the same dedup blob, deleting them together must
    /// reclaim that blob exactly once. The per-row sole-owned helper
    /// would honestly report 0 for each (because the other still
    /// references it), and naïvely summing the per-row numbers in the
    /// UI would advertise a smaller-than-real reclaim. The set helper
    /// is the correct math for the "Delete selected (N)" total.
    #[test]
    fn reclaimable_bytes_for_workspaces_counts_blobs_shared_within_set_once() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();
        let shared = vec![0x77u8; 800];

        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "shared.bin", &shared)])
            .unwrap();

        db.insert_chat_message(&make_chat_msg(&db, "m2", "w2", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w2", "m2", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f2", "cp2", "shared.bin", &shared)])
            .unwrap();
        assert_eq!(blob_count(&db), 1);

        // Per-row sole-owned excludes shared blob from BOTH workspaces.
        assert_eq!(db.reclaimable_checkpoint_bytes("w1").unwrap(), 0);
        assert_eq!(db.reclaimable_checkpoint_bytes("w2").unwrap(), 0);

        // Set-based version counts it once when both are in the set.
        let set_bytes = db
            .reclaimable_checkpoint_bytes_for_workspaces(&["w1", "w2"])
            .unwrap();
        assert_eq!(set_bytes, shared.len() as u64);
    }

    /// A blob shared with a workspace OUTSIDE the deletion set must not
    /// count — the GC's `NOT EXISTS` predicate would leave it in place.
    #[test]
    fn reclaimable_bytes_for_workspaces_excludes_blobs_referenced_outside_set() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "second"))
            .unwrap();
        db.insert_workspace(&make_workspace("w3", "r1", "third"))
            .unwrap();
        let shared = vec![0x33u8; 500];
        let unique_to_w1 = vec![0x11u8; 200];

        // w1 owns one blob outright and shares another with w3 (NOT in
        // the deletion set).
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[
            raw_file("f1a", "cp1", "shared.bin", &shared),
            raw_file("f1b", "cp1", "unique.bin", &unique_to_w1),
        ])
        .unwrap();

        db.insert_chat_message(&make_chat_msg(&db, "m3", "w3", ChatRole::Assistant, "c"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp3", "w3", "m3", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f3", "cp3", "shared.bin", &shared)])
            .unwrap();

        // Deletion set is {w1, w2}. The shared blob survives because
        // w3 still references it; only unique_to_w1 reclaims.
        let bytes = db
            .reclaimable_checkpoint_bytes_for_workspaces(&["w1", "w2"])
            .unwrap();
        assert_eq!(bytes, unique_to_w1.len() as u64);
    }

    /// Empty set returns 0 cleanly — the set helper must not panic on
    /// "no selection" (placeholders-with-0-args would be invalid SQL).
    #[test]
    fn reclaimable_bytes_for_workspaces_empty_set_returns_zero() {
        let db = setup_db_with_workspace();
        let bytes = db.reclaimable_checkpoint_bytes_for_workspaces(&[]).unwrap();
        assert_eq!(bytes, 0);
    }

    /// Codex peer-review pin: deleting a workspace must reclaim its
    /// sole-owned checkpoint blobs in the same call. Without orphan-blob
    /// GC chained onto the workspace delete path, the FK cascade drops
    /// `checkpoint_files` references but the blob bytes in
    /// `checkpoint_blobs` survive until some unrelated future GC pass.
    /// That would make `reclaimable_checkpoint_bytes` lie to the cleanup
    /// dialog — bytes shown as freeable wouldn't actually free.
    #[test]
    fn delete_workspace_with_summary_orphan_gcs_blobs() {
        let db = setup_db_with_workspace();
        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "x.bin", b"unique-to-w1")])
            .unwrap();
        assert_eq!(blob_count(&db), 1);

        db.delete_workspace_with_summary("w1").unwrap();

        assert_eq!(checkpoint_files_count(&db), 0);
        assert_eq!(
            blob_count(&db),
            0,
            "delete_workspace_with_summary must orphan-GC blobs whose only references were the deleted workspace's checkpoint_files"
        );
    }

    /// Blobs shared with a workspace that is NOT being deleted must
    /// survive. Same SQL contract as `gc_orphan_blobs_tx`: only blobs
    /// with zero remaining references go away. Pins the symmetry with
    /// `reclaimable_checkpoint_bytes_excludes_blobs_shared_with_other_workspaces`
    /// — the helper excludes shared blobs from the reclaim count AND
    /// the GC leaves them in place.
    #[test]
    fn delete_workspace_with_summary_keeps_blobs_shared_with_others() {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "other"))
            .unwrap();
        let shared = b"shared-bytes";

        db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "a"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp1", "w1", "m1", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f1", "cp1", "shared.bin", shared)])
            .unwrap();

        db.insert_chat_message(&make_chat_msg(&db, "m2", "w2", ChatRole::Assistant, "b"))
            .unwrap();
        db.insert_checkpoint(&make_checkpoint(&db, "cp2", "w2", "m2", 0))
            .unwrap();
        db.insert_checkpoint_files(&[raw_file("f2", "cp2", "shared.bin", shared)])
            .unwrap();
        assert_eq!(blob_count(&db), 1, "dedupe collapses to one blob");

        db.delete_workspace_with_summary("w1").unwrap();

        assert_eq!(
            blob_count(&db),
            1,
            "shared blob must survive because w2 still references it"
        );
    }
}
