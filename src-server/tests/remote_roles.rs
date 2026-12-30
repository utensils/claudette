//! Host-enforced roles over a real TLS + WebSocket connection.
//!
//! The server is started with a `server.toml` that already holds one paired
//! session per role, plus one saved before roles existed (no `role` key).
//! A recording host stands in for whatever serves requests, so each test
//! can assert a refused call never reached it. The gate sits in front of
//! every [`RpcHost`], so this covers the desktop's in-process host and the
//! standalone server alike.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::remote_access::{AuthorizedCall, FORBIDDEN_CODE, FORBIDDEN_RPC_CODE};
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::ws::ServerState;
use claudette_server::{RpcHost, ServerHandle, ServerOptions};
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Records every call that reaches it and answers each with `{"ok": true}`
/// (plus a `pty_id` for `spawn_pty`).
struct RecordingHost {
    calls: Mutex<Vec<(String, String)>>,
    params: Mutex<Vec<(String, Value)>>,
    /// `chat_session_id` → whether its running agent bypasses approval.
    sessions: Mutex<std::collections::HashMap<String, bool>>,
    events: broadcast::Sender<Value>,
}

impl RecordingHost {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            params: Mutex::new(Vec::new()),
            sessions: Mutex::new(
                [("bypass".to_string(), true), ("asks".to_string(), false)]
                    .into_iter()
                    .collect(),
            ),
            events: broadcast::channel(16).0,
        })
    }

    /// `(method, client_name)` of every call that reached the host.
    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }

    /// The params `method` last reached the host with.
    fn params_of(&self, method: &str) -> Value {
        self.params
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(m, _)| m == method)
            .map(|(_, p)| p.clone())
            .unwrap_or_else(|| panic!("{method} never reached the host"))
    }

    fn saw(&self, method: &str) -> bool {
        self.calls().iter().any(|(m, _)| m == method)
    }
}

#[async_trait::async_trait]
impl RpcHost for RecordingHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        self.calls
            .lock()
            .unwrap()
            .push((call.method().to_string(), call.caller().client_name.clone()));
        self.params
            .lock()
            .unwrap()
            .push((call.method().to_string(), call.params().clone()));
        if call.method() == "spawn_pty" {
            return Ok(json!({"pty_id": 7}));
        }
        if call.method() == "capabilities" {
            // A host that (wrongly) claims its owner's role.
            return Ok(json!({"features": ["chat"], "role": "owner"}));
        }
        Ok(json!({"ok": true}))
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool> {
        self.sessions.lock().unwrap().get(chat_session_id).copied()
    }
}

const SEEDED_CONFIG: &str = r#"
[server]
name = "roles-test"
port = 0
bind = "127.0.0.1"

[auth]
pairing_token = "pairing-token"

[[sessions]]
token = "viewer-token"
name = "viewer"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-01T00:00:00Z"
role = "viewer"

[[sessions]]
token = "collaborator-token"
name = "collaborator"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-01T00:00:00Z"
role = "collaborator"

[[sessions]]
token = "approver-token"
name = "approver"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-01T00:00:00Z"
role = "approver"

[[sessions]]
token = "operator-token"
name = "operator"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-01T00:00:00Z"
role = "operator"

# Paired before roles existed: no `role` key.
[[sessions]]
token = "legacy-token"
name = "legacy"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-01T00:00:00Z"
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    handle: ServerHandle,
    host: Arc<RecordingHost>,
}

async fn setup() -> Fixture {
    let host = RecordingHost::new();
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("server.toml");
    std::fs::write(&config_path, SEEDED_CONFIG).unwrap();
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: None,
            no_mdns: true,
            config_path: Some(config_path),
            tls_dir: Some(dir.path().to_path_buf()),
        },
        host.clone(),
    )
    .await
    .unwrap();
    Fixture {
        _dir: dir,
        handle,
        host,
    }
}

async fn connect_as(f: &Fixture, session_token: &str) -> WebSocketTransport {
    let t = WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport;
    t.authenticate_session(session_token).await.unwrap();
    t
}

async fn send(t: &WebSocketTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .unwrap()
}

/// `method` is refused with the structured forbidden error and never
/// reaches the host.
async fn assert_refused(f: &Fixture, token: &str, method: &str, params: Value) -> Value {
    let t = connect_as(f, token).await;
    let resp = send(&t, method, params).await;
    let error = resp
        .get("error")
        .unwrap_or_else(|| panic!("{token} was allowed {method}: {resp}"));
    assert_eq!(error["code"], FORBIDDEN_RPC_CODE, "{resp}");
    assert_eq!(error["data"]["code"], FORBIDDEN_CODE, "{resp}");
    assert!(!f.host.saw(method), "{method} reached the host");
    error.clone()
}

