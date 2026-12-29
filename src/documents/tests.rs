//! Store-level tests: one per invariant in #1088's acceptance list.

use std::sync::{Arc, Barrier};

use tempfile::TempDir;

use super::error::DocumentError;
use super::store::{DocumentStore, insert_version_row};
use crate::db::Database;
use crate::db::test_support::setup_db_with_workspace;
use crate::model::{
    DiffKind, DocumentAuthor, DocumentEdit, DocumentMetaUpdate, DocumentSearch, DocumentSource,
    NewDocument, SearchScope, WarningCode, WriteOrigin, WriteSource,
};

fn agent() -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Mcp,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: Some("w1".into()),
            repository_id: None,
            chat_session_id: None,
            chat_message_id: Some("m1".into()),
        },
    }
}

fn new_doc(title: &str, html: &str) -> NewDocument {
    NewDocument {
        title: Some(title.into()),
        html: html.into(),
        ..Default::default()
    }
}

fn edit(old: &str, new: &str) -> DocumentEdit {
    DocumentEdit {
        old_string: old.into(),
        new_string: new.into(),
    }
}

/// Files under the document's folder, sorted.
fn files(dir: &TempDir, id: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.path().join(id))
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn numbers(store: &DocumentStore<'_>, id: &str) -> Vec<u32> {
    let mut n: Vec<u32> = store
        .list_versions(id)
        .unwrap()
        .iter()
        .map(|v| v.number)
        .collect();
    n.sort();
    n
}

#[test]
fn create_records_version_one_with_provenance() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let r = store
        .create(
            &NewDocument {
                title: None,
                html: "<title>From the head</title><p>Hello world</p>".into(),
                description: Some("d".into()),
                tags: vec!["CI".into(), "ci".into()],
                change_summary: Some("first".into()),
            },
            &agent(),
        )
        .unwrap();
    assert_eq!(r.document.title, "From the head");
    assert_eq!(r.document.tags, vec!["CI"]);
    assert_eq!(r.version.number, 1);
    assert_eq!(r.version.source, DocumentSource::Mcp);
    assert_eq!(r.url, format!("claudette-doc://{}/v1", r.document.id));
    let a = &r.version.author;
    assert_eq!(a.harness.as_deref(), Some("claude_code"));
    assert_eq!(a.workspace_name.as_deref(), Some("fix-bug"));
    assert_eq!(a.repository_id.as_deref(), Some("r1"));
    assert_eq!(a.repository_name.as_deref(), Some("repo1"));
    assert_eq!(a.chat_message_id.as_deref(), Some("m1"));
    assert_eq!(r.document.provenance, *a);
    assert_eq!(r.diff_from_previous, None);
    assert_eq!(r.version.word_count, 2);

    let got = store.get_version(&r.document.id, None).unwrap();
    assert_eq!(got.html, "<title>From the head</title><p>Hello world</p>");
    assert_eq!(got.text, "Hello world");
    assert_eq!(files(&dir, &r.document.id), vec!["1.html"]);

    let err = store
        .create(&new_doc("", "<p>no title anywhere</p>"), &agent())
        .unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "title", .. }));
}

#[test]
fn versions_cannot_be_updated_or_deleted() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    let update = db
        .conn()
        .execute("UPDATE document_versions SET change_summary = 'x'", []);
    assert!(update.unwrap_err().to_string().contains("immutable"));
    let delete = db.conn().execute("DELETE FROM document_versions", []);
    assert!(delete.unwrap_err().to_string().contains("immutable"));
    assert_eq!(numbers(&store, &id), vec![1]);
}

#[test]
fn restore_adds_a_user_authored_version() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>one</p>"), &agent())
        .unwrap()
        .document
        .id;
    store
        .replace(&id, 1, "<p>two</p>", Some("rewrite"), &agent())
        .unwrap();

    let r = store.restore(&id, 1, 2).unwrap();
    assert_eq!(r.version.number, 3);
    assert_eq!(r.version.source, DocumentSource::Restore);
    assert_eq!(r.version.restored_from, Some(1));
    assert_eq!(r.version.author, Default::default(), "authored by the user");
    assert_eq!(store.get_version(&id, None).unwrap().html, "<p>one</p>");
    assert_eq!(store.get_version(&id, Some(2)).unwrap().html, "<p>two</p>");

    let err = store.restore(&id, 3, 3).unwrap_err();
    assert!(matches!(
        err,
        DocumentError::Invalid {
            field: "number",
            ..
        }
    ));
    let err = store.restore(&id, 9, 3).unwrap_err();
    assert!(matches!(
        err,
        DocumentError::VersionNotFound { number: 9, .. }
    ));
    assert_eq!(numbers(&store, &id), vec![1, 2, 3]);
}

