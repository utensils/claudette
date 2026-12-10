//! Row mapping and small queries shared by the store's reads and writes.

use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::model::{
    ConflictVersion, Document, DocumentAuthor, DocumentLink, DocumentLinkKind, DocumentProvenance,
    DocumentSource, DocumentStatus, DocumentVersion, DocumentWarning,
};

use super::error::DocumentError;

pub(crate) const DOC_COLUMNS: &str = "d.id, d.title, d.description, d.current_version, d.pinned, \
     d.archived, d.harness, d.repository_id, d.repository_name, d.workspace_id, d.workspace_name, \
     d.chat_session_id, d.chat_message_id, d.created_at, d.updated_at, d.status, \
     d.proposed_status, d.author, d.audience, d.reviewers, d.links, d.supersedes, \
     d.superseded_by, d.accepted_at, d.accepted_version";

/// How many columns [`DOC_COLUMNS`] selects, so a query can put its own
/// columns after them.
pub(crate) const DOC_COLUMN_COUNT: usize = 25;

pub(crate) const VERSION_COLUMNS: &str = "v.id, v.document_id, v.number, v.source, \
     v.restored_from, v.change_summary, v.harness, v.repository_id, v.repository_name, \
     v.workspace_id, v.workspace_name, v.chat_session_id, v.chat_message_id, v.byte_size, \
     v.word_count, v.hosts, v.warnings, v.created_at, v.sha256";

/// A document row; `tags` is filled separately.
pub(crate) fn read_document(row: &Row<'_>) -> rusqlite::Result<Document> {
    Ok(Document {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        tags: Vec::new(),
        current_version: row.get(3)?,
        pinned: row.get(4)?,
        archived: row.get(5)?,
        provenance: read_provenance(row, 6)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
        status: read_status(row, 15)?.unwrap_or_default(),
        proposed_status: read_status(row, 16)?,
        author: row.get(17)?,
        audience: row.get(18)?,
        reviewers: read_json_list(row, 19)?,
        links: read_links(row, 20)?,
        supersedes: row.get(21)?,
        superseded_by: row.get(22)?,
        accepted_at: row.get(23)?,
        accepted_version: row.get(24)?,
    })
}

/// Unknown text can only come from a newer build sharing the database; it
/// reads as no status (so `draft` for the main one).
fn read_status(row: &Row<'_>, at: usize) -> rusqlite::Result<Option<DocumentStatus>> {
    Ok(row
        .get::<_, Option<String>>(at)?
        .and_then(|s| DocumentStatus::parse(&s)))
}

/// Stored links, read leniently: a newer build may add fields (ignored) or
/// kinds (that link is skipped) without losing the rest. Input from agents
/// stays strict (`DocumentLink` denies unknown fields).
fn read_links(row: &Row<'_>, at: usize) -> rusqlite::Result<Vec<DocumentLink>> {
    #[derive(serde::Deserialize)]
    struct StoredLink {
        kind: DocumentLinkKind,
        target: String,
        #[serde(default)]
        label: Option<String>,
    }
    let items: Vec<serde_json::Value> = read_json_list(row, at)?;
    Ok(items
        .into_iter()
        .filter_map(|v| serde_json::from_value::<StoredLink>(v).ok())
        .map(|l| DocumentLink {
            kind: l.kind,
            target: l.target,
            label: l.label,
        })
        .collect())
}

fn read_json_list<T: serde::de::DeserializeOwned>(
    row: &Row<'_>,
    at: usize,
) -> rusqlite::Result<Vec<T>> {
    let raw: Option<String> = row.get(at)?;
    Ok(raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default())
}

fn read_provenance(row: &Row<'_>, at: usize) -> rusqlite::Result<DocumentProvenance> {
    Ok(DocumentProvenance {
        harness: row.get(at)?,
        repository_id: row.get(at + 1)?,
        repository_name: row.get(at + 2)?,
        workspace_id: row.get(at + 3)?,
        workspace_name: row.get(at + 4)?,
        chat_session_id: row.get(at + 5)?,
        chat_message_id: row.get(at + 6)?,
    })
}

