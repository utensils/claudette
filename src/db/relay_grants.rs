//! Host person grants and the lookups that scope remote callers to them
//! (issue #1126). Plain rows only: what a grant means is decided in
//! `crate::relay::grants` and `crate::remote_access::scope`.

use rusqlite::{OptionalExtension, params};

use super::Database;

/// What a grant that is not whole-machine covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GrantTargetKind {
    Workspace,
    Repository,
}

impl GrantTargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Repository => "repository",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "workspace" => Some(Self::Workspace),
            "repository" => Some(Self::Repository),
            _ => None,
        }
    }
}

/// One stored grant with its targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonGrantRow {
    pub relay_origin: String,
    pub account_id: String,
    pub account_fingerprint: String,
    pub display_name: Option<String>,
    /// The role's wire spelling (`"viewer"`, ...).
    pub role: String,
    pub whole_machine: bool,
    /// Sorted.
    pub targets: Vec<(GrantTargetKind, String)>,
    pub created_at: String,
    pub updated_at: String,
}

/// One stored invite proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteProposalRow {
    pub relay_origin: String,
    pub invite_id: String,
    pub role: String,
    pub whole_machine: bool,
    /// JSON array of `{"kind", "id"}`.
    pub targets_json: String,
    pub expires_at_ms: i64,
    /// The invite's team and, for a targeted invite, its target (#1128).
    /// `None` for proposals written without them.
    pub team_id: Option<String>,
    pub target_account_id: Option<String>,
}

/// A workspace as scoping needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedWorkspaceRow {
    pub id: String,
    pub repository_id: String,
    pub worktree_path: Option<String>,
}

