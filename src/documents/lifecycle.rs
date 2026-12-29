//! Document lifecycle (D5, D6): status, its transition rules, the
//! metadata that travels with it, and the user's accept.
//!
//! Who may do what is decided here, not in the tool wrappers:
//!
//! - [`MetaFields::apply`], reached through
//!   [`DocumentStore::update_meta`], applies the agent rules whoever calls
//!   (MCP, the CLI over IPC, the GUI's metadata command): `draft` and
//!   `in-review` are settable, `accepted` is recorded as a proposal,
//!   `superseded` is refused, and an accepted or superseded document's
//!   status does not move.
//! - [`DocumentStore::accept`] is the only code that writes `accepted` or
//!   `superseded`. It is exposed only as the GUI's `documents_accept`
//!   command: no MCP tool, IPC method or remote route reaches it.

use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

use crate::model::{
    Document, DocumentAcceptResult, DocumentLink, DocumentMetaUpdate, DocumentStatus,
};

use super::error::DocumentError;
use super::rows::{load_document, now};
use super::rules;
use super::store::DocumentStore;

/// What the agent rules make of a requested status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatusChange {
    /// Already there; nothing to write.
    Unchanged,
    Set(DocumentStatus),
    /// `accepted` was asked for: record it as the proposed status.
    Propose,
}

/// The transition table for agents and the CLI (D5).
pub(crate) fn requested_status(
    current: DocumentStatus,
    requested: DocumentStatus,
) -> Result<StatusChange, DocumentError> {
    use DocumentStatus::*;
    if requested == Superseded {
        return Err(DocumentError::invalid(
            "status",
            "superseded cannot be set; a document becomes superseded when the user accepts a \
             document whose `supersedes` names it",
        ));
    }
    if requested == current {
        return Ok(StatusChange::Unchanged);
    }
    match current {
        Accepted => Err(DocumentError::invalid(
            "status",
            "the document is accepted; its status cannot be changed. Editing its content returns \
             it to in-review",
        )),
        Superseded => Err(DocumentError::invalid(
            "status",
            "the document is superseded; its status cannot be changed",
        )),
        Draft | InReview if requested == Accepted => Ok(StatusChange::Propose),
        Draft | InReview => Ok(StatusChange::Set(requested)),
    }
}

/// The message an agent gets when its request for `accepted` was recorded
/// as a proposal.
fn proposal_notice(current: DocumentStatus) -> String {
    format!(
        "Only the user can accept a document. Recorded proposed_status = accepted; the status \
         stays {}. The user accepts it from the document viewer.",
        current.as_str()
    )
}

/// The lifecycle half of a [`DocumentMetaUpdate`], validated without IO.
/// `Some(None)` clears a field.
#[derive(Debug, Default)]
pub(crate) struct MetaFields {
    status: Option<DocumentStatus>,
    author: Option<Option<String>>,
    audience: Option<Option<String>>,
    reviewers: Option<Vec<String>>,
    links: Option<Vec<DocumentLink>>,
    supersedes: Option<Option<String>>,
}

impl MetaFields {
    pub(crate) fn check(u: &DocumentMetaUpdate) -> Result<Self, DocumentError> {
        let text = |field, s: &Option<String>, max| {
            s.as_deref()
                .map(|s| rules::optional_text(field, s, max))
                .transpose()
        };
        Ok(Self {
            status: u.status,
            author: text("author", &u.author, rules::MAX_AUTHOR_CHARS)?,
            audience: text("for", &u.audience, rules::MAX_AUDIENCE_CHARS)?,
            reviewers: u.reviewers.as_deref().map(rules::reviewers).transpose()?,
            links: u.links.as_deref().map(rules::links).transpose()?,
            supersedes: u
                .supersedes
                .as_deref()
                .map(|s| match s.trim() {
                    "" => Ok(None),
                    s => rules::document_id("supersedes", s).map(Some),
                })
                .transpose()?,
        })
    }

    /// Write the fields onto `doc` inside the caller's write transaction.
    /// Returns the notice for the result, if any.
    pub(crate) fn apply(
        &self,
        conn: &Connection,
        doc: &Document,
    ) -> Result<Option<String>, DocumentError> {
        let id = doc.id.as_str();
        let mut notice = None;
        if let Some(requested) = self.status {
            match requested_status(doc.status, requested)? {
                StatusChange::Unchanged => {}
                StatusChange::Set(DocumentStatus::Draft) => {
                    conn.execute(
                        "UPDATE documents SET status = 'draft', proposed_status = NULL
                         WHERE id = ?1",
                        [id],
                    )?;
                }
                StatusChange::Set(s) => {
                    conn.execute(
                        "UPDATE documents SET status = ?2 WHERE id = ?1",
                        params![id, s.as_str()],
                    )?;
                }
                StatusChange::Propose => {
                    conn.execute(
                        "UPDATE documents SET proposed_status = 'accepted' WHERE id = ?1",
                        [id],
                    )?;
                    notice = Some(proposal_notice(doc.status));
                }
            }
        }
        if let Some(supersedes) = &self.supersedes
            && *supersedes != doc.supersedes
        {
            check_supersedes(conn, doc, supersedes.as_deref())?;
            conn.execute(
                "UPDATE documents SET supersedes = ?2 WHERE id = ?1",
                params![id, supersedes],
            )?;
        }
        if let Some(author) = &self.author {
            conn.execute(
                "UPDATE documents SET author = ?2 WHERE id = ?1",
                params![id, author],
            )?;
        }
        if let Some(audience) = &self.audience {
            conn.execute(
                "UPDATE documents SET audience = ?2 WHERE id = ?1",
                params![id, audience],
            )?;
        }
        if let Some(reviewers) = &self.reviewers {
            conn.execute(
                "UPDATE documents SET reviewers = ?2 WHERE id = ?1",
                params![id, to_json(reviewers)],
            )?;
        }
        if let Some(links) = &self.links {
            conn.execute(
                "UPDATE documents SET links = ?2 WHERE id = ?1",
                params![id, to_json(links)],
            )?;
        }
        Ok(notice)
    }
}

