//! Documents received through the relay mailbox (#1282, D81, D82), kept
//! apart from the user's own documents: their own tables
//! (`relay_received_documents`, `relay_received_versions`), their own
//! folder ([`crate::path::received_documents_dir`]), and their own
//! `claudette-doc` namespace ([`super::protocol`]). No agent tool reads
//! them: the agent document tools go through [`super::store::DocumentStore`]
//! only, which never touches these tables.
//!
//! Everything a version carries is checked again here with this device's
//! own rules (D82): the title, description and tags limits, the HTML
//! limits, and the host scan against this device's CDN allowlist. Nothing
//! the sender computed is kept.
//!
//! This module needs no relay client: listing, reading, serving and
//! deleting work with the relay off (§3.2).

use std::path::PathBuf;

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use uuid::Uuid;

use super::blob::{BlobDir, sha256_hex};
use super::error::DocumentError;
use super::{rules, scan, settings};
use crate::db::Database;
use crate::model::DocumentWarning;

/// The received-documents folder beside the database at `db_path`. The
/// app keeps its database in [`crate::path::data_dir`], so this is
/// [`crate::path::received_documents_dir`] there; tests get their own.
pub fn root_beside(db_path: &std::path::Path) -> PathBuf {
    db_path
        .parent()
        .map(|p| p.join("received_documents"))
        .unwrap_or_else(crate::path::received_documents_dir)
}

/// The `claudette-doc` URL of a received version (see
/// [`super::protocol::parse_document_url`]).
pub fn received_document_url(id: &str, version: u32) -> String {
    format!("{}://received/{id}/v{version}", super::store::URL_SCHEME)
}

/// One version as the mailbox opened it, before this device's rules. The
/// caller has verified the item (§21.9 steps 1 to 8 of the envelope).
#[derive(Clone)]
pub struct IncomingVersion {
    pub relay_origin: String,
    pub sender_account_id: Uuid,
    /// The sender's display name stored with its pin, if any. It is the
    /// name the relay's team list gave, never checked against the log: a
    /// label, not an identity.
    pub sender_name: Option<String>,
    pub from_own_account: bool,
    /// Base64url, as everywhere in the relay.
    pub sender_device_id: String,
    /// The root device id (base64url) of the sender's pinned log the item
    /// was checked against, as `relay_pins.root_device_id` stores it.
    pub sender_root: String,
    pub share_id: Uuid,
    pub doc_version: u32,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub html: String,
    /// The item's signed `created_at` and `expires_at`, milliseconds.
    pub sent_at: u64,
    pub expires_at: u64,
}

impl std::fmt::Debug for IncomingVersion {
    // Contents stay out of logs.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IncomingVersion")
            .field("doc_version", &self.doc_version)
            .field("html_len", &self.html.len())
            .finish_non_exhaustive()
    }
}

/// The replay record written with a version (§21.9).
#[derive(Debug, Clone, Copy)]
pub struct SeenItem<'a> {
    pub relay_origin: &'a str,
    pub item_id: &'a Uuid,
    pub retain_until: u64,
}

/// What [`ReceivedStore::insert`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inserted {
    /// A new received document, or a new version of one.
    Stored { id: String, version: u32, new: bool },
    /// This version with this HTML is already held.
    Duplicate { id: String },
    /// This version is already held with other HTML: discarded, and the
    /// document marked as having conflicting versions (§21.9).
    Conflict { id: String },
}

