//! The document store: the one place documents are written, so the MCP
//! sink, the CLI IPC handler and the GUI all go through the same rules.
//!
//! A content write has two phases.
//!
//! 1. **Prepare, without the lock.** Read the immutable base version if the
//!    write needs it (edit), build the new HTML, check limits, extract the
//!    visible text and scan the hosts. All CPU work happens here, so a large
//!    document never holds the app-wide write lock.
//! 2. **Commit, under the lock.** `BEGIN IMMEDIATE` takes the database write
//!    lock; re-check that `base_version` is still current; insert the
//!    version row (the `UNIQUE(document_id, number)` index and an insert
//!    trigger back the check); stage the file and rename it into place;
//!    update the document, its decisions index ([`super::decisions`]) and
//!    its search row; commit. A failure before the
//!    rename leaves nothing; a failure after it removes the renamed file. A
//!    crash after the rename leaves a file with no row, which is never served
//!    (see [`super::blob`]). Staging and renaming stay under the lock because
//!    `sweep_orphans` relies on it.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior, params};

use crate::db::Database;
use crate::model::{
    DiffStats, Document, DocumentAuthor, DocumentEdit, DocumentMetaResult, DocumentMetaUpdate,
    DocumentSource, DocumentStatus, DocumentVersion, DocumentWarning, DocumentWriteResult,
    NewDocument, WriteOrigin,
};

use super::blob::BlobDir;
use super::checks::{self, PublishContext, SupersedesMeta};
use super::decisions::{self, IndexedDecision};
use super::error::DocumentError;
use super::rows::{self, load_document, load_version, now, resolve_provenance};
use super::{blocks, diff, html, lifecycle, rules, scan, settings};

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

/// What a write builds its new HTML from.
enum Content<'e> {
    /// Edits applied to the base version's HTML.
    Edits(&'e [DocumentEdit]),
    /// New HTML, independent of the base.
    Html(String),
    /// A copy of an earlier version.
    Restore(u32),
}

/// A version's content after the CPU work, ready to commit.
struct Prepared {
    html: String,
    text: String,
    word_count: u64,
    hosts: Vec<String>,
    warnings: Vec<DocumentWarning>,
    /// The valid decision blocks, for the decisions index.
    decisions: Vec<IndexedDecision>,
}

impl Prepared {
    /// Limits, the publish checks (a secret refuses the write here, before
    /// anything is staged), visible text, host scan and decision blocks.
    /// Never called under the lock.
    /// `settable` says whether the document's `supersedes` metadata could
    /// be set to an id (for the `supersedes_mismatch` wording).
    fn new(
        html: String,
        allowlist: &[String],
        ctx: &PublishContext,
        settable: &dyn Fn(&str) -> bool,
    ) -> Result<Self, DocumentError> {
        rules::check_html(&html)?;
        let extraction = blocks::extract(&html);
        let mut ctx = ctx.clone();
        ctx.supersedes.settable = checks::decision_supersedes(&extraction)
            .filter(|t| settable(t))
            .map(str::to_string)
            .collect();
        let checked = checks::run_extracted(&html, &extraction, &ctx)?;
        let text = html::visible_text(&html);
        let found = scan::scan(&html, allowlist);
        let mut warnings = found.warnings;
        warnings.extend(checked);
        prepared_hook();
        Ok(Self {
            word_count: text.split_whitespace().count() as u64,
            text,
            hosts: found.hosts,
            warnings,
            decisions: decisions::from_extraction(&extraction),
            html,
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only hook run at the end of the prepare phase, so a test can
    /// prove the write lock is not held there.
    pub(crate) static PREPARED_HOOK: std::cell::RefCell<Option<Box<dyn Fn()>>> =
        const { std::cell::RefCell::new(None) };
}

fn prepared_hook() {
    #[cfg(test)]
    PREPARED_HOOK.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f();
        }
    });
}

/// Metadata of a version about to be committed. `author` holds ids only;
/// names are snapshotted under the lock.
struct VersionMeta {
    source: DocumentSource,
    restored_from: Option<u32>,
    change_summary: Option<String>,
    author: DocumentAuthor,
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

