//! Which chats belong to a running factory, for remote access
//! (`remote_access::factory_sessions`), and the holds that cover a
//! workspace a factory is still creating.

use rusqlite::params;

use crate::db::{Database, retry_on_busy};

/// How long a hold a crash left behind still counts.
const STALE_HOLD: &str = "-1 day";

/// [`Database::is_factory_chat`]. Every arm reads raw columns, so a row
/// this build cannot fully parse (an unknown run status, say) still counts,
/// and a factory counts unless its status is one of the two ended ones. A
/// chat is a factory's when:
/// - a run of the factory names it (the lead, a worker, a reviewer);
/// - it is in the factory's lead workspace, a workspace one of its tasks is
///   attached to, or a workspace one of its runs used (a tab opened there
///   before its run names it).
const FACTORY_CHAT_SQL: &str = "SELECT
       EXISTS(SELECT 1 FROM factory_runs r JOIN factories f ON f.id = r.factory_id
               WHERE r.chat_session_id = ?1
                 AND f.status NOT IN ('completed', 'archived'))
    OR EXISTS(SELECT 1 FROM chat_sessions c
                JOIN factories f ON f.lead_workspace_id = c.workspace_id
               WHERE c.id = ?1 AND f.status NOT IN ('completed', 'archived'))
    OR EXISTS(SELECT 1 FROM chat_sessions c
                JOIN factory_tasks t ON t.workspace_id = c.workspace_id
                JOIN factories f ON f.id = t.factory_id
               WHERE c.id = ?1 AND f.status NOT IN ('completed', 'archived'))
    OR EXISTS(SELECT 1 FROM chat_sessions c
                JOIN factory_runs r ON r.workspace_id = c.workspace_id
                JOIN factories f ON f.id = r.factory_id
               WHERE c.id = ?1 AND f.status NOT IN ('completed', 'archived'))";

/// [`Database::is_chat_in_held_workspace`]: the chat's workspace was
/// created in a repository since a factory began creating one there
/// ([`Database::insert_factory_workspace_hold`]).
const HELD_CHAT_SQL: &str = "SELECT EXISTS(SELECT 1 FROM chat_sessions c
                JOIN workspaces w ON w.id = c.workspace_id
                JOIN factory_workspace_holds h ON h.repository_id = w.repository_id
               WHERE c.id = ?1 AND w.created_at >= h.created_at
                 AND h.created_at > datetime('now', ?2))";

impl Database {
    /// Whether `chat_session_id` belongs to a factory that has not ended.
    /// One query; see [`FACTORY_CHAT_SQL`].
    pub fn is_factory_chat(&self, chat_session_id: &str) -> rusqlite::Result<bool> {
        self.conn
            .query_row(FACTORY_CHAT_SQL, params![chat_session_id], |r| r.get(0))
    }

    /// Whether `chat_session_id` is in a workspace that may be one a
    /// factory is creating: no factory row names it yet, so it is told by
    /// its repository's hold alone. See [`HELD_CHAT_SQL`].
    pub fn is_chat_in_held_workspace(&self, chat_session_id: &str) -> rusqlite::Result<bool> {
        self.conn
            .query_row(HELD_CHAT_SQL, params![chat_session_id, STALE_HOLD], |r| {
                r.get(0)
            })
    }

    /// Drop every hold. For process start only: a hold lives no longer
    /// than the process that began it, so any row found then was left by
    /// a crash, and would close its repository's new workspaces for a day.
    pub fn clear_factory_workspace_holds(&self) -> rusqlite::Result<usize> {
        retry_on_busy(|| self.conn.execute("DELETE FROM factory_workspace_holds", []))
    }

    /// Drop the holds older than an hour. For a process that may start while
    /// another one is taking holds.
    pub fn clear_abandoned_factory_workspace_holds(&self) -> rusqlite::Result<usize> {
        retry_on_busy(|| {
            self.conn.execute(
                "DELETE FROM factory_workspace_holds
                  WHERE created_at <= datetime('now', '-1 hour')",
                [],
            )
        })
    }

    /// Record that a factory is about to create a workspace in
    /// `repository_id`; returns the hold's id for
    /// [`Self::delete_factory_workspace_hold`].
    pub fn insert_factory_workspace_hold(&self, repository_id: &str) -> rusqlite::Result<i64> {
        retry_on_busy(|| {
            self.conn.execute(
                "INSERT INTO factory_workspace_holds (repository_id) VALUES (?1)",
                params![repository_id],
            )?;
            Ok(self.conn.last_insert_rowid())
        })
    }

    /// Whether a factory is creating a workspace in `repository_id` now.
    pub fn factory_is_creating_workspace_in(&self, repository_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM factory_workspace_holds
               WHERE repository_id = ?1 AND created_at > datetime('now', ?2))",
            params![repository_id, STALE_HOLD],
            |r| r.get(0),
        )
    }

    /// End a hold, and drop the ones a crash left behind.
    pub fn delete_factory_workspace_hold(&self, id: i64) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                "DELETE FROM factory_workspace_holds
                  WHERE id = ?1 OR created_at <= datetime('now', ?2)",
                params![id, STALE_HOLD],
            )?;
            Ok(())
        })
    }
}