#[test]
fn documents_outlive_their_session_workspace_and_repository() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let mut origin = agent();
    origin.author.workspace_id = None;
    origin.author.chat_session_id = Some(session.clone());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &origin)
        .unwrap()
        .document
        .id;
    store.replace(&id, 1, "<p>b</p>", None, &origin).unwrap();

    db.conn()
        .execute("DELETE FROM chat_sessions WHERE id = ?1", [&session])
        .unwrap();
    db.delete_workspace("w1").unwrap();
    db.delete_repository("r1").unwrap();

    let doc = store.get(&id).unwrap();
    assert_eq!(doc.provenance.workspace_name.as_deref(), Some("fix-bug"));
    assert_eq!(doc.provenance.repository_name.as_deref(), Some("repo1"));
    assert_eq!(doc.provenance.chat_session_id.as_deref(), Some(&*session));
    let versions = store.list_versions(&id).unwrap();
    assert_eq!(versions.len(), 2);
    for v in &versions {
        assert_eq!(v.author.workspace_name.as_deref(), Some("fix-bug"));
        assert_eq!(v.author.repository_name.as_deref(), Some("repo1"));
    }
    assert_eq!(store.get_version(&id, Some(1)).unwrap().html, "<p>a</p>");
    // Writing after the workspace is gone keeps the ids with no names.
    let r = store.replace(&id, 2, "<p>c</p>", None, &origin).unwrap();
    assert_eq!(r.version.author.chat_session_id.as_deref(), Some(&*session));
    assert_eq!(r.version.author.workspace_name, None);
}

#[test]
fn failed_edits_save_nothing() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p><p>a</p><p>b</p>"), &agent())
        .unwrap()
        .document
        .id;

    let zero = store
        .edit(
            &id,
            1,
            &[edit("<p>b</p>", "<p>B</p>"), edit("nope", "x")],
            None,
            &agent(),
        )
        .unwrap_err();
    assert!(matches!(
        zero,
        DocumentError::EditFailed {
            index: 1,
            matches: 0
        }
    ));
    let twice = store
        .edit(&id, 1, &[edit("<p>a</p>", "x")], None, &agent())
        .unwrap_err();
    assert!(matches!(
        twice,
        DocumentError::EditFailed {
            index: 0,
            matches: 2
        }
    ));
    let body = serde_json::to_value(&twice).unwrap();
    assert_eq!(body["error"], "edit_failed");
    assert_eq!(body["index"], 0);
    assert_eq!(body["matches"], 2);

    assert_eq!(numbers(&store, &id), vec![1]);
    assert_eq!(
        files(&dir, &id),
        vec!["1.html"],
        "no staged or placed file left"
    );
    assert_eq!(
        store.get_version(&id, None).unwrap().html,
        "<p>a</p><p>a</p><p>b</p>"
    );

    // The second edit sees the first.
    let ok = store
        .edit(
            &id,
            1,
            &[edit("<p>b</p>", "<p>c</p>"), edit("<p>c</p>", "<p>d</p>")],
            Some("chain"),
            &agent(),
        )
        .unwrap();
    assert_eq!(ok.version.number, 2);
    assert_eq!(
        store.get_version(&id, None).unwrap().html,
        "<p>a</p><p>a</p><p>d</p>"
    );
}

#[test]
fn size_limit_applies_to_the_edited_result() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let max = super::rules::MAX_HTML_BYTES;
    let big = format!("<p>{}</p>", "x".repeat(max - 7));
    assert_eq!(big.len(), max);
    let id = store
        .create(&new_doc("T", &big), &agent())
        .unwrap()
        .document
        .id;
    let err = store
        .edit(&id, 1, &[edit("<p>", "<p>y")], None, &agent())
        .unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "html", .. }));
    let err = store
        .create(&new_doc("T", &format!("{big}!")), &agent())
        .unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "html", .. }));
    assert_eq!(numbers(&store, &id), vec![1]);
    assert_eq!(files(&dir, &id), vec!["1.html"]);
}