async fn assert_allowed(f: &Fixture, token: &str, method: &str, params: Value) {
    let t = connect_as(f, token).await;
    let resp = send(&t, method, params).await;
    assert!(
        resp.get("error").is_none(),
        "{token} refused {method}: {resp}"
    );
    assert!(f.host.saw(method), "{method} never reached the host");
}

#[tokio::test]
async fn viewer_is_refused_sending_a_prompt() {
    let f = setup().await;
    let error = assert_refused(
        &f,
        "viewer-token",
        "send_chat_message",
        json!({"chat_session_id": "c", "content": "hi", "permission_level": "readonly"}),
    )
    .await;
    assert_eq!(error["data"]["required_role"], "collaborator");
    assert_allowed(&f, "viewer-token", "load_chat_history", json!({})).await;
}

#[tokio::test]
async fn a_collaborator_prompt_is_clamped_to_an_approval_asking_level() {
    let f = setup().await;
    let t = connect_as(&f, "collaborator-token").await;
    // An older client that sends no level (which means full) still works.
    for params in [
        json!({"chat_session_id": "c", "content": "hi"}),
        json!({"chat_session_id": "c", "content": "hi", "permission_level": "full"}),
    ] {
        let resp = send(&t, "send_chat_message", params).await;
        assert!(resp.get("error").is_none(), "{resp}");
        assert_eq!(
            f.host.params_of("send_chat_message")["permission_level"],
            "standard"
        );
    }
    send(
        &t,
        "send_chat_message",
        json!({"chat_session_id": "c", "content": "hi", "permission_level": "readonly"}),
    )
    .await;
    assert_eq!(
        f.host.params_of("send_chat_message")["permission_level"],
        "readonly"
    );
    // An agent already running without approval can't be prompted by a
    // Collaborator: the host might hand it the prompt before restarting.
    let resp = send(
        &t,
        "send_chat_message",
        json!({"chat_session_id": "bypass", "content": "hi", "permission_level": "readonly"}),
    )
    .await;
    assert_eq!(
        resp["error"]["data"]["reason"], "running_without_approval",
        "{resp}"
    );
    // An Approver's level is left alone.
    let a = connect_as(&f, "approver-token").await;
    send(
        &a,
        "send_chat_message",
        json!({"chat_session_id": "c", "content": "hi", "permission_level": "full"}),
    )
    .await;
    assert_eq!(
        f.host.params_of("send_chat_message")["permission_level"],
        "full"
    );
}

#[tokio::test]
async fn a_collaborator_steers_only_a_turn_that_asks_for_approval() {
    let f = setup().await;
    let t = connect_as(&f, "collaborator-token").await;
    let steer = |id: &str| json!({"chat_session_id": id, "content": "also do X"});

    for session in ["bypass", "unknown-session"] {
        let resp = send(&t, "steer_queued_chat_message", steer(session)).await;
        assert_eq!(resp["error"]["data"]["code"], FORBIDDEN_CODE, "{resp}");
        assert_eq!(resp["error"]["data"]["required_role"], "approver", "{resp}");
    }
    assert!(!f.host.saw("steer_queued_chat_message"));

    let resp = send(&t, "steer_queued_chat_message", steer("asks")).await;
    assert!(resp.get("error").is_none(), "{resp}");
    // The other spelling of the session param is checked the same way.
    let resp = send(
        &t,
        "steer_queued_chat_message",
        json!({"session_id": "bypass", "content": "x"}),
    )
    .await;
    assert_eq!(resp["error"]["data"]["code"], FORBIDDEN_CODE, "{resp}");

    let a = connect_as(&f, "approver-token").await;
    let resp = send(&a, "steer_queued_chat_message", steer("bypass")).await;
    assert!(resp.get("error").is_none(), "{resp}");
}

#[tokio::test]
async fn collaborator_is_refused_tool_approval() {
    let f = setup().await;
    assert_refused(
        &f,
        "collaborator-token",
        "submit_agent_approval",
        json!({"chat_session_id": "c", "tool_use_id": "t", "approved": true}),
    )
    .await;
    assert_allowed(&f, "collaborator-token", "submit_agent_answer", json!({})).await;
}

#[tokio::test]
async fn approver_is_refused_a_terminal() {
    let f = setup().await;
    assert_refused(
        &f,
        "approver-token",
        "spawn_pty",
        json!({"workspace_id": "w"}),
    )
    .await;
    assert_allowed(&f, "approver-token", "stop_agent", json!({})).await;
}

