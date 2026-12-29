//! Search and count over documents: full-text over title, description, tags
//! and the current version's visible text (never markup or script source),
//! plus filters for the library.

use rusqlite::types::Value;

use crate::model::{
    DocumentProvenance, DocumentSearch, DocumentSearchHit, MatchRange, SearchScope, SearchSnippet,
};

use super::error::DocumentError;
use super::rows::{DOC_COLUMN_COUNT, DOC_COLUMNS, read_document, with_tags};
use super::store::DocumentStore;

/// Private-use characters FTS5 wraps matches in; stripped from indexed text.
pub(crate) const MARK_START: char = '\u{E000}';
pub(crate) const MARK_END: char = '\u{E001}';

/// The current version's provenance, joined on to every result (the five
/// columns after the document columns and the snippet).
const CURRENT_COLUMNS: &str =
    "cv.harness, cv.repository_id, cv.repository_name, cv.workspace_id, cv.workspace_name";
const CURRENT_JOIN: &str = "LEFT JOIN document_versions cv
     ON cv.document_id = d.id AND cv.number = d.current_version";

fn read_current(r: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentProvenance> {
    Ok(DocumentProvenance {
        harness: r.get(DOC_COLUMN_COUNT + 1)?,
        repository_id: r.get(DOC_COLUMN_COUNT + 2)?,
        repository_name: r.get(DOC_COLUMN_COUNT + 3)?,
        workspace_id: r.get(DOC_COLUMN_COUNT + 4)?,
        workspace_name: r.get(DOC_COLUMN_COUNT + 5)?,
        ..Default::default()
    })
}

pub const DEFAULT_LIMIT: u32 = 20;
pub const MAX_LIMIT: u32 = 200;
/// Words of a query that count; the rest are ignored.
pub const MAX_TERMS: usize = 8;

/// Letters and digits only, so each term is safe inside an FTS5 string.
fn terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .take(MAX_TERMS)
        .map(str::to_string)
        .collect()
}

