//! Storage for factory proposals (`propose_factory`) and factory drafts
//! ("Save as draft"). Every state move is one guarded statement or one
//! immediate transaction, so two owners (or two windows) racing on the same
//! proposal or draft see exactly one winner.

use rusqlite::{OptionalExtension, Row, Transaction, TransactionBehavior, params};

use crate::factory::starter::Starter;
use crate::model::factory_proposal::{FactoryProposal, ProposalPayload, ProposalStatus};

use super::factory::starter_ops::record_starter_in;
use super::{Database, retry_on_busy};

const COLUMNS: &str = "id, chat_session_id, workspace_id, repository_id, payload_json, status, factory_id, created_at, resolved_at";

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

fn read(row: &Row<'_>) -> rusqlite::Result<FactoryProposal> {
    let payload: String = row.get(4)?;
    let status: String = row.get(5)?;
    Ok(FactoryProposal {
        id: row.get(0)?,
        chat_session_id: row.get(1)?,
        workspace_id: row.get(2)?,
        repository_id: row.get(3)?,
        // A payload a newer build wrote that this one cannot read shows as
        // an empty proposal rather than failing the whole list.
        payload: serde_json::from_str::<ProposalPayload>(&payload).unwrap_or_default(),
        status: ProposalStatus::parse(&status),
        factory_id: row.get(6)?,
        created_at: row.get(7)?,
        resolved_at: row.get(8)?,
    })
}

/// A guarded move of one proposal.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ProposalMove {
    Moved(Box<FactoryProposal>),
    /// It exists but was not in the state the move needs.
    Unchanged(Box<FactoryProposal>),
    NotFound,
}

/// What the first start of a draft found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DraftStart {
    /// This call claimed the start: the factory is now active and the
    /// caller sends the first brief.
    Started,
    /// Another call already started it.
    AlreadyStarted,
    /// The factory was never a draft.
    NotADraft,
    /// The draft is not paused (it was archived), so it cannot start.
    NotPaused,
    /// The person starting it has no whole-machine grant any more.
    StarterWithoutAccess,
}

/// A factory saved as a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FactoryDraftRow {
    pub source_chat_session_id: Option<String>,
    pub started_at: Option<String>,
}

