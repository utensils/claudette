//! Store-level tests for the publish-time checks (#1216): a secret refuses
//! a content write and stores nothing; the other checks come back as saved
//! warnings.

use super::error::DocumentError;
use super::store::DocumentStore;
use crate::db::Database;
use crate::db::test_support::setup_db_with_workspace;
use crate::model::{
    DocumentAuthor, DocumentEdit, NewDocument, WarningCode, WorkspaceStatus, WriteOrigin,
    WriteSource,
};
use crate::secrets::SecretKind;
use crate::secrets::tests_support::{assert_no_slice, fake};

fn origin(source: WriteSource, workspace: Option<&str>) -> WriteOrigin {
    WriteOrigin {
        source,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: workspace.map(str::to_string),
            ..Default::default()
        },
    }
}

fn agent() -> WriteOrigin {
    origin(WriteSource::Mcp, Some("w1"))
}

fn doc(html: &str) -> NewDocument {
    NewDocument {
        title: Some("T".into()),
        html: html.into(),
        ..Default::default()
    }
}

/// (documents, versions, search rows, files under the root).
fn counts(store: &DocumentStore<'_>, root: &std::path::Path) -> (i64, i64, i64, usize) {
    let n = |sql: &str| -> i64 { store.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
    let files = walk(root);
    (
        n("SELECT COUNT(*) FROM documents"),
        n("SELECT COUNT(*) FROM document_versions"),
        n("SELECT COUNT(*) FROM documents_fts"),
        files,
    )
}

fn walk(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |rd| {
        rd.map(|e| e.unwrap().path())
            .map(|p| if p.is_dir() { walk(&p) } else { 1 })
            .sum()
    })
}

fn set_worktree(db: &Database, path: &std::path::Path) {
    db.update_workspace_status("w1", &WorkspaceStatus::Active, path.to_str())
        .unwrap();
}

fn assert_refused(e: DocumentError, kind: SecretKind, line: u32, secret: &str) {
    match &e {
        DocumentError::SecretDetected(f) => {
            assert_eq!((f.kind, f.line), (kind, line));
        }
        other => panic!("expected secret_detected, got {other:?}"),
    }
    assert_eq!(e.code(), "secret_detected");
    let body = serde_json::to_value(e.body()).unwrap();
    assert_eq!(body["error"], "secret_detected");
    assert_eq!(body["secret_kind"], kind.as_str());
    assert_eq!(body["line"], line);
    assert_no_slice(secret, &e.to_string());
    assert_no_slice(secret, &body.to_string());
    assert_no_slice(secret, &format!("{e:?}"));
}

#[test]
fn a_secret_refuses_create_and_stores_nothing() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let secret = fake(SecretKind::SlackToken);
    let before = counts(&store, dir.path());
    let e = store
        .create(&doc(&format!("<h1>Ops</h1>\n<p>{secret}</p>")), &agent())
        .unwrap_err();
    assert_refused(e, SecretKind::SlackToken, 2, &secret);
    assert_eq!(counts(&store, dir.path()), before);
    assert_eq!(before, (0, 0, 0, 0));
}

#[test]
fn a_secret_refuses_edit_and_replace_and_the_document_stays_put() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let r = store.create(&doc("<p>clean</p>"), &agent()).unwrap();
    let id = r.document.id;
    let before = counts(&store, dir.path());
    let secret = fake(SecretKind::PrivateKey);

    let e = store
        .edit(
            &id,
            1,
            &[DocumentEdit {
                old_string: "clean".into(),
                new_string: secret.clone(),
            }],
            None,
            &agent(),
        )
        .unwrap_err();
    assert_refused(e, SecretKind::PrivateKey, 1, &secret);

    let e = store
        .replace(&id, 1, &format!("<pre>\n{secret}</pre>"), None, &agent())
        .unwrap_err();
    assert_refused(e, SecretKind::PrivateKey, 2, &secret);

    let e = store
        .replace_current(
            &id,
            &format!("<p>{secret}</p>"),
            None,
            &origin(WriteSource::Cli, None),
        )
        .unwrap_err();
    assert_refused(e, SecretKind::PrivateKey, 1, &secret);

    assert_eq!(counts(&store, dir.path()), before);
    assert_eq!(store.get(&id).unwrap().current_version, 1);
}

