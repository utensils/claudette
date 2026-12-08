//! The document store: the one place documents are written, so the MCP
//! sink, the CLI IPC handler and the GUI all go through the same rules.
//!
//! Every content write runs in one `BEGIN IMMEDIATE` transaction, which takes
//! the database write lock before reading the current version. Within it:
//! check `base_version`, build the new HTML, stage it to a temp file, insert
//! the version row (the `UNIQUE(document_id, number)` index backs the base
//! check), rename the file into place, update the document and its search
//! row, commit. A failure before the rename leaves nothing; a failure after
//! it removes the renamed file. A crash after the rename leaves a file with
//! no row, which is never served (see [`super::blob`]).

use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};

use crate::db::Database;
use crate::model::{
    DiffStats, Document, DocumentAuthor, DocumentEdit, DocumentMetaResult, DocumentMetaUpdate,
    DocumentProvenance, DocumentSource, DocumentVersion, DocumentWriteResult, NewDocument,
    WriteOrigin,
};

use super::blob::BlobDir;
use super::error::DocumentError;
use super::rows::{self, load_document, load_version, now, resolve_provenance};
use super::{diff, html, rules, scan, settings};

/// URL scheme the app serves documents on.
pub const URL_SCHEME: &str = "claudette-doc";

/// `claudette-doc://<id>/v<number>` (D3).
pub fn document_url(id: &str, number: u32) -> String {
    format!("{URL_SCHEME}://{id}/v{number}")
}

/// Documents in one database, with their HTML under `root`.
pub struct DocumentStore<'a> {
    pub(crate) db: &'a Database,
    pub(crate) blobs: BlobDir,
}

/// Which version a write must sit on.
#[derive(Clone, Copy)]
enum Base {
    /// Exactly this one; anything else is a conflict (D12).
    Exact(u32),
    /// Whatever is current under the write lock.
    Current,
}

/// Content of a version about to be written.
struct NewVersion<'h> {
    html: &'h str,
    source: DocumentSource,
    restored_from: Option<u32>,
    change_summary: Option<String>,
    author: DocumentProvenance,
}

/// Removes a renamed-in blob unless the transaction committed.
struct PlacedBlob(Option<PathBuf>);

impl PlacedBlob {
    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for PlacedBlob {
    fn drop(&mut self) {
        if let Some(path) = self.0.take()
            && let Err(e) = std::fs::remove_file(&path)
        {
            tracing::warn!(
                target: "claudette::documents",
                path = %path.display(),
                error = %e,
                "could not remove document file after a failed write"
            );
        }
    }
}

impl<'a> DocumentStore<'a> {
    /// A store whose HTML lives under `root`.
    pub fn new(db: &'a Database, root: PathBuf) -> Self {
        Self {
            db,
            blobs: BlobDir::new(root),
        }
    }

    /// A store at the app's documents folder, [`crate::path::documents_dir`].
    pub fn open_default(db: &'a Database) -> Self {
        Self::new(db, crate::path::documents_dir())
    }

    pub fn root(&self) -> &Path {
        self.blobs.root()
    }

    pub(crate) fn conn(&self) -> &Connection {
        self.db.documents_conn()
    }

    fn begin(&self) -> Result<Transaction<'_>, DocumentError> {
        Ok(Transaction::new_unchecked(
            self.conn(),
            TransactionBehavior::Immediate,
        )?)
    }

    /// Create a document and its version 1.
    pub fn create(
        &self,
        new: &NewDocument,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.check_enabled()?;
        let title = match new.title.as_deref().map(str::trim) {
            Some(t) if !t.is_empty() => rules::title(t)?,
            _ => rules::title(&html::title(&new.html).unwrap_or_default()).map_err(|_| {
                DocumentError::invalid("title", "is required (the HTML has no <title>)")
            })?,
        };
        let description = rules::description(new.description.as_deref().unwrap_or(""))?;
        let tags = rules::tags(&new.tags)?;
        let change_summary = rules::change_summary(new.change_summary.as_deref())?;
        rules::check_html(&new.html)?;
        let staged_html = &new.html;

        let id = uuid::Uuid::new_v4().to_string();
        let tx = self.begin()?;
        let author = resolve_provenance(&tx, &origin.author)?;
        let at = now();
        tx.execute(
            "INSERT INTO documents (id, title, description, current_version, harness,
                 repository_id, repository_name, workspace_id, workspace_name,
                 chat_session_id, chat_message_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
            params![
                id,
                title,
                description,
                author.harness,
                author.repository_id,
                author.repository_name,
                author.workspace_id,
                author.workspace_name,
                author.chat_session_id,
                author.chat_message_id,
                at,
            ],
        )?;
        write_tags(&tx, &id, &tags)?;
        let (version, placed) = self.insert_version(
            &tx,
            &id,
            1,
            &NewVersion {
                html: staged_html,
                source: origin.source.into(),
                restored_from: None,
                change_summary,
                author,
            },
            &at,
        )?;
        reindex(&tx, &id)?;
        let document = load_document(&tx, &id)?;
        tx.commit()?;
        placed.keep();
        Ok(write_result(document, version, None))
    }

