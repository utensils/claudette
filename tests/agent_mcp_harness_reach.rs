//! Harness reach for the `doc_*` tools (#1089): one test per harness.
//!
//! Each test builds the `claudette` MCP entry the app builds
//! (`agent_mcp::launch`), runs it through that harness's real translation,
//! takes the command, args and env the harness would be handed, and launches
//! that as a process. It then speaks MCP over the child's stdin/stdout:
//! `initialize`, `tools/list`, `doc_create`, `doc_edit`, and a stale-base
//! `doc_edit` that must come back as the conflict. The child talks to a real
//! bridge whose sink runs `agent_mcp::documents::handle` on a temp database
//! and temp blob folder, as the app's sink does.
//!
//! - Claude Code: the `--mcp-config` value from `build_claude_args` (the
//!   persistent path passes the same value; see `agent::session` tests).
//! - Codex: `mcp_servers.claudette` from `build_thread_start_request`.
//! - Antigravity (and custom ACP agents): the `mcpServers` entry from
//!   `acp_mcp_servers_from_claude_config`, which `AcpSession` sends in
//!   `session/new`, `session/resume` and `session/load`.
//!
//! The entry's command is `current_exe()`, which here is this test binary, so
//! `harness = false` and `main` answers `--agent-mcp` the way the app binary
//! does (`src-tauri/src/main.rs`): `run_stdio()` on a fresh runtime.
//!
//! Not exercised: the harness CLIs themselves (their MCP clients, env
//! merging, schema conversion, result limits), the app binary's `main`, and
//! the Tauri sink's wrapper (`src-tauri/src/agent_mcp_documents.rs`).

use std::collections::BTreeMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use claudette::agent::acp::acp_mcp_servers_from_claude_config;
use claudette::agent::codex_app_server::{CodexThreadRequestParams, build_thread_start_request};
use claudette::agent::{AgentSettings, CodexPermissionLevel, build_claude_args};
use claudette::agent_mcp::bridge::{BridgeHandle, McpBridgeSession, Sink};
use claudette::agent_mcp::documents::{DocCallContext, handle};
use claudette::agent_mcp::launch::{ServerFeatures, merge_into_mcp_config, server_entry};
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use claudette::agent_mcp::server::{
    ENV_DOCUMENTS_ENABLED, ENV_INTERACTION_ENABLED, ENV_SOCKET_ADDR, ENV_TOKEN,
};
use claudette::db::Database;
use serde_json::{Value, json};

const TESTS: [(&str, fn()); 3] = [
    ("agent_mcp_harness_reach::claude_code", claude_code),
    ("agent_mcp_harness_reach::codex", codex),
    ("agent_mcp_harness_reach::antigravity", antigravity),
];

const DOC_TOOLS: [&str; 8] = [
    "doc_search",
    "doc_guide",
    "doc_create",
    "doc_edit",
    "doc_replace",
    "doc_get",
    "doc_versions",
    "doc_update_meta",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--agent-mcp") {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        if let Err(e) = rt.block_on(claudette::agent_mcp::server::run_stdio()) {
            eprintln!("agent-mcp child exited with error: {e}");
            std::process::exit(1);
        }
        return;
    }
    // The libtest arguments `cargo test` may pass: name filters, `--skip`,
    // `--exact`, `--list`, `--ignored`, and flags that take a value.
    let (mut filters, mut skips) = (Vec::new(), Vec::new());
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        match arg {
            "--skip" => skips.extend(rest.next()),
            "--test-threads" | "--format" | "--color" | "--logfile" | "-Z" => {
                rest.next();
            }
            a if a.starts_with('-') => {}
            a => filters.push(a),
        }
    }
    let exact = args.iter().any(|a| a == "--exact");
    let matches = |name: &str, f: &str| if exact { name == f } else { name.contains(f) };
    // None of these tests is ignored.
    let only_ignored = args.iter().any(|a| a == "--ignored");
    let selected: Vec<_> = TESTS
        .iter()
        .filter(|(name, _)| {
            !only_ignored
                && (filters.is_empty() || filters.iter().any(|f| matches(name, f)))
                && !skips.iter().any(|s| matches(name, s))
        })
        .collect();
    if args.iter().any(|a| a == "--list") {
        for (name, _) in &selected {
            println!("{name}: test");
        }
        return;
    }
    println!("\nrunning {} tests", selected.len());
    let mut failed = Vec::new();
    for (name, test) in &selected {
        let ok = std::panic::catch_unwind(test).is_ok();
        println!("test {name} ... {}", if ok { "ok" } else { "FAILED" });
        if !ok {
            failed.push(*name);
        }
    }
    let passed = selected.len() - failed.len();
    println!(
        "\ntest result: {}. {passed} passed; {} failed; 0 ignored; 0 measured; {} filtered out\n",
        if failed.is_empty() { "ok" } else { "FAILED" },
        failed.len(),
        TESTS.len() - selected.len()
    );
    if !failed.is_empty() {
        std::process::exit(101);
    }
}

