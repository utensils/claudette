//! The `doc_*` tools end to end inside the crate: the stdio server loop
//! (configured from the env the launch entry carries) talks over a real
//! bridge socket to a sink that runs [`crate::agent_mcp::documents::handle`]
//! on a temp database and temp blob folder. One test per invariant.
//!
//! The per-harness launch tests live in `tests/agent_mcp_harness_reach.rs`.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};

use super::*;
use crate::agent_mcp::bridge::{BridgeHandle, McpBridgeSession, Sink};
use crate::agent_mcp::documents::{
    DocCallContext, DocumentChange, DocumentChangeKind, handle as handle_document,
};
use crate::agent_mcp::launch::{ServerFeatures, server_entry};
use crate::agent_mcp::protocol::BridgeResponse;
use crate::agent_mcp::server::{ServerConfig, serve};
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};

/// A sink like the app's: identity from its own fields, a fresh
/// `Database` per call on a blocking thread, and a record of the changes
/// the app would emit as `document-changed`.
struct DocSink {
    db_path: PathBuf,
    root: PathBuf,
    ctx: DocCallContext,
    calls: AtomicU32,
    changes: Mutex<Vec<DocumentChange>>,
}

impl Sink for DocSink {
    fn handle(
        &self,
        payload: BridgePayload,
    ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (db_path, root, ctx) = (self.db_path.clone(), self.root.clone(), self.ctx.clone());
            let out = tokio::task::spawn_blocking(move || {
                let db = Database::open(&db_path).unwrap();
                handle_document(&db, root, &ctx, payload)
            })
            .await
            .unwrap();
            if let Some(change) = out.change {
                self.changes.lock().unwrap().push(change);
            }
            out.response
        })
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    db_path: PathBuf,
    sink: Arc<DocSink>,
    session: McpBridgeSession,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
        let chat_session_id = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let sink = Arc::new(DocSink {
            db_path: db_path.clone(),
            root: dir.path().join("documents"),
            ctx: DocCallContext {
                harness: "claude_code".into(),
                workspace_id: "w1".into(),
                chat_session_id,
                chat_message_id: Some("m1".into()),
            },
            calls: AtomicU32::new(0),
            changes: Mutex::new(Vec::new()),
        });
        let session = McpBridgeSession::start(Arc::clone(&sink)).await.unwrap();
        Self {
            _dir: dir,
            db_path,
            sink,
            session,
        }
    }

    fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }

    async fn client(&self, documents: bool) -> Client {
        Client::start(self.session.handle(), documents).await
    }

    fn kinds(&self) -> Vec<DocumentChangeKind> {
        self.sink
            .changes
            .lock()
            .unwrap()
            .iter()
            .map(|c| c.kind)
            .collect()
    }
}

/// The server config as the child reads it from the launch entry's env.
fn config_from_entry(handle: &BridgeHandle, documents: bool) -> ServerConfig {
    let entry = server_entry(
        "/app",
        handle,
        ServerFeatures {
            interaction: false,
            documents,
        },
    );
    ServerConfig::from_lookup(|k| entry["env"][k].as_str().map(String::from)).unwrap()
}

/// One line in, one line out, against a running `serve` loop.
struct Client {
    tx: DuplexStream,
    rx: BufReader<DuplexStream>,
    next_id: u64,
}

impl Client {
    async fn start(handle: &BridgeHandle, documents: bool) -> Self {
        let config = config_from_entry(handle, documents);
        let (tx, server_in) = duplex(1 << 20);
        let (mut server_out, rx) = duplex(1 << 20);
        tokio::spawn(async move {
            serve(BufReader::new(server_in), &mut server_out, &config)
                .await
                .unwrap();
        });
        Self {
            tx,
            rx: BufReader::new(rx),
            next_id: 1,
        }
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let mut line =
            json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        line.push('\n');
        self.tx.write_all(line.as_bytes()).await.unwrap();
        let mut out = String::new();
        self.rx.read_line(&mut out).await.unwrap();
        let resp: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(resp["id"], id);
        resp
    }

