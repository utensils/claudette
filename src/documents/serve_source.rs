//! The real [`DocumentHtmlSource`]: reads versions from the document store.

use std::path::PathBuf;

use super::protocol::DocumentHtmlSource;
use super::settings;
use super::store::DocumentStore;
use crate::db::Database;

/// Serves document versions from the store, opening a fresh connection per
/// request (`rusqlite::Connection` is not `Send`). Any error, including a
/// missing document or version, reads as "no such document" (a 404).
pub struct StoreDocuments {
    db_path: PathBuf,
    root: PathBuf,
}

impl StoreDocuments {
    /// `root` is the blob folder, normally [`crate::path::documents_dir`].
    pub fn new(db_path: PathBuf, root: PathBuf) -> Self {
        Self { db_path, root }
    }
}

impl DocumentHtmlSource for StoreDocuments {
    fn html(&self, document_id: &str, version: u32) -> Option<String> {
        let db = Database::open(&self.db_path).ok()?;
        DocumentStore::new(&db, self.root.clone())
            .get_version(document_id, Some(version))
            .ok()
            .map(|content| content.html)
    }

    fn resources(&self, document_id: &str, version: u32) -> Option<String> {
        let db = Database::open(&self.db_path).ok()?;
        match DocumentStore::new(&db, self.root.clone()).version_resources(document_id, version) {
            Ok(found) => found,
            Err(e) => {
                // The page still serves; its file-backed blocks draw "not
                // available". The error names no file contents.
                tracing::warn!(
                    target: "claudette::documents",
                    document_id,
                    version,
                    error = %e,
                    "could not read a version's block resources"
                );
                None
            }
        }
    }

    fn cdn_allowlist(&self) -> Vec<String> {
        match Database::open(&self.db_path) {
            Ok(db) => settings::cdn_allowlist(&db),
            Err(_) => settings::default_cdn_allowlist(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};

    fn origin() -> WriteOrigin {
        WriteOrigin {
            source: WriteSource::Cli,
            author: DocumentAuthor {
                harness: Some("CLI".into()),
                workspace_id: None,
                repository_id: None,
                chat_session_id: None,
                chat_message_id: None,
            },
        }
    }

    #[test]
    fn serves_exactly_the_stored_version() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let root = dir.path().join("documents");
        let id = {
            let db = Database::open(&db_path).unwrap();
            let store = DocumentStore::new(&db, root.clone());
            let id = store
                .create(
                    &NewDocument {
                        title: Some("T".into()),
                        html: "<p>one</p>".into(),
                        ..Default::default()
                    },
                    &origin(),
                )
                .unwrap()
                .document
                .id;
            store
                .replace(&id, 1, "<p>two</p>", None, &origin())
                .unwrap();
            id
        };
        let source = StoreDocuments::new(db_path, root);
        assert_eq!(source.html(&id, 1).as_deref(), Some("<p>one</p>"));
        assert_eq!(source.html(&id, 2).as_deref(), Some("<p>two</p>"));
        assert_eq!(source.html(&id, 3), None);
        assert_eq!(source.html("0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f", 1), None);
    }

    #[test]
    fn allowlist_follows_settings() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let source = StoreDocuments::new(db_path.clone(), dir.path().join("documents"));
        assert_eq!(source.cdn_allowlist(), settings::default_cdn_allowlist());
        let db = Database::open(&db_path).unwrap();
        settings::set_cdn_allowlist(&db, &["esm.sh".to_string()]).unwrap();
        assert_eq!(source.cdn_allowlist(), vec!["esm.sh".to_string()]);
    }
}