/// `supersedes` names another existing document, and is fixed once the
/// document has been accepted (the accept already acted on it; a content
/// write returns the status to in-review but keeps `accepted_at`) or is
/// superseded.
fn check_supersedes(
    conn: &Connection,
    doc: &Document,
    target: Option<&str>,
) -> Result<(), DocumentError> {
    if doc.accepted_at.is_some() {
        return Err(DocumentError::invalid(
            "supersedes",
            "cannot change once the document has been accepted",
        ));
    }
    if doc.status == DocumentStatus::Superseded {
        return Err(DocumentError::invalid(
            "supersedes",
            "cannot change once the document is superseded",
        ));
    }
    let Some(target) = target else {
        return Ok(());
    };
    if target == doc.id {
        return Err(DocumentError::invalid(
            "supersedes",
            "a document cannot supersede itself",
        ));
    }
    match load_document(conn, target) {
        Ok(_) => Ok(()),
        Err(DocumentError::NotFound { .. }) => Err(DocumentError::invalid(
            "supersedes",
            format!("no document with id {target}"),
        )),
        Err(e) => Err(e),
    }
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

/// The status and metadata keys every agent- and CLI-facing JSON result
/// carries (`doc_get`, `doc_search`, `doc_update_meta`, `doc meta`).
pub fn meta_json(d: &Document) -> Map<String, Value> {
    let v = json!({
        "status": d.status,
        "proposed_status": d.proposed_status,
        "author": d.author,
        "for": d.audience,
        "reviewers": d.reviewers,
        "links": d.links,
        "supersedes": d.supersedes,
        "superseded_by": d.superseded_by,
        "accepted_at": d.accepted_at,
        "accepted_version": d.accepted_version,
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl DocumentStore<'_> {
    /// The user accepts a document, from `draft` or `in-review`. Records
    /// `accepted_at` and `accepted_version` (the current version) and clears
    /// the proposal. When `supersedes` names a document that still exists,
    /// that document becomes `superseded` with `superseded_by` set to this
    /// one, in the same transaction; refused if it is already superseded by
    /// a different document. `expected_version` is the version the user is
    /// looking at; if another version became current since, nothing changes
    /// and the result is a version conflict. GUI only: never wire this to an
    /// agent tool, the IPC socket or a remote route.
    pub fn accept(
        &self,
        id: &str,
        expected_version: u32,
    ) -> Result<DocumentAcceptResult, DocumentError> {
        let tx = self.begin()?;
        let doc = load_document(&tx, id)?;
        if doc.current_version != expected_version {
            drop(tx);
            return Err(self.conflict(id, expected_version));
        }
        match doc.status {
            DocumentStatus::Accepted => {
                return Err(DocumentError::invalid(
                    "status",
                    "the document is already accepted",
                ));
            }
            DocumentStatus::Superseded => {
                return Err(DocumentError::invalid(
                    "status",
                    "a superseded document cannot be accepted",
                ));
            }
            DocumentStatus::Draft | DocumentStatus::InReview => {}
        }
        let at = now();
        let mut superseded = None;
        if let Some(older) = &doc.supersedes {
            match load_document(&tx, older) {
                Ok(o) => {
                    if let Some(by) = o.superseded_by.as_deref()
                        && by != id
                    {
                        return Err(DocumentError::invalid(
                            "supersedes",
                            format!("document {older} is already superseded by {by}"),
                        ));
                    }
                    tx.execute(
                        "UPDATE documents SET status = 'superseded', superseded_by = ?2,
                             proposed_status = NULL, updated_at = ?3
                         WHERE id = ?1",
                        params![older, id, at],
                    )?;
                    superseded = Some(older.clone());
                }
                // Gone: accept without it.
                Err(DocumentError::NotFound { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        tx.execute(
            "UPDATE documents SET status = 'accepted', proposed_status = NULL,
                 accepted_at = ?2, accepted_version = current_version, updated_at = ?2
             WHERE id = ?1",
            params![id, at],
        )?;
        let document = load_document(&tx, id)?;
        let superseded = superseded.map(|o| load_document(&tx, &o)).transpose()?;
        tx.commit()?;
        Ok(DocumentAcceptResult {
            document,
            superseded,
            warnings: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests;