    async fn tool_names(&mut self) -> Vec<String> {
        let r = self.request("tools/list", json!({})).await;
        r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    /// The `result` of a tools/call.
    async fn call(&mut self, name: &str, args: Value) -> Value {
        let r = self
            .request("tools/call", json!({ "name": name, "arguments": args }))
            .await;
        r["result"].clone()
    }

    /// A successful call's JSON block.
    async fn ok(&mut self, name: &str, args: Value) -> Value {
        let result = self.call(name, args).await;
        assert_eq!(result["isError"], false, "{name}: {result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// A failed call's error body.
    async fn err(&mut self, name: &str, args: Value) -> Value {
        let result = self.call(name, args).await;
        assert_eq!(result["isError"], true, "{name}: {result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn create(&mut self, html: &str) -> String {
        let r = self
            .ok(DOC_CREATE, json!({ "title": "Plan", "html": html }))
            .await;
        r["id"].as_str().unwrap().to_string()
    }
}

fn names_in(list: &[String]) -> Vec<&str> {
    NAMES
        .iter()
        .copied()
        .filter(|n| list.iter().any(|l| l == n))
        .collect()
}

#[tokio::test]
async fn tools_list_shows_the_eight_tools_only_when_the_env_gate_is_on() {
    let f = Fixture::new().await;
    let on = f.client(true).await.tool_names().await;
    assert_eq!(names_in(&on), NAMES.to_vec());
    let off = f.client(false).await.tool_names().await;
    assert!(names_in(&off).is_empty(), "{off:?}");
    // The base tools stay either way.
    assert!(off.iter().any(|n| n == "send_to_user"));
}

#[tokio::test]
async fn a_call_while_the_env_gate_is_off_never_reaches_the_parent() {
    let f = Fixture::new().await;
    let mut c = f.client(false).await;
    // The same tool error the parent gives, not a JSON-RPC error.
    let body = c
        .err(
            DOC_CREATE,
            json!({ "title": "T", "html": "<p>x</p>", "change_summary": "x" }),
        )
        .await;
    assert_eq!(body["error"], "documents_disabled", "{body}");
    assert_eq!(f.sink.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_parent_refuses_every_tool_once_documents_are_turned_off() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    // Launched while enabled, then switched off in Settings.
    crate::documents::settings::set_documents_enabled(&f.db(), false).unwrap();
    let calls = [
        (DOC_SEARCH, json!({})),
        (DOC_GUIDE, json!({})),
        (DOC_CREATE, json!({ "title": "T", "html": "<p>x</p>" })),
        (
            DOC_EDIT,
            json!({ "id": "d", "base_version": 1, "edits": [{ "old_string": "a", "new_string": "b" }], "change_summary": "s" }),
        ),
        (
            DOC_REPLACE,
            json!({ "id": "d", "base_version": 1, "html": "<p>y</p>", "change_summary": "s" }),
        ),
        (DOC_GET, json!({ "id": "d" })),
        (DOC_VERSIONS, json!({ "id": "d" })),
        (DOC_UPDATE_META, json!({ "id": "d", "title": "New" })),
    ];
    for (name, args) in calls {
        let body = c.err(name, args).await;
        assert_eq!(body["error"], "documents_disabled", "{name}: {body}");
    }
    assert_eq!(f.sink.calls.load(Ordering::SeqCst), 8);
    assert!(f.kinds().is_empty());
}

#[cfg(not(windows))]
#[tokio::test]
async fn every_tool_round_trips_to_a_real_database() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;

    let guide = c.call(DOC_GUIDE, json!({})).await;
    assert_eq!(guide["isError"], false);
    let meta: Value = serde_json::from_str(guide["content"][0]["text"].as_str().unwrap()).unwrap();
    let bundle =
        crate::documents::guide::bundle(&crate::documents::settings::cdn_allowlist(&f.db()));
    assert_eq!(meta["cdn_allowlist"], json!(bundle.cdn_allowlist));
    assert_eq!(guide["content"][1]["text"], bundle.guide_markdown.as_str());
    assert_eq!(guide["content"][2]["text"], bundle.theme_css.as_str());

    let created = c
        .ok(
            DOC_CREATE,
            json!({
                "title": "Release plan",
                "html": "<h1>Plan</h1>\n<p>alpha</p>\n<script src=\"https://evil.example/x.js\"></script>",
                "description": "What ships",
                "tags": ["release"]
            }),
        )
        .await;
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["version"], 1);
    assert_eq!(created["url"], format!("claudette-doc://{id}/v1"));
    assert_eq!(created["warnings"][0]["host"], "evil.example");
    assert!(
        created["message"]
            .as_str()
            .unwrap()
            .contains("base_version 1")
    );

    let got = c.call(DOC_GET, json!({ "id": id })).await;
    let meta: Value = serde_json::from_str(got["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(meta["current_version"], 1);
    assert_eq!(meta["truncated"], false);
    // The HTML arrives verbatim in its own block, not JSON-escaped.
    assert!(
        got["content"][1]["text"]
            .as_str()
            .unwrap()
            .starts_with("<h1>Plan</h1>\n<p>alpha</p>")
    );

    let edited = c
        .ok(
            DOC_EDIT,
            json!({ "id": id, "base_version": 1, "edits": [{ "old_string": "alpha", "new_string": "beta" }], "change_summary": "rename" }),
        )
        .await;
    assert_eq!(edited["version"], 2);
    assert_eq!(edited["diff_from_previous"]["added"], 1);

    let replaced = c
        .ok(
            DOC_REPLACE,
            json!({ "id": id, "base_version": 2, "html": "<h1>Plan</h1>\n<p>gamma</p>", "change_summary": "rewrite" }),
        )
        .await;
    assert_eq!(replaced["version"], 3);
    assert_eq!(replaced["warnings"], json!([]));

    let meta = c
        .ok(
            DOC_UPDATE_META,
            json!({ "id": id, "title": "Ship plan", "tags": ["a", "b"] }),
        )
        .await;
    assert_eq!(meta["version"], 3, "metadata creates no version");
    assert_eq!(meta["tags"], json!(["a", "b"]));
    assert_eq!(meta["warnings"], json!([]));

    let versions = c.ok(DOC_VERSIONS, json!({ "id": id })).await;
    let numbers: Vec<u64> = versions["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["number"].as_u64().unwrap())
        .collect();
    assert_eq!(numbers, vec![3, 2, 1]);
    assert_eq!(versions["versions"][0]["change_summary"], "rewrite");
    assert_eq!(versions["warnings"], json!([]));

    let hits = c.ok(DOC_SEARCH, json!({ "query": "gamma" })).await;
    assert_eq!(hits["count"], 1, "{hits}");
    assert_eq!(hits["results"][0]["id"], id.as_str());
    let none = c.ok(DOC_SEARCH, json!({ "query": "alpha" })).await;
    assert_eq!(none["count"], 0);

    assert_eq!(
        f.kinds(),
        vec![
            DocumentChangeKind::Created,
            DocumentChangeKind::Edited,
            DocumentChangeKind::Replaced,
            DocumentChangeKind::Meta,
        ]
    );
    let changes = f.sink.changes.lock().unwrap().clone();
    assert!(changes.iter().all(|c| c.document_id == id));
    assert_eq!(
        changes.iter().map(|c| c.version).collect::<Vec<_>>(),
        vec![1, 2, 3, 3]
    );
}

#[cfg(not(windows))]
#[tokio::test]
async fn a_stale_base_returns_the_conflict_and_saves_nothing() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>one</p>").await;
    c.ok(
        DOC_REPLACE,
        json!({ "id": id, "base_version": 1, "html": "<p>two</p>\n<p>more</p>", "change_summary": "second" }),
    )
    .await;

    let edit = c
        .err(
            DOC_EDIT,
            json!({ "id": id, "base_version": 1, "edits": [{ "old_string": "one", "new_string": "uno" }], "change_summary": "late" }),
        )
        .await;
    let replace = c
        .err(
            DOC_REPLACE,
            json!({ "id": id, "base_version": 1, "html": "<p>uno</p>", "change_summary": "late" }),
        )
        .await;
    for body in [&edit, &replace] {
        assert_eq!(body["error"], "version_conflict", "{body}");
        assert_eq!(body["base_version"], 1);
        assert_eq!(body["current_version"], 2);
        assert_eq!(body["changes_since"][0]["number"], 2);
        assert_eq!(body["changes_since"][0]["change_summary"], "second");
        assert_eq!(body["changes_since"][0]["author"]["harness"], "claude_code");
        assert_eq!(body["diff_summary"], "+2 \u{2212}1");
        let hint = body["hint"].as_str().unwrap();
        assert!(
            hint.contains("doc_get") && hint.contains("base_version 2"),
            "{hint}"
        );
    }
    let versions = c.ok(DOC_VERSIONS, json!({ "id": id })).await;
    assert_eq!(versions["current_version"], 2);
}

#[cfg(not(windows))]
#[tokio::test]
async fn a_failed_edit_names_the_index_and_match_count_and_saves_nothing() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>a</p><p>a</p><p>b</p>").await;
    let body = c
        .err(
            DOC_EDIT,
            json!({ "id": id, "base_version": 1, "edits": [
                { "old_string": "<p>b</p>", "new_string": "<p>c</p>" },
                { "old_string": "<p>a</p>", "new_string": "<p>z</p>" }
            ], "change_summary": "s" }),
        )
        .await;
    assert_eq!(body["error"], "edit_failed");
    assert_eq!(body["index"], 1);
    assert_eq!(body["matches"], 2);
    assert!(body["hint"].as_str().unwrap().contains("doc_get"));

    let got = c.call(DOC_GET, json!({ "id": id })).await;
    assert_eq!(got["content"][1]["text"], "<p>a</p><p>a</p><p>b</p>");
    assert_eq!(f.kinds(), vec![DocumentChangeKind::Created]);
}

#[cfg(not(windows))]
#[tokio::test]
async fn a_five_megabyte_document_crosses_the_bridge_both_ways() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    // Exactly the limit, with multi-byte characters, quotes and newlines
    // that JSON escapes on every hop.
    let unit = "<p class=\"x\">caf\u{e9} \u{1f600}</p>\n";
    let mut html = unit.repeat(crate::documents::rules::MAX_HTML_BYTES / unit.len());
    html.push_str(&"x".repeat(crate::documents::rules::MAX_HTML_BYTES - html.len()));
    assert_eq!(html.len(), crate::documents::rules::MAX_HTML_BYTES);

    let id = c.create(&html).await;

    let whole = c
        .call(
            DOC_GET,
            json!({ "id": id, "max_bytes": crate::documents::rules::MAX_HTML_BYTES }),
        )
        .await;
    assert_eq!(whole["content"][1]["text"].as_str().unwrap(), html);

    // Paging reassembles the same bytes.
    let (mut offset, mut joined) = (0u64, String::new());
    loop {
        let r = c
            .call(
                DOC_GET,
                json!({ "id": id, "offset": offset, "version": 1, "max_bytes": 1_000_003 }),
            )
            .await;
        let meta: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        joined.push_str(r["content"][1]["text"].as_str().unwrap());
        match meta["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(joined, html);
}

#[tokio::test]
async fn html_over_the_limit_is_refused_before_the_bridge() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let html = "x".repeat(crate::documents::rules::MAX_HTML_BYTES + 1);
    let body = c
        .err(DOC_CREATE, json!({ "title": "Big", "html": html }))
        .await;
    assert_eq!(body["error"], "invalid");
    assert_eq!(body["field"], "html");
    assert!(body["message"].as_str().unwrap().contains("5000000"));
    assert_eq!(f.sink.calls.load(Ordering::SeqCst), 0);
}

#[cfg(not(windows))]
#[tokio::test]
async fn doc_get_pages_on_character_boundaries() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let html = "<p>\u{e9}\u{e9}\u{1f600}</p>";
    let id = c.create(html).await;
    let (mut offset, mut pieces) = (0u64, Vec::new());
    loop {
        let r = c
            .call(
                DOC_GET,
                json!({ "id": id, "offset": offset, "version": 1, "max_bytes": 2 }),
            )
            .await;
        let meta: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(meta["truncated"], true);
        if offset == 0 {
            let message = meta["message"].as_str().unwrap();
            assert!(message.contains("offset 2, version 1"), "{message}");
            assert_eq!(
                meta["next_call"],
                json!({ "id": id, "offset": 2, "version": 1 })
            );
            assert!(message.contains("full HTML"), "{message}");
        }
        pieces.push(r["content"][1]["text"].as_str().unwrap().to_string());
        match meta["next_offset"].as_u64() {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(pieces.concat(), html);
    // A character wider than `max_bytes` still comes back whole.
    assert!(pieces.contains(&"\u{1f600}".to_string()), "{pieces:?}");
    // At or past the end is an error, never an empty block.
    let body = c
        .err(
            DOC_GET,
            json!({ "id": id, "offset": html.len(), "version": 1 }),
        )
        .await;
    assert_eq!(body["error"], "invalid");
    assert_eq!(body["field"], "offset");
}

#[cfg(not(windows))]
#[tokio::test]
async fn arguments_cannot_set_harness_workspace_session_or_chat_link() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let valid = [
        (DOC_SEARCH, json!({})),
        (DOC_GUIDE, json!({})),
        (DOC_CREATE, json!({ "title": "T", "html": "<p>x</p>" })),
        (
            DOC_EDIT,
            json!({ "id": "d", "base_version": 1, "edits": [{ "old_string": "a", "new_string": "b" }], "change_summary": "s" }),
        ),
        (
            DOC_REPLACE,
            json!({ "id": "d", "base_version": 1, "html": "<p>y</p>", "change_summary": "s" }),
        ),
        (DOC_GET, json!({ "id": "d" })),
        (DOC_VERSIONS, json!({ "id": "d" })),
        (DOC_UPDATE_META, json!({ "id": "d" })),
    ];
    assert_eq!(valid.len(), NAMES.len());
    for (tool, args) in valid {
        for key in [
            "harness",
            "workspace_id",
            "repository_id",
            "chat_session_id",
            "session_id",
            "chat_message_id",
            "source",
        ] {
            let mut forged = args.clone();
            forged[key] = json!("forged");
            let body = c.err(tool, forged).await;
            assert_eq!(body["error"], "invalid", "{tool} {key}: {body}");
            assert!(body["message"].as_str().unwrap().contains(key), "{body}");
        }
    }
    assert_eq!(f.sink.calls.load(Ordering::SeqCst), 0);

    // What is stored comes from the sink.
    let id = c.create("<p>x</p>").await;
    let db = f.db();
    let store = crate::documents::store::DocumentStore::new(&db, f.sink.root.clone());
    let p = store.get(&id).unwrap().provenance;
    assert_eq!(p.harness.as_deref(), Some("claude_code"));
    assert_eq!(p.workspace_id.as_deref(), Some("w1"));
    assert_eq!(p.repository_id.as_deref(), Some("r1"));
    assert_eq!(p.chat_session_id, Some(f.sink.ctx.chat_session_id.clone()));
    assert_eq!(p.chat_message_id.as_deref(), Some("m1"));
}

#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_edits_on_one_base_through_the_bridge_exactly_one_wins() {
    let f = Fixture::new().await;
    let id = f.client(true).await.create("<p>start</p>").await;
    let mut a = f.client(true).await;
    let mut b = f.client(true).await;
    let edit = |to: &str| json!({ "id": id, "base_version": 1, "edits": [{ "old_string": "start", "new_string": to }], "change_summary": to });
    let (ra, rb) = tokio::join!(
        a.call(DOC_EDIT, edit("left")),
        b.call(DOC_EDIT, edit("right"))
    );
    let mut errors = Vec::new();
    let mut wins = 0;
    for r in [ra, rb] {
        if r["isError"] == true {
            let body: Value =
                serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
            errors.push(body["error"].as_str().unwrap().to_string());
        } else {
            wins += 1;
        }
    }
    assert_eq!(wins, 1);
    assert_eq!(errors, vec!["version_conflict"]);
    assert_eq!(f.kinds().len(), 2, "one create, one edit");
}

#[cfg(windows)]
#[tokio::test]
async fn documents_are_refused_on_windows() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let body = c
        .err(DOC_CREATE, json!({ "title": "T", "html": "<p>x</p>" }))
        .await;
    assert_eq!(body["error"], "documents_disabled");
    assert_eq!(body["reason"], "platform");
}

/// The schemas use only keywords every harness keeps: Codex's converter
/// keeps these and drops others silently; Gemini-family clients reject or
/// strip some (`additionalProperties`, `$schema`).
#[test]
fn schemas_use_only_portable_keywords() {
    fn walk(schema: &Value, path: &str) {
        let obj = schema.as_object().unwrap_or_else(|| panic!("{path}"));
        for (key, value) in obj {
            assert!(
                [
                    "type",
                    "description",
                    "properties",
                    "required",
                    "items",
                    "enum"
                ]
                .contains(&key.as_str()),
                "{path}: keyword {key:?}"
            );
            match key.as_str() {
                "properties" => {
                    for (name, prop) in value.as_object().unwrap() {
                        walk(prop, &format!("{path}.{name}"));
                    }
                }
                "items" => walk(value, &format!("{path}[]")),
                _ => {}
            }
        }
    }
    let defs = definitions();
    assert_eq!(defs.len(), NAMES.len());
    for (def, name) in defs.iter().zip(NAMES) {
        assert_eq!(def["name"], name);
        walk(&def["inputSchema"], name);
    }
    // Codex prompts for unannotated tools; reads must say read-only.
    for (def, name) in defs.iter().zip(NAMES) {
        let read_only = [DOC_SEARCH, DOC_GUIDE, DOC_GET, DOC_VERSIONS].contains(&name);
        assert_eq!(def["annotations"]["readOnlyHint"], read_only, "{name}");
        assert_eq!(def["annotations"]["openWorldHint"], false, "{name}");
        // Content writes keep history; metadata edits overwrite in place.
        let destructive = match name {
            DOC_CREATE | DOC_EDIT | DOC_REPLACE => json!(false),
            DOC_UPDATE_META => json!(true),
            _ => Value::Null,
        };
        assert_eq!(def["annotations"]["destructiveHint"], destructive, "{name}");
    }
    let edits = &defs[3]["inputSchema"]["properties"]["edits"];
    assert_eq!(
        edits["items"]["required"],
        json!(["old_string", "new_string"])
    );
}

/// Custom providers run on the Claude Code harness, so they reach the doc
/// tools through `--mcp-config`; custom ACP agents use the same ACP
/// translation as Antigravity.
#[test]
fn custom_providers_use_the_claude_code_or_acp_paths() {
    use crate::agent_backend::{AgentBackendKind, AgentBackendRuntimeHarness};
    for kind in [
        AgentBackendKind::CustomAnthropic,
        AgentBackendKind::CustomOpenAi,
        AgentBackendKind::OpenAiApi,
        AgentBackendKind::Ollama,
        AgentBackendKind::CodexSubscription,
    ] {
        assert_eq!(
            kind.default_harness(),
            AgentBackendRuntimeHarness::ClaudeCode,
            "{kind:?}"
        );
        assert_eq!(
            kind.available_harnesses(),
            &[AgentBackendRuntimeHarness::ClaudeCode]
        );
    }
    assert_eq!(
        AgentBackendKind::CustomAcp.available_harnesses(),
        &[AgentBackendRuntimeHarness::Acp]
    );
}

#[test]
fn doc_payloads_round_trip_with_their_kind_tag() {
    use crate::agent_mcp::protocol::BridgeRequest;
    let req = BridgeRequest {
        token: "t".into(),
        payload: BridgePayload::DocEdit(DocEditArgs {
            id: "d".into(),
            base_version: 2,
            edits: vec![DocumentEdit {
                old_string: "a".into(),
                new_string: "b".into(),
            }],
            change_summary: "s".into(),
        }),
    };
    let s = serde_json::to_string(&req).unwrap();
    assert!(s.contains("\"kind\":\"doc_edit\""), "{s}");
    let back: BridgeRequest = serde_json::from_str(&s).unwrap();
    assert!(matches!(back.payload, BridgePayload::DocEdit(a) if a.base_version == 2));
}

/// `doc_search`'s `kind` argument cannot collide with the payload's own
/// `kind` tag on the bridge.
#[test]
fn doc_search_kind_crosses_the_bridge() {
    use crate::agent_mcp::protocol::BridgeRequest;
    let payload = parse(
        DOC_SEARCH,
        json!({ "kind": "decisions", "query": "sqlite" }),
    )
    .unwrap();
    let s = serde_json::to_string(&BridgeRequest {
        token: "t".into(),
        payload,
    })
    .unwrap();
    let back: BridgeRequest = serde_json::from_str(&s).unwrap();
    assert!(
        matches!(back.payload, BridgePayload::DocSearch(a) if a.kind == Some(DocSearchKind::Decisions)),
        "{s}"
    );
}

/// Every page of a paged read comes from one version, even when another
/// session writes between pages; an unpinned follow-up page is refused.
#[cfg(not(windows))]
#[tokio::test]
async fn paged_reads_stay_on_one_version() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let v1 = "<p>first half</p>\n<p>second half</p>";
    let id = c.create(v1).await;

    let page = c.call(DOC_GET, json!({ "id": id, "max_bytes": 18 })).await;
    let meta: Value = serde_json::from_str(page["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(meta["version"], 1);
    let next = meta["next_call"].clone();
    assert_eq!(next["version"], 1);
    let mut joined = page["content"][1]["text"].as_str().unwrap().to_string();

    // Another session's write lands between the pages.
    let mut other = f.client(true).await;
    other
        .ok(
            DOC_REPLACE,
            json!({ "id": id, "base_version": 1, "html": "<p>REWRITTEN ELSEWHERE, MUCH LONGER</p>", "change_summary": "other" }),
        )
        .await;

    let unpinned = c
        .err(DOC_GET, json!({ "id": id, "offset": next["offset"] }))
        .await;
    assert_eq!(unpinned["error"], "invalid");
    assert_eq!(unpinned["field"], "version");

    let rest = c.call(DOC_GET, next).await;
    let meta: Value = serde_json::from_str(rest["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(meta["version"], 1);
    assert_eq!(meta["current_version"], 2);
    assert!(meta["next_offset"].is_null());
    assert!(meta["message"].as_str().unwrap().contains("would conflict"));
    joined.push_str(rest["content"][1]["text"].as_str().unwrap());
    assert_eq!(joined, v1);
}

/// Each scope returns exactly the documents written there.
#[cfg(not(windows))]
#[tokio::test]
async fn search_scopes_select_by_where_the_document_was_written() {
    use crate::documents::store::DocumentStore;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    c.ok(
        DOC_CREATE,
        json!({ "title": "Mine", "html": "<p>shared word</p>" }),
    )
    .await;

    let db = f.db();
    db.insert_repository(&make_repo("r2", "/tmp/repo2", "repo2"))
        .unwrap();
    db.insert_workspace(&make_workspace("w2", "r1", "sibling"))
        .unwrap();
    db.insert_workspace(&make_workspace("w3", "r2", "elsewhere"))
        .unwrap();
    let store = DocumentStore::new(&db, f.sink.root.clone());
    for (title, workspace, session) in [
        ("Other session", "w1", "another-session"),
        ("Other workspace", "w2", "w2-session"),
        ("Other repository", "w3", "w3-session"),
    ] {
        store
            .create(
                &NewDocument {
                    title: Some(title.into()),
                    html: "<p>shared word</p>".into(),
                    ..Default::default()
                },
                &WriteOrigin {
                    source: WriteSource::Mcp,
                    author: DocumentAuthor {
                        harness: Some("codex".into()),
                        workspace_id: Some(workspace.into()),
                        repository_id: None,
                        chat_session_id: Some(session.into()),
                        chat_message_id: None,
                    },
                },
            )
            .unwrap();
    }

    for (scope, expected) in [
        ("session", vec!["Mine"]),
        ("workspace", vec!["Mine", "Other session"]),
        ("repo", vec!["Mine", "Other session", "Other workspace"]),
        (
            "all",
            vec![
                "Mine",
                "Other repository",
                "Other session",
                "Other workspace",
            ],
        ),
    ] {
        let hits = c
            .ok(DOC_SEARCH, json!({ "query": "shared", "scope": scope }))
            .await;
        assert_eq!(hits["scope"], scope);
        let mut titles: Vec<&str> = hits["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["title"].as_str().unwrap())
            .collect();
        titles.sort();
        assert_eq!(titles, expected, "{scope}");
    }
}

/// A metadata call with nothing to change is refused: no event, and
/// `updated_at` stays put.
#[cfg(not(windows))]
#[tokio::test]
async fn an_empty_metadata_update_changes_nothing() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>x</p>").await;
    let db = f.db();
    let store = crate::documents::store::DocumentStore::new(&db, f.sink.root.clone());
    let before = store.get(&id).unwrap().updated_at;

    let body = c.err(DOC_UPDATE_META, json!({ "id": id })).await;
    assert_eq!(body["error"], "invalid");
    assert_eq!(f.kinds(), vec![DocumentChangeKind::Created]);
    assert_eq!(store.get(&id).unwrap().updated_at, before);
}

/// D82: documents received through the relay are not the agent's. No
/// `doc_*` tool finds, reads, lists or changes one, even by its id, and
/// no tool is named after them.
#[cfg(not(windows))]
#[tokio::test]
async fn agent_tools_never_see_received_documents() {
    use crate::documents::received::{IncomingVersion, Inserted, ReceivedStore, root_beside};
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    // A decision block: the decisions index (#1221) must not reach a
    // received document's either.
    let decision = "<script type=\"application/json\" id=\"d\">\
        {\"decided\":\"Zebra crossing\",\"because\":\"zebra\",\"rejected\":[]}</script>\
        <cd-decision src=\"#d\"></cd-decision>";
    let received_html = format!("<p>zebra received</p>{decision}");
    c.ok(
        DOC_CREATE,
        json!({ "title": "Local", "html": "<p>zebra local</p>" }),
    )
    .await;

    let db = f.db();
    let received = ReceivedStore::new(&db, root_beside(&f.db_path));
    let Inserted::Stored { id, .. } = received
        .insert(
            &IncomingVersion {
                relay_origin: "https://relay.example.com".into(),
                sender_account_id: uuid::Uuid::new_v4(),
                sender_name: Some("Kim".into()),
                from_own_account: false,
                sender_device_id: "dev".into(),
                sender_root: "root".into(),
                share_id: uuid::Uuid::new_v4(),
                doc_version: 1,
                title: "Zebra received".into(),
                description: "zebra".into(),
                tags: vec!["zebra".into()],
                html: received_html.clone(),
                sent_at: 1,
                expires_at: 2,
            },
            None,
        )
        .unwrap()
    else {
        panic!("stored")
    };

    let hits = c
        .ok(DOC_SEARCH, json!({ "query": "zebra", "scope": "all" }))
        .await;
    let titles: Vec<&str> = hits["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, vec!["Local"]);
    let hits = c.ok(DOC_SEARCH, json!({ "scope": "all" })).await;
    assert_eq!(hits["results"].as_array().unwrap().len(), 1);
    // The same block in one of the user's own documents is found, so the
    // empty answer above it is about whose document it is.
    for (query, count) in [(json!("zebra"), 0), (Value::Null, 0)] {
        let mut args = json!({ "kind": "decisions", "scope": "all" });
        if !query.is_null() {
            args["query"] = query;
        }
        let found = c.ok(DOC_SEARCH, args.clone()).await;
        assert_eq!(found["count"], count, "{args}: {found}");
    }
    let own = c
        .ok(
            DOC_CREATE,
            json!({ "title": "Own decision", "html": decision }),
        )
        .await;
    let found = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "zebra", "scope": "all" }),
        )
        .await;
    assert_eq!(found["count"], 1, "{found}");
    assert_eq!(found["results"][0]["document"]["id"], own["id"]);
    // Nor can one of the user's documents name a received one as the
    // document it replaces.
    let body = c
        .err(
            DOC_UPDATE_META,
            json!({ "id": own["id"], "supersedes": id }),
        )
        .await;
    assert_ne!(body["error"], Value::Null, "{body}");

    for (tool, args) in [
        (DOC_GET, json!({ "id": id })),
        (DOC_VERSIONS, json!({ "id": id })),
        (
            DOC_EDIT,
            json!({ "id": id, "base_version": 1, "edits": [{ "old_string": "zebra", "new_string": "x" }], "change_summary": "x" }),
        ),
        (
            DOC_REPLACE,
            json!({ "id": id, "base_version": 1, "html": "<p>x</p>", "change_summary": "x" }),
        ),
        (DOC_UPDATE_META, json!({ "id": id, "title": "x" })),
        (DOC_UPDATE_META, json!({ "id": id, "status": "in-review" })),
        (DOC_UPDATE_META, json!({ "id": id, "supersedes": id })),
    ] {
        let body = c.err(tool, args).await;
        assert_eq!(body["error"], "not_found", "{tool}: {body}");
    }
    assert_eq!(received.html(&id, 1).unwrap(), received_html, "untouched");
    for name in c.tool_names().await {
        assert!(!name.contains("received"), "{name}");
        assert!(!name.contains("relay"), "{name}");
        assert!(!name.contains("share"), "{name}");
    }
}

/// An agent asking for `accepted` over MCP gets a proposal, not an accept,
/// and a message saying only the user can accept; `superseded` is refused.
#[cfg(not(windows))]
#[tokio::test]
async fn an_agent_cannot_accept_over_mcp() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>x</p>").await;

    let r = c
        .ok(DOC_UPDATE_META, json!({ "id": id, "status": "accepted" }))
        .await;
    assert_eq!(r["status"], "draft");
    assert_eq!(r["proposed_status"], "accepted");
    assert_eq!(r["accepted_at"], Value::Null);
    assert!(
        r["message"]
            .as_str()
            .unwrap()
            .contains("Only the user can accept"),
        "{r}"
    );

    let body = c
        .err(DOC_UPDATE_META, json!({ "id": id, "status": "superseded" }))
        .await;
    assert_eq!(
        (body["error"].as_str(), body["field"].as_str()),
        (Some("invalid"), Some("status"))
    );

    let db = f.db();
    let d = crate::documents::store::DocumentStore::new(&db, f.sink.root.clone())
        .get(&id)
        .unwrap();
    assert_eq!(d.status, crate::model::DocumentStatus::Draft);
}

/// `doc_update_meta` takes and returns the metadata; `doc_get` and
/// `doc_search` carry it; `doc_guide` lists the blocks, kit and statuses;
/// an edit after the user's accept says it returned to review.
#[cfg(not(windows))]
#[tokio::test]
async fn metadata_and_status_reach_every_read() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>x</p>").await;

    let r = c
        .ok(
            DOC_UPDATE_META,
            json!({
                "id": id,
                "status": "in-review",
                "author": "Sam",
                "for": "Ops",
                "reviewers": ["Ana"],
                "links": [{ "kind": "url", "target": "https://example.com", "label": "Spec" }],
            }),
        )
        .await;
    assert_eq!(r["status"], "in-review");
    assert_eq!(r["for"], "Ops");

    let got = c.ok(DOC_GET, json!({ "id": id })).await;
    assert_eq!(got["status"], "in-review");
    assert_eq!(got["author"], "Sam");
    assert_eq!(got["reviewers"], json!(["Ana"]));
    assert_eq!(got["links"][0]["label"], "Spec");

    let found = c.ok(DOC_SEARCH, json!({ "scope": "all" })).await;
    assert_eq!(found["results"][0]["status"], "in-review");
    assert_eq!(found["results"][0]["for"], "Ops");

    let guide = c.ok(DOC_GUIDE, json!({})).await;
    assert_eq!(guide["blocks"].as_array().unwrap().len(), 11);
    assert_eq!(guide["kit"], "claudette-doc://kit/blocks.js");
    assert_eq!(
        guide["status"],
        json!(["draft", "in-review", "accepted", "superseded"])
    );

    // The user accepts in the GUI; the agent's next edit reopens review.
    let db = f.db();
    crate::documents::store::DocumentStore::new(&db, f.sink.root.clone())
        .accept(&id, 1)
        .unwrap();
    let edited = c
        .ok(
            DOC_EDIT,
            json!({
                "id": id,
                "base_version": 1,
                "edits": [{ "old_string": "x", "new_string": "y" }],
                "change_summary": "fix",
            }),
        )
        .await;
    assert_eq!(edited["status"], "in-review");
    assert!(
        edited["message"]
            .as_str()
            .unwrap()
            .contains("returned it to in-review"),
        "{edited}"
    );
}

/// No document tool can accept: the tool list and the bridge payloads have
/// no accept, and the sink never calls the store's accept.
#[test]
fn no_document_tool_reaches_accept() {
    assert!(NAMES.iter().all(|n| !n.contains("accept")));
    for src in [include_str!("../../documents.rs"), include_str!("mod.rs")] {
        assert!(!src.contains(".accept("));
        assert!(!src.contains("documents_accept"));
    }
}

/// A tracing writer that keeps everything in memory.
#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn a_secret_is_refused_through_the_bridge_and_never_echoed() {
    use crate::secrets::SecretKind;
    use crate::secrets::tests_support::{assert_no_slice, fake};

    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let secret = fake(SecretKind::GithubToken);
    let html = format!("<h1>Setup</h1>\n<p>Use {secret} to log in.</p>");
    let result = c
        .call(DOC_CREATE, json!({ "title": "T", "html": html }))
        .await;
    assert_eq!(result["isError"], true, "{result}");
    let body: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["error"], "secret_detected");
    assert_eq!(body["secret_kind"], "github_token");
    assert_eq!(body["line"], 2);
    assert_no_slice(&secret, &result.to_string());
    assert!(f.kinds().is_empty(), "nothing was written");

    // A replace is refused the same way and the document stays at v1.
    let id = c.create("<p>clean</p>").await;
    let body = c
        .err(
            DOC_REPLACE,
            json!({ "id": id, "base_version": 1, "html": format!("<p>{secret}</p>"), "change_summary": "s" }),
        )
        .await;
    assert_eq!(body["error"], "secret_detected");
    assert_no_slice(&secret, &body.to_string());
    let versions = c.ok(DOC_VERSIONS, json!({ "id": id })).await;
    assert_eq!(
        versions["versions"].as_array().unwrap().len(),
        1,
        "{versions}"
    );
}