#[test]
fn stale_base_conflicts_whether_older_or_newer() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>1</p>\n<p>keep</p>"), &agent())
        .unwrap()
        .document
        .id;
    store
        .replace(
            &id,
            1,
            "<p>2</p>\n<p>keep</p>\n<p>more</p>",
            Some("two"),
            &agent(),
        )
        .unwrap();
    let mut cli = agent();
    cli.source = WriteSource::Cli;
    cli.author.harness = Some("CLI".into());
    store
        .edit(&id, 2, &[edit("<p>2</p>", "<p>3</p>")], Some("three"), &cli)
        .unwrap();

    let older = store
        .replace(&id, 1, "<p>mine</p>", None, &agent())
        .unwrap_err();
    let DocumentError::Conflict(c) = &older else {
        panic!("expected conflict, got {older:?}");
    };
    assert_eq!((c.base_version, c.current_version), (1, 3));
    let since: Vec<_> = c
        .changes_since
        .iter()
        .map(|v| {
            (
                v.number,
                v.change_summary.as_deref(),
                v.author.harness.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        since,
        vec![
            (2, Some("two"), Some("claude_code")),
            (3, Some("three"), Some("CLI"))
        ]
    );
    assert_eq!(c.diff_summary.as_deref(), Some("+2 \u{2212}1"));

    let json = serde_json::to_value(&older).unwrap();
    assert_eq!(json["error"], "version_conflict");
    assert_eq!(json["base_version"], 1);
    assert_eq!(json["current_version"], 3);
    assert_eq!(json["changes_since"][1]["source"], "cli");
    assert_eq!(json["diff"]["added"], 2);
    assert!(json["hint"].as_str().unwrap().contains("base_version 3"));

    let newer = store
        .edit(&id, 5, &[edit("<p>3</p>", "x")], None, &agent())
        .unwrap_err();
    let DocumentError::Conflict(c) = &newer else {
        panic!("expected conflict, got {newer:?}");
    };
    assert_eq!((c.base_version, c.current_version), (5, 3));
    assert!(c.changes_since.is_empty());
    assert_eq!(c.diff, None);

    assert_eq!(numbers(&store, &id), vec![1, 2, 3]);
    assert_eq!(files(&dir, &id), vec!["1.html", "2.html", "3.html"]);
}

#[test]
fn two_connections_writing_the_same_base_exactly_one_wins() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let blobs = dir.path().join("documents");
    let id = {
        let db = Database::open(&db_path).unwrap();
        DocumentStore::new(&db, blobs.clone())
            .create(&new_doc("T", "<p>base</p>"), &agent())
            .unwrap()
            .document
            .id
    };

    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = ["<p>writer A</p>", "<p>writer B</p>"]
        .into_iter()
        .map(|html| {
            let (barrier, db_path, blobs, id) =
                (barrier.clone(), db_path.clone(), blobs.clone(), id.clone());
            std::thread::spawn(move || {
                // A separate connection per writer, as each command opens one.
                let db = Database::open(&db_path).unwrap();
                let store = DocumentStore::new(&db, blobs);
                barrier.wait();
                (html, store.replace(&id, 1, html, None, &agent()))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    let winners: Vec<_> = results.iter().filter(|(_, r)| r.is_ok()).collect();
    assert_eq!(winners.len(), 1, "exactly one write succeeds: {results:?}");
    let loser = results.iter().find(|(_, r)| r.is_err()).unwrap();
    assert!(
        matches!(&loser.1, Err(DocumentError::Conflict(c)) if c.current_version == 2),
        "the other gets a conflict: {:?}",
        loser.1
    );

    let db = Database::open(&db_path).unwrap();
    let store = DocumentStore::new(&db, blobs);
    assert_eq!(numbers(&store, &id), vec![1, 2], "no gap, no duplicate");
    assert_eq!(
        store.get_version(&id, Some(2)).unwrap().html,
        winners[0].0,
        "version 2 serves the winner's HTML"
    );
}

#[test]
fn duplicate_version_number_is_rejected_by_the_index() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let r = store.create(&new_doc("T", "<p>a</p>"), &agent()).unwrap();
    let mut dup = r.version.clone();
    dup.id = uuid::Uuid::new_v4().to_string();
    let err = insert_version_row(db.conn(), &dup, "sha", "").unwrap_err();
    assert!(matches!(err, DocumentError::Conflict(_)), "got {err:?}");
    assert_eq!(numbers(&store, &r.document.id), vec![1]);
}

#[test]
fn insert_or_replace_cannot_overwrite_a_version() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let r = store.create(&new_doc("T", "<p>a</p>"), &agent()).unwrap();
    let v = &r.version;
    let replace = |id: &str, number: u32| {
        db.conn().execute(
            "INSERT OR REPLACE INTO document_versions (id, document_id, number, source,
                 byte_size, sha256, created_at)
             VALUES (?1, ?2, ?3, 'mcp', 1, 'x', 'now')",
            rusqlite::params![id, v.document_id, number],
        )
    };
    let same_id = replace(&v.id, 9).unwrap_err().to_string();
    assert!(same_id.contains("already exists"), "{same_id}");
    let same_number = replace("other-id", 1).unwrap_err().to_string();
    assert!(same_number.contains("already exists"), "{same_number}");
    let kept = store.list_versions(&v.document_id).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].id, v.id);
    assert_eq!(kept[0].byte_size, v.byte_size);
}