    /// Apply find-and-replace edits on top of `base_version` (D12).
    pub fn edit(
        &self,
        id: &str,
        base_version: u32,
        edits: &[DocumentEdit],
        change_summary: Option<&str>,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.check_enabled()?;
        let change_summary = rules::change_summary(change_summary)?;
        self.write_version(id, Base::Exact(base_version), |current_html, _, _| {
            Ok(NewVersionDraft {
                html: rules::apply_edits(current_html, edits)?,
                source: origin.source.into(),
                restored_from: None,
                change_summary,
                author: origin.author.clone(),
            })
        })
    }

    /// Replace the whole HTML on top of `base_version`.
    pub fn replace(
        &self,
        id: &str,
        base_version: u32,
        html: &str,
        change_summary: Option<&str>,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.replace_on(id, Base::Exact(base_version), html, change_summary, origin)
    }

    /// Replace the whole HTML on top of whatever version is current when the
    /// write lock is taken. For `claudette doc publish --id` without
    /// `--base-version`; agents always pass a base.
    pub fn replace_current(
        &self,
        id: &str,
        html: &str,
        change_summary: Option<&str>,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.replace_on(id, Base::Current, html, change_summary, origin)
    }

    fn replace_on(
        &self,
        id: &str,
        base: Base,
        html: &str,
        change_summary: Option<&str>,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.check_enabled()?;
        let change_summary = rules::change_summary(change_summary)?;
        rules::check_html(html)?;
        self.write_version(id, base, |_, _, _| {
            Ok(NewVersionDraft {
                html: html.to_string(),
                source: origin.source.into(),
                restored_from: None,
                change_summary,
                author: origin.author.clone(),
            })
        })
    }

    /// Make version `number` current again by copying it into a new version
    /// with source `restore`, authored by the user (D13). History is never
    /// rewritten. Restoring the current version is refused.
    pub fn restore(
        &self,
        id: &str,
        number: u32,
        base_version: u32,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.write_version(id, Base::Exact(base_version), |_, current, store| {
            if number == current {
                return Err(DocumentError::invalid(
                    "number",
                    format!("version {number} is already the current version"),
                ));
            }
            let (old, sha) = load_version(store.conn(), id, number)?;
            Ok(NewVersionDraft {
                html: store.blobs.read(id, number, old.byte_size, &sha)?,
                source: DocumentSource::Restore,
                restored_from: Some(number),
                change_summary: Some(format!("Restored version {number}")),
                author: DocumentAuthor::user(),
            })
        })
    }

    /// Refuse agent and CLI writes unless documents are available and
    /// switched on (D18). User actions in the library (restore, metadata,
    /// pin, archive) are not gated.
    fn check_enabled(&self) -> Result<(), DocumentError> {
        if let Some(reason) = settings::unavailable_reason() {
            return Err(DocumentError::Disabled {
                reason: Some(reason),
            });
        }
        if !settings::documents_switched_on(self.db) {
            return Err(DocumentError::Disabled { reason: None });
        }
        Ok(())
    }

    /// The shared write path for every version after the first. `build`
    /// gets the current HTML and version number.
    fn write_version(
        &self,
        id: &str,
        base: Base,
        build: impl FnOnce(&str, u32, &Self) -> Result<NewVersionDraft, DocumentError>,
    ) -> Result<DocumentWriteResult, DocumentError> {
        let tx = self.begin()?;
        let current = load_document(&tx, id)?;
        let base_version = match base {
            Base::Exact(n) => n,
            Base::Current => current.current_version,
        };
        if current.current_version != base_version {
            drop(tx);
            return Err(self.conflict(id, base_version));
        }
        let (cur_version, cur_sha) = load_version(&tx, id, base_version)?;
        let current_html = self
            .blobs
            .read(id, base_version, cur_version.byte_size, &cur_sha)?;
        let draft = build(&current_html, base_version, self)?;
        let author = resolve_provenance(&tx, &draft.author)?;
        let number = base_version + 1;
        let at = now();
        let inserted = self.insert_version(
            &tx,
            id,
            number,
            &NewVersion {
                html: &draft.html,
                source: draft.source,
                restored_from: draft.restored_from,
                change_summary: draft.change_summary.clone(),
                author,
            },
            &at,
        );
        let (version, placed) = match inserted {
            Err(DocumentError::Conflict(_)) => {
                drop(tx);
                return Err(self.conflict(id, base_version));
            }
            other => other?,
        };
        tx.execute(
            "UPDATE documents SET current_version = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, number, at],
        )?;
        reindex(&tx, id)?;
        let document = load_document(&tx, id)?;
        tx.commit()?;
        placed.keep();
        // Outside the write lock: Myers may take up to its deadline.
        let stats = diff::stats(&current_html, &draft.html);
        Ok(write_result(document, version, Some(stats)))
    }