#[test]
fn a_workspace_env_value_refuses_the_write() {
    let db = setup_db_with_workspace();
    let work = tempfile::tempdir().unwrap();
    set_worktree(&db, work.path());
    let value = fake(SecretKind::EnvValue);
    std::fs::write(work.path().join(".env.local"), format!("TOKEN={value}\n")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html = format!("<p>Connect with</p>\n<code>{value}</code>");
    let e = store.create(&doc(&html), &agent()).unwrap_err();
    assert_refused(e, SecretKind::EnvValue, 2, &value);
    assert_eq!(counts(&store, dir.path()).1, 0);
    // The same HTML from outside any workspace is just text.
    assert!(
        store
            .create(&doc(&html), &origin(WriteSource::Cli, None))
            .is_ok()
    );
}

#[test]
fn the_guide_document_publishes_clean() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html =
        include_str!("guide/fixture.html").replace("/*THEME*/", include_str!("guide/theme.css"));
    let r = store.create(&doc(&html), &agent()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // A restore copies a stored version and is never refused.
    store
        .replace(&r.document.id, 1, "<p>v2</p>", None, &agent())
        .unwrap();
    assert_eq!(
        store.restore(&r.document.id, 1, 2).unwrap().version.number,
        3
    );
}

#[test]
fn publish_warnings_are_saved_with_the_version() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html = r#"<style>.x { color: #ff0000 } .y { color: red }</style>
<img src="data:image/png;base64,AAAA">
<cd-metrics data='[{"label":"p95","value":1}]'></cd-metrics>
<cd-code data='{"path":"a.rs","lines":[1,2]}'></cd-code>
<cd-choice data='{}'></cd-choice>
<script src="https://evil.example/x.js"></script>"#;
    let r = store.create(&doc(html), &agent()).unwrap();
    let codes: Vec<WarningCode> = r.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        vec![
            WarningCode::BlockedScriptHost,
            WarningCode::BlockSchema,
            WarningCode::RawColour,
            WarningCode::StrayStyle,
            WarningCode::MissingSource,
            WarningCode::CodeUnpinned,
            WarningCode::MissingAlt,
            // The cd-code block's file cannot be stored: no worktree (#1220).
            WarningCode::ResourceUnavailable,
        ]
    );
    // The workspace has no worktree, so there is no HEAD to name.
    let unpinned = &r.warnings[5].message;
    assert!(unpinned.contains("no workspace"), "{unpinned}");
    let stored = store.list_versions(&r.document.id).unwrap();
    assert_eq!(stored[0].warnings, r.warnings);
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json["warnings"][1]["code"], "block_schema");
    assert_eq!(json["warnings"][2]["code"], "raw_colour");
}

#[test]
fn warnings_written_by_the_previous_release_still_read() {
    let old = r#"[{"code":"blocked_script_host","message":"m","host":"evil.example"},
                  {"code":"blocked_image_host","message":"n"}]"#;
    let parsed: Vec<crate::model::DocumentWarning> = serde_json::from_str(old).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].code, WarningCode::BlockedScriptHost);
    for (code, wire) in [
        (WarningCode::BlockSchema, "block_schema"),
        (WarningCode::RawColour, "raw_colour"),
        (WarningCode::StrayStyle, "stray_style"),
        (WarningCode::MissingSource, "missing_source"),
        (WarningCode::CodeUnpinned, "code_unpinned"),
        (WarningCode::MissingAlt, "missing_alt"),
        (WarningCode::SupersedesMismatch, "supersedes_mismatch"),
        (WarningCode::MissingTheme, "missing_theme"),
        (WarningCode::ResourceUnavailable, "resource_unavailable"),
    ] {
        assert_eq!(serde_json::to_value(code).unwrap(), wire);
    }
}