    pub(crate) fn begin(&self) -> Result<Transaction<'_>, DocumentError> {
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
            _ => match html::title(&new.html) {
                Some(t) => rules::title(&t)?,
                None => {
                    return Err(DocumentError::invalid(
                        "title",
                        "is required (the HTML has no <title>)",
                    ));
                }
            },
        };
        let description = rules::description(new.description.as_deref().unwrap_or(""))?;
        let tags = rules::tags(&new.tags)?;
        let change_summary = rules::change_summary(new.change_summary.as_deref())?;
        let prepared = Prepared::new(
            new.html.clone(),
            &settings::cdn_allowlist(self.db),
            &self.publish_context(&origin.author),
            &|t| self.document_exists(t),
        )?;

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
        let (version, placed) = self.place_version(
            &tx,
            &id,
            1,
            &prepared,
            VersionMeta {
                source: origin.source.into(),
                restored_from: None,
                change_summary,
                author: origin.author.clone(),
            },
            &at,
        )?;
        decisions::write_index(&tx, &id, 1, &prepared.decisions)?;
        reindex(&tx, &id)?;
        let document = load_document(&tx, &id)?;
        tx.commit()?;
        placed.keep();
        Ok(write_result(document, version, None))
    }

    /// Apply find-and-replace edits on top of `base_version` (D12). At most
    /// [`rules::MAX_EDITS`] edits per call.
    pub fn edit(
        &self,
        id: &str,
        base_version: u32,
        edits: &[DocumentEdit],
        change_summary: Option<&str>,
        origin: &WriteOrigin,
    ) -> Result<DocumentWriteResult, DocumentError> {
        self.check_enabled()?;
        rules::check_edit_count(edits)?;
        let meta = agent_meta(origin, rules::change_summary(change_summary)?);
        let ctx = self.publish_context(&origin.author);
        self.write_version(
            id,
            Base::Exact(base_version),
            Content::Edits(edits),
            meta,
            &ctx,
        )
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
        let meta = agent_meta(origin, rules::change_summary(change_summary)?);
        rules::check_html(html)?;
        let ctx = self.publish_context(&origin.author);
        self.write_version(id, base, Content::Html(html.to_string()), meta, &ctx)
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
        let meta = VersionMeta {
            source: DocumentSource::Restore,
            restored_from: Some(number),
            change_summary: Some(format!("Restored version {number}")),
            author: DocumentAuthor::user(),
        };
        // A restore copies a version already stored, so it never refuses;
        // its warnings are recomputed with no workspace.
        let ctx = PublishContext {
            refuse_secrets: false,
            ..PublishContext::without_workspace()
        };
        self.write_version(
            id,
            Base::Exact(base_version),
            Content::Restore(number),
            meta,
            &ctx,
        )
    }

    /// Whether a document with this id exists (read without the lock; it
    /// only words a warning).
    fn document_exists(&self, id: &str) -> bool {
        self.conn()
            .query_row("SELECT 1 FROM documents WHERE id = ?1", [id], |_| Ok(()))
            .is_ok()
    }

    /// The workspace a write's checks run against: the author's worktree,
    /// if the write names a workspace and it still has one.
    fn publish_context(&self, author: &DocumentAuthor) -> PublishContext {
        let Some(workspace_id) = author.workspace_id.as_deref() else {
            return PublishContext::without_workspace();
        };
        let path: Option<String> = self
            .conn()
            .query_row(
                "SELECT worktree_path FROM workspaces WHERE id = ?1",
                [workspace_id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        PublishContext::for_worktree(path.as_deref())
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

    /// The shared write path for every version after the first.
    fn write_version(
        &self,
        id: &str,
        base: Base,
        content: Content<'_>,
        meta: VersionMeta,
        ctx: &PublishContext,
    ) -> Result<DocumentWriteResult, DocumentError> {
        // Phase 1, no lock. Versions are immutable, so reading the base and
        // the restored version outside the transaction is safe; the base
        // check is repeated under the lock.
        let seen_doc = load_document(self.conn(), id)?;
        let seen = seen_doc.current_version;
        // The supersedes check reads the metadata as it was here; it only
        // words a warning.
        let ctx = &PublishContext {
            supersedes: SupersedesMeta::of(&seen_doc),
            ..ctx.clone()
        };
        let base_version = match base {
            Base::Exact(n) if n != seen => return Err(self.conflict(id, n)),
            Base::Exact(n) => n,
            Base::Current => seen,
        };
        let mut base_html: Option<String> = None;
        let new_html = match content {
            // Only an edit depends on the base's bytes, so only an edit
            // needs its file.
            Content::Edits(edits) => {
                let current = self.version_html(id, base_version)?;
                let out = rules::apply_edits(&current, edits)?;
                base_html = Some(current);
                out
            }
            Content::Html(html) => html,
            Content::Restore(number) => {
                if number == base_version {
                    return Err(DocumentError::invalid(
                        "number",
                        format!("version {number} is already the current version"),
                    ));
                }
                self.version_html(id, number)?
            }
        };
        let prepared = Prepared::new(new_html, &settings::cdn_allowlist(self.db), ctx, &|t| {
            t != id && self.document_exists(t)
        })?;

        // Phase 2, under the lock.
        let tx = self.begin()?;
        let before = load_document(&tx, id)?;
        let current = before.current_version;
        let base_version = match base {
            Base::Current => current,
            Base::Exact(_) => base_version,
        };
        if current != base_version {
            drop(tx);
            return Err(self.conflict(id, base_version));
        }
        // Under Base::Current the content never depends on the base, so a
        // version that became current after phase 1 is fine to build on.
        let number = base_version + 1;
        let at = now();
        let placed = self.place_version(&tx, id, number, &prepared, meta, &at);
        let (version, placed) = match placed {
            Err(DocumentError::Conflict(_)) => {
                drop(tx);
                return Err(self.conflict(id, base_version));
            }
            other => other?,
        };
        decisions::write_index(&tx, id, number, &prepared.decisions)?;
        // New content on an accepted document needs review again (D5); a
        // superseded one keeps its status.
        tx.execute(
            "UPDATE documents SET current_version = ?2, updated_at = ?3,
                 status = CASE status WHEN 'accepted' THEN 'in-review' ELSE status END
             WHERE id = ?1",
            params![id, number, at],
        )?;
        reindex(&tx, id)?;
        let document = load_document(&tx, id)?;
        tx.commit()?;
        placed.keep();

        // After commit, outside the lock. Best effort: a missing base file
        // costs the summary, not the write.
        let base_html = match base_html {
            Some(h) => Some(h),
            None => self.version_html(id, base_version).ok(),
        };
        let stats = base_html.map(|b| diff::stats(&b, &prepared.html));
        let mut result = write_result(document, version, stats);
        result.returned_to_review = before.status == DocumentStatus::Accepted;
        Ok(result)
    }

    /// Insert a version row, then stage and rename its HTML into place.
    /// Returns the placed file's guard; the caller keeps it once the
    /// transaction commits. Call only inside the write transaction.
    fn place_version(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        number: u32,
        p: &Prepared,
        meta: VersionMeta,
        at: &str,
    ) -> Result<(DocumentVersion, PlacedBlob), DocumentError> {
        let provenance = resolve_provenance(tx, &meta.author)?;
        let staged = self.blobs.stage(id, &p.html)?;
        let version = DocumentVersion {
            id: uuid::Uuid::new_v4().to_string(),
            document_id: id.to_string(),
            number,
            source: meta.source,
            restored_from: meta.restored_from,
            change_summary: meta.change_summary,
            author: provenance,
            byte_size: p.html.len() as u64,
            word_count: p.word_count,
            hosts: p.hosts.clone(),
            warnings: p.warnings.clone(),
            created_at: at.to_string(),
        };
        insert_version_row(tx, &version, &staged.sha256, &p.text)?;
        let path = self.blobs.commit(staged, id, number)?;
        Ok((version, PlacedBlob(Some(path))))
    }

    /// Build the conflict for a stale base, reading after the write
    /// transaction ended so it shows what the caller missed.
    pub(crate) fn conflict(&self, id: &str, base_version: u32) -> DocumentError {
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
        // Best effort: a missing file costs the summary, not the conflict.
        let diff = if base_version >= 1 && base_version < current.current_version {
            match (
                self.version_html(id, base_version),
                self.version_html(id, current.current_version),
            ) {
                (Ok(base), Ok(cur)) => Some(diff::stats(&base, &cur)),
                _ => None,
            }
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

    /// Change title, description, tags, status or the lifecycle metadata
    /// (lists replace the whole list). Status follows the agent rules
    /// whoever calls ([`super::lifecycle`]). Takes no base version and
    /// creates no version (D17).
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
        let lifecycle = lifecycle::MetaFields::check(update)?;
        let tx = self.begin()?;
        let before = load_document(&tx, id)?;
        let notice = lifecycle.apply(&tx, &before)?;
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
        Ok(DocumentMetaResult {
            notice,
            ..meta_result(document)
        })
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

/// Metadata for an agent or CLI write; provenance is resolved under the lock.
fn agent_meta(origin: &WriteOrigin, change_summary: Option<String>) -> VersionMeta {
    VersionMeta {
        source: origin.source.into(),
        restored_from: None,
        change_summary,
        author: origin.author.clone(),
    }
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
        returned_to_review: false,
    }
}

fn meta_result(document: Document) -> DocumentMetaResult {
    DocumentMetaResult {
        document,
        warnings: Vec::new(),
        notice: None,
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

/// The unique index, or the insert guard trigger, refused a version that
/// already exists.
fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(f, msg)
            if f.code == ErrorCode::ConstraintViolation
                && (f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                    || (f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER
                        && msg.as_deref() == Some("document version already exists")))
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