/// One received document, as the UI lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceivedDocument {
    /// The local id: never the sender's document id or share id.
    pub id: String,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub latest_version: u32,
    pub sender_account_id: String,
    /// The name stored with the sender's pin: what the relay's team list
    /// called the account, never checked against its log. Show it as a
    /// label next to `sender_trust`, not as proof of who sent it.
    pub sender_name: Option<String>,
    pub from_own_account: bool,
    /// How far this device trusts the identity that sent the latest
    /// version, worked out now (#1304):
    /// - `own`: this account, under its current root;
    /// - `compared`, `link`, `first_use`: the sender's pin's trust now,
    ///   while the pin still has the root the version was opened under,
    ///   so a later comparison upgrades it;
    /// - `superseded`: the sender's identity changed since (even if the
    ///   new one was verified), so this copy is vouched for by nothing;
    /// - `refused`: the account is refused now;
    /// - `unpinned`: this device no longer pins the account.
    pub sender_trust: String,
    pub relay_origin: String,
    /// A version arrived twice with different HTML (§21.9).
    pub conflicting: bool,
    /// When the latest version's item expired or expires (milliseconds).
    /// The copy here stays until the user deletes it (D81).
    pub expires_at: u64,
    pub received_at: String,
    pub updated_at: String,
}

/// One received version without its HTML.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceivedVersion {
    pub version: u32,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub byte_size: u64,
    /// This device's scan of the HTML, against its own allowlist.
    pub hosts: Vec<String>,
    pub warnings: Vec<DocumentWarning>,
    pub sender_device_id: String,
    pub sent_at: u64,
    pub expires_at: u64,
    pub received_at: String,
    /// Where the document frame loads it.
    pub url: String,
}

/// A received document with every version, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReceivedDocumentDetail {
    pub document: ReceivedDocument,
    pub versions: Vec<ReceivedVersion>,
}

/// The received documents in one database, their HTML under `root`.
pub struct ReceivedStore<'a> {
    db: &'a Database,
    blobs: BlobDir,
}

const DOC_COLUMNS: &str = "d.id, v.title, v.description, v.tags, d.latest_version,
     d.sender_account_id, d.sender_name, d.from_own_account, d.relay_origin, d.conflicting,
     v.expires_at, d.received_at, d.updated_at,
     CASE
       WHEN t.refused_reason IS NOT NULL THEN 'refused'
       WHEN p.root_device_id IS NULL THEN 'unpinned'
       WHEN v.sender_root_device_id = '' THEN 'first_use'
       WHEN p.root_device_id <> v.sender_root_device_id THEN 'superseded'
       WHEN d.from_own_account <> 0 THEN 'own'
       WHEN t.verified_by IN ('link', 'compared') THEN t.verified_by
       ELSE 'first_use'
     END";

/// The latest version of each document, with the sender's pin and trust
/// now, for [`DOC_COLUMNS`].
const DOC_FROM: &str = "relay_received_documents d
     JOIN relay_received_versions v
       ON v.received_id = d.id AND v.doc_version = d.latest_version
     LEFT JOIN relay_pins p
       ON p.relay_origin = d.relay_origin AND p.account_id = d.sender_account_id
     LEFT JOIN relay_contact_trust t
       ON t.relay_origin = d.relay_origin AND t.account_id = d.sender_account_id";

fn read_document(r: &rusqlite::Row<'_>) -> rusqlite::Result<ReceivedDocument> {
    let tags: String = r.get(3)?;
    Ok(ReceivedDocument {
        id: r.get(0)?,
        title: r.get(1)?,
        description: r.get(2)?,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        latest_version: r.get(4)?,
        sender_account_id: r.get(5)?,
        sender_name: r.get(6)?,
        from_own_account: r.get::<_, i64>(7)? != 0,
        relay_origin: r.get(8)?,
        conflicting: r.get::<_, i64>(9)? != 0,
        expires_at: r.get::<_, i64>(10)?.max(0) as u64,
        received_at: r.get(11)?,
        updated_at: r.get(12)?,
        sender_trust: r.get(13)?,
    })
}

/// A local id as the store makes them: a lowercase UUID. Anything else is
/// refused before it reaches SQL or the disk.
fn check_id(id: &str) -> Result<(), DocumentError> {
    match Uuid::parse_str(id) {
        Ok(u) if u.to_string() == id => Ok(()),
        _ => Err(DocumentError::NotFound { id: id.to_string() }),
    }
}