#[cfg(not(windows))]
#[tokio::test]
async fn write_replies_carry_the_publish_warnings() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let r = c
        .ok(
            DOC_CREATE,
            json!({
                "title": "T",
                "html": "<img src=\"data:image/png;base64,AAAA\">\n<cd-code data='{\"path\":\"a.rs\",\"lines\":[1,2]}'></cd-code>",
            }),
        )
        .await;
    let codes: Vec<&str> = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap())
        .collect();
    // a.rs cannot be stored with the version (#1220), so the block will
    // draw "not available".
    assert_eq!(
        codes,
        vec!["code_unpinned", "missing_alt", "resource_unavailable"]
    );
}

#[cfg(not(windows))]
#[test]
fn a_refused_secret_is_never_logged() {
    use crate::agent_mcp::protocol::BridgePayload;
    use crate::secrets::SecretKind;
    use crate::secrets::tests_support::{assert_no_slice, fake};

    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
        .unwrap();
    // The workspace's .env holds the value the document leaks.
    let work = tempfile::tempdir().unwrap();
    let value = fake(SecretKind::EnvValue);
    std::fs::write(work.path().join(".env"), format!("API_TOKEN={value}\n")).unwrap();
    db.update_workspace_status(
        "w1",
        &crate::model::WorkspaceStatus::Active,
        work.path().to_str(),
    )
    .unwrap();
    let ctx = DocCallContext {
        harness: "claude_code".into(),
        workspace_id: "w1".into(),
        chat_session_id: db.default_session_id_for_workspace("w1").unwrap().unwrap(),
        chat_message_id: None,
    };
    let logs = LogBuffer::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let out = tracing::subscriber::with_default(subscriber, || {
        tracing::info!("capture is live");
        handle_document(
            &db,
            dir.path().join("documents"),
            &ctx,
            BridgePayload::DocCreate(DocCreateArgs {
                title: "T".into(),
                html: format!("<p>{value}</p>"),
                description: None,
                tags: Vec::new(),
            }),
        )
    });
    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("capture is live"), "the capture works");
    assert!(!out.response.ok);
    let reply = serde_json::to_string(&out.response).unwrap();
    assert!(reply.contains("secret_detected"), "{reply}");
    assert_no_slice(&value, &reply);
    assert_no_slice(&value, &logged);
    assert!(out.change.is_none());
}

