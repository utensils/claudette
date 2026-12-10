//! The decisions index (#1221): the valid `cd-decision` blocks of every
//! document's current version, for the Decisions view, `doc_search` with
//! `kind: "decisions"` and `claudette doc search --decisions`.
//!
//! **What is stored.** `document_decisions` holds only the block's own
//! fields. The document's title, status, author, `superseded_by` and the
//! version's date are joined in when the index is read, so metadata edits,
//! accepts and archiving never write to it.
//!
//! **Keeping it current.** The store builds the rows in the prepare phase
//! of every content write and restore ([`from_extraction`]) and rewrites
//! them in the same transaction as the version ([`write_index`]), together
//! with `documents.decisions_version`. A write that fails or dies before
//! its commit rolls back with the old rows and the old current version.
//!
//! **Documents written before the index.** Their `decisions_version` is
//! NULL. [`DocumentStore::index_pending_decisions`] indexes every document
//! whose `decisions_version` is not its current version, one transaction
//! per document, and runs before every read of the index and once after
//! launch. It is idempotent and re-checks the version under the write lock.
//! A document whose HTML file is missing, or does not match its record, is
//! indexed as having no decisions (a later content write indexes it again);
//! any other read failure leaves it pending, to be retried on the next read,
//! and that read's reply says the list may be incomplete.

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::model::{DecisionFilter, DocumentDecision, DocumentRef, DocumentStatus, SearchScope};

use super::blocks::{BlockKind, Extraction};
use super::error::DocumentError;
use super::store::{DocumentStore, document_url};

pub const DEFAULT_LIMIT: u32 = 50;
pub const MAX_LIMIT: u32 = 500;
/// Words of a query that count; the rest are ignored.
pub const MAX_TERMS: usize = 8;

/// One decision block's fields, as indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IndexedDecision {
    pub decided: String,
    pub because: String,
    pub rejected: Vec<String>,
    pub revisit_if: Option<String>,
    pub supersedes: Option<String>,
}

/// The valid decision blocks in `extraction`, in document order. Blocks
/// that fail the schema are left out.
pub(crate) fn from_extraction(extraction: &Extraction) -> Vec<IndexedDecision> {
    extraction
        .blocks
        .iter()
        .filter(|b| b.kind == BlockKind::Decision && b.is_valid())
        .filter_map(|b| b.json.as_ref())
        .filter_map(|json| {
            let text = |k: &str| json.get(k).and_then(Value::as_str).map(str::to_string);
            Some(IndexedDecision {
                decided: text("decided")?,
                because: text("because")?,
                rejected: json
                    .get("rejected")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                revisit_if: text("revisit_if"),
                supersedes: text("supersedes"),
            })
        })
        .collect()
}

/// Replace document `id`'s rows with `decisions` from `version`, and record
/// that version as indexed. Call inside the write transaction.
pub(crate) fn write_index(
    conn: &Connection,
    id: &str,
    version: u32,
    decisions: &[IndexedDecision],
) -> Result<(), DocumentError> {
    conn.execute(
        "DELETE FROM document_decisions WHERE document_id = ?1",
        [id],
    )?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO document_decisions (document_id, version, position, decided, because,
             rejected, revisit_if, supersedes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (i, d) in decisions.iter().enumerate() {
        let rejected = serde_json::to_string(&d.rejected).unwrap_or_else(|_| "[]".into());
        stmt.execute(params![
            id,
            version,
            i as i64,
            d.decided,
            d.because,
            rejected,
            d.revisit_if,
            d.supersedes,
        ])?;
    }
    conn.execute(
        "UPDATE documents SET decisions_version = ?2 WHERE id = ?1",
        params![id, version],
    )?;
    Ok(())
}

/// Words of `query`, each made safe for `LIKE … ESCAPE '\'`.
fn like_terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .take(MAX_TERMS)
        .map(|t| {
            let mut s = String::with_capacity(t.len() + 2);
            s.push('%');
            for c in t.chars() {
                if matches!(c, '%' | '_' | '\\') {
                    s.push('\\');
                }
                s.push(c);
            }
            s.push('%');
            s
        })
        .collect()
}

struct Filters {
    sql: Vec<String>,
    params: Vec<SqlValue>,
}

impl Filters {
    /// `clause` with every `?` bound to `value`.
    fn push(&mut self, clause: &str, value: impl Into<SqlValue>) {
        self.params.push(value.into());
        self.sql
            .push(clause.replace('?', &format!("?{}", self.params.len())));
    }

    fn version_in(&mut self, column: &str, value: &str) {
        self.push(
            &format!(
                "EXISTS (SELECT 1 FROM document_versions w WHERE w.document_id = d.id \
                 AND w.{column} = ?)"
            ),
            value.to_string(),
        );
    }
}

