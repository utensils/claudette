//! `doc.publish` / `doc.search` through the handler functions the IPC
//! dispatcher calls, on a temp database and temp blob folder.

use claudette::model::{AgentStatus, DocumentSource, Repository, Workspace, WorkspaceStatus};
use serde_json::{Value, json};

use super::*;

struct Fixture {
    dir: tempfile::TempDir,
    db_path: PathBuf,
    worktree: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let worktree = dir.path().join("wt").join("fix-bug");
        std::fs::create_dir_all(&worktree).unwrap();
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: dir.path().join("repo").display().to_string(),
            name: "repo1".into(),
            path_slug: "repo1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        db.insert_workspace(&Workspace {
            id: "w1".into(),
            repository_id: "r1".into(),
            name: "fix-bug".into(),
            branch_name: "claudette/fix-bug".into(),
            worktree_path: Some(worktree.display().to_string()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        })
        .unwrap();
        Self {
            dir,
            db_path,
            worktree,
        }
    }

    fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("documents")
    }

    fn publish(&self, params: Value) -> Result<(Value, DocumentChange), String> {
        publish(&self.db(), self.root(), params).map(|p| (p.value, p.change))
    }

    fn search(&self, params: Value) -> Result<Value, String> {
        search(&self.db(), self.root(), params)
    }
}

fn error_body(e: &str) -> Value {
    serde_json::from_str(e).unwrap_or_else(|_| panic!("not a JSON error body: {e}"))
}

#[test]
fn doc_methods_are_listed_in_the_ipc_methods() {
    for m in [PUBLISH, SEARCH, META, DECISIONS] {
        assert!(crate::ipc::METHODS.contains(&m), "{m} missing from METHODS");
    }
}

#[test]
fn paired_remote_devices_are_refused_every_doc_method() {
    for method in [PUBLISH, SEARCH, META, DECISIONS, "doc.anything_later"] {
        let err = check_caller(Caller::PairedRemote, method).unwrap_err();
        assert!(
            err.contains(method) && err.contains("local CLI"),
            "unclear refusal: {err}"
        );
        assert_eq!(check_caller(Caller::LocalCli, method), Ok(()));
    }
    // Nothing else changes for remote devices.
    for method in ["list_workspaces", "send_chat_message", "routine.list"] {
        assert_eq!(check_caller(Caller::PairedRemote, method), Ok(()));
    }
}

/// `capabilities` for a remote device does not advertise what it cannot call.
#[test]
fn capabilities_for_a_remote_device_hide_doc_methods() {
    let mut caps =
        json!({ "methods": ["capabilities", "doc.publish", "doc.search", "routine.list"] });
    hide_from_remote(&mut caps);
    assert_eq!(caps["methods"], json!(["capabilities", "routine.list"]));
}

/// The remote host can only reach the dispatcher through `dispatch_remote`,
/// which fixes the caller: `dispatch_method` is private to `ipc.rs`, so a
/// remote path cannot name `LocalCli` (the compiler enforces that). This
/// pins that the remote host really goes through it.
#[test]
fn the_remote_host_dispatches_only_through_dispatch_remote() {
    let remote = include_str!("../remote_host.rs");
    assert_eq!(remote.matches("ipc::dispatch_remote(").count(), 1);
    assert!(!remote.contains("dispatch_method"));
}