/// `doc_search` without `kind`, or with `kind: "documents"`, replies byte
/// for byte as it did before decisions were searchable (#1221).
#[cfg(not(windows))]
#[tokio::test]
async fn doc_search_default_reply_is_byte_for_byte_unchanged() {
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create("<p>pinned words</p>").await;
    let db = f.db();
    let updated_at = crate::documents::store::DocumentStore::new(&db, f.sink.root.clone())
        .get(&id)
        .unwrap()
        .updated_at;
    // Captured from the reply before `kind` existed; only the id and the
    // time are substituted.
    let expected = format!(
        r#"{{"count":1,"results":[{{"accepted_at":null,"accepted_version":null,"author":null,"current_version":1,"description":"","for":null,"id":"{id}","links":[],"proposed_status":null,"reviewers":[],"snippet":"pinned words","status":"draft","superseded_by":null,"supersedes":null,"tags":[],"title":"Plan","updated_at":"{updated_at}","url":"claudette-doc://{id}/v1"}}],"scope":"repo","warnings":[]}}"#
    );
    for args in [
        json!({ "query": "pinned" }),
        json!({ "query": "pinned", "kind": "documents" }),
    ] {
        let r = c.call(DOC_SEARCH, args.clone()).await;
        assert_eq!(r["isError"], false, "{args}: {r}");
        assert_eq!(r["content"].as_array().unwrap().len(), 1, "{args}");
        assert_eq!(
            r["content"][0]["text"].as_str().unwrap(),
            expected,
            "{args}"
        );
    }
}