#[tokio::test]
async fn operator_is_refused_settings() {
    let f = setup().await;
    assert_refused(
        &f,
        "operator-token",
        "set_app_setting",
        json!({"key": "theme", "value": "dark"}),
    )
    .await;
    assert_allowed(&f, "operator-token", "spawn_pty", json!({})).await;
}

#[tokio::test]
async fn a_device_paired_before_roles_is_an_owner() {
    let f = setup().await;
    for method in [
        "send_chat_message",
        "submit_agent_approval",
        "spawn_pty",
        "set_app_setting",
    ] {
        assert_allowed(&f, "legacy-token", method, json!({"key": "theme"})).await;
    }
    // Pairing today also yields an Owner.
    let t = WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport;
    t.authenticate_pairing("pairing-token", "new-device")
        .await
        .unwrap();
    let resp = send(&t, "get_app_setting", json!({"key": "theme"})).await;
    assert!(resp.get("error").is_none(), "{resp}");
}

#[tokio::test]
async fn an_unlisted_method_never_reaches_the_host() {
    let f = setup().await;
    let error = assert_refused(&f, "legacy-token", "no_such_method", json!({})).await;
    assert_eq!(error["message"], "Unknown method: no_such_method");
}

#[tokio::test]
async fn even_an_owner_cannot_write_relay_settings_remotely() {
    let f = setup().await;
    let error = assert_refused(
        &f,
        "legacy-token",
        "set_app_setting",
        json!({"key": "relay_url", "value": "wss://evil.example"}),
    )
    .await;
    assert_eq!(error["data"]["reason"], "protected_setting");
}

#[tokio::test]
async fn terminals_a_client_opened_are_closed_when_it_disconnects() {
    let f = setup().await;
    let t = connect_as(&f, "operator-token").await;
    let resp = send(&t, "spawn_pty", json!({})).await;
    assert_eq!(resp["result"]["pty_id"], 7);
    t.close().await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !f.host.saw("close_pty") {
        assert!(
            tokio::time::Instant::now() < deadline,
            "close_pty never dispatched: {:?}",
            f.host.calls()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        f.host
            .calls()
            .contains(&("close_pty".to_string(), "operator".to_string()))
    );
}

/// The standalone server's own `set_app_setting` handler refuses relay
/// settings too, independently of the gate in front of it.
#[tokio::test]
async fn the_standalone_settings_handler_refuses_relay_keys() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    claudette::db::Database::open(&db_path).unwrap();
    let state = Arc::new(ServerState::new(db_path, dir.path().join("workspaces")));

    let err = claudette_server::handler::dispatch(
        &state,
        "set_app_setting",
        json!({"key": "relay_url", "value": "wss://evil.example"}),
    )
    .await
    .unwrap_err();
    assert!(err.starts_with("Forbidden"), "{err}");
    let stored =
        claudette_server::handler::dispatch(&state, "get_app_setting", json!({"key": "relay_url"}))
            .await
            .unwrap();
    assert_eq!(stored, Value::Null);

    claudette_server::handler::dispatch(
        &state,
        "set_app_setting",
        json!({"key": "theme", "value": "dark"}),
    )
    .await
    .unwrap();
}

/// Wait for the next event named `name` on `rx`, failing after a deadline.
async fn next_named(
    rx: &mut broadcast::Receiver<claudette::transport::ServerEvent>,
    name: &str,
) -> Vec<String> {
    let mut seen = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let event = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("{name} never arrived; saw {seen:?}"))
            .unwrap();
        seen.push(event.event.clone());
        if event.event == name {
            return seen;
        }
    }
}

#[tokio::test]
async fn terminal_output_reaches_only_operators_and_above() {
    let f = setup().await;
    let approver = connect_as(&f, "approver-token").await;
    let operator = connect_as(&f, "operator-token").await;
    let mut approver_events = approver.event_stream();
    let mut operator_events = operator.event_stream();
    // Both connections are subscribed once a request has round-tripped.
    send(&approver, "stop_agent", json!({})).await;
    send(&operator, "stop_agent", json!({})).await;

    for event in ["pty-output", "pty-exit", "agent-stream"] {
        f.host
            .events
            .send(json!({"event": event, "payload": {"pty_id": 1}}))
            .unwrap();
    }
    // Events arrive in order, so by the time the approver sees the chat
    // event, any terminal event sent before it would have arrived too.
    assert_eq!(
        next_named(&mut approver_events, "agent-stream").await,
        ["agent-stream"]
    );
    assert_eq!(
        next_named(&mut operator_events, "agent-stream").await,
        ["pty-output", "pty-exit", "agent-stream"]
    );
}