impl Database {
    /// The workspace and repository of a chat session, or `None` when the
    /// session (or its workspace) does not exist.
    pub(crate) fn chat_session_location(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<(String, String)>> {
        self.conn
            .query_row(
                "SELECT w.id, w.repository_id FROM chat_sessions s
                 JOIN workspaces w ON w.id = s.workspace_id WHERE s.id = ?1",
                [chat_session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    // ----- proposals -----

    pub(crate) fn insert_factory_proposal(&self, p: &FactoryProposal) -> rusqlite::Result<()> {
        let payload = serde_json::to_string(&p.payload)
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        self.conn.execute(
            &format!("INSERT INTO factory_proposals ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"),
            params![
                p.id,
                p.chat_session_id,
                p.workspace_id,
                p.repository_id,
                payload,
                p.status.as_str(),
                p.factory_id,
                p.created_at,
                p.resolved_at,
            ],
        )?;
        Ok(())
    }

    pub(crate) fn get_factory_proposal(
        &self,
        id: &str,
    ) -> rusqlite::Result<Option<FactoryProposal>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM factory_proposals WHERE id = ?1"),
                [id],
                read,
            )
            .optional()
    }

    /// A chat's proposals, oldest first.
    pub(crate) fn list_factory_proposals_for_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Vec<FactoryProposal>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM factory_proposals WHERE chat_session_id = ?1
             ORDER BY created_at, rowid"
        ))?;
        stmt.query_map([chat_session_id], read)?.collect()
    }

    fn move_proposal(
        &self,
        id: &str,
        sql: &str,
        values: &[&dyn rusqlite::ToSql],
    ) -> rusqlite::Result<ProposalMove> {
        let moved = self.conn.query_row(sql, values, read).optional()?;
        Ok(match moved {
            Some(p) => ProposalMove::Moved(Box::new(p)),
            None => match self.get_factory_proposal(id)? {
                Some(p) => ProposalMove::Unchanged(Box::new(p)),
                None => ProposalMove::NotFound,
            },
        })
    }

    /// `open` -> `dismissed`, and the chat refuses further proposals.
    pub(crate) fn dismiss_factory_proposal(&self, id: &str) -> rusqlite::Result<ProposalMove> {
        let stamp = now();
        self.move_proposal(
            id,
            &format!(
                "UPDATE factory_proposals SET status = 'dismissed', refuses = 1, resolved_at = ?2
                 WHERE id = ?1 AND status = 'open' RETURNING {COLUMNS}"
            ),
            &[&id, &stamp],
        )
    }

    /// `open` -> `accepted`, with no factory yet. Exactly one caller wins.
    pub(crate) fn claim_factory_proposal(&self, id: &str) -> rusqlite::Result<ProposalMove> {
        let stamp = now();
        self.move_proposal(
            id,
            &format!(
                "UPDATE factory_proposals SET status = 'accepted', resolved_at = ?2
                 WHERE id = ?1 AND status = 'open' RETURNING {COLUMNS}"
            ),
            &[&id, &stamp],
        )
    }

    /// Link the factory set up from a claimed proposal.
    pub(crate) fn link_factory_proposal(
        &self,
        id: &str,
        factory_id: &str,
    ) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "UPDATE factory_proposals SET factory_id = ?2
             WHERE id = ?1 AND status = 'accepted' AND factory_id IS NULL",
            params![id, factory_id],
        )?;
        Ok(n > 0)
    }

    /// Undo a claim whose creation failed: `accepted` (no factory) -> `open`.
    pub(crate) fn reopen_factory_proposal(&self, id: &str) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "UPDATE factory_proposals SET status = 'open', resolved_at = NULL
             WHERE id = ?1 AND status = 'accepted' AND factory_id IS NULL",
            [id],
        )?;
        Ok(n > 0)
    }

    /// Whether the owner declined a proposal in this chat and has not
    /// cleared it since.
    pub(crate) fn factory_proposals_refused(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM factory_proposals
                            WHERE chat_session_id = ?1 AND refuses = 1)",
            [chat_session_id],
            |r| r.get(0),
        )
    }

    /// Let the chat propose again. Returns how many dismissals it cleared.
    pub(crate) fn clear_factory_proposal_refusal(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<usize> {
        self.conn.execute(
            "UPDATE factory_proposals SET refuses = 0 WHERE chat_session_id = ?1 AND refuses = 1",
            [chat_session_id],
        )
    }

    // ----- drafts -----

    /// Mark `factory_id` (not written yet) as a draft.
    pub(crate) fn insert_factory_draft(
        &self,
        factory_id: &str,
        source_chat_session_id: Option<&str>,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT INTO factory_drafts (factory_id, source_chat_session_id, created_at)
             VALUES (?1, ?2, ?3)",
            params![factory_id, source_chat_session_id, now()],
        )?;
        Ok(())
    }

    /// Drop a draft marker whose factory was never written.
    pub(crate) fn delete_factory_draft(&self, factory_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM factory_drafts WHERE factory_id = ?1",
            [factory_id],
        )?;
        Ok(())
    }

    pub(crate) fn get_factory_draft(
        &self,
        factory_id: &str,
    ) -> rusqlite::Result<Option<FactoryDraftRow>> {
        self.conn
            .query_row(
                "SELECT source_chat_session_id, started_at FROM factory_drafts WHERE factory_id = ?1",
                [factory_id],
                |r| {
                    Ok(FactoryDraftRow {
                        source_chat_session_id: r.get(0)?,
                        started_at: r.get(1)?,
                    })
                },
            )
            .optional()
    }

    /// Start a draft, once: in one immediate transaction, claim
    /// `started_at`, move the factory `paused` -> `active` and write its
    /// `factory_status_changed` note (`first_start: true`), storing
    /// `starter`, who must have access now. Anything but
    /// [`DraftStart::Started`] writes nothing.
    pub(crate) fn start_factory_draft(
        &self,
        factory_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<DraftStart> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            let stamp = now();
            let claimed = tx.execute(
                "UPDATE factory_drafts SET started_at = ?2
                 WHERE factory_id = ?1 AND started_at IS NULL",
                params![factory_id, stamp],
            )?;
            if claimed == 0 {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM factory_drafts WHERE factory_id = ?1)",
                    [factory_id],
                    |r| r.get(0),
                )?;
                return Ok(if exists {
                    DraftStart::AlreadyStarted
                } else {
                    DraftStart::NotADraft
                });
            }
            let activated = tx.execute(
                "UPDATE factories SET status = 'active', updated_at = ?2
                 WHERE id = ?1 AND status = 'paused'",
                params![factory_id, stamp],
            )?;
            if activated == 0 {
                // Dropping the transaction undoes the claim.
                return Ok(DraftStart::NotPaused);
            }
            if !record_starter_in(&tx, factory_id, starter)? {
                return Ok(DraftStart::StarterWithoutAccess);
            }
            tx.execute(
                "INSERT INTO factory_events (factory_id, kind, body, data_json, created_at)
                 VALUES (?1, 'note', 'Factory active', ?2, ?3)",
                params![
                    factory_id,
                    serde_json::json!({
                        "event": "factory_status_changed",
                        "from": "paused",
                        "to": "active",
                        "first_start": true,
                    })
                    .to_string(),
                    stamp,
                ],
            )?;
            tx.commit()?;
            Ok(DraftStart::Started)
        })
    }

    /// Whether the first brief of a factory that was just started may go to
    /// its lead now. A factory that is no longer active (the person who
    /// started it was removed) is a draft again instead, so that whoever
    /// resumes it sends the brief.
    pub(crate) fn first_brief_may_be_sent(
        &self,
        factory_id: &str,
        source_chat_session_id: Option<&str>,
    ) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
            let status: Option<String> = tx
                .query_row(
                    "SELECT status FROM factories WHERE id = ?1",
                    [factory_id],
                    |r| r.get(0),
                )
                .optional()?;
            if status.as_deref() == Some("active") {
                return Ok(true);
            }
            if status.as_deref() == Some("paused") {
                tx.execute(
                    "INSERT INTO factory_drafts (factory_id, source_chat_session_id, created_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT (factory_id) DO UPDATE SET started_at = NULL",
                    params![factory_id, source_chat_session_id, now()],
                )?;
                tx.commit()?;
            }
            Ok(false)
        })
    }
}