#[test]
fn replace_and_restore_work_when_the_current_file_is_missing() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    store.replace(&id, 1, "<p>b</p>", None, &agent()).unwrap();
    std::fs::remove_file(dir.path().join(&id).join("2.html")).unwrap();

    // Edit needs the base bytes, so it reports the damage.
    let err = store
        .edit(&id, 2, &[edit("b", "c")], None, &agent())
        .unwrap_err();
    assert_eq!(err.code(), "internal");
    // Restore and replace do not, so the document is not stuck.
    let r = store.restore(&id, 1, 2).unwrap();
    assert_eq!(r.version.number, 3);
    assert_eq!(r.diff_from_previous, None, "no base file, no summary");
    let r = store.replace(&id, 3, "<p>d</p>", None, &agent()).unwrap();
    assert_eq!(r.version.number, 4);
    assert_eq!(store.get_version(&id, None).unwrap().html, "<p>d</p>");
    // A conflict against the damaged version still reports what moved.
    let err = store
        .replace(&id, 2, "<p>e</p>", None, &agent())
        .unwrap_err();
    assert_eq!(err.code(), "version_conflict");
}

#[test]
fn an_over_long_html_title_says_so() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html = format!("<title>{}</title><p>x</p>", "t".repeat(201));
    let err = store
        .create(
            &NewDocument {
                title: None,
                ..new_doc("", &html)
            },
            &agent(),
        )
        .unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "title", .. }));
    assert!(err.to_string().contains("limit is 200"), "{err}");
}

#[test]
fn too_many_edits_in_one_call_are_refused() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    let edits = vec![edit("a", "a"); super::rules::MAX_EDITS + 1];
    let err = store.edit(&id, 1, &edits, None, &agent()).unwrap_err();
    assert!(matches!(err, DocumentError::Invalid { field: "edits", .. }));
    assert_eq!(numbers(&store, &id), vec![1]);
}

#[test]
fn a_file_without_a_row_is_never_served() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    // What a crash between rename and commit leaves behind.
    std::fs::write(dir.path().join(&id).join("2.html"), "<p>half</p>").unwrap();
    std::fs::write(dir.path().join(&id).join(".staging-x.tmp"), "junk").unwrap();
    let ghost = dir.path().join(uuid::Uuid::new_v4().to_string());
    let foreign = dir.path().join("not-a-document");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::create_dir_all(&ghost).unwrap();
    std::fs::write(ghost.join("1.html"), "<p>ghost</p>").unwrap();

    assert!(matches!(
        store.get_version(&id, Some(2)),
        Err(DocumentError::VersionNotFound { number: 2, .. })
    ));
    assert_eq!(store.get(&id).unwrap().current_version, 1);
    assert_eq!(numbers(&store, &id), vec![1]);

    // The next write of that number replaces the orphan.
    store
        .replace(&id, 1, "<p>real</p>", None, &agent())
        .unwrap();
    assert_eq!(store.get_version(&id, Some(2)).unwrap().html, "<p>real</p>");

    // The sweep removes what is left and keeps every committed version.
    std::fs::write(dir.path().join(&id).join("7.html"), "<p>orphan</p>").unwrap();
    assert_eq!(store.sweep_orphans().unwrap(), 3);
    assert_eq!(files(&dir, &id), vec!["1.html", "2.html"]);
    assert!(!ghost.exists());
    assert!(foreign.exists(), "non-UUID folders are left alone");
}