fn build_filters(f: &DecisionFilter) -> Filters {
    let mut out = Filters {
        sql: Vec::new(),
        params: Vec::new(),
    };
    if let Some(status) = f.status {
        out.push("d.status = ?", status.as_str().to_string());
    }
    match &f.scope {
        SearchScope::All => {}
        SearchScope::Repository(id) => out.version_in("repository_id", id),
        SearchScope::Workspace(id) => out.version_in("workspace_id", id),
        SearchScope::Session(id) => out.version_in("chat_session_id", id),
    }
    if let Some(id) = &f.repository_id {
        out.version_in("repository_id", id);
    }
    for tag in &f.tags {
        let tag = tag.trim();
        if !tag.is_empty() {
            out.push(
                "EXISTS (SELECT 1 FROM document_tags t WHERE t.document_id = d.id AND t.tag = ?)",
                tag.to_string(),
            );
        }
    }
    out.push("d.archived = ?", i64::from(f.archived.unwrap_or(false)));
    for term in f.query.as_deref().map(like_terms).unwrap_or_default() {
        out.push(
            "(dd.decided LIKE ? ESCAPE '\\' OR dd.because LIKE ? ESCAPE '\\' \
             OR dd.revisit_if LIKE ? ESCAPE '\\' \
             OR EXISTS (SELECT 1 FROM json_each(dd.rejected) j WHERE j.value LIKE ? ESCAPE '\\'))",
            term,
        );
    }
    out
}

/// What [`DocumentStore::index_pending_decisions`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexOutcome {
    /// Documents indexed now.
    pub indexed: usize,
    /// Documents left pending after a failure, to retry on the next read.
    pub failed: usize,
}

/// Decisions plus notices for the reply's `warnings`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecisionList {
    pub decisions: Vec<DocumentDecision>,
    /// Set when some documents could not be indexed, so the list may miss
    /// or show out-of-date decisions.
    pub warnings: Vec<String>,
}

/// How a pending document's HTML read went.
enum HtmlRead {
    Decisions(Vec<IndexedDecision>),
    /// A failure that may pass (not a missing or mismatched file): leave
    /// the document pending.
    Retry,
}