/// `doc_search` with `kind: "decisions"` returns decision rows under the
/// same scopes as a document search (default repo).
#[cfg(not(windows))]
#[tokio::test]
async fn doc_search_finds_decisions_by_scope() {
    use crate::documents::store::DocumentStore;
    use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
    let block = |decided: &str| {
        format!(
            "<script type=\"application/json\" id=\"d\">{}</script><cd-decision src=\"#d\"></cd-decision>",
            json!({ "decided": decided, "because": "it is simpler", "rejected": ["Redis"] })
        )
    };
    let f = Fixture::new().await;
    let mut c = f.client(true).await;
    let id = c.create(&block("Use SQLite here")).await;

    let db = f.db();
    db.insert_repository(&make_repo("r2", "/tmp/repo2", "repo2"))
        .unwrap();
    db.insert_workspace(&make_workspace("w3", "r2", "elsewhere"))
        .unwrap();
    DocumentStore::new(&db, f.sink.root.clone())
        .create(
            &NewDocument {
                title: Some("Elsewhere".into()),
                html: block("Use SQLite there"),
                ..Default::default()
            },
            &WriteOrigin {
                source: WriteSource::Mcp,
                author: DocumentAuthor {
                    harness: Some("codex".into()),
                    workspace_id: Some("w3".into()),
                    ..Default::default()
                },
            },
        )
        .unwrap();

    let r = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "sqlite" }),
        )
        .await;
    assert_eq!(
        (r["kind"].as_str(), r["scope"].as_str()),
        (Some("decisions"), Some("repo"))
    );
    assert_eq!(r["count"], 1, "{r}");
    let row = &r["results"][0];
    assert_eq!(row["decided"], "Use SQLite here");
    assert_eq!(row["because"], "it is simpler");
    assert_eq!(row["rejected"], json!(["Redis"]));
    assert_eq!(row["document"], json!({ "id": id, "title": "Plan" }));
    assert_eq!(row["status"], "draft");
    assert_eq!(row["written_by"], "claude_code");
    assert_eq!(row["superseded_by"], Value::Null);
    assert_eq!(row["url"], format!("claudette-doc://{id}/v1"));

    let all = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "sqlite", "scope": "all" }),
        )
        .await;
    assert_eq!(all["count"], 2, "{all}");
    let none = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "redis cluster" }),
        )
        .await;
    assert_eq!(none["count"], 0);

    let bad = c.err(DOC_SEARCH, json!({ "kind": "people" })).await;
    assert_eq!(bad["error"], "invalid");

    // `status` narrows decisions to documents with that status...
    let accepted = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "sqlite", "status": "accepted" }),
        )
        .await;
    assert_eq!(accepted["count"], 0, "{accepted}");
    let drafts = c
        .ok(
            DOC_SEARCH,
            json!({ "kind": "decisions", "query": "sqlite", "status": "draft" }),
        )
        .await;
    assert_eq!(drafts["count"], 1, "{drafts}");
    // ...and is refused, before the bridge, for a document search.
    let calls = f.sink.calls.load(Ordering::SeqCst);
    for args in [
        json!({ "query": "sqlite", "status": "accepted" }),
        json!({ "kind": "documents", "status": "accepted" }),
    ] {
        let body = c.err(DOC_SEARCH, args.clone()).await;
        assert_eq!(
            (body["error"].as_str(), body["field"].as_str()),
            (Some("invalid"), Some("status")),
            "{args}"
        );
    }
    assert_eq!(f.sink.calls.load(Ordering::SeqCst), calls);
}