#[test]
fn failure_after_the_rename_removes_the_file() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    // Fail the step after the file is renamed into place.
    db.execute_batch(
        "CREATE TEMP TRIGGER fail_doc_update BEFORE UPDATE OF current_version ON documents
         BEGIN SELECT RAISE(ABORT, 'injected'); END;",
    )
    .unwrap();
    let err = store
        .replace(&id, 1, "<p>b</p>", None, &agent())
        .unwrap_err();
    assert!(err.to_string().contains("injected"), "{err}");
    assert_eq!(files(&dir, &id), vec!["1.html"]);
    assert_eq!(numbers(&store, &id), vec![1]);
}

#[test]
fn a_tampered_file_is_reported_not_served() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    std::fs::write(dir.path().join(&id).join("1.html"), "<p>b</p>").unwrap();
    let err = store.get_version(&id, None).unwrap_err();
    assert_eq!(err.code(), "internal");
}

#[test]
fn search_matches_visible_text_only() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html = r#"<html><head><title>Report</title><style>.zebracolumn{}</style></head>
        <body class="giraffeclass"><p>The café saw a flakeword failure.</p>
        <script>const hippovariable = 1;</script></body></html>"#;
    let id = store
        .create(&new_doc("Nightly report", html), &agent())
        .unwrap()
        .document
        .id;
    let search = |q: &str| {
        store
            .search(&DocumentSearch {
                query: Some(q.into()),
                ..Default::default()
            })
            .unwrap()
    };

    let hits = search("flakeword");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].document.id, id);
    let snippet = hits[0].snippet.as_ref().unwrap();
    let utf16: Vec<u16> = snippet.text.encode_utf16().collect();
    let r = snippet.ranges[0];
    assert_eq!(
        String::from_utf16(&utf16[r.start as usize..r.end as usize]).unwrap(),
        "flakeword",
        "range is in UTF-16 units after the accented é"
    );
    assert!(!snippet.text.contains('<'));

    for markup_only in ["giraffeclass", "zebracolumn", "hippovariable", "script"] {
        assert!(
            search(markup_only).is_empty(),
            "{markup_only} must not match"
        );
    }
    assert_eq!(search("flakew").len(), 1, "last term matches as a prefix");
    assert_eq!(search("cafe flakeword").len(), 1, "diacritics are folded");
    assert_eq!(search("nightly").len(), 1, "title is searched");
    assert!(
        search("flakeword nosuchword").is_empty(),
        "every term must match"
    );

    // Edits re-index: the old word stops matching, the new one starts.
    store
        .edit(&id, 1, &[edit("flakeword", "timeoutword")], None, &agent())
        .unwrap();
    assert!(search("flakeword").is_empty());
    assert_eq!(search("timeoutword").len(), 1);
    store
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                title: Some("Weekly digest".into()),
                tags: Some(vec!["ci".into()]),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(search("digest").len(), 1);
    assert!(search("nightly").is_empty());
    assert_eq!(
        store.get(&id).unwrap().current_version,
        2,
        "meta adds no version"
    );
}