impl<'a> ReceivedStore<'a> {
    /// `root` is normally [`crate::path::received_documents_dir`].
    pub fn new(db: &'a Database, root: PathBuf) -> Self {
        Self {
            db,
            blobs: BlobDir::new(root),
        }
    }

    pub fn open_default(db: &'a Database) -> Self {
        Self::new(db, crate::path::received_documents_dir())
    }

    /// Store a version after applying this device's document rules (D82),
    /// with its replay record when `seen` is given, in one transaction.
    /// A version that breaks a rule is refused with the rule's error and
    /// nothing is stored.
    pub fn insert(
        &self,
        v: &IncomingVersion,
        seen: Option<SeenItem<'_>>,
    ) -> Result<Inserted, DocumentError> {
        let title = rules::title(&v.title)?;
        let description = rules::description(&v.description)?;
        let tags = rules::tags(&v.tags)?;
        rules::check_html(&v.html)?;
        if v.doc_version == 0 {
            return Err(DocumentError::invalid("version", "must be 1 or more"));
        }
        let found = scan::scan(&v.html, &settings::cdn_allowlist(self.db));
        let sha = sha256_hex(v.html.as_bytes());

        let tx = Transaction::new_unchecked(
            self.db.relay_shares_conn(),
            TransactionBehavior::Immediate,
        )?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM relay_received_documents
                 WHERE relay_origin = ?1 AND sender_account_id = ?2 AND share_id = ?3",
                params![
                    v.relay_origin,
                    v.sender_account_id.to_string(),
                    v.share_id.to_string()
                ],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = &existing {
            let held: Option<String> = tx
                .query_row(
                    "SELECT sha256 FROM relay_received_versions
                     WHERE received_id = ?1 AND doc_version = ?2",
                    params![id, v.doc_version],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(held) = held {
                let outcome = if held == sha {
                    Inserted::Duplicate { id: id.clone() }
                } else {
                    tx.execute(
                        "UPDATE relay_received_documents SET conflicting = 1,
                             updated_at = datetime('now') WHERE id = ?1",
                        [id],
                    )?;
                    Inserted::Conflict { id: id.clone() }
                };
                record_seen(&tx, seen)?;
                tx.commit()?;
                return Ok(outcome);
            }
        }
        let new = existing.is_none();
        let id = existing.unwrap_or_else(|| Uuid::new_v4().to_string());
        let staged = self.blobs.stage(&id, &v.html)?;
        if new {
            tx.execute(
                "INSERT INTO relay_received_documents (id, relay_origin, sender_account_id,
                     sender_name, from_own_account, share_id, latest_version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id,
                    v.relay_origin,
                    v.sender_account_id.to_string(),
                    v.sender_name,
                    v.from_own_account as i64,
                    v.share_id.to_string(),
                    v.doc_version,
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE relay_received_documents
                 SET latest_version = MAX(latest_version, ?2),
                     sender_name = COALESCE(?3, sender_name),
                     updated_at = datetime('now')
                 WHERE id = ?1",
                params![id, v.doc_version, v.sender_name],
            )?;
        }
        tx.execute(
            "INSERT INTO relay_received_versions (received_id, doc_version, title, description,
                 tags, sha256, byte_size, hosts, warnings, sender_device_id, sent_at, expires_at,
                 sender_root_device_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                id,
                v.doc_version,
                title,
                description,
                serde_json::to_string(&tags).unwrap_or_else(|_| "[]".into()),
                staged.sha256,
                v.html.len() as i64,
                serde_json::to_string(&found.hosts).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(&found.warnings).unwrap_or_else(|_| "[]".into()),
                v.sender_device_id,
                v.sent_at as i64,
                v.expires_at as i64,
                v.sender_root,
            ],
        )?;
        record_seen(&tx, seen)?;
        // Under the write lock, as the document store does: a file without
        // a committed row is never served, and the sweep removes it.
        self.blobs.commit(staged, &id, v.doc_version)?;
        tx.commit()?;
        Ok(Inserted::Stored {
            id,
            version: v.doc_version,
            new,
        })
    }

