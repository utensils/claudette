//! IPC routing, auth and discovery isolation against a tempdir SQLite
//! database and a real local socket (never the user's discovery file).

use std::sync::{Arc, Mutex};

use claudette::db::Database;
use serde_json::{Value, json};

use super::*;
use crate::backend::{Emitter, Event, Worker, agent_runtime};
use crate::os::fixtures::{repository, workspace};

struct Fixture {
    _dir: tempfile::TempDir,
    ctx: Ctx,
    events: std::sync::mpsc::Receiver<Event>,
    ui_calls: Arc<Mutex<Vec<UiCall>>>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repository("r1", "alpha", 0)).unwrap();
    db.insert_workspace(&workspace("w1", "r1", "one")).unwrap();
    let (emitter, events) = Emitter::test_pair();
    let worker = Worker {
        db_path,
        emitter,
        running: Arc::default(),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    let ui_calls: Arc<Mutex<Vec<UiCall>>> = Arc::default();
    let seen = ui_calls.clone();
    // A stand-in UI thread: records the call and answers at once.
    let ui: UiSink = Arc::new(move |r: UiRequest| {
        seen.lock().unwrap().push(r.call.clone());
        let _ = r.reply.send(Ok(json!({"ok": true})));
    });
    let snapshot = Arc::new(Mutex::new(LiveSnapshot {
        hydrated: true,
        selected_workspace: Some("w1".into()),
        running: Vec::new(),
        attention: Vec::new(),
    }));
    Fixture {
        _dir: dir,
        ctx: Ctx {
            token: "secret".into(),
            worker,
            snapshot,
            ui,
        },
        events,
        ui_calls,
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn call(f: &Fixture, method: &str, params: Value) -> RpcResponse {
    let line = serde_json::to_vec(&json!({
        "token": f.ctx.token, "id": 7, "method": method, "params": params,
    }))
    .unwrap();
    rt().block_on(respond(&f.ctx, &line))
}

fn ok(r: RpcResponse) -> Value {
    assert!(r.error.is_none(), "unexpected error: {:?}", r.error);
    r.result.unwrap_or(Value::Null)
}

fn err(r: RpcResponse) -> String {
    r.error.expect("expected an error").message
}

/// `claudette chat send` from a setup script, for the script's own workspace:
/// the agent waits for the script and the script for the agent.
#[cfg(unix)]
#[test]
fn a_setup_script_can_send_its_workspace_a_message() {
    use crate::backend::setup::{Policy, after_create, env_waits};
    use crate::backend::workspace_env::resolve_gate;
    let f = fixture();
    let worktree = f._dir.path().join("wt");
    std::fs::create_dir(&worktree).unwrap();
    let mut ws = workspace("w2", "r1", "two");
    ws.worktree_path = Some(worktree.to_string_lossy().into_owned());
    let mut repo = repository("r1", "alpha", 0);
    repo.setup_script_auto_run = true;
    repo.setup_script = Some(
        "n=0; while [ ! -f answered ] && [ $n -lt 50 ]; do sleep 0.1; n=$((n+1)); done; \
         [ -f answered ]"
            .into(),
    );
    let db = Database::open(&f.ctx.worker.db_path).unwrap();
    db.insert_workspace(&ws).unwrap();
    let chat = db.default_session_id_for_workspace("w2").unwrap().unwrap();
    rt().block_on(async {
        let waits = env_waits(&ws, &repo, Policy::Unattended).await;
        let w = &f.ctx.worker;
        let setup = after_create(w, &ws, &chat, &repo, Policy::Unattended, waits);
        let script = async {
            let mut agent = Box::pin(resolve_gate(&worktree));
            let early = Duration::from_millis(300);
            assert!(tokio::time::timeout(early, &mut agent).await.is_err());
            let params = json!({"chat_session_id": chat, "content": "hi"});
            dispatch(&f.ctx, "send_chat_message", &params)
                .await
                .unwrap();
            drop(agent.await);
            std::fs::write(worktree.join("answered"), "").unwrap();
        };
        let (result, ()) = tokio::join!(setup, script);
        assert!(result.unwrap().success);
    });
}

#[test]
fn every_method_has_a_route_and_unknown_is_refused() {
    for m in all_methods() {
        assert_ne!(route(m), Route::Unknown, "{m}");
    }
    assert_eq!(route("list_workspaces"), Route::Db);
    assert_eq!(route("create_workspace"), Route::Ops);
    assert_eq!(route("send_chat_message"), Route::Ui);
    assert_eq!(route("capabilities"), Route::Static);
    assert_eq!(route("routine.run"), Route::Routines);
    assert_eq!(route("nope.method"), Route::Unknown);
    let f = fixture();
    assert_eq!(
        err(call(&f, "nope.method", json!({}))),
        "Unknown method: nope.method"
    );
}

#[test]
fn token_and_framing_are_enforced() {
    let f = fixture();
    let bad =
        serde_json::to_vec(&json!({"token": "nope", "id": 1, "method": "version", "params": {}}))
            .unwrap();
    let r = rt().block_on(respond(&f.ctx, &bad));
    assert_eq!(r.error.unwrap().message, "unauthorized");
    let r = rt().block_on(respond(&f.ctx, b"{not json"));
    assert!(r.error.unwrap().message.starts_with("bad request"));
}

#[test]
fn capabilities_are_sorted_and_versioned() {
    let f = fixture();
    let v = ok(call(&f, "capabilities", json!({})));
    assert_eq!(v["protocol"], PROTOCOL_NAME);
    assert_eq!(v["version"], PROTOCOL_VERSION);
    let methods: Vec<String> = serde_json::from_value(v["methods"].clone()).unwrap();
    let mut sorted = methods.clone();
    sorted.sort();
    assert_eq!(methods, sorted);
    assert!(methods.contains(&"list_workspaces".to_string()));
    assert_eq!(
        ok(call(&f, "version", json!({})))["version"],
        crate::app::VERSION
    );
}

#[test]
fn reads_come_from_the_database() {
    let f = fixture();
    let repos = ok(call(&f, "list_repositories", json!({})));
    assert_eq!(repos[0]["id"], "r1");
    let wss = ok(call(&f, "list_workspaces", json!({})));
    assert_eq!(wss[0]["id"], "w1");
    let status = ok(call(&f, "status", json!({})));
    assert_eq!(status["selected_workspace"], "w1");
    assert_eq!(status["hydrated"], true);
    assert_eq!(
        err(call(&f, "list_chat_sessions", json!({}))),
        "missing workspace_id"
    );
    assert_eq!(
        err(call(&f, "get_chat_session", json!({"session_id": "nope"}))),
        "Session not found"
    );
}

#[test]
fn create_session_emits_and_lists_with_live_status() {
    let f = fixture();
    let session = ok(call(
        &f,
        "create_chat_session",
        json!({"workspace_id": "w1"}),
    ));
    let id = session["id"].as_str().unwrap().to_string();
    // The window adds the tab and stays on the one in use.
    let mut state = crate::state::AppState::default();
    state.sessions.insert("w1".into(), Vec::new());
    state.active_session.insert("w1".into(), "in-use".into());
    for event in f.events.try_iter() {
        state.apply_event(event);
    }
    assert_eq!(state.sessions["w1"][0].id, id);
    assert_eq!(state.active_session["w1"], "in-use");
    {
        let mut snap = f.ctx.snapshot.lock().unwrap();
        snap.running.push(id.clone());
        snap.attention.push((id.clone(), true));
    }
    // `list_sessions` is the alias of `list_chat_sessions`.
    let list = ok(call(&f, "list_sessions", json!({"workspace_id": "w1"})));
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == id.as_str())
        .unwrap();
    assert_eq!(row["agent_status"], "Running");
    assert_eq!(row["needs_attention"], true);
    let got = ok(call(&f, "get_chat_session", json!({"chat_session_id": id})));
    assert_eq!(got["attention_kind"], "Plan");
}

#[test]
fn window_methods_go_to_the_ui_thread() {
    let f = fixture();
    let session = ok(call(
        &f,
        "create_chat_session",
        json!({"workspace_id": "w1"}),
    ));
    let id = session["id"].as_str().unwrap().to_string();
    ok(call(&f, "select_workspace", json!({"workspace_id": "w1"})));
    ok(call(
        &f,
        "send_message",
        json!({"session_id": id, "content": "hi", "plan_mode": true, "permission_level": "readonly"}),
    ));
    ok(call(&f, "open_settings", json!({"section": "keyboard"})));
    ok(call(&f, "stop_agent", json!({"chat_session_id": id})));
    let calls = f.ui_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 4);
    assert_eq!(
        calls[0],
        UiCall::SelectWorkspace {
            workspace_id: "w1".into()
        }
    );
    match &calls[1] {
        UiCall::SendMessage {
            workspace_id,
            from_agent,
            send,
            send_ack_id,
        } => {
            assert_eq!(workspace_id, "w1");
            assert!(!from_agent);
            assert!(send_ack_id.is_some());
            assert_eq!(
                send.as_ref(),
                &crate::os::ipc_send::SendParams {
                    chat_session_id: id.clone(),
                    content: "hi".into(),
                    plan_mode: Some(true),
                    permission_level: Some("readonly".into()),
                    ..Default::default()
                }
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        calls[2],
        UiCall::OpenSettings {
            section: Some("keyboard".into())
        }
    );
    assert_eq!(
        calls[3],
        UiCall::StopAgent {
            chat_session_id: id.clone(),
            from_agent: false,
        }
    );
    // An unknown permission level is rejected instead of silently ignored.
    assert!(
        err(call(
            &f,
            "send_chat_message",
            json!({"session_id": id, "content": "hi", "permission_level": "bogus"})
        ))
        .contains("Unknown permission_level")
    );
    // An unknown session never reaches the UI.
    assert_eq!(
        err(call(
            &f,
            "send_chat_message",
            json!({"session_id": "x", "content": "hi"})
        )),
        "Session not found"
    );
}

#[test]
fn a_silent_ui_times_out_instead_of_hanging() {
    let mut f = fixture();
    // Drop the reply without answering: the window closed.
    f.ctx.ui = Arc::new(|r: UiRequest| drop(r.reply));
    assert!(err(call(&f, "select_workspace", json!({"workspace_id": "w1"}))).contains("closed"));
}

#[test]
fn discovery_is_isolated_per_data_dir() {
    let data = std::path::Path::new("/tmp/data");
    let shared = std::path::Path::new("/tmp/shared/app.json");
    assert_eq!(
        choose_discovery(false, data, shared, None),
        Discovery::Shared(shared.to_path_buf())
    );
    assert_eq!(
        choose_discovery(true, data, shared, None),
        Discovery::Isolated(data.join(ISOLATED_INFO_FILENAME))
    );
    // A live GUI already owns the shared file: never steal it.
    assert_eq!(
        choose_discovery(false, data, shared, Some(42)),
        Discovery::Isolated(data.join(ISOLATED_INFO_FILENAME))
    );
}

#[cfg(unix)]
#[test]
fn live_owner_ignores_us_and_dead_pids() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.json");
    let write = |pid: u32| {
        let info = AppInfo {
            pid,
            socket: "/tmp/x.sock".into(),
            token: "t".into(),
            app_version: "0".into(),
            started_at: String::new(),
        };
        std::fs::write(&path, serde_json::to_vec(&info).unwrap()).unwrap();
    };
    assert_eq!(live_owner(&path), None);
    write(std::process::id());
    assert_eq!(live_owner(&path), None);
    write(4_000_000);
    assert_eq!(live_owner(&path), None);
    let parent = std::os::unix::process::parent_id();
    write(parent);
    assert_eq!(live_owner(&path), Some(parent));
}

#[cfg(unix)]
#[test]
fn second_instance_on_one_data_dir_does_not_steal_discovery() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let shared = dir.path().join("app.json");
    let isolated = data.join(ISOLATED_INFO_FILENAME);
    assert_eq!(
        resolve_discovery(true, &data, &shared),
        Ok(Discovery::Isolated(isolated.clone()))
    );
    // A stale file from a dead instance is reclaimed.
    let write = |path: &std::path::Path, pid: u32| {
        let info = AppInfo {
            pid,
            socket: "/tmp/x.sock".into(),
            token: "t".into(),
            app_version: "0".into(),
            started_at: String::new(),
        };
        std::fs::write(path, serde_json::to_vec(&info).unwrap()).unwrap();
    };
    write(&isolated, 4_000_000);
    assert_eq!(
        resolve_discovery(true, &data, &shared),
        Ok(Discovery::Isolated(isolated.clone()))
    );
    // A live instance already serves this data dir: back off.
    let parent = std::os::unix::process::parent_id();
    write(&isolated, parent);
    assert_eq!(resolve_discovery(true, &data, &shared), Err(parent));
    // Default instance with a live shared owner falls back to the data dir,
    // which a live instance also holds: back off too.
    write(&shared, parent);
    assert_eq!(resolve_discovery(false, &data, &shared), Err(parent));
    std::fs::remove_file(&isolated).unwrap();
    assert_eq!(
        resolve_discovery(false, &data, &shared),
        Ok(Discovery::Isolated(isolated))
    );
}