#[test]
fn search_filters_and_count() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let mut in_session = agent();
    in_session.author.chat_session_id = Some(session.clone());
    let mut elsewhere = agent();
    elsewhere.author.workspace_id = None;
    elsewhere.author.harness = Some("codex".into());

    let a = store
        .create(
            &NewDocument {
                tags: vec!["ci".into()],
                ..new_doc("Alpha", "<p>shared word</p>")
            },
            &in_session,
        )
        .unwrap()
        .document
        .id;
    let b = store
        .create(&new_doc("Beta", "<p>shared word</p>"), &elsewhere)
        .unwrap()
        .document
        .id;
    let c = store
        .create(&new_doc("Gamma", "<p>shared word</p>"), &elsewhere)
        .unwrap()
        .document
        .id;
    store.set_archived(&c, true).unwrap();
    store.set_pinned(&b, true).unwrap();

    let ids = |q: DocumentSearch| -> Vec<String> {
        let mut v: Vec<String> = store
            .search(&q)
            .unwrap()
            .into_iter()
            .map(|h| h.document.id)
            .collect();
        v.sort();
        v
    };
    let sorted = |mut v: Vec<String>| {
        v.sort();
        v
    };
    let base = DocumentSearch {
        query: Some("shared".into()),
        ..Default::default()
    };
    assert_eq!(ids(base.clone()), sorted(vec![a.clone(), b.clone()]));
    assert_eq!(store.count(&base).unwrap(), 2);
    assert_eq!(
        ids(DocumentSearch {
            archived: Some(true),
            ..base.clone()
        }),
        vec![c.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            tags: vec!["CI".into()],
            ..base.clone()
        }),
        vec![a.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            scope: SearchScope::Session(session),
            ..Default::default()
        }),
        vec![a.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            scope: SearchScope::Repository("r1".into()),
            ..Default::default()
        }),
        vec![a.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            harness: Some("codex".into()),
            ..Default::default()
        }),
        vec![b.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            pinned: Some(true),
            ..Default::default()
        }),
        vec![b.clone()]
    );
    assert_eq!(
        ids(DocumentSearch {
            updated_after: Some("2000-01-01T00:00:00Z".into()),
            updated_before: Some("2999-01-01T00:00:00+02:00".into()),
            ..Default::default()
        }),
        sorted(vec![a.clone(), b.clone()])
    );
    assert!(
        ids(DocumentSearch {
            updated_after: Some("2999-01-01T00:00:00Z".into()),
            ..Default::default()
        })
        .is_empty()
    );
    assert!(matches!(
        store.search(&DocumentSearch {
            updated_after: Some("yesterday".into()),
            ..Default::default()
        }),
        Err(DocumentError::Invalid { .. })
    ));
    // No query: most recently updated first, no snippet.
    let listed = store.search(&DocumentSearch::default()).unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().all(|h| h.snippet.is_none()));
    assert_eq!(store.count(&DocumentSearch::default()).unwrap(), 2);
}

#[test]
fn writes_carry_warnings_from_the_allowlist() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let r = store
        .create(
            &new_doc(
                "T",
                r#"<script src="https://evil.example/x.js"></script>
                   <script src="https://cdn.jsdelivr.net/npm/chart.js"></script>"#,
            ),
            &agent(),
        )
        .unwrap();
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(r.warnings[0].code, WarningCode::BlockedScriptHost);
    assert_eq!(r.warnings[0].host.as_deref(), Some("evil.example"));
    assert_eq!(r.version.hosts, vec!["cdn.jsdelivr.net", "evil.example"]);
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["warnings"][0]["code"], "blocked_script_host");

    // The allowlist in settings applies at save time and is kept on the row.
    super::settings::set_cdn_allowlist(&db, &["evil.example".into()]).unwrap();
    let r2 = store
        .replace(
            &r.document.id,
            1,
            r#"<script src="https://evil.example/x.js"></script>"#,
            None,
            &agent(),
        )
        .unwrap();
    assert!(r2.warnings.is_empty());
    let versions = store.list_versions(&r.document.id).unwrap();
    assert_eq!(versions[1].warnings.len(), 1, "v1 keeps its saved warnings");

    let meta = store.set_pinned(&r.document.id, true).unwrap();
    assert!(serde_json::to_value(&meta).unwrap()["warnings"].is_array());
}

#[test]
fn diffs_between_versions() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>one</p>\n<script>a()</script>"), &agent())
        .unwrap()
        .document
        .id;
    let r = store
        .replace(&id, 1, "<p>one</p>\n<script>b()</script>", None, &agent())
        .unwrap();
    assert_eq!(r.diff_from_previous.unwrap().summary(), "+1 \u{2212}1");

    let text = store.diff(&id, 1, 2, DiffKind::Text).unwrap();
    assert_eq!(text.summary, "+0 \u{2212}0", "only the script changed");
    assert!(text.hunks.is_empty());
    let html = store.diff(&id, 1, 2, DiffKind::Html).unwrap();
    assert_eq!(html.summary, "+1 \u{2212}1");
    assert_eq!(html.hunks.len(), 1);
    assert!(!html.too_large);
    assert_eq!((html.old_lines, html.new_lines), (2, 2));
    assert!(matches!(
        store.diff(&id, 1, 9, DiffKind::Html),
        Err(DocumentError::VersionNotFound { number: 9, .. })
    ));
}

#[test]
fn a_diff_with_one_huge_line_degrades_to_counts() {
    // Minified HTML is one line: two rows, but megabytes of text. The
    // store must answer with counts and no rows.
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let one = format!("<p>{}</p>", "a".repeat(900_000));
    let two = format!("<p>{}</p>", "b".repeat(900_000));
    let id = store
        .create(&new_doc("T", &one), &agent())
        .unwrap()
        .document
        .id;
    store.replace(&id, 1, &two, None, &agent()).unwrap();
    let d = store.diff(&id, 1, 2, DiffKind::Html).unwrap();
    assert!(d.too_large);
    assert!(d.hunks.is_empty());
    assert_eq!(d.summary, "+1 \u{2212}1");
}