/// Every term must match; the last also as a prefix, so results come while
/// typing.
fn match_expr(terms: &[String]) -> String {
    let last = terms.len().saturating_sub(1);
    terms
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i == last {
                format!("\"{t}\"*")
            } else {
                format!("\"{t}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

struct Filters {
    sql: Vec<String>,
    params: Vec<Value>,
}

impl Filters {
    fn push(&mut self, clause: &str, value: impl Into<Value>) {
        self.params.push(value.into());
        self.sql
            .push(clause.replace('?', &format!("?{}", self.params.len())));
    }

    fn version_in(&mut self, column: &str, value: &str) {
        self.push(
            &format!(
                "EXISTS (SELECT 1 FROM document_versions v WHERE v.document_id = d.id AND v.{column} = ?)"
            ),
            value.to_string(),
        );
    }
}

fn normalize_time(field: &'static str, value: &str) -> Result<String, DocumentError> {
    chrono::DateTime::parse_from_rfc3339(value.trim())
        .map(|t| {
            t.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
        })
        .map_err(|_| DocumentError::invalid(field, "must be an RFC 3339 timestamp"))
}

fn build_filters(q: &DocumentSearch) -> Result<Filters, DocumentError> {
    let mut f = Filters {
        sql: Vec::new(),
        params: Vec::new(),
    };
    for tag in &q.tags {
        let tag = tag.trim();
        if !tag.is_empty() {
            f.push(
                "EXISTS (SELECT 1 FROM document_tags t WHERE t.document_id = d.id AND t.tag = ?)",
                tag.to_string(),
            );
        }
    }
    match &q.scope {
        SearchScope::All => {}
        SearchScope::Repository(id) => f.version_in("repository_id", id),
        SearchScope::Workspace(id) => f.version_in("workspace_id", id),
        SearchScope::Session(id) => f.version_in("chat_session_id", id),
    }
    if let Some(id) = &q.repository_id {
        f.version_in("repository_id", id);
    }
    if let Some(id) = &q.workspace_id {
        f.version_in("workspace_id", id);
    }
    if let Some(h) = &q.harness {
        f.version_in("harness", h);
    }
    if let Some(t) = &q.updated_after {
        f.push("d.updated_at >= ?", normalize_time("updated_after", t)?);
    }
    if let Some(t) = &q.updated_before {
        f.push("d.updated_at <= ?", normalize_time("updated_before", t)?);
    }
    if let Some(p) = q.pinned {
        f.push("d.pinned = ?", i64::from(p));
    }
    if let Some(status) = q.status {
        f.push("d.status = ?", status.as_str().to_string());
    }
    f.push("d.archived = ?", i64::from(q.archived.unwrap_or(false)));
    Ok(f)
}

/// Turn an FTS5 snippet with [`MARK_START`]/[`MARK_END`] around matches
/// into plain text and UTF-16 match ranges.
fn parse_snippet(raw: &str) -> SearchSnippet {
    let mut text = String::with_capacity(raw.len());
    let mut ranges = Vec::new();
    let mut utf16 = 0u32;
    let mut start: Option<u32> = None;
    for c in raw.chars() {
        match c {
            MARK_START => start = Some(utf16),
            MARK_END => {
                if let Some(s) = start.take()
                    && utf16 > s
                {
                    ranges.push(MatchRange {
                        start: s,
                        end: utf16,
                    });
                }
            }
            _ => {
                text.push(c);
                utf16 += c.len_utf16() as u32;
            }
        }
    }
    SearchSnippet { text, ranges }
}

impl DocumentStore<'_> {
    /// Search or list documents. With a query, best matches first, each with
    /// a snippet; without one, most recently updated first.
    pub fn search(&self, q: &DocumentSearch) -> Result<Vec<DocumentSearchHit>, DocumentError> {
        let terms = q.query.as_deref().map(terms).unwrap_or_default();
        let mut f = build_filters(q)?;
        let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let offset = q.offset.unwrap_or(0);
        let sql = if terms.is_empty() {
            let mut where_sql = f.sql.join(" AND ");
            if where_sql.is_empty() {
                where_sql = "1".into();
            }
            format!(
                "SELECT {DOC_COLUMNS}, NULL, {CURRENT_COLUMNS}
                 FROM documents d {CURRENT_JOIN} WHERE {where_sql}
                 ORDER BY d.updated_at DESC, d.id DESC LIMIT {limit} OFFSET {offset}"
            )
        } else {
            f.push("documents_fts MATCH ?", match_expr(&terms));
            let where_sql = f.sql.join(" AND ");
            // Weights per column: document_id, title, description, tags, body.
            format!(
                "SELECT {DOC_COLUMNS},
                     snippet(documents_fts, -1, char(57344), char(57345), '…', 24),
                     {CURRENT_COLUMNS}
                 FROM documents_fts JOIN documents d ON d.search_rowid = documents_fts.rowid
                 {CURRENT_JOIN}
                 WHERE {where_sql}
                 ORDER BY bm25(documents_fts, 0.0, 10.0, 4.0, 4.0, 1.0), d.updated_at DESC
                 LIMIT {limit} OFFSET {offset}"
            )
        };
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(f.params.iter()), |r| {
            Ok((
                read_document(r)?,
                r.get::<_, Option<String>>(DOC_COLUMN_COUNT)?,
                read_current(r)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (doc, snippet, current) = row?;
            hits.push(DocumentSearchHit {
                current,
                document: with_tags(conn, doc)?,
                snippet: snippet.map(|s| parse_snippet(&s)),
            });
        }
        Ok(hits)
    }

    /// How many documents [`Self::search`] would find with no limit.
    pub fn count(&self, q: &DocumentSearch) -> Result<u64, DocumentError> {
        let terms = q.query.as_deref().map(terms).unwrap_or_default();
        let mut f = build_filters(q)?;
        let from = if terms.is_empty() {
            "documents d".to_string()
        } else {
            f.push("documents_fts MATCH ?", match_expr(&terms));
            "documents_fts JOIN documents d ON d.search_rowid = documents_fts.rowid".to_string()
        };
        let where_sql = if f.sql.is_empty() {
            "1".to_string()
        } else {
            f.sql.join(" AND ")
        };
        let n: i64 = self.conn().query_row(
            &format!("SELECT COUNT(*) FROM {from} WHERE {where_sql}"),
            rusqlite::params_from_iter(f.params.iter()),
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }
}

/// The `{count, scope, results, warnings}` object the agent tools and the
/// CLI both return for a search. `scope` says where the search looked.
pub fn results_json(
    hits: Vec<DocumentSearchHit>,
    scope: impl serde::Serialize,
) -> serde_json::Value {
    let results: Vec<serde_json::Value> = hits
        .into_iter()
        .map(|h| {
            let d = h.document;
            let meta = super::lifecycle::meta_json(&d);
            let mut v = serde_json::json!({
                "id": d.id,
                "title": d.title,
                "description": d.description,
                "tags": d.tags,
                "current_version": d.current_version,
                "updated_at": d.updated_at,
                "url": super::store::document_url(&d.id, d.current_version),
                "snippet": h.snippet.map(|s| s.text),
            });
            if let Some(o) = v.as_object_mut() {
                o.extend(meta);
            }
            v
        })
        .collect();
    serde_json::json!({
        "count": results.len(),
        "scope": scope,
        "results": results,
        "warnings": [],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_drop_fts_syntax() {
        assert_eq!(
            terms(r#"flake" OR title:* NEAR(x) -y"#),
            vec!["flake", "OR", "title", "NEAR", "x", "y"]
        );
        assert_eq!(match_expr(&terms("flaky tes")), r#""flaky" "tes"*"#);
        assert!(terms("  ***  ").is_empty());
    }

    #[test]
    fn snippet_ranges_are_utf16() {
        let raw = format!("café 😀 {MARK_START}flake{MARK_END} report");
        let s = parse_snippet(&raw);
        assert_eq!(s.text, "café 😀 flake report");
        // "café " is 5 UTF-16 units, the emoji 2, the space 1.
        assert_eq!(s.ranges, vec![MatchRange { start: 8, end: 13 }]);
    }
}