#[test]
fn warnings_come_through_the_handler_from_the_core() {
    let f = Fixture::new();
    let (value, _) = f
        .publish(json!({
            "html": "<script src=\"https://evil.example/x.js\"></script><p>hi</p>",
            "title": "Warn",
        }))
        .unwrap();
    let warnings = value["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0]["code"], "blocked_script_host");
    assert_eq!(warnings[0]["host"], "evil.example");
    assert!(!warnings[0]["message"].as_str().unwrap().is_empty());
}

#[test]
fn publish_creates_version_one_with_cli_provenance() {
    let f = Fixture::new();
    let (value, change) = f
        .publish(json!({
            "html": "<html><title>Flakes</title><p>run 1</p></html>",
            "title": "Nightly flake report",
            "tags": ["ci"],
            "description": "d",
            "cwd": f.worktree.join("src").display().to_string(),
        }))
        .unwrap();
    let id = value["id"].as_str().unwrap().to_string();
    assert_eq!(value["version"], 1);
    assert_eq!(value["url"], format!("claudette-doc://{id}/v1"));
    assert_eq!(value["title"], "Nightly flake report");
    assert_eq!(value["warnings"], json!([]));
    assert_eq!(change.document_id, id);
    assert_eq!(change.version, 1);
    assert_eq!(change.kind, DocumentChangeKind::Created);

    let db = f.db();
    let v = DocumentStore::new(&db, f.root())
        .get_version(&id, Some(1))
        .unwrap()
        .version;
    assert_eq!(v.source, DocumentSource::Cli);
    assert_eq!(v.author.harness.as_deref(), Some("CLI"));
    assert_eq!(v.author.workspace_id.as_deref(), Some("w1"));
    assert_eq!(v.author.repository_id.as_deref(), Some("r1"));
    assert_eq!(v.author.chat_session_id, None);
}

#[test]
fn provenance_is_empty_outside_a_workspace_and_never_taken_from_params() {
    let f = Fixture::new();
    let (value, _) = f
        .publish(json!({
            "html": "<p>x</p>", "title": "T", "cwd": f.dir.path().display().to_string(),
        }))
        .unwrap();
    let id = value["id"].as_str().unwrap();
    let db = f.db();
    let v = DocumentStore::new(&db, f.root())
        .get_version(id, Some(1))
        .unwrap()
        .version;
    assert_eq!(v.author.workspace_id, None);
    assert_eq!(v.author.harness.as_deref(), Some("CLI"));

    for forged in ["workspace_id", "harness", "source", "chat_session_id"] {
        let err = f
            .publish(json!({ "html": "<p>x</p>", "title": "T", forged: "w1" }))
            .unwrap_err();
        let body = error_body(&err);
        assert_eq!(body["error"], "invalid");
        assert!(body["message"].as_str().unwrap().contains(forged));
    }
}

#[test]
fn replace_without_a_base_lands_on_the_current_version() {
    let f = Fixture::new();
    let (v1, _) = f
        .publish(json!({ "html": "<p>a</p>", "title": "T" }))
        .unwrap();
    let id = v1["id"].as_str().unwrap();
    let (v2, c2) = f
        .publish(json!({ "html": "<p>b</p>", "id": id, "summary": "Tuesday run" }))
        .unwrap();
    let (v3, c3) = f.publish(json!({ "html": "<p>c</p>", "id": id })).unwrap();
    assert_eq!(
        (v2["version"].clone(), v3["version"].clone()),
        (json!(2), json!(3))
    );
    assert_eq!(
        v2["diff_from_previous"],
        json!({ "added": 1, "removed": 1 })
    );
    assert_eq!(
        (c2.kind, c3.kind),
        (DocumentChangeKind::Replaced, DocumentChangeKind::Replaced)
    );
    let db = f.db();
    let store = DocumentStore::new(&db, f.root());
    assert_eq!(
        store
            .get_version(id, Some(2))
            .unwrap()
            .version
            .change_summary
            .as_deref(),
        Some("Tuesday run")
    );
}

#[test]
fn a_stale_base_is_the_cores_conflict_and_saves_nothing() {
    let f = Fixture::new();
    let (v1, _) = f
        .publish(json!({ "html": "<p>a</p>", "title": "T" }))
        .unwrap();
    let id = v1["id"].as_str().unwrap();
    f.publish(json!({ "html": "<p>b</p>", "id": id })).unwrap();
    f.publish(json!({ "html": "<p>c</p>", "id": id })).unwrap();

    let err = f
        .publish(json!({ "html": "<p>d</p>", "id": id, "base_version": 1 }))
        .unwrap_err();
    let body = error_body(&err);
    assert_eq!(body["error"], "version_conflict");
    assert_eq!(body["base_version"], 1);
    assert_eq!(body["current_version"], 3);
    assert_eq!(body["changes_since"].as_array().unwrap().len(), 2);
    assert_eq!(body["diff_summary"], "+1 \u{2212}1");
    let db = f.db();
    assert_eq!(
        DocumentStore::new(&db, f.root())
            .get(id)
            .unwrap()
            .current_version,
        3
    );

    // The right base succeeds.
    let (ok, _) = f
        .publish(json!({ "html": "<p>d</p>", "id": id, "base_version": 3 }))
        .unwrap();
    assert_eq!(ok["version"], 4);
}

#[test]
fn base_version_without_an_id_and_metadata_with_an_id_are_refused() {
    let f = Fixture::new();
    let err = f
        .publish(json!({ "html": "<p>a</p>", "title": "T", "base_version": 1 }))
        .unwrap_err();
    assert_eq!(error_body(&err)["field"], "base_version");
    let (v1, _) = f
        .publish(json!({ "html": "<p>a</p>", "title": "T" }))
        .unwrap();
    let err = f
        .publish(json!({ "html": "<p>b</p>", "id": v1["id"], "tags": ["x"] }))
        .unwrap_err();
    assert_eq!(error_body(&err)["error"], "invalid");
}

#[test]
fn html_at_the_limit_is_saved_and_one_byte_over_is_refused() {
    let f = Fixture::new();
    let limit = claudette::documents::rules::MAX_HTML_BYTES;
    let pad = |n: usize| format!("<p>{}</p>", "a".repeat(n - "<p></p>".len()));
    let (ok, _) = f
        .publish(json!({ "html": pad(limit), "title": "Big" }))
        .unwrap();
    assert_eq!(ok["version"], 1);
    let err = f
        .publish(json!({ "html": pad(limit + 1), "title": "Bigger" }))
        .unwrap_err();
    let body = error_body(&err);
    assert_eq!(
        (body["error"].as_str(), body["field"].as_str()),
        (Some("invalid"), Some("html"))
    );
}

#[test]
fn switched_off_blocks_publish_but_not_search() {
    let f = Fixture::new();
    let (v1, _) = f
        .publish(json!({ "html": "<p>flaky tests</p>", "title": "Flakes", "tags": ["ci"] }))
        .unwrap();
    settings::set_documents_enabled(&f.db(), false).unwrap();

    let err = f
        .publish(json!({ "html": "<p>x</p>", "title": "T" }))
        .unwrap_err();
    assert_eq!(error_body(&err)["error"], "documents_disabled");

    let found = f
        .search(json!({ "query": "flaky", "tags": ["ci"] }))
        .unwrap();
    assert_eq!(found["count"], 1);
    assert_eq!(found["scope"], "all");
    assert_eq!(found["results"][0]["id"], v1["id"]);
    assert_eq!(
        found["results"][0]["url"],
        format!("claudette-doc://{}/v1", v1["id"].as_str().unwrap())
    );
    assert_eq!(
        f.search(json!({ "query": "flaky", "tags": ["other"] }))
            .unwrap()["count"],
        0
    );
    assert_eq!(f.search(Value::Null).unwrap()["count"], 1);
}

#[test]
fn two_unbased_publishes_both_land_as_distinct_versions() {
    let f = Fixture::new();
    let (v1, _) = f
        .publish(json!({ "html": "<p>a</p>", "title": "T" }))
        .unwrap();
    let id = v1["id"].as_str().unwrap().to_string();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = ["b", "c"]
        .into_iter()
        .map(|text| {
            let (db_path, root, id, barrier) =
                (f.db_path.clone(), f.root(), id.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = Database::open(&db_path).unwrap();
                barrier.wait();
                publish(
                    &db,
                    root,
                    json!({ "html": format!("<p>{text}</p>"), "id": id }),
                )
            })
        })
        .collect();
    let mut versions: Vec<u64> = handles
        .into_iter()
        .map(|h| {
            h.join().unwrap().unwrap().value["version"]
                .as_u64()
                .unwrap()
        })
        .collect();
    versions.sort();
    assert_eq!(versions, [2, 3]);
}