fn proposal_row(
    relay_origin: &str,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<InviteProposalRow> {
    Ok(InviteProposalRow {
        relay_origin: relay_origin.to_string(),
        invite_id: row.get(0)?,
        role: row.get(1)?,
        whole_machine: row.get::<_, i64>(2)? != 0,
        targets_json: row.get(3)?,
        expires_at_ms: row.get(4)?,
        team_id: row.get(5)?,
        target_account_id: row.get(6)?,
    })
}

impl Database {
    /// Insert or replace the grant for `(relay_origin, account_id)` and its
    /// targets, in one transaction.
    pub fn relay_grant_put(&self, grant: &PersonGrantRow) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO relay_person_grants
               (relay_origin, account_id, account_fingerprint, display_name, role, whole_machine)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (relay_origin, account_id) DO UPDATE SET
               account_fingerprint = excluded.account_fingerprint,
               display_name = excluded.display_name,
               role = excluded.role,
               whole_machine = excluded.whole_machine,
               updated_at = datetime('now')",
            params![
                grant.relay_origin,
                grant.account_id,
                grant.account_fingerprint,
                grant.display_name,
                grant.role,
                grant.whole_machine as i64,
            ],
        )?;
        tx.execute(
            "DELETE FROM relay_person_grant_targets WHERE relay_origin = ?1 AND account_id = ?2",
            params![grant.relay_origin, grant.account_id],
        )?;
        for (kind, id) in &grant.targets {
            tx.execute(
                "INSERT OR IGNORE INTO relay_person_grant_targets
                   (relay_origin, account_id, kind, target_id) VALUES (?1, ?2, ?3, ?4)",
                params![grant.relay_origin, grant.account_id, kind.as_str(), id],
            )?;
        }
        tx.commit()
    }

    /// Change only the role. Returns whether a grant existed.
    pub fn relay_grant_set_role(
        &self,
        relay_origin: &str,
        account_id: &str,
        role: &str,
    ) -> Result<bool, rusqlite::Error> {
        Ok(self.conn.execute(
            "UPDATE relay_person_grants SET role = ?3, updated_at = datetime('now')
             WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id, role],
        )? > 0)
    }

    /// Remove a grant and its targets. Returns whether one existed.
    pub fn relay_grant_delete(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<bool, rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        // Explicit, so it holds even on a connection without foreign keys.
        tx.execute(
            "DELETE FROM relay_person_grant_targets WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id],
        )?;
        let n = tx.execute(
            "DELETE FROM relay_person_grants WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// The grant for `(relay_origin, account_id)`.
    pub fn relay_grant_get(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<Option<PersonGrantRow>, rusqlite::Error> {
        let head = self
            .conn
            .query_row(
                "SELECT account_fingerprint, display_name, role, whole_machine, created_at, updated_at
                 FROM relay_person_grants WHERE relay_origin = ?1 AND account_id = ?2",
                params![relay_origin, account_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((account_fingerprint, display_name, role, whole_machine, created_at, updated_at)) =
            head
        else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(
            "SELECT kind, target_id FROM relay_person_grant_targets
             WHERE relay_origin = ?1 AND account_id = ?2 ORDER BY kind, target_id",
        )?;
        let targets = stmt
            .query_map(params![relay_origin, account_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(kind, id)| GrantTargetKind::parse(&kind).map(|k| (k, id)))
            .collect();
        Ok(Some(PersonGrantRow {
            relay_origin: relay_origin.to_string(),
            account_id: account_id.to_string(),
            account_fingerprint,
            display_name,
            role,
            whole_machine,
            targets,
            created_at,
            updated_at,
        }))
    }

    /// Every grant for `relay_origin`, oldest first.
    pub fn relay_grant_list(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<PersonGrantRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT account_id FROM relay_person_grants WHERE relay_origin = ?1
             ORDER BY created_at, account_id",
        )?;
        let accounts = stmt
            .query_map(params![relay_origin], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(accounts.len());
        for account in accounts {
            if let Some(g) = self.relay_grant_get(relay_origin, &account)? {
                out.push(g);
            }
        }
        Ok(out)
    }

    /// Insert or replace an invite proposal.
    pub fn relay_invite_proposal_put(
        &self,
        proposal: &InviteProposalRow,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR REPLACE INTO relay_invite_proposals
               (relay_origin, invite_id, role, whole_machine, targets, expires_at_ms,
                team_id, target_account_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                proposal.relay_origin,
                proposal.invite_id,
                proposal.role,
                proposal.whole_machine as i64,
                proposal.targets_json,
                proposal.expires_at_ms,
                proposal.team_id,
                proposal.target_account_id,
            ],
        )?;
        Ok(())
    }

    pub fn relay_invite_proposal_get(
        &self,
        relay_origin: &str,
        invite_id: &str,
    ) -> Result<Option<InviteProposalRow>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT invite_id, role, whole_machine, targets, expires_at_ms, team_id,
                        target_account_id
                 FROM relay_invite_proposals WHERE relay_origin = ?1 AND invite_id = ?2",
                params![relay_origin, invite_id],
                |row| proposal_row(relay_origin, row),
            )
            .optional()
    }

    /// Every proposal kept for `relay_origin`, oldest first.
    pub fn relay_invite_proposal_list(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<InviteProposalRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT invite_id, role, whole_machine, targets, expires_at_ms, team_id,
                    target_account_id
             FROM relay_invite_proposals WHERE relay_origin = ?1
             ORDER BY created_at, invite_id",
        )?;
        stmt.query_map(params![relay_origin], |row| proposal_row(relay_origin, row))?
            .collect()
    }

    pub fn relay_invite_proposal_delete(
        &self,
        relay_origin: &str,
        invite_id: &str,
    ) -> Result<bool, rusqlite::Error> {
        Ok(self.conn.execute(
            "DELETE FROM relay_invite_proposals WHERE relay_origin = ?1 AND invite_id = ?2",
            params![relay_origin, invite_id],
        )? > 0)
    }

    /// Drop proposals that expired before `now_ms`.
    pub fn relay_invite_proposal_prune(&self, now_ms: i64) -> Result<usize, rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_invite_proposals WHERE expires_at_ms < ?1",
            params![now_ms],
        )
    }

    /// The workspace `id`, for scoping a remote caller.
    pub fn scope_workspace(&self, id: &str) -> Result<Option<ScopedWorkspaceRow>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT id, repository_id, worktree_path FROM workspaces WHERE id = ?1",
                params![id],
                |row| {
                    Ok(ScopedWorkspaceRow {
                        id: row.get(0)?,
                        repository_id: row.get(1)?,
                        worktree_path: row.get(2)?,
                    })
                },
            )
            .optional()
    }

    /// Every workspace, for scoping a remote caller.
    pub fn scope_workspaces(&self) -> Result<Vec<ScopedWorkspaceRow>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, repository_id, worktree_path FROM workspaces")?;
        stmt.query_map([], |row| {
            Ok(ScopedWorkspaceRow {
                id: row.get(0)?,
                repository_id: row.get(1)?,
                worktree_path: row.get(2)?,
            })
        })?
        .collect()
    }

    /// The workspace a chat session belongs to.
    pub fn scope_chat_workspace(
        &self,
        chat_session_id: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT workspace_id FROM chat_sessions WHERE id = ?1",
                params![chat_session_id],
                |row| row.get(0),
            )
            .optional()
    }

    /// The workspace an attachment's message belongs to.
    pub fn scope_attachment_workspace(
        &self,
        attachment_id: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT m.workspace_id FROM attachments a
                 JOIN chat_messages m ON m.id = a.message_id
                 WHERE a.id = ?1",
                params![attachment_id],
                |row| row.get(0),
            )
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};

    fn grant(account: &str, targets: Vec<(GrantTargetKind, String)>) -> PersonGrantRow {
        PersonGrantRow {
            relay_origin: "https://relay.example.com".into(),
            account_id: account.into(),
            account_fingerprint: "11111 22222".into(),
            display_name: Some("Kim".into()),
            role: "viewer".into(),
            whole_machine: false,
            targets,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn a_grant_round_trips_and_replaces_its_targets() {
        let db = Database::open_in_memory().unwrap();
        let origin = "https://relay.example.com";
        db.relay_grant_put(&grant(
            "a1",
            vec![
                (GrantTargetKind::Workspace, "w1".into()),
                (GrantTargetKind::Repository, "r1".into()),
            ],
        ))
        .unwrap();
        let got = db.relay_grant_get(origin, "a1").unwrap().unwrap();
        assert_eq!(got.role, "viewer");
        assert_eq!(
            got.targets,
            vec![
                (GrantTargetKind::Repository, "r1".into()),
                (GrantTargetKind::Workspace, "w1".into()),
            ]
        );
        db.relay_grant_put(&grant(
            "a1",
            vec![(GrantTargetKind::Workspace, "w2".into())],
        ))
        .unwrap();
        let got = db.relay_grant_get(origin, "a1").unwrap().unwrap();
        assert_eq!(got.targets, vec![(GrantTargetKind::Workspace, "w2".into())]);
        assert!(db.relay_grant_set_role(origin, "a1", "operator").unwrap());
        assert_eq!(
            db.relay_grant_get(origin, "a1").unwrap().unwrap().role,
            "operator"
        );
        // Keyed by origin too.
        assert!(
            db.relay_grant_get("https://other.example.com", "a1")
                .unwrap()
                .is_none()
        );
        assert_eq!(db.relay_grant_list(origin).unwrap().len(), 1);
        assert!(db.relay_grant_delete(origin, "a1").unwrap());
        assert!(db.relay_grant_get(origin, "a1").unwrap().is_none());
        assert!(!db.relay_grant_delete(origin, "a1").unwrap());
    }

    #[test]
    fn scope_lookups_find_the_owning_workspace() {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        let mut ws = make_workspace("w1", "r1", "one");
        ws.worktree_path = Some("/tmp/wt1".into());
        db.insert_workspace(&ws).unwrap();
        let row = db.scope_workspace("w1").unwrap().unwrap();
        assert_eq!(row.repository_id, "r1");
        assert_eq!(row.worktree_path.as_deref(), Some("/tmp/wt1"));
        assert!(db.scope_workspace("nope").unwrap().is_none());
        let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        assert_eq!(
            db.scope_chat_workspace(&chat).unwrap().as_deref(),
            Some("w1")
        );
        assert!(db.scope_chat_workspace("nope").unwrap().is_none());
    }
}