#[test]
fn document_tools_tolerate_null_tags_and_stringified_arrays() {
    // Explicit `null` tags default to empty.
    let search = parse(DOC_SEARCH, json!({ "query": "x", "tags": null })).unwrap();
    assert!(matches!(search, BridgePayload::DocSearch(a) if a.tags.is_empty()));

    let create = parse(
        DOC_CREATE,
        json!({ "title": "T", "html": "<p>x</p>", "tags": null }),
    )
    .unwrap();
    assert!(matches!(create, BridgePayload::DocCreate(a) if a.tags.is_empty()));

    // `doc_edit` accepts `edits` as a JSON-encoded array string.
    let edits_json = serde_json::to_string(&json!([
        { "old_string": "a", "new_string": "b" }
    ]))
    .unwrap();
    let edit = parse(
        DOC_EDIT,
        json!({
            "id": "doc-1",
            "base_version": 1,
            "edits": edits_json,
            "change_summary": "update"
        }),
    )
    .unwrap();
    assert!(matches!(edit, BridgePayload::DocEdit(a) if a.edits.len() == 1));

    // A null element inside `edits` hints at the JSON-string fallback.
    let err = parse(
        DOC_EDIT,
        json!({
            "id": "doc-1",
            "base_version": 1,
            "edits": [null],
            "change_summary": "update"
        }),
    )
    .unwrap_err();
    assert!(err.to_string().contains("JSON string"), "{err}");

    // `doc_update_meta` accepts `links` as a JSON-encoded array string and hints on null element.
    let links_json = serde_json::to_string(&json!([
        { "kind": "url", "target": "https://example.com" }
    ]))
    .unwrap();
    let meta = parse(
        DOC_UPDATE_META,
        json!({ "id": "doc-1", "links": links_json }),
    )
    .unwrap();
    assert!(matches!(
        meta,
        BridgePayload::DocUpdateMeta(a) if a.links.as_ref().is_some_and(|l| l.len() == 1)
    ));

    let meta_err = parse(DOC_UPDATE_META, json!({ "id": "doc-1", "links": [null] })).unwrap_err();
    assert!(meta_err.to_string().contains("JSON string"), "{meta_err}");
}
