//! Claude account CRUD and the repository / workspace assignments.

use rusqlite::{OptionalExtension, params};

use crate::model::{ClaudeAccount, RepositoryClaudeAccounts, WorkspaceClaudeAccountChoice};

use super::Database;

impl Database {
    pub fn list_claude_accounts(&self) -> Result<Vec<ClaudeAccount>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, label, sort_order, created_at FROM claude_accounts
             ORDER BY sort_order, created_at, id",
        )?;
        stmt.query_map([], parse_account_row)?.collect()
    }

    pub fn get_claude_account(&self, id: &str) -> Result<Option<ClaudeAccount>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT id, label, sort_order, created_at FROM claude_accounts WHERE id = ?1",
                params![id],
                parse_account_row,
            )
            .optional()
    }

    /// Insert an account at the end of the list.
    pub fn insert_claude_account(&self, id: &str, label: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO claude_accounts (id, label, sort_order)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM claude_accounts))",
            params![id, label],
        )?;
        Ok(())
    }

    /// Returns false when no account has this id.
    pub fn rename_claude_account(&self, id: &str, label: &str) -> Result<bool, rusqlite::Error> {
        let n = self.conn.execute(
            "UPDATE claude_accounts SET label = ?2 WHERE id = ?1",
            params![id, label],
        )?;
        Ok(n > 0)
    }

    /// Delete an account. Its repository and workspace assignments go with it
    /// (`ON DELETE CASCADE`), so affected workspaces fall back to their
    /// repository default.
    pub fn delete_claude_account(&self, id: &str) -> Result<bool, rusqlite::Error> {
        let n = self
            .conn
            .execute("DELETE FROM claude_accounts WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn get_repository_claude_accounts(
        &self,
        repository_id: &str,
    ) -> Result<RepositoryClaudeAccounts, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT rca.account_id, rca.is_default
             FROM repository_claude_accounts rca
             JOIN claude_accounts a ON a.id = rca.account_id
             WHERE rca.repository_id = ?1
             ORDER BY a.sort_order, a.created_at, a.id",
        )?;
        let mut out = RepositoryClaudeAccounts::default();
        let rows = stmt.query_map(params![repository_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })?;
        for row in rows {
            let (id, is_default) = row?;
            if is_default {
                out.default_account_id = Some(id.clone());
            }
            out.account_ids.push(id);
        }
        Ok(out)
    }

    /// Replace a repository's enabled accounts and default in one transaction.
    /// A default that is not among `account_ids` is enabled with it, so the
    /// stored state always satisfies "the default is enabled".
    pub fn set_repository_claude_accounts(
        &self,
        repository_id: &str,
        assignment: &RepositoryClaudeAccounts,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM repository_claude_accounts WHERE repository_id = ?1",
            params![repository_id],
        )?;
        let mut ids: Vec<&str> = assignment.account_ids.iter().map(String::as_str).collect();
        if let Some(default) = assignment.default_account_id.as_deref()
            && !ids.contains(&default)
        {
            ids.push(default);
        }
        for id in ids {
            let is_default = assignment.default_account_id.as_deref() == Some(id);
            tx.execute(
                "INSERT OR IGNORE INTO repository_claude_accounts
                     (repository_id, account_id, is_default)
                 VALUES (?1, ?2, ?3)",
                params![repository_id, id, is_default as i64],
            )?;
        }
        tx.commit()
    }

    pub fn get_workspace_claude_account(
        &self,
        workspace_id: &str,
    ) -> Result<WorkspaceClaudeAccountChoice, rusqlite::Error> {
        let row: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT account_id FROM workspace_claude_accounts WHERE workspace_id = ?1",
                params![workspace_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(match row {
            None => WorkspaceClaudeAccountChoice::Inherit,
            Some(None) => WorkspaceClaudeAccountChoice::SystemLogin,
            Some(Some(id)) => WorkspaceClaudeAccountChoice::Account(id),
        })
    }

    pub fn set_workspace_claude_account(
        &self,
        workspace_id: &str,
        choice: &WorkspaceClaudeAccountChoice,
    ) -> Result<(), rusqlite::Error> {
        match choice {
            WorkspaceClaudeAccountChoice::Inherit => {
                self.conn.execute(
                    "DELETE FROM workspace_claude_accounts WHERE workspace_id = ?1",
                    params![workspace_id],
                )?;
            }
            WorkspaceClaudeAccountChoice::SystemLogin => {
                self.conn.execute(
                    "INSERT INTO workspace_claude_accounts (workspace_id, account_id)
                     VALUES (?1, NULL)
                     ON CONFLICT(workspace_id) DO UPDATE SET account_id = NULL",
                    params![workspace_id],
                )?;
            }
            WorkspaceClaudeAccountChoice::Account(id) => {
                self.conn.execute(
                    "INSERT INTO workspace_claude_accounts (workspace_id, account_id)
                     VALUES (?1, ?2)
                     ON CONFLICT(workspace_id) DO UPDATE SET account_id = excluded.account_id",
                    params![workspace_id, id],
                )?;
            }
        }
        Ok(())
    }
}

fn parse_account_row(row: &rusqlite::Row) -> rusqlite::Result<ClaudeAccount> {
    Ok(ClaudeAccount {
        id: row.get(0)?,
        label: row.get(1)?,
        sort_order: row.get(2)?,
        created_at: row.get(3)?,
    })
}