#[test]
fn the_deepest_containing_worktree_wins_and_siblings_do_not_match() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().join("app");
    let inner = outer.join("nested");
    let sibling = dir.path().join("app-2");
    for p in [&inner, &sibling] {
        std::fs::create_dir_all(p).unwrap();
    }
    let (o, i, s) = (
        outer.display().to_string(),
        inner.display().to_string(),
        sibling.display().to_string(),
    );
    let all = [
        ("outer", o.as_str()),
        ("inner", i.as_str()),
        ("sib", s.as_str()),
    ];
    assert_eq!(workspace_for_cwd(&all, &inner.join("x")), Some("inner"));
    assert_eq!(workspace_for_cwd(&all, &outer), Some("outer"));
    assert_eq!(workspace_for_cwd(&all[..1], &sibling), None);
    assert_eq!(workspace_for_cwd(&all[..1], dir.path()), None);
}

/// `doc.meta` runs the agent rules in the core: asking for `accepted`
/// records a proposal and leaves the status, `superseded` is refused, and
/// the metadata is set and returned.
#[test]
fn the_cli_cannot_accept_through_doc_meta() {
    let f = Fixture::new();
    let (created, _) = f
        .publish(json!({ "html": "<p>x</p>", "title": "Plan" }))
        .unwrap();
    let id = created["id"].as_str().unwrap();

    let (r, change) = meta(
        &f.db(),
        f.root(),
        json!({
            "id": id,
            "status": "accepted",
            "for": "Ops",
            "reviewers": ["Sam"],
            "links": [{ "kind": "url", "target": "https://example.com" }],
        }),
    )
    .unwrap();
    assert_eq!(r["status"], "draft");
    assert_eq!(r["proposed_status"], "accepted");
    assert_eq!(r["for"], "Ops");
    assert!(
        r["notice"]
            .as_str()
            .unwrap()
            .contains("Only the user can accept")
    );
    assert_eq!(change.kind, DocumentChangeKind::Meta);

    let err = meta(
        &f.db(),
        f.root(),
        json!({ "id": id, "status": "superseded" }),
    )
    .unwrap_err();
    assert_eq!(error_body(&err)["field"], "status");
    let err = meta(&f.db(), f.root(), json!({ "id": id })).unwrap_err();
    assert_eq!(error_body(&err)["error"], "invalid");
    let err = meta(&f.db(), f.root(), json!({ "id": id, "accepted_at": "now" })).unwrap_err();
    assert_eq!(error_body(&err)["field"], "params");

    let doc = DocumentStore::new(&f.db(), f.root()).get(id).unwrap();
    assert_eq!(doc.status, claudette::model::DocumentStatus::Draft);
    assert_eq!(doc.accepted_at, None);
}