    /// Insert a version row, then move its HTML into place. Returns the
    /// placed file's guard; the caller keeps it once the transaction commits.
    fn insert_version(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        number: u32,
        v: &NewVersion<'_>,
        at: &str,
    ) -> Result<(DocumentVersion, PlacedBlob), DocumentError> {
        rules::check_html(v.html)?;
        let text = html::visible_text(v.html);
        let found = scan::scan(v.html, &settings::cdn_allowlist(self.db));
        let staged = self.blobs.stage(id, v.html)?;
        let version = DocumentVersion {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: id.to_string(),
            number,
            source: v.source,
            restored_from: v.restored_from,
            change_summary: v.change_summary.clone(),
            author: v.author.clone(),
            byte_size: v.html.len() as u64,
            word_count: text.split_whitespace().count() as u64,
            hosts: found.hosts,
            warnings: found.warnings,
            created_at: at.to_string(),
        };
        insert_version_row(tx, &version, &staged.sha256, &text)?;
        let path = self.blobs.commit(staged, id, number)?;
        Ok((version, PlacedBlob(Some(path))))
    }

    /// Build the conflict for a stale base, reading after the write
    /// transaction ended so it shows what the caller missed.
    fn conflict(&self, id: &str, base_version: u32) -> DocumentError {
        match self.build_conflict(id, base_version) {
            Ok(c) => DocumentError::Conflict(Box::new(c)),
            Err(e) => e,
        }
    }

    fn build_conflict(
        &self,
        id: &str,
        base_version: u32,
    ) -> Result<crate::model::DocumentConflict, DocumentError> {
        let current = load_document(self.conn(), id)?;
        let changes_since = rows::versions_after(self.conn(), id, base_version)?;
        let diff = if base_version >= 1 && base_version < current.current_version {
            let base = self.version_html(id, base_version)?;
            let cur = self.version_html(id, current.current_version)?;
            Some(diff::stats(&base, &cur))
        } else {
            None
        };
        Ok(crate::model::DocumentConflict {
            base_version,
            current_version: current.current_version,
            changes_since,
            diff_summary: diff.map(|d| d.summary()),
            diff,
        })
    }

    pub(crate) fn version_html(&self, id: &str, number: u32) -> Result<String, DocumentError> {
        let (v, sha) = load_version(self.conn(), id, number)?;
        self.blobs.read(id, number, v.byte_size, &sha)
    }

    /// Change title, description or tags (`tags` replaces the list). Takes no
    /// base version and creates no version (D17).
    pub fn update_meta(
        &self,
        id: &str,
        update: &DocumentMetaUpdate,
    ) -> Result<DocumentMetaResult, DocumentError> {
        let title = update.title.as_deref().map(rules::title).transpose()?;
        let description = update
            .description
            .as_deref()
            .map(rules::description)
            .transpose()?;
        let tags = update.tags.as_deref().map(rules::tags).transpose()?;
        let tx = self.begin()?;
        load_document(&tx, id)?;
        tx.execute(
            "UPDATE documents SET title = COALESCE(?2, title),
                 description = COALESCE(?3, description), updated_at = ?4
             WHERE id = ?1",
            params![id, title, description, now()],
        )?;
        if let Some(tags) = &tags {
            write_tags(&tx, id, tags)?;
        }
        reindex(&tx, id)?;
        let document = load_document(&tx, id)?;
        tx.commit()?;
        Ok(meta_result(document))
    }

    /// Pin or unpin. Does not change `updated_at`.
    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<DocumentMetaResult, DocumentError> {
        self.set_flag(id, "pinned", pinned)
    }

    /// Archive or unarchive. Archived documents drop out of search unless
    /// asked for. Does not change `updated_at`.
    pub fn set_archived(
        &self,
        id: &str,
        archived: bool,
    ) -> Result<DocumentMetaResult, DocumentError> {
        self.set_flag(id, "archived", archived)
    }

