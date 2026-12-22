//! Decisions index invariants (#1221): one test each.

use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace, setup_db_with_workspace};
use crate::model::{
    DocumentAuthor, DocumentEdit, DocumentMetaUpdate, DocumentWarning, NewDocument, WarningCode,
    WriteOrigin, WriteSource,
};

fn origin(harness: &str, workspace: &str) -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Mcp,
        author: DocumentAuthor {
            harness: Some(harness.into()),
            workspace_id: Some(workspace.into()),
            ..Default::default()
        },
    }
}

/// HTML with one `cd-decision` per JSON value, read through `src="#…"`.
fn page(decisions: &[serde_json::Value]) -> String {
    let mut html = String::from("<h1>Plan</h1>\n");
    for (i, d) in decisions.iter().enumerate() {
        html.push_str(&format!(
            "<script type=\"application/json\" id=\"d{i}\">{d}</script>\n\
             <cd-decision src=\"#d{i}\"></cd-decision>\n"
        ));
    }
    html
}

fn decision(decided: &str) -> serde_json::Value {
    json!({ "decided": decided, "because": format!("because {decided}") })
}

struct Fixture {
    db: Database,
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            db: setup_db_with_workspace(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn store(&self) -> DocumentStore<'_> {
        DocumentStore::new(&self.db, self.dir.path().to_path_buf())
    }

    fn create_as(&self, title: &str, html: &str, o: &WriteOrigin) -> String {
        self.store()
            .create(
                &NewDocument {
                    title: Some(title.into()),
                    html: html.into(),
                    ..Default::default()
                },
                o,
            )
            .unwrap()
            .document
            .id
    }

    fn create(&self, title: &str, decided: &[&str]) -> String {
        let html = page(&decided.iter().map(|d| decision(d)).collect::<Vec<_>>());
        self.create_as(title, &html, &origin("claude_code", "w1"))
    }

    fn current(&self, id: &str) -> u32 {
        self.store().get(id).unwrap().current_version
    }

    fn replace(&self, id: &str, html: &str) -> Vec<DocumentWarning> {
        self.store()
            .replace(
                id,
                self.current(id),
                html,
                Some("rewrite"),
                &origin("codex", "w1"),
            )
            .unwrap()
            .warnings
    }

    fn meta(&self, id: &str, update: DocumentMetaUpdate) {
        self.store().update_meta(id, &update).unwrap();
    }

    fn list(&self, filter: DecisionFilter) -> Vec<DocumentDecision> {
        self.store().decisions(&filter).unwrap()
    }

    fn all(&self) -> Vec<DocumentDecision> {
        self.list(DecisionFilter::default())
    }

    fn decided(&self, filter: DecisionFilter) -> Vec<String> {
        self.list(filter).into_iter().map(|d| d.decided).collect()
    }

