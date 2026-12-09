//! The capability handshake over a real TLS + WebSocket server, driven by
//! the client transport the phone uses (`claudette::model::capabilities`).

use std::sync::Arc;
use std::time::Duration;

use claudette::model::capabilities::{self, HostKind};
use claudette::plugin_runtime::PluginRegistry;
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::ws::ServerState;
use claudette_server::{ServerHandle, ServerOptions, StandaloneHost};
use serde_json::{Value, json};

struct Fixture {
    _dirs: Vec<tempfile::TempDir>,
    handle: ServerHandle,
    pairing_token: String,
    state: Arc<ServerState>,
}

async fn setup() -> Fixture {
    let state_dir = tempfile::tempdir().unwrap();
    let worktree_base = state_dir.path().join("workspaces");
    std::fs::create_dir_all(&worktree_base).unwrap();
    let state = Arc::new(ServerState::new_with_plugins(
        state_dir.path().join("test.db"),
        worktree_base,
        PluginRegistry::discover(state_dir.path()),
    ));
    let config_dir = tempfile::tempdir().unwrap();
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("test-server".into()),
            no_mdns: true,
            config_path: Some(config_dir.path().join("server.toml")),
            tls_dir: Some(config_dir.path().to_path_buf()),
        },
        Arc::new(StandaloneHost {
            state: Arc::clone(&state),
        }),
    )
    .await
    .unwrap();
    let pairing_token = handle
        .connection_string()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    Fixture {
        _dirs: vec![state_dir, config_dir],
        handle,
        pairing_token,
        state,
    }
}

async fn connect(f: &Fixture) -> WebSocketTransport {
    WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport
}

async fn paired(f: &Fixture) -> WebSocketTransport {
    let t = connect(f).await;
    t.authenticate_pairing(&f.pairing_token, "phone")
        .await
        .unwrap();
    t
}

async fn request(t: &WebSocketTransport, method: &str) -> Value {
    t.send(json!({"method": method, "params": {}}))
        .await
        .unwrap()
}

/// An authenticated phone gets the documented shape.
#[tokio::test]
async fn an_authenticated_client_gets_the_documented_shape() {
    let f = setup().await;
    let t = paired(&f).await;
    let resp = request(&t, "capabilities").await;
    assert!(resp.get("error").is_none(), "{resp}");
    let reply = &resp["result"];

    assert_eq!(reply["protocol"], "claudette-ws");
    assert_eq!(reply["version"], 1);
    assert_eq!(reply["app_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(reply["remote_protocol"], capabilities::REMOTE_PROTOCOL);
    assert_eq!(reply["host_kind"], "server");
    assert_eq!(
        reply["features"],
        json!(capabilities::host_features(HostKind::Server))
    );
    let methods: Vec<&str> = reply["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let mut sorted = methods.clone();
    sorted.sort();
    assert_eq!(methods, sorted, "methods are not sorted");
    for m in capabilities::mobile_methods(HostKind::Server)
        .iter()
        .chain(&["load_initial_data"])
    {
        assert!(methods.contains(m), "{m} missing from {methods:?}");
    }
    // What a phone derives from it.
    assert_eq!(
        capabilities::features_from_reply(Ok(reply)).unwrap(),
        capabilities::host_features(HostKind::Server)
    );
}

/// Before authenticating, `capabilities` is refused like everything else.
#[tokio::test]
async fn an_unauthenticated_call_is_refused() {
    let f = setup().await;
    let t = connect(&f).await;
    let resp = request(&t, "capabilities").await;
    assert!(resp.get("result").is_none(), "{resp}");
    assert_eq!(resp["error"]["message"], "Must authenticate first");
}

/// A method this server doesn't serve (one a newer phone may try) gets the
/// pinned legacy reply: the bare `Unknown method: <name>` message, which is
/// exactly what a server that predates the handshake answers to
/// `capabilities` (`capabilities::LEGACY_UNKNOWN_METHOD`).
#[tokio::test]
async fn an_unknown_method_gets_the_pinned_legacy_reply() {
    let f = setup().await;
    let t = paired(&f).await;
    let resp = request(&t, "inbox_from_the_future").await;
    assert!(resp.get("result").is_none(), "{resp}");
    assert_eq!(
        resp["error"]["message"],
        "Unknown method: inbox_from_the_future"
    );
    assert_eq!(
        capabilities::LEGACY_UNKNOWN_METHOD,
        format!("Unknown method: {}", "capabilities")
    );
    // The handler's own fall-through answers the same way, for a method
    // that passes the role check but that nothing serves.
    let direct =
        claudette_server::handler::dispatch(&f.state, "inbox_from_the_future", json!({})).await;
    assert_eq!(direct, Err("Unknown method: inbox_from_the_future".into()));
}

/// The server fans events out by name without knowing them: an event a
/// newer host adds reaches a paired client (an Owner; lower roles get only
/// events listed in `remote_access::events`).
#[tokio::test]
async fn events_with_unknown_names_reach_paired_clients() {
    let f = setup().await;
    let t = paired(&f).await;
    let mut events = t.event_stream();
    // The connection subscribes before reading its first request, so once
    // one is answered nothing sent afterwards can be missed.
    request(&t, "capabilities").await;
    f.state
        .events
        .send(json!({"event": "inbox-from-the-future", "payload": {"n": 1}}))
        .unwrap();
    let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("the unknown event never arrived")
        .unwrap();
    assert_eq!(event.event, "inbox-from-the-future");
    assert_eq!(event.payload, json!({"n": 1}));
}
