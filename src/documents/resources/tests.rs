//! Publish-time resources (#1220): one test per invariant. Every test
//! builds a throwaway git repository.

use std::path::{Path, PathBuf};

use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::documents::blob::RESOURCES_SUFFIX;
use crate::documents::protocol::{self, DocumentHtmlSource, DocumentRef, Namespace, ServePolicy};
use crate::documents::serve_source::StoreDocuments;
use crate::documents::store::DocumentStore;
use crate::documents::{csp, settings};
use crate::model::{
    DocumentAuthor, DocumentEdit, DocumentMetaUpdate, NewDocument, WorkspaceStatus, WriteOrigin,
    WriteSource,
};
use crate::secrets::SecretKind;
use crate::secrets::tests_support::{assert_no_slice, fake};

const AUTHOR_ENV: [(&str, &str); 6] = [
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@t"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@t"),
    ("GIT_AUTHOR_DATE", "1700000000 +0000"),
    ("GIT_COMMITTER_DATE", "1700000000 +0000"),
];

/// A tiny file with the PNG signature (enough for the type check).
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = crate::process::std_command("git")
        .current_dir(dir)
        .envs(AUTHOR_ENV)
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A repository with a few files committed; returns (dir, HEAD).
fn repo() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main", "--object-format=sha1"]);
    write(root, "src/lib.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    write(root, "data/latency.csv", "day,p50\nMon,120\n");
    write(root, "notes/before.txt", "old\n");
    write(root, "notes/after.txt", "new\n");
    std::fs::create_dir_all(root.join("shots")).unwrap();
    std::fs::write(root.join("shots/before.png"), PNG).unwrap();
    std::fs::write(root.join("shots/after.png"), PNG).unwrap();
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "init"]);
    let head = git(root, &["rev-parse", "HEAD"]);
    (dir, head)
}

fn write(root: &Path, rel: &str, text: &str) {
    let full = root.join(rel);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, text).unwrap();
}

fn ws(root: &Path) -> Workspace {
    Workspace::Root(root.to_path_buf())
}

fn page(blocks: &str) -> String {
    format!("<!doctype html><html><body>\n{blocks}\n</body></html>")
}

fn table(source: &str) -> String {
    format!(
        r#"<cd-table data='{{"columns":[{{"key":"day"}},{{"key":"p50"}}],"source":"{source}"}}'></cd-table>"#
    )
}

fn annotate(image: &str) -> String {
    format!(
        r#"<cd-annotate data='{{"image":"{image}","alt":"x","pins":[{{"x":1,"y":2,"text":"here"}}]}}'></cd-annotate>"#
    )
}

fn resolve_html(html: &str, w: &Workspace) -> Result<Resolved, DocumentError> {
    resolve(&blocks::extract(html), w)
}

fn codes(r: &Resolved) -> Vec<WarningCode> {
    r.warnings.iter().map(|w| w.code).collect()
}

// ---- Each resolved kind ----

#[test]
fn a_table_source_is_stored_by_the_path_the_block_wrote() {
    let (dir, _) = repo();
    let r = resolve_html(&page(&table(" data/latency.csv ")), &ws(dir.path())).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let res = r.resources.unwrap();
    let file = &res.files["data/latency.csv"];
    assert_eq!(file.content.as_deref(), Some("day,p50\nMon,120\n"));
    assert!(!file.is_binary && !file.truncated);
}

#[test]
fn compare_stores_text_sides_as_files_and_image_sides_as_data_urls() {
    let (dir, _) = repo();
    let html = page(concat!(
        r#"<cd-compare data='{"before":"notes/before.txt","after":"notes/after.txt"}'></cd-compare>"#,
        "\n",
        r#"<cd-compare data='{"before":"shots/before.png","after":"shots/after.png","alt":["a","b"]}'></cd-compare>"#
    ));
    let res = resolve_html(&html, &ws(dir.path()))
        .unwrap()
        .resources
        .unwrap();
    assert_eq!(
        res.files["notes/before.txt"].content.as_deref(),
        Some("old\n")
    );
    assert_eq!(
        res.files["notes/after.txt"].content.as_deref(),
        Some("new\n")
    );
    let expected = format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(PNG)
    );
    assert_eq!(res.images["shots/before.png"], expected);
    assert_eq!(res.images["shots/after.png"], expected);
}