    fn set_flag(
        &self,
        id: &str,
        column: &'static str,
        value: bool,
    ) -> Result<DocumentMetaResult, DocumentError> {
        let changed = self.conn().execute(
            &format!("UPDATE documents SET {column} = ?2 WHERE id = ?1"),
            params![id, value],
        )?;
        if changed == 0 {
            return Err(DocumentError::NotFound { id: id.into() });
        }
        Ok(meta_result(load_document(self.conn(), id)?))
    }
}

/// What a write's `build` step returns; provenance is resolved afterwards.
struct NewVersionDraft {
    html: String,
    source: DocumentSource,
    restored_from: Option<u32>,
    change_summary: Option<String>,
    author: DocumentAuthor,
}

fn write_result(
    document: Document,
    version: DocumentVersion,
    diff_from_previous: Option<DiffStats>,
) -> DocumentWriteResult {
    DocumentWriteResult {
        url: document_url(&document.id, version.number),
        warnings: version.warnings.clone(),
        document,
        version,
        diff_from_previous,
    }
}

fn meta_result(document: Document) -> DocumentMetaResult {
    DocumentMetaResult {
        document,
        warnings: Vec::new(),
    }
}

/// Insert one version row. A duplicate `(document_id, number)` is a stale
/// write and comes back as [`DocumentError::Conflict`] (with placeholder
/// details the caller replaces).
pub(crate) fn insert_version_row(
    conn: &Connection,
    v: &DocumentVersion,
    sha256: &str,
    text: &str,
) -> Result<(), DocumentError> {
    let hosts = serde_json::to_string(&v.hosts).unwrap_or_else(|_| "[]".into());
    let warnings = serde_json::to_string(&v.warnings).unwrap_or_else(|_| "[]".into());
    let result = conn.execute(
        "INSERT INTO document_versions (id, document_id, number, source, restored_from,
             change_summary, harness, repository_id, repository_name, workspace_id,
             workspace_name, chat_session_id, chat_message_id, byte_size, sha256, word_count,
             text_content, hosts, warnings, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
             ?18, ?19, ?20)",
        params![
            v.id,
            v.document_id,
            v.number,
            v.source.as_str(),
            v.restored_from,
            v.change_summary,
            v.author.harness,
            v.author.repository_id,
            v.author.repository_name,
            v.author.workspace_id,
            v.author.workspace_name,
            v.author.chat_session_id,
            v.author.chat_message_id,
            v.byte_size as i64,
            sha256,
            v.word_count as i64,
            text,
            hosts,
            warnings,
            v.created_at,
        ],
    );
    match result {
        Ok(_) => Ok(()),
        Err(e) if is_unique_violation(&e) => Err(DocumentError::Conflict(Box::new(
            crate::model::DocumentConflict {
                base_version: v.number.saturating_sub(1),
                current_version: v.number,
                changes_since: Vec::new(),
                diff: None,
                diff_summary: None,
            },
        ))),
        Err(e) => Err(e.into()),
    }
}

fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == ErrorCode::ConstraintViolation
                && f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

fn write_tags(conn: &Connection, id: &str, tags: &[String]) -> Result<(), DocumentError> {
    conn.execute("DELETE FROM document_tags WHERE document_id = ?1", [id])?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO document_tags (document_id, tag, position) VALUES (?1, ?2, ?3)",
    )?;
    for (i, tag) in tags.iter().enumerate() {
        stmt.execute(params![id, tag, i as i64])?;
    }
    Ok(())
}

/// Rebuild the document's search row from its current state. Run inside the
/// write transaction.
fn reindex(conn: &Connection, id: &str) -> Result<(), DocumentError> {
    let (rowid, title, description, body): (Option<i64>, String, String, String) = conn.query_row(
        "SELECT d.search_rowid, d.title, d.description, v.text_content
             FROM documents d
             JOIN document_versions v ON v.document_id = d.id AND v.number = d.current_version
             WHERE d.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let tags = rows::tags_for(conn, id)?.join(" ");
    // The snippet markers must not occur in indexed text.
    let clean = |s: &str| s.replace([super::search::MARK_START, super::search::MARK_END], "");
    if let Some(rowid) = rowid {
        conn.execute("DELETE FROM documents_fts WHERE rowid = ?1", [rowid])?;
    }
    conn.execute(
        "INSERT INTO documents_fts (rowid, document_id, title, description, tags, body)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            rowid,
            id,
            clean(&title),
            clean(&description),
            clean(&tags),
            clean(&body)
        ],
    )?;
    if rowid.is_none() {
        conn.execute(
            "UPDATE documents SET search_rowid = ?2 WHERE id = ?1",
            params![id, conn.last_insert_rowid()],
        )?;
    }
    Ok(())
}