#[test]
fn socket_round_trip_and_cleanup() {
    use interprocess::local_socket::tokio::Stream;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let f = fixture();
    let dir = tempfile::tempdir().unwrap();
    let info_path = dir.path().join(ISOLATED_INFO_FILENAME);
    let runtime = rt();
    let server = IpcServer::start(
        runtime.handle(),
        (
            f.ctx.worker.clone(),
            f.ctx.snapshot.clone(),
            f.ctx.ui.clone(),
        ),
        Discovery::Isolated(info_path.clone()),
    )
    .unwrap();
    let info: AppInfo = serde_json::from_slice(&std::fs::read(&info_path).unwrap()).unwrap();
    assert_eq!(info.pid, std::process::id());
    assert_eq!(info.socket, server.socket);
    assert_eq!(info.token.len(), 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&info_path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let reply: Value = runtime.block_on(async {
        let conn = Stream::connect(name_for(&info.socket).unwrap())
            .await
            .unwrap();
        let mut reader = BufReader::new(&conn);
        let mut writer = &conn;
        let req =
            json!({"token": info.token, "id": "1", "method": "list_workspaces", "params": {}});
        let mut bytes = serde_json::to_vec(&req).unwrap();
        bytes.push(b'\n');
        writer.write_all(&bytes).await.unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    });
    assert_eq!(reply["id"], "1");
    assert_eq!(reply["result"][0]["id"], "w1");
    let socket_file = server.socket.clone();
    drop(server);
    assert!(!info_path.exists(), "discovery file retracted");
    #[cfg(unix)]
    assert!(
        !std::path::Path::new(&socket_file).exists(),
        "socket removed"
    );
    let _ = socket_file;
}

#[path = "ipc_parity_tests.rs"]
mod parity;

#[test]
fn paired_devices_cannot_drive_the_local_window() {
    let f = fixture();
    for method in ["select_workspace", "open_settings"] {
        let e = rt()
            .block_on(respond_remote(
                &f.ctx,
                method,
                &json!({"workspace_id": "w1"}),
            ))
            .unwrap_err();
        assert!(e.message.contains("local CLI"), "{method}: {e:?}");
    }
    assert!(
        f.ui_calls.lock().unwrap().is_empty(),
        "never reached the UI"
    );
    let caps = rt()
        .block_on(respond_remote(&f.ctx, "capabilities", &json!({})))
        .unwrap();
    let methods = caps["methods"].as_array().unwrap();
    assert!(
        !methods
            .iter()
            .any(|m| m == "select_workspace" || m == "open_settings")
    );
    // The local CLI still has them.
    ok(call(&f, "select_workspace", json!({"workspace_id": "w1"})));
}

/// A paired device opens the gate itself, but only for the commit it was
/// shown. An open gate is not asked about.
#[test]
fn allowing_code_needs_the_shown_commit_from_a_paired_device() {
    let f = fixture();
    let remote = |params: Value| {
        rt().block_on(respond_remote(&f.ctx, "allow_workspace_code", &params))
            .unwrap_err()
            .message
    };
    assert_eq!(remote(json!({"workspace_id": "w1"})), "missing head_sha");
    assert_eq!(remote(json!({"head_sha": "a"})), "missing workspace_id");
    let local = call(&f, "allow_workspace_code", json!({"workspace_id": "w1"}));
    assert_eq!(ok(local), json!({"changed": false}));
    for method in ["allow_workspace_code", "workspace_code_head"] {
        assert_eq!(err(call(&f, method, json!({}))), "missing workspace_id");
    }
    let bad = err(call(
        &f,
        "create_review_workspace",
        json!({"repo_id": "r1"}),
    ));
    assert!(bad.contains("number"), "{bad}");
}

#[test]
fn an_agent_shells_send_and_stop_carry_from_agent_explicitly() {
    let f = fixture();
    let id = Database::open(&f.ctx.worker.db_path)
        .unwrap()
        .default_session_id_for_workspace("w1")
        .unwrap()
        .unwrap();
    ok(call(
        &f,
        "send_chat_message",
        json!({"session_id": id, "content": "hi", "caller_session_id": "lead",
               "message_id": "m-1", "mentioned_files": ["a.rs"],
               "chrome_enabled": true, "disable_1m_context": true}),
    ));
    ok(call(
        &f,
        "stop_agent",
        json!({"session_id": id, "caller_session_id": "lead"}),
    ));
    ok(call(&f, "stop_agent", json!({"session_id": id})));
    let calls = f.ui_calls.lock().unwrap().clone();
    match &calls[0] {
        UiCall::SendMessage {
            from_agent, send, ..
        } => {
            assert!(*from_agent);
            assert_eq!(send.message_id.as_deref(), Some("m-1"));
            assert_eq!(send.mentioned_files, vec!["a.rs".to_string()]);
            assert_eq!(send.chrome, Some(true));
            assert_eq!(send.disable_1m_context, Some(true));
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        calls[1],
        UiCall::StopAgent {
            from_agent: true,
            ..
        }
    ));
    assert!(matches!(
        calls[2],
        UiCall::StopAgent {
            from_agent: false,
            ..
        }
    ));
}

#[test]
fn only_an_authenticated_line_may_exceed_one_mib() {
    async fn read(bytes: Vec<u8>, token: &str) -> (RequestLine, usize) {
        let mut r = tokio::io::BufReader::new(std::io::Cursor::new(bytes));
        let mut line = Vec::new();
        let got = read_request_line(&mut r, &mut line, token).await.unwrap();
        (got, line.len())
    }
    let big = |token: &str, n: usize| {
        let mut v = format!(
            "{{\"token\":\"{token}\",\"id\":1,\"method\":\"doc.publish\",\"params\":{{\"html\":\""
        )
        .into_bytes();
        v.extend(std::iter::repeat_n(b'a', n));
        v.extend(b"\"}}\n");
        v
    };
    let rt = rt();
    let two_mib = 2 * 1024 * 1024;
    let (got, len) = rt.block_on(read(big("secret", two_mib), "secret"));
    assert_eq!(got, RequestLine::Line);
    assert!(len > two_mib);
    let (got, _) = rt.block_on(read(big("wrong!", two_mib), "secret"));
    assert_eq!(got, RequestLine::TooLong(1024 * 1024));
    let (got, _) = rt.block_on(read(
        big("secret", MAX_AUTHENTICATED_REQUEST_BYTES as usize),
        "secret",
    ));
    assert_eq!(got, RequestLine::TooLong(MAX_AUTHENTICATED_REQUEST_BYTES));
    let (got, _) = rt.block_on(read(b"{\"token\":\"x\"}\n".to_vec(), "secret"));
    assert_eq!(got, RequestLine::Line);
    let (got, _) = rt.block_on(read(Vec::new(), "secret"));
    assert_eq!(got, RequestLine::Closed);
}
