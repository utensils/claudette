//! Review links: the `workspace_scm_links` rows with `purpose = 'review'`.
//!
//! A review link says "this workspace was made to review that pull request".
//! It pins the workspace's agents to the `review` level
//! (`crate::factory::orchestration::session_info`), so it is written in the
//! same transaction as the workspace row: no reader ever sees the workspace
//! without its pin.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::model::Workspace;

use super::Database;
use super::scm::{WorkspaceScmLinkRow, read_scm_link};
use super::workspace::insert_workspace_in;

/// The pull request a new review workspace is linked to.
#[derive(Debug, Clone, Copy)]
pub struct NewReviewLink<'a> {
    pub number: i64,
    pub url: &'a str,
    pub title: &'a str,
    /// The pull request head the worktree was created on.
    pub head_sha: &'a str,
}

/// A review workspace and the pull request it reviews.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewWorkspaceLink {
    pub workspace_id: String,
    pub number: i64,
    /// The pull request head the worktree was last put on.
    pub head_sha: Option<String>,
}

/// The pull request a session's workspace was made to review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewedPr {
    pub number: i64,
    /// As the SCM provider gave it.
    pub url: String,
}

const ACTIVE_REVIEW_SQL: &str = "SELECT l.workspace_id, l.number, l.review_head_sha
     FROM workspace_scm_links l
     JOIN workspaces w ON w.id = l.workspace_id
     WHERE l.repo_id = ?1 AND l.kind = 'pr' AND l.number = ?2
       AND l.purpose = 'review' AND w.status = 'active'
     ORDER BY l.created_at DESC, l.workspace_id LIMIT 1";

/// The other active workspaces that review the same pull request as review
/// workspace `?1`.
pub(super) const OTHER_ACTIVE_REVIEWS: &str = "FROM workspace_scm_links mine
     JOIN workspace_scm_links l
       ON l.repo_id = mine.repo_id AND l.kind = mine.kind
      AND l.number = mine.number AND l.workspace_id != mine.workspace_id
     JOIN workspaces w ON w.id = l.workspace_id
     WHERE mine.workspace_id = ?1 AND mine.purpose = 'review'
       AND l.purpose = 'review' AND w.status = 'active'";

fn read_review_link(row: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewWorkspaceLink> {
    Ok(ReviewWorkspaceLink {
        workspace_id: row.get(0)?,
        number: row.get(1)?,
        head_sha: row.get(2)?,
    })
}

impl Database {
    /// The active review workspace of a pull request. Archived ones don't
    /// count: reviewing again after archiving makes a new workspace.
    pub fn active_review_workspace(
        &self,
        repo_id: &str,
        number: i64,
    ) -> rusqlite::Result<Option<ReviewWorkspaceLink>> {
        self.conn
            .query_row(ACTIVE_REVIEW_SQL, params![repo_id, number], |row| {
                read_review_link(row)
            })
            .optional()
    }

    /// The name of another active workspace that reviews the same pull request
    /// as review workspace `workspace_id`. `None` for any other workspace.
    pub fn other_active_review(&self, workspace_id: &str) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                &format!("SELECT w.name {OTHER_ACTIVE_REVIEWS} LIMIT 1"),
                params![workspace_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// Insert a review workspace with its link and default chat session, all
    /// or nothing, unless the pull request already has an active one.
    /// Returns that one then, and writes nothing.
    ///
    /// The check and the insert hold SQLite's write lock (`IMMEDIATE`), so of
    /// any number of concurrent callers, on any connection or in any process,
    /// exactly one inserts.
    ///
    /// Also claims the branch auto-rename: the first prompt must not rename
    /// a review branch.
    pub fn insert_review_workspace(
        &self,
        ws: &Workspace,
        link: NewReviewLink<'_>,
    ) -> rusqlite::Result<Option<ReviewWorkspaceLink>> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                ACTIVE_REVIEW_SQL,
                params![ws.repository_id, link.number],
                read_review_link,
            )
            .optional()?;
        if existing.is_some() {
            return Ok(existing);
        }
        insert_workspace_in(&tx, ws)?;
        tx.execute(
            "UPDATE workspaces SET branch_auto_rename_claimed = 1 WHERE id = ?1",
            params![ws.id],
        )?;
        tx.execute(
            "INSERT INTO workspace_scm_links
                (workspace_id, repo_id, kind, number, url, title, created_at,
                 purpose, review_head_sha)
             VALUES (?1, ?2, 'pr', ?3, ?4, ?5, datetime('now'), 'review', ?6)",
            params![
                ws.id,
                ws.repository_id,
                link.number,
                link.url,
                link.title,
                link.head_sha,
            ],
        )?;
        tx.commit()?;
        Ok(None)
    }

    /// Record the pull request head a review worktree was moved to, with the
    /// pull request's current title and URL.
    pub fn set_review_head(
        &self,
        workspace_id: &str,
        head_sha: &str,
        url: &str,
        title: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE workspace_scm_links SET review_head_sha = ?2, url = ?3, title = ?4
             WHERE workspace_id = ?1 AND purpose = 'review'",
            params![workspace_id, head_sha, url, title],
        )?;
        Ok(())
    }

    /// Record that a review of `sha` finished. Returns the updated link, or
    /// `None` when the workspace is gone or not a review workspace.
    pub fn mark_reviewed(
        &self,
        workspace_id: &str,
        sha: &str,
    ) -> rusqlite::Result<Option<WorkspaceScmLinkRow>> {
        self.conn.execute(
            "UPDATE workspace_scm_links
             SET reviewed_sha = ?2, reviewed_at = datetime('now')
             WHERE workspace_id = ?1 AND purpose = 'review'",
            params![workspace_id, sha],
        )?;
        self.review_link_row(workspace_id)
    }

    /// The full link row of a review workspace.
    pub fn review_link_row(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Option<WorkspaceScmLinkRow>> {
        self.conn
            .query_row(
                "SELECT workspace_id, repo_id, kind, number, url, title, created_at,
                        purpose, reviewed_sha, reviewed_at, review_head_sha
                 FROM workspace_scm_links
                 WHERE workspace_id = ?1 AND purpose = 'review'",
                params![workspace_id],
                read_scm_link,
            )
            .optional()
    }

    /// The pull request a chat session's workspace was made to review; `None` for a session in any other workspace. Two primary-key
    /// lookups: every send reads it.
    pub fn reviewed_pr_for_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<ReviewedPr>> {
        self.conn
            .query_row(
                "SELECT l.number, l.url FROM chat_sessions s
                 JOIN workspace_scm_links l ON l.workspace_id = s.workspace_id
                 WHERE s.id = ?1 AND l.purpose = 'review'",
                params![chat_session_id],
                |row| {
                    Ok(ReviewedPr {
                        number: row.get(0)?,
                        url: row.get(1)?,
                    })
                },
            )
            .optional()
    }
}

#[cfg(test)]
#[path = "review_link_tests.rs"]
mod tests;