#[tokio::test]
async fn the_standalone_diff_handlers_refuse_paths_outside_shared_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    claudette::db::Database::open(&db_path).unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::write(home.join(".ssh/id_ed25519"), "PRIVATE").unwrap();
    let state = Arc::new(ServerState::new(db_path, dir.path().join("workspaces")));

    for (method, rev_key) in [
        ("load_file_diff", "merge_base"),
        ("load_commit_file_diff", "commit_hash"),
    ] {
        let err = claudette_server::handler::dispatch(
            &state,
            method,
            json!({
                "worktree_path": home.to_string_lossy(),
                "file_path": ".ssh/id_ed25519",
                rev_key: "abc123",
                "diff_layer": "untracked",
            }),
        )
        .await
        .unwrap_err();
        assert!(err.starts_with("Forbidden"), "{method}: {err}");
        assert!(!err.contains("PRIVATE"));
    }
}

/// Hosts disagree on which spelling of the chat id wins, so a bypassing
/// agent named under either one refuses a Collaborator, even when the
/// other spelling names an agent that asks, or is null.
#[tokio::test]
async fn a_collaborator_cannot_reach_a_bypassing_agent_under_another_spelling() {
    let f = setup().await;
    let t = connect_as(&f, "collaborator-token").await;
    for method in ["send_chat_message", "steer_queued_chat_message"] {
        for ids in [
            json!({"chat_session_id": null, "session_id": "bypass"}),
            json!({"chat_session_id": "asks", "session_id": "bypass"}),
        ] {
            let mut params = ids.clone();
            params["content"] = json!("hi");
            params["permission_level"] = json!("readonly");
            let resp = send(&t, method, params).await;
            assert_eq!(
                resp["error"]["data"]["code"], FORBIDDEN_CODE,
                "{method} {ids}: {resp}"
            );
        }
        assert!(!f.host.saw(method), "{method} reached the host");
    }
}

/// `capabilities` carries each device's own role (#1203), written by the
/// transport from the authenticated session whatever the host answered
/// (this host claims `owner` for everyone), so it holds for the desktop's
/// in-process host and the standalone server alike. A device paired
/// before roles existed is an Owner.
#[tokio::test]
async fn capabilities_tells_each_device_its_own_role() {
    let f = setup().await;
    for (token, role) in [
        ("viewer-token", "viewer"),
        ("collaborator-token", "collaborator"),
        ("approver-token", "approver"),
        ("operator-token", "operator"),
        ("legacy-token", "owner"),
    ] {
        let t = connect_as(&f, token).await;
        let resp = send(&t, "capabilities", json!({})).await;
        assert_eq!(resp["result"]["role"], role, "{token}: {resp}");
        assert_eq!(resp["result"]["features"], json!(["chat"]), "{resp}");
    }
}

/// The role in `capabilities` is advisory: a client that claims another
/// role is still told its own, and still refused what its role can't do.
/// (The role check itself is pinned per role by the tests above.)
#[tokio::test]
async fn a_client_claiming_a_higher_role_gains_nothing() {
    let f = setup().await;
    let t = connect_as(&f, "viewer-token").await;
    let resp = send(&t, "capabilities", json!({"role": "owner"})).await;
    assert_eq!(resp["result"]["role"], "viewer", "{resp}");
    let resp = send(&t, "spawn_pty", json!({"role": "owner"})).await;
    assert_eq!(resp["error"]["code"], FORBIDDEN_RPC_CODE, "{resp}");
    assert!(!f.host.saw("spawn_pty"));
}

/// `send_chat_photos` prompts the agent like `send_chat_message`, so it
/// gets the same clamp and the same running-without-approval refusal.
#[tokio::test]
async fn a_collaborator_photo_send_is_confined_like_a_prompt() {
    let f = setup().await;
    let t = connect_as(&f, "collaborator-token").await;
    let resp = send(
        &t,
        "send_chat_photos",
        json!({"chat_session_id": "c", "content": "hi", "message_id": "m", "photos": []}),
    )
    .await;
    assert!(resp.get("error").is_none(), "{resp}");
    assert_eq!(
        f.host.params_of("send_chat_photos")["permission_level"],
        "standard"
    );
    let resp = send(
        &t,
        "send_chat_photos",
        json!({"chat_session_id": "bypass", "content": "hi", "message_id": "m2",
               "permission_level": "readonly", "photos": []}),
    )
    .await;
    assert_eq!(
        resp["error"]["data"]["reason"], "running_without_approval",
        "{resp}"
    );
}
