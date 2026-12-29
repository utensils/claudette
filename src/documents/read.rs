//! Reads: documents, versions, diffs, and the orphaned-file sweep.

use std::fs;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use crate::model::{DiffKind, Document, DocumentDiff, DocumentVersion, DocumentVersionContent};

use super::diff;
use super::error::DocumentError;
use super::rows::{VERSION_COLUMNS, load_document, load_version, read_version};
use super::store::DocumentStore;

impl DocumentStore<'_> {
    pub fn get(&self, id: &str) -> Result<Document, DocumentError> {
        load_document(self.conn(), id)
    }

    /// One version with its HTML; `None` means the current version.
    pub fn get_version(
        &self,
        id: &str,
        number: Option<u32>,
    ) -> Result<DocumentVersionContent, DocumentError> {
        let number = match number {
            Some(n) => n,
            None => self.get(id)?.current_version,
        };
        let (version, sha) = load_version(self.conn(), id, number)?;
        let html = self.blobs.read(id, number, version.byte_size, &sha)?;
        let text: String = self.conn().query_row(
            "SELECT text_content FROM document_versions WHERE id = ?1",
            [&version.id],
            |r| r.get(0),
        )?;
        Ok(DocumentVersionContent {
            version,
            html,
            text,
        })
    }

    /// Every version, newest first, without HTML.
    pub fn list_versions(&self, id: &str) -> Result<Vec<DocumentVersion>, DocumentError> {
        load_document(self.conn(), id)?;
        let mut stmt = self.conn().prepare(&format!(
            "SELECT {VERSION_COLUMNS} FROM document_versions v
             WHERE v.document_id = ?1 ORDER BY v.number DESC"
        ))?;
        let rows = stmt.query_map([id], read_version)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?.0);
        }
        Ok(out)
    }

    /// Line diff from version `from` to version `to`, over visible text or
    /// HTML source (D7).
    pub fn diff(
        &self,
        id: &str,
        from: u32,
        to: u32,
        kind: DiffKind,
    ) -> Result<DocumentDiff, DocumentError> {
        let (old, new) = match kind {
            DiffKind::Text => (self.version_text(id, from)?, self.version_text(id, to)?),
            DiffKind::Html => (self.version_html(id, from)?, self.version_html(id, to)?),
        };
        let (stats, rows) = diff::render(&old, &new);
        let (hunks, too_large) = match rows {
            Some(hunks) => (hunks, false),
            None => (Vec::new(), true),
        };
        Ok(DocumentDiff {
            kind,
            from,
            to,
            summary: stats.summary(),
            stats,
            too_large,
            hunks,
            old_lines: diff::line_count(&old),
            new_lines: diff::line_count(&new),
        })
    }

    fn version_text(&self, id: &str, number: u32) -> Result<String, DocumentError> {
        self.conn()
            .query_row(
                "SELECT text_content FROM document_versions WHERE document_id = ?1 AND number = ?2",
                params![id, number],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| DocumentError::VersionNotFound {
                id: id.into(),
                number,
            })
    }

    /// Remove files no committed row points at: staging files, version files
    /// left by a crash between rename and commit, and folders of documents
    /// that never committed. Only UUID-named folders are considered. Holds the write lock while it looks, so it never
    /// races a writer. Meant for app startup. Returns how many entries it
    /// removed.
    pub fn sweep_orphans(&self) -> Result<usize, DocumentError> {
        let root = self.blobs.root();
        if !root.is_dir() {
            return Ok(0);
        }
        let tx = Transaction::new_unchecked(self.conn(), TransactionBehavior::Immediate)?;
        let mut removed = 0;
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let doc_id = entry.file_name().to_string_lossy().into_owned();
            // Only folders the store could have made; anything else under the
            // root is left alone.
            if uuid::Uuid::parse_str(&doc_id).is_err() {
                continue;
            }
            let current: Option<u32> = tx
                .query_row(
                    "SELECT current_version FROM documents WHERE id = ?1",
                    [&doc_id],
                    |r| r.get(0),
                )
                .optional()?;
            if current.is_none() {
                fs::remove_dir_all(entry.path())?;
                removed += 1;
                continue;
            }
            for file in fs::read_dir(entry.path())? {
                let file = file?;
                if file.file_type()?.is_dir() {
                    continue;
                }
                let name = file.file_name().to_string_lossy().into_owned();
                // A version's HTML and its resources sidecar stay while the
                // version's row exists; anything else goes.
                let keep = name
                    .strip_suffix(".html")
                    .or_else(|| name.strip_suffix(super::blob::RESOURCES_SUFFIX))
                    .and_then(|n| n.parse::<u32>().ok())
                    .map(|n| version_exists(&tx, &doc_id, n))
                    .transpose()?
                    .unwrap_or(false);
                if !keep {
                    fs::remove_file(file.path())?;
                    removed += 1;
                }
            }
        }
        tx.commit()?;
        Ok(removed)
    }
}

fn version_exists(conn: &rusqlite::Connection, id: &str, n: u32) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM document_versions WHERE document_id = ?1 AND number = ?2)",
        params![id, n],
        |r| r.get(0),
    )
}