#[test]
fn adversarial_documents_are_checked_in_linear_time() {
    // Each input repeats a secret prefix that never completes, so a naive
    // detector rescans to the end for every candidate.
    let units = [
        ("sk- runs", "-sk-".to_string()),
        ("jwt headers", ["-ey", "J"].concat()),
        ("pem headers", "-----BEGIN ".to_string()),
        ("aws ids", ["-AK", "IA"].concat()),
        ("css", "a{color:#ff;--x:url(#".to_string()),
        ("blocks", "<cd-chart data='[".to_string()),
    ];
    for (label, unit) in units {
        let html = unit.repeat(1_000_000 / unit.len());
        let start = std::time::Instant::now();
        let out = super::checks::run(&html, &super::checks::PublishContext::without_workspace());
        let took = start.elapsed();
        eprintln!("{label}: {took:?}");
        assert!(out.is_ok(), "{label}: refused");
        assert!(
            took < std::time::Duration::from_secs(6),
            "{label} took {took:?}"
        );
    }
}

/// Store a version below the checks, as the previous release could.
fn seed_legacy_version(store: &DocumentStore<'_>, id: &str, number: u32, html: &str) {
    let staged = store.blobs.stage(id, html).unwrap();
    let mut v = store.list_versions(id).unwrap()[0].clone();
    v.id = uuid::Uuid::new_v4().to_string();
    v.number = number;
    v.byte_size = html.len() as u64;
    v.warnings = Vec::new();
    super::store::insert_version_row(store.conn(), &v, &staged.sha256, "legacy").unwrap();
    store.blobs.commit(staged, id, number).unwrap();
    store
        .conn()
        .execute(
            "UPDATE documents SET current_version = ?2 WHERE id = ?1",
            rusqlite::params![id, number],
        )
        .unwrap();
}

#[test]
fn a_legacy_secret_blocks_edits_but_never_a_restore() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&doc("<p>v1</p>"), &agent())
        .unwrap()
        .document
        .id;
    let secret = fake(SecretKind::Jwt);
    seed_legacy_version(&store, &id, 2, &format!("<p>draft</p>\n<p>{secret}</p>"));

    // An edit keeps the token, so it is refused like any new write.
    let e = store
        .edit(
            &id,
            2,
            &[DocumentEdit {
                old_string: "draft".into(),
                new_string: "final".into(),
            }],
            None,
            &agent(),
        )
        .unwrap_err();
    assert_refused(e, SecretKind::Jwt, 2, &secret);

    // Replacing it with clean HTML works, and restoring the old version is
    // the user's call: never refused.
    store
        .replace(&id, 2, "<p>clean</p>", None, &agent())
        .unwrap();
    let restored = store.restore(&id, 2, 3).unwrap();
    assert_eq!(restored.version.number, 4);
}

#[test]
fn non_ascii_css_saves_and_restores() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let html = "<style>h1 { font-family: 微软雅黑, sans-serif }</style>\n<p style=\"font-family: 微软雅黑\">中文</p>";
    let id = store.create(&doc(html), &agent()).unwrap().document.id;
    store.replace(&id, 1, "<p>v2</p>", None, &agent()).unwrap();
    let r = store.restore(&id, 1, 2).unwrap();
    assert_eq!(r.version.number, 3);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn an_edit_that_removes_a_legacy_token_succeeds() {
    let db = setup_db_with_workspace();
    let dir = tempfile::tempdir().unwrap();
    let store = DocumentStore::new(&db, dir.path().to_path_buf());
    let id = store
        .create(&doc("<p>v1</p>"), &agent())
        .unwrap()
        .document
        .id;
    let secret = fake(SecretKind::GithubToken);
    seed_legacy_version(&store, &id, 2, &format!("<p>key: {secret}</p>"));
    let r = store
        .edit(
            &id,
            2,
            &[DocumentEdit {
                old_string: secret.clone(),
                new_string: "(in the vault)".into(),
            }],
            None,
            &agent(),
        )
        .unwrap();
    assert_eq!(r.version.number, 3);
}