/// A version row plus its stored sha256.
pub(crate) fn read_version(row: &Row<'_>) -> rusqlite::Result<(DocumentVersion, String)> {
    let source: String = row.get(3)?;
    let hosts: String = row.get(15)?;
    let warnings: String = row.get(16)?;
    let byte_size: i64 = row.get(13)?;
    let word_count: i64 = row.get(14)?;
    Ok((
        DocumentVersion {
            id: row.get(0)?,
            document_id: row.get(1)?,
            number: row.get(2)?,
            // Unknown text can only come from a newer build sharing the DB.
            source: DocumentSource::parse(&source).unwrap_or(DocumentSource::Mcp),
            restored_from: row.get(4)?,
            change_summary: row.get(5)?,
            author: read_provenance(row, 6)?,
            byte_size: byte_size.max(0) as u64,
            word_count: word_count.max(0) as u64,
            hosts: serde_json::from_str(&hosts).unwrap_or_default(),
            warnings: serde_json::from_str::<Vec<DocumentWarning>>(&warnings).unwrap_or_default(),
            created_at: row.get(17)?,
        },
        row.get(18)?,
    ))
}

pub(crate) fn tags_for(conn: &Connection, document_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn
        .prepare_cached("SELECT tag FROM document_tags WHERE document_id = ?1 ORDER BY position")?;
    stmt.query_map([document_id], |r| r.get(0))?.collect()
}

pub(crate) fn load_document(conn: &Connection, id: &str) -> Result<Document, DocumentError> {
    let doc = conn
        .query_row(
            &format!("SELECT {DOC_COLUMNS} FROM documents d WHERE d.id = ?1"),
            [id],
            read_document,
        )
        .optional()?
        .ok_or_else(|| DocumentError::NotFound { id: id.into() })?;
    with_tags(conn, doc)
}

pub(crate) fn with_tags(conn: &Connection, mut doc: Document) -> Result<Document, DocumentError> {
    doc.tags = tags_for(conn, &doc.id)?;
    Ok(doc)
}

pub(crate) fn load_version(
    conn: &Connection,
    id: &str,
    number: u32,
) -> Result<(DocumentVersion, String), DocumentError> {
    conn.query_row(
        &format!(
            "SELECT {VERSION_COLUMNS} FROM document_versions v
             WHERE v.document_id = ?1 AND v.number = ?2"
        ),
        params![id, number],
        read_version,
    )
    .optional()?
    .ok_or_else(|| DocumentError::VersionNotFound {
        id: id.into(),
        number,
    })
}

pub(crate) fn versions_after(
    conn: &Connection,
    id: &str,
    after: u32,
) -> Result<Vec<ConflictVersion>, DocumentError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {VERSION_COLUMNS} FROM document_versions v
         WHERE v.document_id = ?1 AND v.number > ?2 ORDER BY v.number"
    ))?;
    let rows = stmt.query_map(params![id, after], read_version)?;
    let mut out = Vec::new();
    for row in rows {
        let (v, _) = row?;
        out.push(ConflictVersion {
            number: v.number,
            source: v.source,
            author: v.author,
            change_summary: v.change_summary,
            created_at: v.created_at,
        });
    }
    Ok(out)
}

/// Snapshot the names behind an author's ids. The workspace fills in the
/// repository, and the session fills in the workspace, when they are absent.
/// Ids that no longer resolve are kept with no name.
pub(crate) fn resolve_provenance(
    conn: &Connection,
    author: &DocumentAuthor,
) -> rusqlite::Result<DocumentProvenance> {
    let mut p = DocumentProvenance {
        harness: author.harness.clone(),
        repository_id: author.repository_id.clone(),
        repository_name: None,
        workspace_id: author.workspace_id.clone(),
        workspace_name: None,
        chat_session_id: author.chat_session_id.clone(),
        chat_message_id: author.chat_message_id.clone(),
    };
    if p.workspace_id.is_none()
        && let Some(session) = &p.chat_session_id
    {
        p.workspace_id = conn
            .query_row(
                "SELECT workspace_id FROM chat_sessions WHERE id = ?1",
                [session],
                |r| r.get(0),
            )
            .optional()?;
    }
    if let Some(ws) = &p.workspace_id
        && let Some((name, repo)) = conn
            .query_row(
                "SELECT name, repository_id FROM workspaces WHERE id = ?1",
                [ws],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
    {
        p.workspace_name = Some(name);
        if p.repository_id.is_none() {
            p.repository_id = Some(repo);
        }
    }
    if let Some(repo) = &p.repository_id {
        p.repository_name = conn
            .query_row("SELECT name FROM repositories WHERE id = ?1", [repo], |r| {
                r.get(0)
            })
            .optional()?;
    }
    Ok(p)
}

pub(crate) fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}