#[test]
fn annotate_stores_its_image() {
    let (dir, _) = repo();
    let res = resolve_html(&page(&annotate("shots/before.png")), &ws(dir.path()))
        .unwrap()
        .resources
        .unwrap();
    assert!(res.images["shots/before.png"].starts_with("data:image/png;base64,"));
}

#[test]
fn code_is_read_at_its_commit_or_pinned_to_head_and_recorded() {
    let (dir, first) = repo();
    write(
        dir.path(),
        "src/lib.rs",
        "fn a() {}\nfn changed() {}\nfn c() {}\n",
    );
    git(dir.path(), &["commit", "-qam", "change"]);
    let head = git(dir.path(), &["rev-parse", "HEAD"]);
    let short = &first[..7];
    let html = page(&format!(
        concat!(
            r#"<cd-code data='{{"path":"src/lib.rs","commit":"{short}","lines":[1,2]}}'></cd-code>"#,
            "\n",
            r#"<cd-code data='{{"path":"src/lib.rs","lines":[2.0,2],"diff":{{"from":"{short}"}}}}'></cd-code>"#
        ),
        short = short
    ));
    let res = resolve_html(&html, &ws(dir.path()))
        .unwrap()
        .resources
        .unwrap();
    assert_eq!(res.excerpts.len(), 2);
    let pinned = &res.excerpts[0];
    assert_eq!(pinned.commit.as_deref(), Some(short), "keyed as written");
    assert_eq!(pinned.excerpt.commit, first);
    assert_eq!(pinned.excerpt.lines[1].text, "fn b() {}");
    let unpinned = &res.excerpts[1];
    assert_eq!(unpinned.commit, None);
    assert_eq!((unpinned.from, unpinned.to), (2, 2));
    assert_eq!(unpinned.diff_from.as_deref(), Some(short));
    assert_eq!(unpinned.excerpt.commit, head, "HEAD used is recorded");
    assert_eq!(unpinned.excerpt.lines[0].text, "fn changed() {}");
    assert!(unpinned.excerpt.diff.is_some());
}

#[test]
fn repeated_reads_are_stored_once() {
    let (dir, _) = repo();
    let html = page(&format!(
        "{}\n{}",
        table("data/latency.csv"),
        table("data/latency.csv")
    ));
    let r = resolve_html(&html, &ws(dir.path())).unwrap();
    assert_eq!(r.resources.unwrap().files.len(), 1);
}

