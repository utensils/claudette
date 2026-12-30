//! The Factories area (#1187) on the headless server, driven by the client
//! transport the phone uses: nothing of factories before authenticating,
//! and, once authenticated, no `factories` feature and no factory method
//! (the server has no factory orchestrator; the desktop serves them).
//! The desktop's in-process server ("Share this machine") runs the same
//! connection loop, so its pre-authentication refusal is this one.

use std::sync::Arc;

use claudette::model::capabilities::factories::{CONTRACT_METHODS, FACTORIES};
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
        Arc::new(StandaloneHost { state }),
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
    }
}

async fn connect(f: &Fixture) -> WebSocketTransport {
    WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport
}

async fn call(t: &WebSocketTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .unwrap()
}

#[tokio::test]
async fn an_unauthenticated_caller_reaches_no_factory_method() {
    let f = setup().await;
    for method in CONTRACT_METHODS {
        // A fresh connection each: the server drops one after a few
        // unauthenticated requests.
        let anonymous = connect(&f).await;
        let resp = call(&anonymous, method, json!({"factory_id": "f"})).await;
        assert!(resp.get("result").is_none(), "{method}: {resp}");
        assert_eq!(
            resp["error"]["message"], "Must authenticate first",
            "{method}"
        );
    }
}

#[tokio::test]
async fn the_server_claims_no_factories() {
    let f = setup().await;
    let phone = connect(&f).await;
    phone
        .authenticate_pairing(&f.pairing_token, "phone")
        .await
        .unwrap();
    let caps = call(&phone, "capabilities", json!({})).await;
    let features = caps["result"]["features"].as_array().unwrap();
    assert!(!features.contains(&json!(FACTORIES)), "{caps}");
    // A new phone that tried anyway gets the plain unknown-method reply.
    let resp = call(&phone, "factory_portfolio", json!({})).await;
    assert_eq!(
        resp["error"]["message"],
        "Unknown method: factory_portfolio"
    );
}