#[test]
fn missing_documents_are_not_found() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    assert_eq!(store.get("nope").unwrap_err().code(), "not_found");
    assert_eq!(
        store
            .replace("nope", 1, "<p>x</p>", None, &agent())
            .unwrap_err()
            .code(),
        "not_found"
    );
    assert_eq!(
        store.set_pinned("nope", true).unwrap_err().code(),
        "not_found"
    );
    assert_eq!(
        store
            .update_meta("nope", &DocumentMetaUpdate::default())
            .unwrap_err()
            .code(),
        "not_found"
    );
}

#[test]
fn tags_replace_the_whole_list() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(
            &NewDocument {
                tags: vec!["ci".into(), "flaky".into()],
                ..new_doc("T", "<p>a</p>")
            },
            &agent(),
        )
        .unwrap()
        .document
        .id;
    let r = store
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                tags: Some(vec!["release".into()]),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r.document.tags, vec!["release"]);
    let r = store
        .update_meta(
            &id,
            &DocumentMetaUpdate {
                description: Some("new".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(r.document.tags, vec!["release"], "tags: None leaves them");
    assert_eq!(r.document.description, "new");
}

#[test]
fn replace_current_bases_on_whatever_is_current() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    store.replace(&id, 1, "<p>b</p>", None, &agent()).unwrap();
    let mut cli = agent();
    cli.source = WriteSource::Cli;
    let r = store.replace_current(&id, "<p>c</p>", None, &cli).unwrap();
    assert_eq!(r.version.number, 3);
    assert_eq!(r.version.source, DocumentSource::Cli);
}

#[test]
fn agent_writes_are_refused_when_switched_off() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    super::settings::set_documents_enabled(&db, false).unwrap();

    let err = store
        .create(&new_doc("T", "<p>x</p>"), &agent())
        .unwrap_err();
    let json = serde_json::to_value(&err).unwrap();
    assert_eq!(json["error"], "documents_disabled");
    assert!(json.get("reason").is_none());
    assert!(matches!(
        store.replace(&id, 1, "<p>b</p>", None, &agent()),
        Err(DocumentError::Disabled { reason: None })
    ));
    assert!(matches!(
        store.edit(&id, 1, &[edit("a", "b")], None, &agent()),
        Err(DocumentError::Disabled { reason: None })
    ));
    // Reads and the user's own library actions still work.
    assert_eq!(store.count(&DocumentSearch::default()).unwrap(), 1);
    store.set_pinned(&id, true).unwrap();
    assert_eq!(numbers(&store, &id), vec![1]);
}

#[cfg(not(windows))]
#[test]
fn agent_writes_are_refused_when_marked_unavailable() {
    use crate::model::DocumentsUnavailableReason;
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&new_doc("T", "<p>a</p>"), &agent())
        .unwrap()
        .document
        .id;
    store.replace(&id, 1, "<p>b</p>", None, &agent()).unwrap();
    super::settings::mark_unavailable(DocumentsUnavailableReason::WebviewHardening);

    let err = store
        .create(&new_doc("T", "<p>x</p>"), &agent())
        .unwrap_err();
    let json = serde_json::to_value(&err).unwrap();
    assert_eq!(json["error"], "documents_disabled");
    assert_eq!(json["reason"], "webview_hardening");
    assert!(matches!(
        store.replace_current(&id, "<p>c</p>", None, &agent()),
        Err(DocumentError::Disabled {
            reason: Some(DocumentsUnavailableReason::WebviewHardening)
        })
    ));
    // A restore is the user's action, not an agent's: not gated.
    assert_eq!(store.restore(&id, 1, 2).unwrap().version.number, 3);
}

#[cfg(windows)]
#[test]
fn agent_writes_are_refused_on_windows() {
    use crate::model::DocumentsUnavailableReason;
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    assert!(matches!(
        store.create(&new_doc("T", "<p>x</p>"), &agent()),
        Err(DocumentError::Disabled {
            reason: Some(DocumentsUnavailableReason::Platform)
        })
    ));
}