impl DocumentStore<'_> {
    /// [`Self::list_decisions`] without the notices (the GUI's command).
    pub fn decisions(
        &self,
        filter: &DecisionFilter,
    ) -> Result<Vec<DocumentDecision>, DocumentError> {
        Ok(self.list_decisions(filter)?.decisions)
    }

    /// The decisions of every document's current version that match
    /// `filter`, newest version first, then in document order. Indexes any
    /// document still pending first (see the module docs); documents that
    /// could not be indexed are logged and named in `warnings`, and their
    /// stale rows are never shown.
    pub fn list_decisions(&self, filter: &DecisionFilter) -> Result<DecisionList, DocumentError> {
        let failed = match self.index_pending_decisions() {
            Ok(outcome) => outcome.failed,
            Err(e) => {
                tracing::warn!(
                    target: "claudette::documents",
                    error = %e,
                    "could not index pending document decisions"
                );
                1
            }
        };
        let mut warnings = Vec::new();
        if failed > 0 {
            warnings.push(
                "Some documents could not be indexed just now, so their decisions may be \
                 missing from this list. Try again shortly."
                    .to_string(),
            );
        }
        let f = build_filters(filter);
        let limit = filter.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let offset = filter.offset.unwrap_or(0);
        let where_sql = if f.sql.is_empty() {
            "1".to_string()
        } else {
            f.sql.join(" AND ")
        };
        let sql = format!(
            "SELECT d.id, d.title, d.status, dd.version, dd.position, dd.decided, dd.because,
                 dd.rejected, dd.revisit_if, dd.supersedes, COALESCE(d.author, d.harness),
                 v.created_at, d.superseded_by, s.title
             FROM document_decisions dd
             JOIN documents d ON d.id = dd.document_id AND d.current_version = dd.version
             JOIN document_versions v ON v.document_id = dd.document_id AND v.number = dd.version
             LEFT JOIN documents s ON s.id = d.superseded_by
             WHERE {where_sql}
             ORDER BY v.created_at DESC, d.id DESC, dd.position ASC
             LIMIT {limit} OFFSET {offset}"
        );
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(f.params.iter()), |r| {
            let status: Option<String> = r.get(2)?;
            let rejected: String = r.get(7)?;
            let superseded_by: Option<String> = r.get(12)?;
            let superseded_title: Option<String> = r.get(13)?;
            Ok(DocumentDecision {
                document: DocumentRef {
                    id: r.get(0)?,
                    title: r.get(1)?,
                },
                // Unknown text can only come from a newer build.
                status: status
                    .and_then(|s| DocumentStatus::parse(&s))
                    .unwrap_or_default(),
                version: r.get(3)?,
                position: r.get(4)?,
                decided: r.get(5)?,
                because: r.get(6)?,
                rejected: serde_json::from_str(&rejected).unwrap_or_default(),
                revisit_if: r.get(8)?,
                supersedes: r.get(9)?,
                written_by: r.get(10)?,
                written_at: r.get(11)?,
                // Documents are never deleted, so the title is there; the id
                // stands in if it ever is not.
                superseded_by: superseded_by.map(|id| DocumentRef {
                    title: superseded_title.unwrap_or_else(|| id.clone()),
                    id,
                }),
            })
        })?;
        Ok(DecisionList {
            decisions: rows.collect::<Result<_, _>>()?,
            warnings,
        })
    }

    /// Index every document whose decision rows were not built from its
    /// current version: those written before the index existed, or by an
    /// older build. Safe to run any number of times, from any connection,
    /// alongside writes. A document that fails is logged (id and error
    /// only), counted in `failed` and left pending; the rest go on.
    pub fn index_pending_decisions(&self) -> Result<IndexOutcome, DocumentError> {
        let pending: Vec<(String, u32)> = {
            let mut stmt = self.conn().prepare(
                "SELECT id, current_version FROM documents
                 WHERE decisions_version IS NOT current_version ORDER BY id",
            )?;
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut out = IndexOutcome::default();
        for (id, version) in pending {
            let HtmlRead::Decisions(decisions) = self.read_decisions(&id, version) else {
                out.failed += 1;
                continue;
            };
            match self.commit_decisions(&id, version, &decisions) {
                Ok(true) => out.indexed += 1,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::documents",
                        document_id = %id,
                        error = %e,
                        "could not write a document's decisions index; will retry"
                    );
                    out.failed += 1;
                }
            }
        }
        Ok(out)
    }

    /// The decisions in version `number` of `id`, read without the lock. A
    /// missing file, or one that does not match its record, reads as none
    /// for good; any other failure asks for a retry. Logs carry the id and
    /// the error, never the HTML.
    fn read_decisions(&self, id: &str, number: u32) -> HtmlRead {
        let warn = |e: &dyn std::fmt::Display, what: &str| {
            tracing::warn!(
                target: "claudette::documents",
                document_id = id,
                version = number,
                error = %e,
                "{what}"
            );
        };
        let (version, sha) = match super::rows::load_version(self.conn(), id, number) {
            Ok(v) => v,
            Err(e) => {
                warn(
                    &e,
                    "could not read a document version for its decisions; will retry",
                );
                return HtmlRead::Retry;
            }
        };
        let path = match self.blobs.path(id, number) {
            Ok(p) => p,
            Err(e) => {
                warn(&e, "bad document path; indexing it with no decisions");
                return HtmlRead::Decisions(Vec::new());
            }
        };
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                warn(&e, "document HTML missing; indexing it with no decisions");
                return HtmlRead::Decisions(Vec::new());
            }
            Err(e) => {
                warn(
                    &e,
                    "could not read document HTML for its decisions; will retry",
                );
                return HtmlRead::Retry;
            }
        };
        let matches =
            bytes.len() as u64 == version.byte_size && super::blob::sha256_hex(&bytes) == sha;
        match String::from_utf8(bytes) {
            Ok(html) if matches => {
                HtmlRead::Decisions(from_extraction(&super::blocks::extract(&html)))
            }
            _ => {
                warn(
                    &"does not match its record",
                    "document HTML corrupt; indexing it with no decisions",
                );
                HtmlRead::Decisions(Vec::new())
            }
        }
    }

    /// Write `decisions` as `id`'s index for `version`, under the write
    /// lock, unless the document moved on from `version` or is already
    /// indexed at it. Returns whether it wrote.
    pub(crate) fn commit_decisions(
        &self,
        id: &str,
        version: u32,
        decisions: &[IndexedDecision],
    ) -> Result<bool, DocumentError> {
        let tx = self.begin()?;
        let state: Option<(u32, Option<u32>)> = tx
            .query_row(
                "SELECT current_version, decisions_version FROM documents WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match state {
            Some((current, indexed)) if current == version && indexed != Some(version) => {
                write_index(&tx, id, version, decisions)?;
                tx.commit()?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// The `{count, kind, scope, results, warnings}` object `doc_search` with
/// `kind: "decisions"` and `claudette doc search --decisions --json`
/// return. Each result is a [`DocumentDecision`] plus the document's `url`;
/// each warning is `{code: "decisions_incomplete", message}`.
pub fn results_json(list: DecisionList, scope: impl serde::Serialize) -> Value {
    let warnings: Vec<Value> = list
        .warnings
        .into_iter()
        .map(|m| serde_json::json!({ "code": "decisions_incomplete", "message": m }))
        .collect();
    let results: Vec<Value> = list
        .decisions
        .into_iter()
        .map(|d| {
            let url = document_url(&d.document.id, d.version);
            let mut v = serde_json::to_value(&d).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                o.insert("url".into(), Value::String(url));
            }
            v
        })
        .collect();
    serde_json::json!({
        "count": results.len(),
        "kind": "decisions",
        "scope": scope,
        "results": results,
        "warnings": warnings,
    })
}

#[cfg(test)]
mod tests;