/// Accept is a GUI command only: neither the IPC router, the document IPC
/// handler nor the remote host names it or calls the store's accept, and no
/// IPC method is about accepting.
#[test]
fn accept_is_not_reachable_over_ipc_or_remote() {
    for (name, src) in [
        ("ipc.rs", include_str!("../ipc.rs")),
        ("ipc_documents.rs", include_str!("../ipc_documents.rs")),
        ("remote_host.rs", include_str!("../remote_host.rs")),
        (
            "src-server handler.rs",
            include_str!("../../../src-server/src/handler.rs"),
        ),
    ] {
        assert!(
            !src.contains("documents_accept"),
            "{name} names documents_accept"
        );
        // A socket's `.accept()` takes no argument; the store's takes an id.
        assert_eq!(
            src.matches(".accept(").count(),
            src.matches(".accept()").count(),
            "{name} calls an accept with an argument"
        );
    }
    assert!(
        crate::ipc::METHODS.iter().all(|m| !m.contains("accept")),
        "an IPC method mentions accept"
    );
}

/// Behaviour, not source text: an accept-shaped method changes nothing for
/// either caller. A paired remote device is refused at the caller gate; the
/// local CLI reaches the `doc.*` router (every `doc.` method goes there) and
/// gets "Unknown method", and the document stays a draft.
#[test]
fn an_accept_method_is_refused_for_every_caller() {
    let f = Fixture::new();
    let (created, _) = f
        .publish(json!({ "html": "<p>x</p>", "title": "Plan" }))
        .unwrap();
    let id = created["id"].as_str().unwrap();
    for method in ["doc.accept", "doc.accept_document", "documents_accept"] {
        let params = json!({ "id": id, "expected_version": 1 });
        if is_document_method(method) {
            assert!(
                check_caller(Caller::PairedRemote, method).is_err(),
                "{method}"
            );
            assert_eq!(check_caller(Caller::LocalCli, method), Ok(()));
            let err = route(&f.db(), f.root(), method, params).unwrap_err();
            assert!(err.contains("Unknown method"), "{method}: {err}");
        } else {
            // Not a doc method: the main dispatcher has no arm for it.
            assert!(!crate::ipc::METHODS.contains(&method));
        }
    }
    let doc = DocumentStore::new(&f.db(), f.root()).get(id).unwrap();
    assert_eq!(doc.status, claudette::model::DocumentStatus::Draft);
    assert_eq!(doc.accepted_at, None);
}