/// Generous bound for one pass over a ~1 MB pathological input. Linear code
/// takes about 100 ms in a debug build on a quiet machine and up to 1.8 s
/// under heavy load; the old quadratic passes took 9 s or more unloaded.
const PASS_BOUND: std::time::Duration = std::time::Duration::from_secs(6);

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let out = f();
    let took = start.elapsed();
    eprintln!("{label}: {took:?}");
    assert!(took < PASS_BOUND, "{label} took {took:?}");
    out
}

#[test]
fn unmatched_end_tags_under_a_deep_hidden_stack_are_linear() {
    // 100k open <svg> then 125k stray </p> and </template>: ~1 MB.
    let html = format!(
        "{}{}{}",
        "<svg>".repeat(100_000),
        "</p>".repeat(62_500),
        "</template>".repeat(24_000)
    );
    assert!(html.len() > 1_000_000);
    let text = timed("visible_text deep stack", || {
        super::html::visible_text(&html)
    });
    assert_eq!(text, "");
}

#[test]
fn unclosed_css_urls_are_linear() {
    for (label, unit) in [
        ("unquoted", "url("),
        ("quoted", "url(\""),
        ("single", "url('"),
    ] {
        let css = unit.repeat(1_000_000 / unit.len());
        let html = format!("<style>{css}</style><div style=\"{css}\"></div>");
        let found = timed(&format!("scan unclosed {label} url("), || {
            super::scan::scan(&html, &[])
        });
        // Quoted runs read `url(` as a (relative) value: one deduplicated warning.
        assert!(found.warnings.len() <= 1, "{:?}", found.warnings);
    }
}

#[test]
fn many_font_faces_and_urls_are_linear() {
    let css = format!(
        "{}{}",
        "@font-face{src:url(a.woff)}".repeat(20_000),
        "x{background:url(b.png)}".repeat(20_000)
    );
    let html = format!("<style>{css}</style>");
    assert!(html.len() > 1_000_000);
    let found = timed("scan font-face ranges", || super::scan::scan(&html, &[]));
    let codes: Vec<_> = found.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        vec![WarningCode::BlockedFontHost, WarningCode::BlockedImageHost]
    );
}

#[test]
fn large_document_prepare_phase_does_not_hold_the_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    let store = DocumentStore::new(&db, dir.path().join("documents"));
    let id = store
        .create(&new_doc("T", "<p>base</p>"), &agent())
        .unwrap()
        .document
        .id;

    // During the CPU phase, a second connection writes an unrelated row. If
    // the write lock were held, it would time out with SQLITE_BUSY.
    let wrote = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = wrote.clone();
    let path = db_path.clone();
    super::store::PREPARED_HOOK.with(|h| {
        *h.borrow_mut() = Some(Box::new(move || {
            let other = Database::open(&path).unwrap();
            other.set_busy_timeout_for_test(std::time::Duration::from_millis(100));
            other.set_app_setting("unrelated", "written").unwrap();
            flag.set(true);
        }));
    });
    let big = format!("<p>{}</p>", "word ".repeat(800_000));
    let r = store.replace(&id, 1, &big, None, &agent());
    super::store::PREPARED_HOOK.with(|h| *h.borrow_mut() = None);
    assert_eq!(r.unwrap().version.number, 2);
    assert!(wrote.get());
    assert_eq!(
        db.get_app_setting("unrelated").unwrap().as_deref(),
        Some("written")
    );
}

#[test]
fn search_filters_by_status() {
    use crate::model::DocumentStatus;
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let make = |title: &str| {
        store
            .create(&new_doc(title, "<p>status word</p>"), &agent())
            .unwrap()
            .document
            .id
    };
    let draft = make("Draft one");
    let accepted = make("Accepted one");
    store.accept(&accepted, 1).unwrap();

    let ids = |status: Option<DocumentStatus>, query: Option<&str>| -> Vec<String> {
        store
            .search(&DocumentSearch {
                status,
                query: query.map(str::to_string),
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|h| h.document.id)
            .collect()
    };
    assert_eq!(ids(Some(DocumentStatus::Draft), None), vec![draft.clone()]);
    assert_eq!(
        ids(Some(DocumentStatus::Accepted), None),
        vec![accepted.clone()]
    );
    assert_eq!(
        ids(Some(DocumentStatus::Accepted), Some("status")),
        vec![accepted]
    );
    assert!(ids(Some(DocumentStatus::InReview), None).is_empty());
    assert_eq!(ids(None, None).len(), 2);
    let count = store
        .count(&DocumentSearch {
            status: Some(DocumentStatus::Draft),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(count, 1);
}