    /// The raw index rows of `id`: (version, position, decided).
    fn rows(&self, id: &str) -> Vec<(u32, u32, String)> {
        let conn = self.db.documents_conn();
        let mut stmt = conn
            .prepare(
                "SELECT version, position, decided FROM document_decisions
                 WHERE document_id = ?1 ORDER BY position",
            )
            .unwrap();
        stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn indexed_version(&self, id: &str) -> Option<u32> {
        self.db
            .documents_conn()
            .query_row(
                "SELECT decisions_version FROM documents WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Put the database back as the previous release left it: no index
    /// rows, no `decisions_version`.
    fn forget_index(&self) {
        self.db
            .documents_conn()
            .execute_batch(
                "DELETE FROM document_decisions; UPDATE documents SET decisions_version = NULL;",
            )
            .unwrap();
    }
}

/// The index holds the current version's decisions after a create, an
/// edit, a replace and a restore, with all of a block's fields.
#[test]
fn the_index_follows_create_edit_replace_and_restore() {
    let f = Fixture::new();
    let id = f.create("Plan", &["Use SQLite", "Ship weekly"]);
    assert_eq!(
        f.rows(&id),
        vec![(1, 0, "Use SQLite".into()), (1, 1, "Ship weekly".into())]
    );

    f.store()
        .edit(
            &id,
            1,
            &[DocumentEdit {
                old_string: r#""decided":"Ship weekly""#.into(),
                new_string: r#""decided":"Ship daily""#.into(),
            }],
            Some("faster"),
            &origin("claude_code", "w1"),
        )
        .unwrap();
    assert_eq!(
        f.rows(&id),
        vec![(2, 0, "Use SQLite".into()), (2, 1, "Ship daily".into())]
    );

    f.replace(
        &id,
        &page(&[json!({
            "decided": "Use Postgres",
            "because": "we need replicas",
            "rejected": ["SQLite", "MySQL"],
            "revisit_if": "load drops",
            "supersedes": "an-old-doc",
        })]),
    );
    let d = &f.all()[0];
    assert_eq!(
        (
            d.version,
            d.decided.as_str(),
            d.because.as_str(),
            d.rejected.clone(),
            d.revisit_if.as_deref(),
            d.supersedes.as_deref(),
        ),
        (
            3,
            "Use Postgres",
            "we need replicas",
            vec!["SQLite".to_string(), "MySQL".to_string()],
            Some("load drops"),
            Some("an-old-doc"),
        )
    );

    f.store().restore(&id, 1, 3).unwrap();
    assert_eq!(
        f.rows(&id),
        vec![(4, 0, "Use SQLite".into()), (4, 1, "Ship weekly".into())]
    );
    assert_eq!(f.indexed_version(&id), Some(4));
}

/// Blocks that fail the decision schema are left out; the valid ones keep
/// their order.
#[test]
fn invalid_decision_blocks_are_not_indexed() {
    let f = Fixture::new();
    let html = page(&[
        json!({ "decided": "No reason given" }),
        decision("Kept"),
        json!({ "decided": "  ", "because": "blank decided" }),
        json!({ "decided": "Too many", "because": "x", "rejected": ["1", "2", "3", "4", "5", "6", "7"] }),
    ]) + "<cd-decision data=\"not json\"></cd-decision>";
    let id = f.create_as("Plan", &html, &origin("claude_code", "w1"));
    assert_eq!(f.rows(&id), vec![(1, 0, "Kept".into())]);
}

/// A content write that fails after the index was rewritten leaves the old
/// index: the rows are written in the version's transaction.
#[test]
fn a_failed_write_keeps_the_old_index() {
    let f = Fixture::new();
    let id = f.create("Plan", &["Old decision"]);
    // Fail the write's last statement, after the new rows were written.
    f.db.documents_conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_write BEFORE UPDATE OF current_version ON documents
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let err = f
        .store()
        .replace(
            &id,
            1,
            &page(&[decision("New decision")]),
            None,
            &origin("codex", "w1"),
        )
        .unwrap_err();
    assert!(err.to_string().contains("injected failure"), "{err}");
    assert_eq!(f.rows(&id), vec![(1, 0, "Old decision".into())]);
    assert_eq!(f.indexed_version(&id), Some(1));
    assert_eq!(f.current(&id), 1);
}

/// Documents written before the index (no rows, no `decisions_version`)
/// are indexed before the first read, and indexing again changes nothing.
#[test]
fn existing_documents_are_indexed_once_before_the_first_read() {
    let f = Fixture::new();
    let a = f.create("A", &["First", "Second"]);
    let b = f.create("B", &[]);
    f.forget_index();
    assert_eq!(f.indexed_version(&a), None);

    let mut listed = f.decided(DecisionFilter::default());
    listed.sort();
    assert_eq!(listed, vec!["First", "Second"]);
    assert_eq!(
        (f.indexed_version(&a), f.indexed_version(&b)),
        (Some(1), Some(1))
    );

    assert_eq!(
        f.store().index_pending_decisions().unwrap(),
        IndexOutcome::default()
    );
    assert_eq!(
        f.rows(&a),
        vec![(1, 0, "First".into()), (1, 1, "Second".into())]
    );
}

/// A document whose HTML file is gone, or does not match its record, is
/// indexed with no decisions for good; the read and the other documents
/// are unaffected.
#[test]
fn a_missing_or_corrupt_file_is_indexed_as_no_decisions() {
    let f = Fixture::new();
    let gone = f.create("Gone", &["Lost"]);
    let corrupt = f.create("Corrupt", &["Tampered"]);
    f.create("Kept", &["Still here"]);
    f.forget_index();
    std::fs::remove_file(f.store().blobs.path(&gone, 1).unwrap()).unwrap();
    let path = f.store().blobs.path(&corrupt, 1).unwrap();
    let tampered = std::fs::read_to_string(&path)
        .unwrap()
        .replace("Tampered", "Tempered");
    std::fs::write(&path, tampered).unwrap();

    let list = f
        .store()
        .list_decisions(&DecisionFilter::default())
        .unwrap();
    assert_eq!(
        list.decisions
            .iter()
            .map(|d| d.decided.as_str())
            .collect::<Vec<_>>(),
        vec!["Still here"]
    );
    assert!(list.warnings.is_empty(), "{:?}", list.warnings);
    assert_eq!(f.indexed_version(&gone), Some(1));
    assert_eq!(f.indexed_version(&corrupt), Some(1));
    assert_eq!(
        f.store().index_pending_decisions().unwrap(),
        IndexOutcome::default()
    );
}

/// A lazy index built from a version that is no longer current is dropped
/// under the lock, so it never overwrites a newer write's rows.
#[test]
fn a_stale_lazy_index_never_overwrites_a_newer_write() {
    let f = Fixture::new();
    let id = f.create("Plan", &["Version one"]);
    f.forget_index();
    // Read version 1 without the lock, as the lazy indexer does...
    let HtmlRead::Decisions(stale) = f.store().read_decisions(&id, 1) else {
        panic!("version 1 is readable");
    };
    // ...while a content write lands.
    f.replace(&id, &page(&[decision("Version two")]));
    assert!(!f.store().commit_decisions(&id, 1, &stale).unwrap());
    assert_eq!(f.rows(&id), vec![(2, 0, "Version two".into())]);
    // Already indexed at the current version: nothing to redo.
    assert!(!f.store().commit_decisions(&id, 2, &stale).unwrap());
}

/// Newest version first; within a document, in document order.
#[test]
fn decisions_list_newest_first() {
    let f = Fixture::new();
    let older = f.create("Older", &["O1", "O2"]);
    f.create("Newer", &["N1"]);
    assert_eq!(f.decided(DecisionFilter::default()), vec!["N1", "O1", "O2"]);
    // A new version makes the older document's decisions the newest.
    f.replace(&older, &page(&[decision("O3"), decision("O4")]));
    assert_eq!(f.decided(DecisionFilter::default()), vec!["O3", "O4", "N1"]);
}

#[test]
fn the_status_filter_uses_the_documents_status() {
    let f = Fixture::new();
    let review = f.create("Review", &["In review"]);
    f.create("Draft", &["Drafted"]);
    f.meta(
        &review,
        DocumentMetaUpdate {
            status: Some(DocumentStatus::InReview),
            ..Default::default()
        },
    );
    let only = |status| {
        f.decided(DecisionFilter {
            status: Some(status),
            ..Default::default()
        })
    };
    assert_eq!(only(DocumentStatus::InReview), vec!["In review"]);
    assert_eq!(only(DocumentStatus::Draft), vec!["Drafted"]);
    assert!(only(DocumentStatus::Accepted).is_empty());
    assert_eq!(f.all()[0].status, DocumentStatus::Draft);
}

#[test]
fn the_repository_filter_keeps_documents_written_there() {
    let f = Fixture::new();
    f.db.insert_repository(&make_repo("r2", "/tmp/repo2", "repo2"))
        .unwrap();
    f.db.insert_workspace(&make_workspace("w2", "r2", "elsewhere"))
        .unwrap();
    f.create("Here", &["In r1"]);
    f.create_as("There", &page(&[decision("In r2")]), &origin("codex", "w2"));
    let only = |repo: &str| {
        f.decided(DecisionFilter {
            repository_id: Some(repo.into()),
            ..Default::default()
        })
    };
    assert_eq!(only("r1"), vec!["In r1"]);
    assert_eq!(only("r2"), vec!["In r2"]);
    assert_eq!(
        f.decided(DecisionFilter {
            scope: SearchScope::Repository("r2".into()),
            ..Default::default()
        }),
        vec!["In r2"]
    );
}

/// Every word must appear in decided, because, rejected or revisit_if,
/// ASCII case aside; `%` and `_` are matched literally.
#[test]
fn the_query_matches_every_word_in_the_decision_text() {
    let f = Fixture::new();
    f.create_as(
        "Plan",
        &page(&[
            json!({ "decided": "Use SQLite", "because": "it is embedded" }),
            json!({ "decided": "Cache", "because": "speed", "rejected": ["Redis cluster"] }),
            json!({ "decided": "Retry", "because": "flaky", "revisit_if": "errors pass 5%" }),
            json!({ "decided": "Name", "because": "a_b" }),
        ]),
        &origin("claude_code", "w1"),
    );
    let q = |query: &str| {
        let mut out = f.decided(DecisionFilter {
            query: Some(query.into()),
            ..Default::default()
        });
        out.sort();
        out
    };
    assert_eq!(q("sqlite"), vec!["Use SQLite"]);
    assert_eq!(q("EMBEDDED"), vec!["Use SQLite"]);
    assert_eq!(q("redis"), vec!["Cache"]);
    assert_eq!(q("errors 5%"), vec!["Retry"]);
    assert_eq!(q("sqlite redis"), Vec::<String>::new());
    assert_eq!(q("%"), vec!["Retry"]);
    assert_eq!(q("_"), vec!["Name"]);
    // `rejected` matches on its texts, not its JSON punctuation.
    assert_eq!(q("["), Vec::<String>::new());
    assert_eq!(q("\""), Vec::<String>::new());
    assert_eq!(q("cluster"), vec!["Cache"]);
    assert_eq!(q("   ").len(), 4);
}

#[test]
fn archived_documents_are_left_out_unless_asked_for() {
    let f = Fixture::new();
    let archived = f.create("Archived", &["Old news"]);
    f.create("Live", &["Current"]);
    f.store().set_archived(&archived, true).unwrap();
    assert_eq!(f.decided(DecisionFilter::default()), vec!["Current"]);
    assert_eq!(
        f.decided(DecisionFilter {
            archived: Some(true),
            ..Default::default()
        }),
        vec!["Old news"]
    );
}

/// Written by: the author override, else the harness of version 1 (not of
/// the current version). The date is the current version's.
#[test]
fn written_by_is_the_author_else_the_first_harness() {
    let f = Fixture::new();
    let id = f.create("Plan", &["One"]);
    f.replace(&id, &page(&[decision("Two")]));
    let d = &f.all()[0];
    assert_eq!(d.written_by.as_deref(), Some("claude_code"));
    let v2 = f.store().get_version(&id, Some(2)).unwrap().version;
    assert_eq!(d.written_at, v2.created_at);

    f.meta(
        &id,
        DocumentMetaUpdate {
            author: Some("Sam".into()),
            ..Default::default()
        },
    );
    assert_eq!(f.all()[0].written_by.as_deref(), Some("Sam"));
}

/// After the user accepts a document that supersedes another, the older
/// document's decisions show it as superseded, by the newer one.
#[test]
fn an_accept_marks_the_older_decisions_superseded() {
    let f = Fixture::new();
    let old = f.create("Old plan", &["Use MySQL"]);
    let new = f.create_as(
        "New plan",
        &page(&[json!({ "decided": "Use Postgres", "because": "x", "supersedes": old })]),
        &origin("claude_code", "w1"),
    );
    f.meta(
        &new,
        DocumentMetaUpdate {
            supersedes: Some(old.clone()),
            ..Default::default()
        },
    );
    assert!(f.all().iter().all(|d| d.superseded_by.is_none()));

    f.store().accept(&new, 1).unwrap();
    let rows = f.all();
    let older = rows.iter().find(|d| d.document.id == old).unwrap();
    assert_eq!(older.status, DocumentStatus::Superseded);
    assert_eq!(
        older.superseded_by,
        Some(DocumentRef {
            id: new.clone(),
            title: "New plan".into(),
        })
    );
    let newer = rows.iter().find(|d| d.document.id == new).unwrap();
    assert_eq!(
        (newer.status, newer.document.title.as_str()),
        (DocumentStatus::Accepted, "New plan")
    );
}

/// A decision block whose `supersedes` the document's metadata does not
/// match is a warning that points at `doc_update_meta`; once they match it
/// goes away, and once the document was accepted it says the metadata can
/// no longer change.
#[test]
fn a_supersedes_mismatch_is_a_warning() {
    let f = Fixture::new();
    let old = f.create("Old", &[]);
    let block = |target: &str| {
        page(&[json!({ "decided": "Replace it", "because": "x", "supersedes": target })])
    };
    let mismatches = |w: &[DocumentWarning]| -> Vec<String> {
        w.iter()
            .filter(|w| w.code == WarningCode::SupersedesMismatch)
            .map(|w| w.message.clone())
            .collect()
    };

    let created = f
        .store()
        .create(
            &NewDocument {
                title: Some("New".into()),
                html: block(&old),
                ..Default::default()
            },
            &origin("claude_code", "w1"),
        )
        .unwrap();
    let new = created.document.id.clone();
    let m = mismatches(&created.warnings);
    assert_eq!(m.len(), 1, "{m:?}");
    assert!(
        m[0].contains("is not set") && m[0].contains("doc_update_meta"),
        "{}",
        m[0]
    );

    f.meta(
        &new,
        DocumentMetaUpdate {
            supersedes: Some(old.clone()),
            ..Default::default()
        },
    );
    assert!(mismatches(&f.replace(&new, &block(&old))).is_empty());
    // Another existing document: the warning suggests setting it.
    let other = f.create("Other", &[]);
    let m = mismatches(&f.replace(&new, &block(&other)));
    assert!(m[0].contains(&format!("is \"{old}\"")), "{}", m[0]);
    assert!(m[0].contains("doc_update_meta"), "{}", m[0]);
    // An id the metadata would refuse (no such document, or this document
    // itself) is never suggested: the warning only says they disagree.
    for target in ["someone-else", new.as_str()] {
        let m = mismatches(&f.replace(&new, &block(target)));
        assert!(m[0].contains("disagree"), "{}", m[0]);
        assert!(!m[0].contains("doc_update_meta"), "{}", m[0]);
    }
    // A block with no supersedes never warns.
    assert!(mismatches(&f.replace(&new, &page(&[decision("Plain")]))).is_empty());

    f.replace(&new, &block(&old));
    f.store().accept(&new, f.current(&new)).unwrap();
    let m = mismatches(&f.replace(&new, &block("someone-else")));
    assert!(m[0].contains("can no longer change"), "{}", m[0]);
    assert!(!m[0].contains("doc_update_meta"), "{}", m[0]);
}

/// The agent and CLI reply: one result per decision, with the document's
/// URL and the scope that was searched.
#[test]
fn results_json_carries_the_rows_and_urls() {
    let f = Fixture::new();
    let id = f.create("Plan", &["Use SQLite"]);
    let v = results_json(
        DecisionList {
            decisions: f.all(),
            warnings: Vec::new(),
        },
        "repo",
    );
    assert_eq!(v["count"], 1);
    assert_eq!(v["kind"], "decisions");
    assert_eq!(v["scope"], "repo");
    let r = &v["results"][0];
    assert_eq!(r["decided"], "Use SQLite");
    assert_eq!(r["document"]["id"], id.as_str());
    assert_eq!(r["status"], "draft");
    assert_eq!(r["url"], format!("claudette-doc://{id}/v1"));
}

#[test]
fn the_tags_filter_keeps_documents_with_every_tag() {
    let f = Fixture::new();
    let tagged = f.create("Tagged", &["With tags"]);
    f.create("Plain", &["Without tags"]);
    f.meta(
        &tagged,
        DocumentMetaUpdate {
            tags: Some(vec!["infra".into(), "db".into()]),
            ..Default::default()
        },
    );
    let only = |tags: &[&str]| {
        f.decided(DecisionFilter {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..Default::default()
        })
    };
    assert_eq!(only(&["INFRA"]), vec!["With tags"]);
    assert_eq!(only(&["infra", "db"]), vec!["With tags"]);
    assert!(only(&["infra", "web"]).is_empty());
}

impl Fixture {
    /// What an older build does on a content write: add version `n` (row,
    /// and the file unless `file` is false) and make it current, without
    /// touching the decisions index.
    fn older_build_writes(&self, id: &str, n: u32, html: &str, file: bool) {
        let conn = self.db.documents_conn();
        conn.execute(
            "INSERT INTO document_versions (id, document_id, number, source, byte_size, sha256,
                 created_at)
             VALUES (?1, ?2, ?3, 'mcp', ?4, ?5, ?6)",
            rusqlite::params![
                format!("{id}-v{n}"),
                id,
                n,
                html.len() as i64,
                crate::documents::blob::sha256_hex(html.as_bytes()),
                crate::documents::rows::now(),
            ],
        )
        .unwrap();
        let path = self.store().blobs.path(id, n).unwrap();
        if file {
            std::fs::write(&path, html).unwrap();
        } else {
            // A directory where the file should be: reading it fails, but
            // not with NotFound, so it reads as a failure that may pass.
            std::fs::create_dir_all(&path).unwrap();
        }
        conn.execute(
            "UPDATE documents SET current_version = ?2 WHERE id = ?1",
            rusqlite::params![id, n],
        )
        .unwrap();
    }
}

/// A version an older build wrote (index still at the previous version)
/// is indexed before the next read: pending means "not indexed at the
/// current version", not only "never indexed".
#[test]
fn a_version_written_by_an_older_build_is_indexed_before_the_next_read() {
    let f = Fixture::new();
    let id = f.create("Plan", &["One"]);
    assert_eq!(f.indexed_version(&id), Some(1));
    f.older_build_writes(&id, 2, &page(&[decision("Two")]), true);
    assert_eq!(f.decided(DecisionFilter::default()), vec!["Two"]);
    assert_eq!(f.indexed_version(&id), Some(2));
}

/// A read failure that may pass leaves the document pending: its stale
/// rows are not shown, the reply says the list may be incomplete, and the
/// next read retries and indexes it.
#[test]
fn a_transient_read_failure_is_retried_and_stale_rows_are_never_shown() {
    let f = Fixture::new();
    let id = f.create("Plan", &["One"]);
    let html = page(&[decision("Two")]);
    f.older_build_writes(&id, 2, &html, false);

    let list = f
        .store()
        .list_decisions(&DecisionFilter::default())
        .unwrap();
    assert!(list.decisions.is_empty(), "{:?}", list.decisions);
    assert_eq!(list.warnings.len(), 1);
    assert_eq!(f.indexed_version(&id), Some(1));
    let json = results_json(list, "all");
    assert_eq!(json["warnings"][0]["code"], "decisions_incomplete");

    let path = f.store().blobs.path(&id, 2).unwrap();
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, &html).unwrap();
    let list = f
        .store()
        .list_decisions(&DecisionFilter::default())
        .unwrap();
    assert!(list.warnings.is_empty());
    assert_eq!(
        list.decisions
            .iter()
            .map(|d| d.decided.as_str())
            .collect::<Vec<_>>(),
        vec!["Two"]
    );
}