/// A fake `.env` value and a fake GitHub token, built from pieces so no
/// scanner finds a token in the repository.
fn fake_env_value() -> String {
    ["fake-", "env-", "value-", "42"].concat()
}

fn fake_github_token() -> String {
    ["gh", "p_", &"Fake0".repeat(8)].concat()
}

fn assert_no_slice(secret: &str, text: &str) {
    let chars: Vec<char> = secret.chars().collect();
    for w in chars.windows(6) {
        let slice: String = w.iter().collect();
        assert!(!text.contains(&slice), "output holds {slice:?}");
    }
}

#[test]
fn a_secret_refuses_the_publish_and_saves_nothing() {
    let f = Fixture::new();
    let token = fake_github_token();
    let err = f
        .publish(json!({ "html": format!("<p>a</p>\n<p>{token}</p>"), "title": "T" }))
        .unwrap_err();
    let body = error_body(&err);
    assert_eq!(body["error"], "secret_detected");
    assert_eq!(body["secret_kind"], "github_token");
    assert_eq!(body["line"], 2);
    assert_no_slice(&token, &err);
    let all = f.search(json!({})).unwrap();
    assert_eq!(all["count"], 0, "nothing was saved: {all}");
}

#[test]
fn an_env_value_refuses_only_inside_its_workspace() {
    let f = Fixture::new();
    let value = fake_env_value();
    std::fs::write(f.worktree.join(".env"), format!("SECRET={value}\n")).unwrap();
    let html = format!("<p>{value}</p>");
    let inside = f
        .publish(json!({ "html": html, "title": "T", "cwd": f.worktree.join("src").display().to_string() }))
        .unwrap_err();
    assert_eq!(error_body(&inside)["error"], "secret_detected");
    assert_eq!(error_body(&inside)["secret_kind"], "env_value");
    assert_no_slice(&value, &inside);
    // From outside any workspace there is no .env to match.
    let outside = f.dir.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();
    f.publish(json!({ "html": html, "title": "T", "cwd": outside.display().to_string() }))
        .unwrap();
}

/// `doc.decisions` lists the decisions of every document, filters by
/// status, and refuses unknown params; `doc.search` is unchanged.
#[test]
fn doc_decisions_lists_decisions_through_the_router() {
    let f = Fixture::new();
    let html = format!(
        "<script type=\"application/json\" id=\"d\">{}</script><cd-decision src=\"#d\"></cd-decision>",
        json!({ "decided": "Use SQLite", "because": "embedded" })
    );
    let (published, _) = f.publish(json!({ "html": html, "title": "Plan" })).unwrap();
    let (value, announce) =
        route(&f.db(), f.root(), DECISIONS, json!({ "query": "sqlite" })).unwrap();
    assert!(announce.is_none());
    assert_eq!(
        (value["kind"].as_str(), value["scope"].as_str()),
        (Some("decisions"), Some("all"))
    );
    assert_eq!(value["results"][0]["decided"], "Use SQLite");
    assert_eq!(value["results"][0]["document"]["id"], published["id"]);
    assert_eq!(value["results"][0]["written_by"], "CLI");

    let accepted = decisions(&f.db(), f.root(), json!({ "status": "accepted" })).unwrap();
    assert_eq!(accepted["count"], 0);
    let err = decisions(&f.db(), f.root(), json!({ "kind": "x" })).unwrap_err();
    assert_eq!(error_body(&err)["error"], "invalid");
    assert!(f.search(json!({})).unwrap().get("kind").is_none());
}

/// Factory IPC dispatch runs before [`check_caller`], which is only safe
/// while no factory method is a `doc.*` method.
#[test]
fn no_factory_ipc_method_is_a_doc_method() {
    let factory = crate::commands::factory::ipc::METHODS
        .iter()
        .chain(crate::commands::factory::start::ipc_methods());
    for method in factory {
        assert!(!method.starts_with("doc."), "{method}");
    }
}