#[test]
fn invalid_blocks_and_citation_sources_are_not_read() {
    let (dir, _) = repo();
    let html = page(concat!(
        // Invalid: lines missing.
        r#"<cd-code data='{"path":"src/lib.rs"}'></cd-code>"#,
        "\n",
        r#"<cd-table data='{"columns":[{"key":"a"}],"rows":[{"a":1}],"source":{"label":"ops"}}'></cd-table>"#
    ));
    let r = resolve_html(&html, &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert!(r.warnings.is_empty());
}

// ---- Paths ----

#[test]
fn traversal_absolute_home_and_urls_are_refused_before_reading() {
    for bad in [
        "../secret.txt",
        "data/../../x",
        "/etc/passwd",
        "~/x",
        "C:\\x",
        "https://example.com/a.csv",
        "file:///etc/passwd",
        "data:text/plain,hi",
    ] {
        assert!(refused_path(bad).is_some(), "{bad:?} must be refused");
    }
    assert_eq!(refused_path("data/latency.csv"), None);
    assert_eq!(refused_path(".env.example"), None);
}

#[test]
fn env_files_and_git_internals_are_refused() {
    for bad in [
        ".env",
        "config/.env.local",
        ".envrc",
        ".git/config",
        "a/.GIT/HEAD",
    ] {
        assert!(refused_path(bad).is_some(), "{bad:?} must be refused");
    }
}

/// A `cd-code` excerpt comes from git objects and never touches the
/// canonical-path check, so the name check before reading is its only guard
/// against a committed `.envrc`.
#[test]
fn a_code_block_citing_a_committed_env_file_is_refused_and_stores_nothing() {
    let (dir, _) = repo();
    write(dir.path(), ".envrc", "export SCHEDULER_MODE=wake\n");
    git(dir.path(), &["add", "-f", ".envrc"]);
    git(dir.path(), &["commit", "-qm", "envrc"]);
    let html = page(r#"<cd-code data='{"path":".envrc","lines":[1,1]}'></cd-code>"#);
    let r = resolve_html(&html, &ws(dir.path())).unwrap();
    assert!(r.resources.is_none(), "{:?}", r.resources);
    assert_eq!(codes(&r), [WarningCode::ResourceUnavailable]);
    assert!(r.warnings[0].message.contains("which is a .env file"));
    assert!(!r.warnings[0].message.contains("SCHEDULER_MODE"));
}

/// The name check refuses before any read; the canonical re-check (which
/// words it "leads to a file that is") is only the second line.
#[test]
fn a_table_pointing_at_an_env_file_is_refused_before_reading_in_any_case() {
    let (dir, _) = repo();
    write(dir.path(), ".env", "day,p50\nMon,1\n");
    write(dir.path(), "config/.ENV.local", "day,p50\nMon,1\n");
    for path in [".env", "config/.ENV.local"] {
        let r = resolve_html(&page(&table(path)), &ws(dir.path())).unwrap();
        assert!(r.resources.is_none(), "{path}: {:?}", r.resources);
        assert_eq!(codes(&r), [WarningCode::ResourceUnavailable], "{path}");
        assert!(
            r.warnings[0].message.contains("which is a .env file"),
            "{path}: {}",
            r.warnings[0].message
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_workspace_is_refused_and_says_nothing_about_the_target() {
    let (dir, _) = repo();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(
        outside.path().join("private.csv"),
        "day,p50\nsecret-row,1\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("private.csv"),
        dir.path().join("link.csv"),
    )
    .unwrap();
    let r = resolve_html(&page(&table("link.csv")), &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert_eq!(codes(&r), [WarningCode::ResourceUnavailable]);
    let msg = &r.warnings[0].message;
    assert!(msg.contains("leads outside the workspace"), "{msg}");
    assert!(!msg.contains("secret-row"));
    assert!(!msg.contains(&outside.path().display().to_string()));
}

#[cfg(unix)]
#[test]
fn a_symlink_to_an_env_file_inside_the_workspace_is_refused() {
    let (dir, _) = repo();
    write(dir.path(), ".env", "TOKEN=abcdefgh12345678\n");
    std::os::unix::fs::symlink(dir.path().join(".env"), dir.path().join("vars.csv")).unwrap();
    let r = resolve_html(&page(&table("vars.csv")), &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert!(r.warnings[0].message.contains(".env"), "{:?}", r.warnings);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_not_read() {
    let (dir, _) = repo();
    let status = crate::process::std_command("mkfifo")
        .arg(dir.path().join("pipe.csv"))
        .status()
        .unwrap();
    assert!(status.success());
    let r = resolve_html(&page(&table("pipe.csv")), &ws(dir.path())).unwrap();
    assert!(r.warnings[0].message.contains("not a regular file"));
}

#[test]
fn a_missing_file_is_a_warning_and_the_rest_still_resolve() {
    let (dir, _) = repo();
    let html = page(&format!(
        "{}\n{}",
        table("data/nope.csv"),
        table("data/latency.csv")
    ));
    let r = resolve_html(&html, &ws(dir.path())).unwrap();
    assert_eq!(codes(&r), [WarningCode::ResourceUnavailable]);
    assert!(r.warnings[0].message.contains("data/nope.csv"));
    assert!(r.warnings[0].message.contains("line 2"));
    assert!(r.resources.unwrap().files.contains_key("data/latency.csv"));
}

#[test]
fn no_workspace_warns_once_per_block_read_and_stores_nothing() {
    let html = page(&format!("{}\n{}", table("a.csv"), annotate("b.png")));
    for w in [Workspace::None, Workspace::Missing] {
        let r = resolve_html(&html, &w).unwrap();
        assert!(r.resources.is_none());
        assert_eq!(codes(&r), [WarningCode::ResourceUnavailable; 2]);
    }
}

#[test]
fn an_image_whose_bytes_are_not_its_type_is_refused() {
    let (dir, _) = repo();
    write(dir.path(), "shots/fake.png", "TOKEN=not an image\n");
    let r = resolve_html(&page(&annotate("shots/fake.png")), &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert!(r.warnings[0].message.contains("not a PNG image"));
}

// ---- Caps ----

#[test]
fn a_text_file_over_its_cap_is_a_warning() {
    let (dir, _) = repo();
    write(
        dir.path(),
        "big.csv",
        &"a\n".repeat(MAX_TEXT_FILE_BYTES as usize / 2 + 1),
    );
    let r = resolve_html(&page(&table("big.csv")), &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert!(
        r.warnings[0].message.contains("256 KiB"),
        "{:?}",
        r.warnings
    );
}

#[test]
fn an_image_over_its_cap_is_a_warning() {
    let (dir, _) = repo();
    let mut big = PNG.to_vec();
    big.resize(MAX_IMAGE_BYTES as usize + 1, 0);
    std::fs::write(dir.path().join("shots/big.png"), big).unwrap();
    let r = resolve_html(&page(&annotate("shots/big.png")), &ws(dir.path())).unwrap();
    assert!(r.resources.is_none());
    assert!(r.warnings[0].message.contains("2 MiB"));
}

#[test]
fn reads_past_the_item_cap_are_warnings() {
    let (dir, _) = repo();
    let mut blocks = String::new();
    for i in 0..MAX_ITEMS + 2 {
        write(dir.path(), &format!("t/{i}.csv"), "day,p50\n");
        blocks.push_str(&table(&format!("t/{i}.csv")));
        blocks.push('\n');
    }
    let r = resolve_html(&page(&blocks), &ws(dir.path())).unwrap();
    assert_eq!(r.resources.as_ref().unwrap().files.len(), MAX_ITEMS);
    assert_eq!(codes(&r), [WarningCode::ResourceUnavailable; 2]);
    assert!(r.warnings[0].message.contains("limit of 32"));
}

#[test]
fn reads_past_the_version_cap_are_warnings() {
    let (dir, _) = repo();
    // Each image is under its own cap; base64 makes five of them pass 8 MiB.
    let mut img = PNG.to_vec();
    img.resize(MAX_IMAGE_BYTES as usize - 1024, 7);
    let mut blocks = String::new();
    for i in 0..5 {
        std::fs::write(dir.path().join(format!("shots/{i}.png")), &img).unwrap();
        blocks.push_str(&annotate(&format!("shots/{i}.png")));
        blocks.push('\n');
    }
    let r = resolve_html(&page(&blocks), &ws(dir.path())).unwrap();
    let res = r.resources.as_ref().unwrap();
    assert!(to_sidecar(res).len() <= MAX_VERSION_BYTES);
    assert_eq!(res.images.len(), 3);
    assert_eq!(codes(&r), [WarningCode::ResourceUnavailable; 2]);
    assert!(r.warnings[0].message.contains("8 MiB"));
}

// ---- Secrets ----

fn assert_secret(
    e: DocumentError,
    kind: SecretKind,
    tag: &str,
    line: u32,
    path: &str,
    secret: &str,
) {
    match &e {
        DocumentError::SecretInResource {
            finding,
            tag: t,
            path: p,
            ..
        } => {
            assert_eq!((finding.kind, *t, p.as_str()), (kind, tag, path));
            let _ = line;
        }
        other => panic!("expected a secret in a resource, got {other:?}"),
    }
    assert_eq!(e.code(), "secret_detected");
    let body = serde_json::to_value(e.body()).unwrap();
    assert_eq!(body["secret_kind"], kind.as_str());
    assert_eq!(body["path"], path);
    assert!(e.to_string().contains(&format!("<{tag}>")));
    assert!(e.to_string().contains(path));
    assert!(e.to_string().contains(&format!("line {line} of that file")));
    assert_no_slice(secret, &e.to_string());
    assert_no_slice(secret, &body.to_string());
    assert_no_slice(secret, &format!("{e:?}"));
}

#[test]
fn a_secret_in_a_resolved_file_refuses() {
    let (dir, _) = repo();
    let secret = fake(SecretKind::GithubToken);
    write(
        dir.path(),
        "data/keys.csv",
        &format!("day,p50\nMon,{secret}\n"),
    );
    let e = resolve_html(&page(&table("data/keys.csv")), &ws(dir.path())).unwrap_err();
    assert_secret(
        e,
        SecretKind::GithubToken,
        "cd-table",
        2,
        "data/keys.csv",
        &secret,
    );
}

#[test]
fn a_secret_in_a_code_excerpt_refuses_with_the_file_line() {
    let (dir, _) = repo();
    let secret = fake(SecretKind::SkApiKey);
    write(
        dir.path(),
        "src/cfg.rs",
        &format!("a\nb\nconst K: &str = \"{secret}\";\n"),
    );
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "cfg"]);
    let html = page(r#"<cd-code data='{"path":"src/cfg.rs","lines":[2,3]}'></cd-code>"#);
    let e = resolve_html(&html, &ws(dir.path())).unwrap_err();
    assert_secret(e, SecretKind::SkApiKey, "cd-code", 3, "src/cfg.rs", &secret);
}

#[test]
fn a_workspace_env_value_in_a_resolved_file_refuses() {
    let (dir, _) = repo();
    let value = fake(SecretKind::EnvValue);
    write(dir.path(), ".env", &format!("API_TOKEN={value}\n"));
    write(
        dir.path(),
        "notes/after.txt",
        &format!("token is {value}\n"),
    );
    let html = page(
        r#"<cd-compare data='{"before":"notes/before.txt","after":"notes/after.txt"}'></cd-compare>"#,
    );
    let e = resolve_html(&html, &ws(dir.path())).unwrap_err();
    assert_secret(
        e,
        SecretKind::EnvValue,
        "cd-compare",
        1,
        "notes/after.txt",
        &value,
    );
}

// ---- Injection ----

const ID: &str = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

#[test]
fn hostile_file_content_cannot_leave_the_injected_element() {
    let hostile = "</script><script>alert(1)</script><!-- </SCRIPT ";
    let res = BlockResources {
        files: [(
            "a.csv".to_string(),
            ResourceFile {
                content: Some(hostile.into()),
                is_binary: false,
                truncated: false,
            },
        )]
        .into(),
        ..Default::default()
    };
    let html = protocol::inject_bridge_with_resources(
        "<html><body><p>x</p></body></html>",
        DocumentRef {
            namespace: Namespace::Documents,
            document_id: ID,
            version: 1,
        },
        Some(&to_sidecar(&res)),
    );
    let start = html
        .find("<script type=\"application/json\" data-claudette-block-resources>")
        .unwrap();
    let body_start = start + html[start..].find('>').unwrap() + 1;
    let end = body_start + html[body_start..].find("</script>").unwrap();
    let inner = &html[body_start..end];
    assert!(!inner.contains('<') && !inner.contains('>'), "{inner}");
    let back: serde_json::Value = serde_json::from_str(inner).unwrap();
    assert_eq!(back["files"]["a.csv"]["content"], hostile);
    // Exactly the resources element and the bridge: nothing else opened.
    assert_eq!(html.matches("<script").count(), 2);
    assert!(!html[..html.find("data-claudette-bridge").unwrap()].contains("<!--"));
}

#[test]
fn a_sidecar_that_is_not_a_json_object_injects_nothing() {
    for bad in ["", "[]", "not json", "\"</script>\""] {
        assert_eq!(resources_element(bad), None, "{bad:?}");
    }
}

// ---- Store: storage, immutability, restore, serving ----

fn origin(workspace: Option<&str>) -> WriteOrigin {
    WriteOrigin {
        source: WriteSource::Mcp,
        author: DocumentAuthor {
            harness: Some("claude_code".into()),
            workspace_id: workspace.map(str::to_string),
            ..Default::default()
        },
    }
}

struct Env {
    _repo: tempfile::TempDir,
    repo: PathBuf,
    docs: tempfile::TempDir,
    _db_dir: tempfile::TempDir,
    db_path: PathBuf,
    db: Database,
}

/// A database on disk (the doc scheme opens it by path) with workspace
/// `w1` on a fresh repository, and an empty documents folder.
fn env() -> Env {
    let (repo_dir, _) = repo();
    let db_dir = tempfile::tempdir().unwrap();
    let db_path = db_dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
        .unwrap();
    db.update_workspace_status("w1", &WorkspaceStatus::Active, repo_dir.path().to_str())
        .unwrap();
    Env {
        repo: repo_dir.path().to_path_buf(),
        _repo: repo_dir,
        docs: tempfile::tempdir().unwrap(),
        _db_dir: db_dir,
        db_path,
        db,
    }
}

impl Env {
    fn store(&self) -> DocumentStore<'_> {
        DocumentStore::new(&self.db, self.docs.path().to_path_buf())
    }
    fn sidecar(&self, id: &str, n: u32) -> PathBuf {
        self.docs
            .path()
            .join(id)
            .join(format!("{n}{RESOURCES_SUFFIX}"))
    }
    fn files(&self) -> usize {
        fn walk(d: &Path) -> usize {
            std::fs::read_dir(d).map_or(0, |rd| {
                rd.map(|e| e.unwrap().path())
                    .map(|p| if p.is_dir() { walk(&p) } else { 1 })
                    .sum()
            })
        }
        walk(self.docs.path())
    }
}

fn new_doc(html: &str) -> NewDocument {
    NewDocument {
        title: Some("T".into()),
        html: html.into(),
        ..Default::default()
    }
}

#[test]
fn create_stores_a_sidecar_beside_the_html_that_the_scheme_injects() {
    let e = env();
    let r = e
        .store()
        .create(
            &new_doc(&page(&table("data/latency.csv"))),
            &origin(Some("w1")),
        )
        .unwrap();
    let id = r.document.id;
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(e.sidecar(&id, 1).is_file());
    assert!(e.docs.path().join(&id).join("1.html").is_file());

    let source = StoreDocuments::new(e.db_path.clone(), e.docs.path().to_path_buf());
    let served = serve(&source, &id, 1);
    assert!(served.contains("data-claudette-block-resources"));
    assert!(served.contains("Mon,120"));
}

fn serve(source: &dyn DocumentHtmlSource, id: &str, n: u32) -> String {
    let policy = ServePolicy {
        cdn_hosts: settings::default_cdn_allowlist(),
        frame_ancestors: vec!["tauri://localhost".into()],
        shape: csp::SchemeShape::Custom,
    };
    let r = protocol::serve_request(
        protocol::MAIN_WEBVIEW,
        Ok(()),
        "GET",
        &format!("claudette-doc://{id}/v{n}"),
        source,
        &policy,
        None,
    );
    assert_eq!(r.status, 200);
    String::from_utf8(r.body).unwrap()
}

#[test]
fn a_secret_in_a_resolved_file_leaves_no_document_version_or_file() {
    let e = env();
    let secret = fake(SecretKind::SlackToken);
    write(
        &e.repo,
        "data/keys.csv",
        &format!("day,p50\nMon,{secret}\n"),
    );
    let err = e
        .store()
        .create(
            &new_doc(&page(&table("data/keys.csv"))),
            &origin(Some("w1")),
        )
        .unwrap_err();
    assert_eq!(err.code(), "secret_detected");
    let n: i64 = e
        .store()
        .conn()
        .query_row("SELECT COUNT(*) FROM document_versions", [], |r| r.get(0))
        .unwrap();
    assert_eq!((n, e.files()), (0, 0));

    // The same on an edit: the document stays at version 1.
    let id = e
        .store()
        .create(&new_doc(&page("<p>clean</p>")), &origin(Some("w1")))
        .unwrap()
        .document
        .id;
    let files = e.files();
    let err = e
        .store()
        .replace(
            &id,
            1,
            &page(&table("data/keys.csv")),
            None,
            &origin(Some("w1")),
        )
        .unwrap_err();
    assert_eq!(err.code(), "secret_detected");
    assert_eq!(e.store().get(&id).unwrap().current_version, 1);
    assert_eq!(e.files(), files);
}

#[test]
fn a_version_sidecar_never_changes_and_restore_copies_it() {
    let e = env();
    let html = page(&table("data/latency.csv"));
    let id = e
        .store()
        .create(&new_doc(&html), &origin(Some("w1")))
        .unwrap()
        .document
        .id;
    let v1 = std::fs::read(e.sidecar(&id, 1)).unwrap();

    // The file changes and the document is edited: v2 has the new rows,
    // v1 keeps its own.
    write(&e.repo, "data/latency.csv", "day,p50\nTue,99\n");
    e.store()
        .edit(
            &id,
            1,
            &[DocumentEdit {
                old_string: "<body>".into(),
                new_string: "<body><p>again</p>".into(),
            }],
            None,
            &origin(Some("w1")),
        )
        .unwrap();
    assert_eq!(std::fs::read(e.sidecar(&id, 1)).unwrap(), v1);
    assert!(
        String::from_utf8(std::fs::read(e.sidecar(&id, 2)).unwrap())
            .unwrap()
            .contains("Tue,99")
    );

    // The file goes away; restoring v1 copies v1's sidecar, not a new read.
    std::fs::remove_file(e.repo.join("data/latency.csv")).unwrap();
    let r = e.store().restore(&id, 1, 2).unwrap();
    assert_eq!(r.version.number, 3);
    assert_eq!(std::fs::read(e.sidecar(&id, 3)).unwrap(), v1);
    assert!(
        r.warnings
            .iter()
            .all(|w| w.code != WarningCode::ResourceUnavailable)
    );
}

#[test]
fn restore_carries_the_resource_warnings_of_the_restored_version() {
    let e = env();
    let id = e
        .store()
        .create(
            &new_doc(&page(&table("data/nope.csv"))),
            &origin(Some("w1")),
        )
        .unwrap()
        .document
        .id;
    e.store()
        .replace(&id, 1, &page("<p>plain</p>"), None, &origin(Some("w1")))
        .unwrap();
    let r = e.store().restore(&id, 1, 2).unwrap();
    assert_eq!(
        r.warnings
            .iter()
            .filter(|w| w.code == WarningCode::ResourceUnavailable)
            .count(),
        1
    );
    assert!(!e.sidecar(&id, 3).exists());
}

#[test]
fn a_version_without_a_sidecar_serves_as_before() {
    let e = env();
    let id = e
        .store()
        .create(&new_doc(&page("<p>old</p>")), &origin(None))
        .unwrap()
        .document
        .id;
    assert!(!e.sidecar(&id, 1).exists());
    let source = StoreDocuments::new(e.db_path.clone(), e.docs.path().to_path_buf());
    assert_eq!(source.resources(&id, 1), None);
    let served = serve(&source, &id, 1);
    assert!(!served.contains("data-claudette-block-resources"));
    assert_eq!(
        served,
        protocol::inject_bridge(
            &page("<p>old</p>"),
            DocumentRef {
                namespace: Namespace::Documents,
                document_id: &id,
                version: 1,
            }
        )
    );
}

#[test]
fn an_orphan_sidecar_at_the_next_number_is_not_adopted() {
    let e = env();
    let id = e
        .store()
        .create(&new_doc(&page("<p>a</p>")), &origin(Some("w1")))
        .unwrap()
        .document
        .id;
    // A crash after renaming v2's sidecar, before its row committed.
    std::fs::write(
        e.sidecar(&id, 2),
        r#"{"files":{},"images":{},"excerpts":[]}"#,
    )
    .unwrap();
    e.store()
        .replace(&id, 1, &page("<p>b</p>"), None, &origin(Some("w1")))
        .unwrap();
    assert!(!e.sidecar(&id, 2).exists());
    assert_eq!(e.store().version_resources(&id, 2).unwrap(), None);
}

#[test]
fn a_write_that_fails_after_placing_the_sidecar_removes_it() {
    let e = env();
    let id = e
        .store()
        .create(&new_doc(&page("<p>a</p>")), &origin(Some("w1")))
        .unwrap()
        .document
        .id;
    // The HTML rename fails: a directory squats on 2.html.
    std::fs::create_dir(e.docs.path().join(&id).join("2.html")).unwrap();
    e.store()
        .replace(
            &id,
            1,
            &page(&table("data/latency.csv")),
            None,
            &origin(Some("w1")),
        )
        .unwrap_err();
    assert!(!e.sidecar(&id, 2).exists());
    assert_eq!(e.store().get(&id).unwrap().current_version, 1);
}

#[test]
fn sweep_keeps_live_sidecars_and_removes_orphans() {
    let e = env();
    let id = e
        .store()
        .create(
            &new_doc(&page(&table("data/latency.csv"))),
            &origin(Some("w1")),
        )
        .unwrap()
        .document
        .id;
    std::fs::write(e.sidecar(&id, 9), "{}").unwrap();
    assert_eq!(e.store().sweep_orphans().unwrap(), 1);
    assert!(e.sidecar(&id, 1).is_file());
    assert!(!e.sidecar(&id, 9).exists());
}

#[test]
fn export_inlines_the_resources() {
    let e = env();
    let id = e
        .store()
        .create(
            &new_doc(&page(&table("data/latency.csv"))),
            &origin(Some("w1")),
        )
        .unwrap()
        .document
        .id;
    let out = e
        .store()
        .export_html_with_kit(&id, None, Some("/* kit */"))
        .unwrap();
    assert!(out.html.contains("data-claudette-block-resources"));
    assert!(out.html.contains("Mon,120"));
}

/// The form pages publish (D96): the same export, minus the resources.
#[test]
fn export_without_resources_leaves_them_out_and_keeps_the_policy() {
    let e = env();
    let id = e
        .store()
        .create(
            &new_doc(&page(&table("data/latency.csv"))),
            &origin(Some("w1")),
        )
        .unwrap()
        .document
        .id;
    let with = e.store().export_html(&id, None).unwrap();
    let without = e.store().export_html_without_resources(&id, None).unwrap();
    assert!(with.html.contains("data-claudette-block-resources"));
    assert!(with.html.contains("Mon,120"));
    assert!(!without.html.contains("data-claudette-block-resources"));
    assert!(!without.html.contains("Mon,120"));
    assert!(without.html.contains("<cd-table"));
    assert_eq!(without.file_name, with.file_name);
    // Apart from the resources, the two are the same bytes: one byte order
    // mark, then the meta policy for the allowlist in Settings.
    let stored = e.store().get_version(&id, None).unwrap().html;
    assert_eq!(
        without.html,
        crate::documents::export::with_meta_csp(&stored, &settings::cdn_allowlist(&e.db))
    );
}

#[test]
fn export_with_a_corrupt_sidecar_goes_out_without_resources() {
    let e = env();
    let id = e
        .store()
        .create(
            &new_doc(&page(&table("data/latency.csv"))),
            &origin(Some("w1")),
        )
        .unwrap()
        .document
        .id;
    for corrupt in [&b"\xff\xfe not utf-8"[..], b"{not json", b"[1,2]"] {
        std::fs::write(e.sidecar(&id, 1), corrupt).unwrap();
        let out = e
            .store()
            .export_html_with_kit(&id, None, Some("/* kit */"))
            .expect("export still succeeds");
        assert!(out.html.contains("<cd-table"));
        assert!(
            !out.html
                .contains("<script type=\"application/json\" data-claudette-block-resources")
        );
    }
}

// ---- The kit reads what the resolver writes ----

/// The resolved resources for `resolved-resources.html` against a fixed
/// repository equal the checked-in JSON the TypeScript document host test
/// reads (`documentHost.test.ts`), so the keys cannot drift.
#[test]
fn resolved_json_matches_the_shared_fixture() {
    let (dir, _) = repo();
    let html = include_str!("../../tests/fixtures/documents/resolved-resources.html");
    let r = resolve_html(html, &ws(dir.path())).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let got: serde_json::Value = serde_json::from_str(&to_sidecar(&r.resources.unwrap())).unwrap();
    let want: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/documents/resolved-resources.json"
    ))
    .unwrap();
    assert_eq!(got, want, "{}", serde_json::to_string_pretty(&got).unwrap());
}

// ---- Fixtures ----

#[test]
fn fixture_documents_paste_the_guide_theme_as_is() {
    // They are the model document an agent writes from `doc_guide`.
    let theme = crate::documents::guide::bundle(&[]).theme_css;
    for (name, html) in [
        (
            "scheduler-timing",
            include_str!("../../tests/fixtures/documents/scheduler-timing.html"),
        ),
        (
            "missed-scheduled-runs",
            include_str!("../../tests/fixtures/documents/missed-scheduled-runs.html"),
        ),
    ] {
        assert!(html.contains(&format!("<style>\n{theme}")), "{name}");
    }
}

#[test]
fn fixture_documents_pass_the_checks_with_exactly_the_expected_warnings() {
    let e = env();
    let store = e.store();
    let timing = store
        .create(
            &new_doc(include_str!(
                "../../tests/fixtures/documents/scheduler-timing.html"
            )),
            &origin(Some("w1")),
        )
        .unwrap();
    assert_eq!(timing.warnings, vec![], "Scheduler timing");

    let missed_html = include_str!("../../tests/fixtures/documents/missed-scheduled-runs.html")
        .replace("{{SCHEDULER_TIMING_ID}}", &timing.document.id);
    let missed = store
        .create(&new_doc(&missed_html), &origin(Some("w1")))
        .unwrap();
    // One tile set has no source; the decision names a document the new
    // document's metadata does not supersede yet.
    let codes: Vec<WarningCode> = missed.warnings.iter().map(|w| w.code).collect();
    assert_eq!(
        codes,
        [WarningCode::MissingSource, WarningCode::SupersedesMismatch],
        "{:?}",
        missed.warnings
    );

    // With the metadata set, only the missing source remains.
    store
        .update_meta(
            &missed.document.id,
            &DocumentMetaUpdate {
                supersedes: Some(timing.document.id.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    let again = store
        .replace(
            &missed.document.id,
            1,
            &missed_html,
            None,
            &origin(Some("w1")),
        )
        .unwrap();
    let codes: Vec<WarningCode> = again.warnings.iter().map(|w| w.code).collect();
    assert_eq!(codes, [WarningCode::MissingSource]);
}