fn claude_code() {
    let rig = Rig::start("claude_code");
    let settings = AgentSettings {
        mcp_config: Some(rig.mcp_config.clone()),
        ..Default::default()
    };
    let args = build_claude_args("s", "hi", false, &[], None, &settings, false);
    let at = args.iter().position(|a| a == "--mcp-config").unwrap();
    let handed: Value = serde_json::from_str(&args[at + 1]).unwrap();
    let entry = &handed["mcpServers"]["claudette"];
    assert_eq!(entry["type"], "stdio");
    rig.drive(Launch {
        command: entry["command"].as_str().unwrap().into(),
        args: string_array(&entry["args"]),
        env: entry["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect(),
    });
}

fn codex() {
    let rig = Rig::start("codex");
    let request = build_thread_start_request(
        1,
        CodexThreadRequestParams {
            model: Some("gpt-5.4"),
            cwd: std::path::Path::new("/tmp/work"),
            permission_level: CodexPermissionLevel::Full,
            fast_mode: false,
            reasoning_effort: None,
            custom_instructions: None,
            mcp_config: Some(&rig.mcp_config),
            agent_identity: None,
        },
    );
    let value = serde_json::to_value(request).unwrap();
    let entry = &value["params"]["config"]["mcp_servers"]["claudette"];
    rig.drive(Launch {
        command: entry["command"].as_str().unwrap().into(),
        args: string_array(&entry["args"]),
        env: entry["env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect(),
    });
}

fn antigravity() {
    let rig = Rig::start("antigravity");
    let servers = acp_mcp_servers_from_claude_config(Some(&rig.mcp_config));
    let entry = servers
        .iter()
        .find(|s| s["name"] == "claudette")
        .expect("claudette in mcpServers");
    rig.drive(Launch {
        command: entry["command"].as_str().unwrap().into(),
        args: string_array(&entry["args"]),
        env: entry["env"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                (
                    e["name"].as_str().unwrap().to_string(),
                    e["value"].as_str().unwrap().to_string(),
                )
            })
            .collect(),
    });
}

fn string_array(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect()
}

/// What a harness launches: the translated command, args and env.
struct Launch {
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

/// A sink like the app's: identity from its own fields, a fresh database
/// connection per call on a blocking thread.
struct DocSink {
    db_path: PathBuf,
    root: PathBuf,
    ctx: DocCallContext,
}

impl Sink for DocSink {
    fn handle(
        &self,
        payload: BridgePayload,
    ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
        Box::pin(async move {
            let (db_path, root, ctx) = (self.db_path.clone(), self.root.clone(), self.ctx.clone());
            tokio::task::spawn_blocking(move || {
                let db = Database::open(&db_path).unwrap();
                handle(&db, root, &ctx, payload).response
            })
            .await
            .unwrap()
        })
    }
}

struct Rig {
    rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
    session: Option<McpBridgeSession>,
    handle: BridgeHandle,
    documents: bool,
    mcp_config: String,
}

impl Rig {
    fn start(harness: &str) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        // The gate as the app computes it at launch.
        let documents = claudette::documents::settings::documents_enabled(&db);
        let sink = Arc::new(DocSink {
            db_path,
            root: dir.path().join("documents"),
            ctx: DocCallContext {
                harness: harness.into(),
                workspace_id: "w1".into(),
                chat_session_id: "s1".into(),
                chat_message_id: None,
            },
        });
        let session = rt.block_on(McpBridgeSession::start(sink)).unwrap();
        let handle = session.handle().clone();
        let exe = std::env::current_exe().unwrap();
        let entry = server_entry(
            &exe.to_string_lossy(),
            &handle,
            ServerFeatures {
                interaction: false,
                documents,
            },
        );
        let mcp_config = merge_into_mcp_config(None, entry).unwrap();
        Self {
            rt,
            _dir: dir,
            session: Some(session),
            handle,
            documents,
            mcp_config,
        }
    }

    fn drive(mut self, launch: Launch) {
        // Documents are on by default everywhere but Windows (D18); never
        // let a wrong gate skip the tool calls below unnoticed.
        assert_eq!(self.documents, cfg!(not(windows)), "documents gate");
        let exe = std::env::current_exe().unwrap();
        assert_eq!(launch.command, exe.to_string_lossy());
        assert_eq!(launch.args, vec!["--agent-mcp".to_string()]);
        assert_eq!(launch.env[ENV_SOCKET_ADDR], self.handle.socket_addr);
        assert_eq!(launch.env[ENV_TOKEN], self.handle.token);
        assert_eq!(launch.env[ENV_INTERACTION_ENABLED], "false");
        let gate = if self.documents { "true" } else { "false" };
        assert_eq!(launch.env[ENV_DOCUMENTS_ENABLED], gate);

        let mut child = Mcp::spawn(&launch);
        let init = child.request(
            "initialize",
            json!({ "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } }),
        );
        assert_eq!(init["result"]["serverInfo"]["name"], "claudette");
        child.notify("notifications/initialized");

        let list = child.request("tools/list", json!({}));
        let tools = list["result"]["tools"].as_array().unwrap();
        let listed: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        if !self.documents {
            // Windows (D18): the tools are not listed at all.
            assert!(DOC_TOOLS.iter().all(|t| !listed.contains(t)), "{listed:?}");
            child.finish();
            return;
        }
        for t in DOC_TOOLS {
            assert!(listed.contains(&t), "{t} missing from {listed:?}");
        }
        let edit_tool = tools.iter().find(|t| t["name"] == "doc_edit").unwrap();
        let edits = &edit_tool["inputSchema"]["properties"]["edits"];
        assert_eq!(edits["type"], "array");
        assert_eq!(edits["items"]["type"], "object");
        assert_eq!(
            edits["items"]["required"],
            json!(["old_string", "new_string"])
        );

        let created = child.tool(
            "doc_create",
            json!({ "title": "Reach", "html": "<h1>Reach</h1>\n<p>one</p>" }),
        );
        assert_eq!(created["version"], 1, "{created}");
        let id = created["id"].as_str().unwrap().to_string();

        let edit = |to: &str| json!({ "id": id, "base_version": 1, "edits": [{ "old_string": "one", "new_string": to }], "change_summary": to });
        let edited = child.tool("doc_edit", edit("two"));
        assert_eq!(edited["version"], 2, "{edited}");

        let stale = child.call("doc_edit", edit("three"));
        assert_eq!(stale["isError"], true, "{stale}");
        let body: Value =
            serde_json::from_str(stale["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["error"], "version_conflict", "{body}");
        assert_eq!(body["current_version"], 2);
        assert!(body["hint"].as_str().unwrap().contains("base_version 2"));

        child.finish();
        // Unlinks the socket; the runtime stops with the rig.
        drop(self.session.take());
        let _ = &self.rt;
    }
}

/// The launched stdio server.
struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl Mcp {
    fn spawn(launch: &Launch) -> Self {
        let mut cmd = claudette::process::std_command(&launch.command);
        cmd.args(&launch.args);
        // Only the translated env, to prove it is enough. Coverage builds
        // need their profile path; Windows needs SystemRoot to start a
        // process at all.
        cmd.env_clear();
        for key in ["LLVM_PROFILE_FILE", "SystemRoot", "SYSTEMROOT"] {
            if let Ok(v) = std::env::var(key) {
                cmd.env(key, v);
            }
        }
        cmd.envs(&launch.env);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("launch the stdio server");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self {
            stdin: child.stdin.take(),
            child,
            lines,
            next_id: 1,
        }
    }

    fn send(&mut self, message: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str) {
        self.send(json!({ "jsonrpc": "2.0", "method": method }));
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let line = self
            .lines
            .recv_timeout(Duration::from_secs(60))
            .expect("the stdio server answered within 60 s");
        let resp: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(resp["id"], id, "{resp}");
        resp
    }

    fn call(&mut self, name: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )["result"]
            .clone()
    }

    /// A successful call's JSON block.
    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let result = self.call(name, arguments);
        assert_eq!(result["isError"], false, "{name}: {result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// Close stdin, as a harness does at shutdown; the server exits cleanly.
    fn finish(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "stdio server exit: {status}");
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        // A failed assertion leaves the child running; never leak it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