    /// Every received document, most recently updated first, with its
    /// latest version's metadata.
    pub fn list(&self) -> Result<Vec<ReceivedDocument>, DocumentError> {
        let mut stmt = self.db.relay_shares_conn().prepare(&format!(
            "SELECT {DOC_COLUMNS} FROM {DOC_FROM}
             ORDER BY d.updated_at DESC, d.id"
        ))?;
        let rows = stmt.query_map([], read_document)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One received document and its versions, newest first.
    pub fn get(&self, id: &str) -> Result<ReceivedDocumentDetail, DocumentError> {
        check_id(id)?;
        let conn = self.db.relay_shares_conn();
        let document = conn
            .query_row(
                &format!(
                    "SELECT {DOC_COLUMNS} FROM {DOC_FROM}
                     WHERE d.id = ?1"
                ),
                [id],
                read_document,
            )
            .optional()?
            .ok_or_else(|| DocumentError::NotFound { id: id.to_string() })?;
        let mut stmt = conn.prepare(
            "SELECT doc_version, title, description, tags, byte_size, hosts, warnings,
                    sender_device_id, sent_at, expires_at, received_at
             FROM relay_received_versions WHERE received_id = ?1 ORDER BY doc_version DESC",
        )?;
        let versions = stmt
            .query_map([id], |r| {
                let version: u32 = r.get(0)?;
                let tags: String = r.get(3)?;
                let hosts: String = r.get(5)?;
                let warnings: String = r.get(6)?;
                Ok(ReceivedVersion {
                    version,
                    title: r.get(1)?,
                    description: r.get(2)?,
                    tags: serde_json::from_str(&tags).unwrap_or_default(),
                    byte_size: r.get::<_, i64>(4)?.max(0) as u64,
                    hosts: serde_json::from_str(&hosts).unwrap_or_default(),
                    warnings: serde_json::from_str(&warnings).unwrap_or_default(),
                    sender_device_id: r.get(7)?,
                    sent_at: r.get::<_, i64>(8)?.max(0) as u64,
                    expires_at: r.get::<_, i64>(9)?.max(0) as u64,
                    received_at: r.get(10)?,
                    url: received_document_url(id, version),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(ReceivedDocumentDetail { document, versions })
    }

    /// A received version's HTML, checked against its row.
    pub fn html(&self, id: &str, version: u32) -> Result<String, DocumentError> {
        check_id(id)?;
        let (byte_size, sha): (i64, String) = self
            .db
            .relay_shares_conn()
            .query_row(
                "SELECT byte_size, sha256 FROM relay_received_versions
                 WHERE received_id = ?1 AND doc_version = ?2",
                params![id, version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| DocumentError::VersionNotFound {
                id: id.to_string(),
                number: version,
            })?;
        self.blobs.read(id, version, byte_size.max(0) as u64, &sha)
    }

    /// Delete a received document, every version and its files. Returns
    /// whether it existed. Its replay records stay, so the same items are
    /// not taken in again while the relay still holds them.
    pub fn delete(&self, id: &str) -> Result<bool, DocumentError> {
        check_id(id)?;
        let tx = Transaction::new_unchecked(
            self.db.relay_shares_conn(),
            TransactionBehavior::Immediate,
        )?;
        tx.execute(
            "DELETE FROM relay_received_versions WHERE received_id = ?1",
            [id],
        )?;
        let n = tx.execute("DELETE FROM relay_received_documents WHERE id = ?1", [id])?;
        tx.commit()?;
        // After the commit: a failed delete leaves the files, which are
        // still served; the orphan sweep removes any left behind here.
        let dir = self.blobs.document_dir(id)?;
        if dir.is_dir() {
            std::fs::remove_dir_all(&dir)?;
        }
        Ok(n > 0)
    }

    /// Remove files no committed row points at (a crash between writing a
    /// file and committing its row, or a delete interrupted between the
    /// two). Only UUID-named folders are considered. Returns how many
    /// entries it removed.
    pub fn sweep_orphans(&self) -> Result<usize, DocumentError> {
        let root = self.blobs.root();
        if !root.is_dir() {
            return Ok(0);
        }
        let tx = Transaction::new_unchecked(
            self.db.relay_shares_conn(),
            TransactionBehavior::Immediate,
        )?;
        let mut removed = 0;
        for entry in std::fs::read_dir(root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            if check_id(&id).is_err() {
                continue;
            }
            let known: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM relay_received_documents WHERE id = ?1)",
                [&id],
                |r| r.get(0),
            )?;
            if !known {
                std::fs::remove_dir_all(entry.path())?;
                removed += 1;
                continue;
            }
            for file in std::fs::read_dir(entry.path())? {
                let file = file?;
                if file.file_type()?.is_dir() {
                    continue;
                }
                let name = file.file_name().to_string_lossy().into_owned();
                let keep = match name
                    .strip_suffix(".html")
                    .and_then(|n| n.parse::<u32>().ok())
                {
                    Some(n) => tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM relay_received_versions
                             WHERE received_id = ?1 AND doc_version = ?2)",
                        params![id, n],
                        |r| r.get::<_, bool>(0),
                    )?,
                    None => false,
                };
                if !keep {
                    std::fs::remove_file(file.path())?;
                    removed += 1;
                }
            }
        }
        tx.commit()?;
        Ok(removed)
    }
}

fn record_seen(tx: &Transaction<'_>, seen: Option<SeenItem<'_>>) -> Result<(), DocumentError> {
    if let Some(s) = seen {
        tx.execute(
            "INSERT INTO relay_mailbox_seen (relay_origin, item_id, retain_until)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (relay_origin, item_id)
             DO UPDATE SET retain_until = MAX(retain_until, excluded.retain_until)",
            params![s.relay_origin, s.item_id.to_string(), s.retain_until as i64],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn incoming(share: Uuid, version: u32, html: &str) -> IncomingVersion {
        IncomingVersion {
            relay_origin: "https://relay.example.com".into(),
            sender_account_id: Uuid::nil(),
            sender_name: Some("Kim".into()),
            from_own_account: false,
            sender_device_id: "dev".into(),
            sender_root: "root".into(),
            share_id: share,
            doc_version: version,
            title: "  Plan  ".into(),
            description: "d".into(),
            tags: vec!["a".into(), "A".into(), " ".into()],
            html: html.into(),
            sent_at: 1,
            expires_at: 2,
        }
    }

    fn store(dir: &std::path::Path) -> Database {
        Database::open(&dir.join("claudette.db")).unwrap()
    }

    #[test]
    fn versions_thread_by_share_and_conflicts_are_marked() {
        let dir = tempfile::tempdir().unwrap();
        let db = store(dir.path());
        let s = ReceivedStore::new(&db, dir.path().join("received"));
        let share = Uuid::new_v4();
        let Inserted::Stored { id, new: true, .. } =
            s.insert(&incoming(share, 1, "<p>one</p>"), None).unwrap()
        else {
            panic!()
        };
        assert!(matches!(
            s.insert(&incoming(share, 2, "<p>two</p>"), None).unwrap(),
            Inserted::Stored {
                new: false,
                version: 2,
                ..
            }
        ));
        assert_eq!(
            s.insert(&incoming(share, 2, "<p>two</p>"), None).unwrap(),
            Inserted::Duplicate { id: id.clone() }
        );
        assert_eq!(
            s.insert(&incoming(share, 1, "<p>other</p>"), None).unwrap(),
            Inserted::Conflict { id: id.clone() }
        );
        let list = s.list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].latest_version, 2);
        assert!(list[0].conflicting);
        // This device's rules: trimmed title, deduplicated tags.
        assert_eq!(list[0].title, "Plan");
        assert_eq!(list[0].tags, vec!["a".to_string()]);
        assert_eq!(s.html(&id, 1).unwrap(), "<p>one</p>");
        let detail = s.get(&id).unwrap();
        assert_eq!(detail.versions.len(), 2);
        assert_eq!(detail.versions[0].url, received_document_url(&id, 2));
        // Another share is another document.
        s.insert(&incoming(Uuid::new_v4(), 1, "<p>x</p>"), None)
            .unwrap();
        assert_eq!(s.list().unwrap().len(), 2);
    }

    #[test]
    fn rules_are_applied_again_and_nothing_is_stored_on_a_break() {
        let dir = tempfile::tempdir().unwrap();
        let db = store(dir.path());
        let s = ReceivedStore::new(&db, dir.path().join("received"));
        let mut v = incoming(Uuid::new_v4(), 1, "   ");
        assert!(s.insert(&v, None).is_err(), "blank HTML");
        v.html = "<p>x</p>".into();
        v.title = "   ".into();
        assert!(s.insert(&v, None).is_err(), "blank title");
        v.title = "t".into();
        v.tags = vec!["x".repeat(41)];
        assert!(s.insert(&v, None).is_err(), "tag too long");
        assert!(s.list().unwrap().is_empty());
        assert!(!dir.path().join("received").exists() || s.sweep_orphans().unwrap() == 0);
    }

    #[test]
    fn hosts_come_from_this_devices_scan() {
        let dir = tempfile::tempdir().unwrap();
        let db = store(dir.path());
        let s = ReceivedStore::new(&db, dir.path().join("received"));
        let html = r#"<script src="https://evil.example.net/x.js"></script>"#;
        let Inserted::Stored { id, .. } =
            s.insert(&incoming(Uuid::new_v4(), 1, html), None).unwrap()
        else {
            panic!()
        };
        let v = &s.get(&id).unwrap().versions[0];
        assert_eq!(v.hosts, vec!["evil.example.net".to_string()]);
        assert!(!v.warnings.is_empty(), "blocked by this device's allowlist");
    }

    #[test]
    fn delete_removes_rows_and_files_and_sweep_removes_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let db = store(dir.path());
        let root = dir.path().join("received");
        let s = ReceivedStore::new(&db, root.clone());
        let Inserted::Stored { id, .. } = s
            .insert(&incoming(Uuid::new_v4(), 1, "<p>x</p>"), None)
            .unwrap()
        else {
            panic!()
        };
        // An orphan folder and an orphan file.
        let stray = Uuid::new_v4().to_string();
        std::fs::create_dir_all(root.join(&stray)).unwrap();
        std::fs::write(root.join(&id).join("9.html"), "x").unwrap();
        std::fs::write(root.join("not-a-uuid"), "keep").unwrap();
        assert_eq!(s.sweep_orphans().unwrap(), 2);
        assert!(root.join(&id).join("1.html").exists());
        assert!(root.join("not-a-uuid").exists());
        assert!(s.delete(&id).unwrap());
        assert!(!root.join(&id).exists());
        assert!(s.list().unwrap().is_empty());
        assert!(!s.delete(&id).unwrap());
        assert!(s.get("../x").is_err() && s.html("../x", 1).is_err());
    }

    #[test]
    fn the_replay_record_is_written_with_the_version() {
        let dir = tempfile::tempdir().unwrap();
        let db = store(dir.path());
        let s = ReceivedStore::new(&db, dir.path().join("received"));
        let item = Uuid::new_v4();
        s.insert(
            &incoming(Uuid::new_v4(), 1, "<p>x</p>"),
            Some(SeenItem {
                relay_origin: "https://relay.example.com",
                item_id: &item,
                retain_until: 42,
            }),
        )
        .unwrap();
        let until: i64 = db
            .conn()
            .query_row(
                "SELECT retain_until FROM relay_mailbox_seen WHERE item_id = ?1",
                [item.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(until, 42);
    }
}
