//! Single-use pairing and local-only role management over a real TLS +
//! WebSocket connection.
//!
//! A recording host stands in for whatever serves requests, so a test can
//! assert a refused call never reached it.

use std::io::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::remote_access::methods::LOCAL_ONLY_METHODS;
use claudette::remote_access::{AuthorizedCall, FORBIDDEN_CODE, FORBIDDEN_RPC_CODE, Role};
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::auth::ServerConfig;
use claudette_server::{RpcHost, ServerHandle, ServerOptions};
use serde_json::{Value, json};
use tokio::sync::broadcast;

struct RecordingHost {
    calls: Mutex<Vec<String>>,
    events: broadcast::Sender<Value>,
}

#[async_trait::async_trait]
impl RpcHost for RecordingHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        self.calls.lock().unwrap().push(call.method().to_string());
        Ok(json!({"ok": true}))
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    async fn session_bypasses_approval(&self, _chat_session_id: &str) -> Option<bool> {
        None
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    config_path: std::path::PathBuf,
    handle: ServerHandle,
    host: Arc<RecordingHost>,
}

impl Fixture {
    fn saw(&self, method: &str) -> bool {
        self.host.calls.lock().unwrap().iter().any(|m| m == method)
    }

    /// The token at the end of the current connection string.
    fn pairing_token(&self) -> String {
        token_of(&self.handle.connection_string())
    }

    fn on_disk(&self) -> ServerConfig {
        toml::from_str(&std::fs::read_to_string(&self.config_path).unwrap()).unwrap()
    }

    async fn device_id(&self, name: &str) -> String {
        self.handle
            .pairing()
            .devices()
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("{name} is not paired"))
            .id
    }
}

fn token_of(connection_string: &str) -> String {
    connection_string.rsplit('/').next().unwrap().to_string()
}

async fn setup() -> Fixture {
    let host = Arc::new(RecordingHost {
        calls: Mutex::new(Vec::new()),
        events: broadcast::channel(16).0,
    });
    let dir = tempfile::tempdir().unwrap();
    let config_path = dir.path().join("server.toml");
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("pairing-test".into()),
            no_mdns: true,
            config_path: Some(config_path.clone()),
            tls_dir: Some(dir.path().to_path_buf()),
        },
        host.clone(),
    )
    .await
    .unwrap();
    Fixture {
        _dir: dir,
        config_path,
        handle,
        host,
    }
}

async fn connect(f: &Fixture) -> WebSocketTransport {
    WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport
}

/// Pair a new device under `name`; returns the connection and its token.
async fn pair(f: &Fixture, name: &str) -> (WebSocketTransport, String) {
    let t = connect(f).await;
    let auth = t
        .authenticate_pairing(&f.pairing_token(), name)
        .await
        .unwrap();
    (t, auth.session_token.unwrap())
}

async fn send(t: &WebSocketTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .unwrap()
}

async fn assert_closes(t: &WebSocketTransport, why: &str) {
    let mut closed = t.closed();
    tokio::time::timeout(Duration::from_secs(5), closed.wait_for(|c| *c))
        .await
        .unwrap_or_else(|_| panic!("the connection stayed open after {why}"))
        .unwrap();
}

#[tokio::test]
async fn a_connection_string_pairs_exactly_one_device() {
    let f = setup().await;
    let mut changes = f.handle.pairing().subscribe();
    let first = f.handle.connection_string();
    let mut paired = f.handle.pairing().subscribe_paired();

    // The auth message and its answer are what older clients send and read.
    let t = connect(&f).await;
    let auth = t
        .authenticate_pairing(&token_of(&first), "phone")
        .await
        .unwrap();
    assert_eq!(auth.server_name, "pairing-test");
    assert!(auth.session_token.is_some());

    let second = f.handle.connection_string();
    assert_ne!(first, second, "the connection string did not rotate");
    // The Share modal and the headless console announce the new device.
    let device = paired.try_recv().expect("no new-device notice");
    assert_eq!(
        (device.name.as_str(), device.role.as_str()),
        ("phone", "owner")
    );
    // Watchers (the Share modal, the headless console) learn the new one.
    tokio::time::timeout(Duration::from_secs(5), changes.wait_for(|cs| *cs == second))
        .await
        .expect("no pairing-changed notice")
        .unwrap();

    let again = connect(&f).await;
    let Err(err) = again
        .authenticate_pairing(&token_of(&first), "laptop")
        .await
    else {
        panic!("a used connection string paired a second device");
    };
    assert!(err.contains("Authentication failed"), "{err}");
    let laptop = connect(&f).await;
    laptop
        .authenticate_pairing(&token_of(&second), "laptop")
        .await
        .unwrap();
    assert_eq!(f.handle.pairing().devices().await.unwrap().len(), 2);
    // The first device's session still works.
    let reconnect = connect(&f).await;
    reconnect
        .authenticate_session(&auth.session_token.unwrap())
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clients_racing_with_one_token_have_exactly_one_winner() {
    let f = setup().await;
    for round in 0..5 {
        let token = f.pairing_token();
        let mut clients = Vec::new();
        for _ in 0..8 {
            clients.push(connect(&f).await);
        }
        let attempts = clients.iter().enumerate().map(|(i, t)| {
            let token = token.clone();
            async move { t.authenticate_pairing(&token, &format!("racer-{i}")).await }
        });
        let results = futures_util::future::join_all(attempts).await;
        let winners = results.iter().filter(|r| r.is_ok()).count();
        assert_eq!(winners, 1, "round {round}: {winners} clients paired");
        assert_eq!(f.handle.pairing().devices().await.unwrap().len(), round + 1);
    }
}

#[tokio::test]
async fn a_device_pairs_with_the_chosen_role_and_it_is_saved() {
    let f = setup().await;
    let before = f.handle.connection_string();
    f.handle
        .pairing()
        .set_pairing_role(Role::Viewer)
        .await
        .unwrap();
    assert_ne!(
        f.handle.connection_string(),
        before,
        "a string shown for another role must stop working"
    );
    let (t, _) = pair(&f, "tablet").await;

    let on_disk = f.on_disk();
    assert_eq!(on_disk.auth.pairing_role.as_str(), "viewer");
    assert_eq!(on_disk.sessions[0].role.as_str(), "viewer");

    let resp = send(&t, "spawn_pty", json!({})).await;
    assert_eq!(resp["error"]["data"]["code"], FORBIDDEN_CODE, "{resp}");
    assert!(!f.saw("spawn_pty"));
}

#[tokio::test]
async fn a_role_change_ends_the_live_connection_and_applies_on_reconnect() {
    let f = setup().await;
    let (t, token) = pair(&f, "laptop").await;
    let resp = send(&t, "spawn_pty", json!({})).await;
    assert!(resp.get("error").is_none(), "{resp}");

    let id = f.device_id("laptop").await;
    let changed = f
        .handle
        .pairing()
        .set_device_role(&id, Role::Viewer)
        .await
        .unwrap();
    assert_eq!(changed.role, "viewer");
    assert_closes(&t, "a role change").await;
    assert_eq!(f.on_disk().sessions[0].role.as_str(), "viewer");

    let back = connect(&f).await;
    back.authenticate_session(&token).await.unwrap();
    let resp = send(&back, "write_pty", json!({"pty_id": 1, "data": "ls"})).await;
    assert_eq!(resp["error"]["code"], FORBIDDEN_RPC_CODE, "{resp}");
    assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");
}

#[tokio::test]
async fn revoking_a_device_ends_its_connection() {
    let f = setup().await;
    let (t, token) = pair(&f, "lost-phone").await;
    let (other, _) = pair(&f, "laptop").await;
    let id = f.device_id("lost-phone").await;
    f.handle.pairing().revoke_device(&id).await.unwrap();
    assert_closes(&t, "revoking the device").await;
    assert!(
        connect(&f)
            .await
            .authenticate_session(&token)
            .await
            .is_err()
    );
    // Other devices stay connected.
    let resp = send(&other, "load_initial_data", json!({})).await;
    assert!(resp.get("error").is_none(), "{resp}");
}

#[tokio::test]
async fn an_edit_by_another_process_reaches_the_running_server() {
    let f = setup().await;
    let (t, token) = pair(&f, "laptop").await;
    let id = f.device_id("laptop").await;

    // What `claudette-server set-role` does.
    ServerConfig::edit_file(&f.config_path, |c| c.set_device_role(&id, Role::Viewer))
        .unwrap()
        .unwrap();
    assert_closes(&t, "a role change made by the CLI").await;

    // The server's own next write keeps the CLI's change.
    let back = connect(&f).await;
    back.authenticate_session(&token).await.unwrap();
    let (_other, _) = pair(&f, "tablet").await;
    let on_disk = f.on_disk();
    let laptop = on_disk
        .sessions
        .iter()
        .find(|s| s.name == "laptop")
        .unwrap();
    assert_eq!(laptop.role.as_str(), "viewer");
    let resp = send(&back, "spawn_pty", json!({})).await;
    assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");

    // A fresh string printed by `new-pairing` is the one that pairs.
    let printed = ServerConfig::new_pairing(&f.config_path, None).unwrap();
    let printed = printed.auth.pairing_token;
    let t = connect(&f).await;
    t.authenticate_pairing(&printed, "desktop").await.unwrap();
}

/// `new-pairing` while `server.toml` is missing: the running server would
/// read a new, empty config as every device revoked.
#[tokio::test]
async fn new_pairing_never_replaces_a_running_servers_missing_config() {
    let mut f = setup().await;
    let (_t, token) = pair(&f, "phone").await;
    // Again if the server wrote the file back in between.
    let refused = (0..20).find_map(|_| {
        std::fs::remove_file(&f.config_path).unwrap();
        ServerConfig::new_pairing(&f.config_path, None).err()
    });
    let refused = refused.expect("a missing config was replaced").to_string();
    assert!(refused.contains("a server is running with it"), "{refused}");
    returns_and_is_served(&f, &token).await.unwrap();
    // Now it is back, and so is the command.
    let config = ServerConfig::new_pairing(&f.config_path, Some(Role::Viewer)).unwrap();
    assert_eq!(config.sessions.len(), 1);
    assert_eq!(config.auth.pairing_role.as_str(), "viewer");

    // Without a server, nothing is lost by starting over.
    f.handle.stop_and_wait().await;
    std::fs::remove_file(&f.config_path).unwrap();
    ServerConfig::new_pairing(&f.config_path, None).unwrap();
}

/// Setting up a machine: the string printed before the first start pairs.
#[tokio::test]
async fn new_pairing_works_before_the_first_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new/server.toml");
    let config = ServerConfig::new_pairing(&path, Some(Role::Collaborator)).unwrap();
    let saved: ServerConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved.auth.pairing_token, config.auth.pairing_token);
    assert_eq!(saved.auth.pairing_role.as_str(), "collaborator");
}

#[tokio::test]
async fn paired_devices_cannot_manage_roles_or_other_devices() {
    let f = setup().await;
    let (owner, owner_token) = pair(&f, "owner-phone").await;
    let (_other, other_token) = pair(&f, "other").await;
    f.handle
        .pairing()
        .set_device_role(&f.device_id("other").await, Role::Viewer)
        .await
        .unwrap();
    let other_id = f.device_id("other").await;

    for method in LOCAL_ONLY_METHODS {
        let resp = send(
            &owner,
            method,
            json!({"id": other_id, "device": other_id, "role": "owner"}),
        )
        .await;
        assert_eq!(
            resp["error"]["code"], FORBIDDEN_RPC_CODE,
            "{method}: {resp}"
        );
        assert_eq!(resp["error"]["data"]["reason"], "unknown_method", "{resp}");
        assert!(!f.saw(method), "{method} reached the host");
    }

    // Un-pairing names only the caller, whatever the params say.
    let resp = send(
        &owner,
        "revoke_session",
        json!({"session_token": other_token, "id": other_id}),
    )
    .await;
    assert_eq!(resp["result"]["revoked"], true, "{resp}");
    let devices = f.handle.pairing().devices().await.unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, other_id);
    assert_eq!(devices[0].role, "viewer");
    assert!(
        connect(&f)
            .await
            .authenticate_session(&owner_token)
            .await
            .is_err()
    );
    connect(&f)
        .await
        .authenticate_session(&other_token)
        .await
        .unwrap();
}

/// Pairing must not succeed, or use the token up, when it can't be saved.
#[cfg(unix)]
#[tokio::test]
async fn a_pairing_that_cannot_be_saved_fails_and_keeps_the_token() {
    use std::os::unix::fs::PermissionsExt;
    let f = setup().await;
    let token = f.pairing_token();
    let dir = f.config_path.parent().unwrap().to_path_buf();
    // The atomic save writes a sibling temp file, so a read-only
    // directory makes every save fail (the lock file already exists).
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let t = connect(&f).await;
    let refused = t.authenticate_pairing(&token, "phone").await.is_err();
    let role_change = f.handle.pairing().set_pairing_role(Role::Viewer).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(refused, "paired without saving the session");
    assert!(
        role_change.is_err(),
        "a management call succeeded without saving"
    );
    assert_eq!(f.pairing_token(), token, "the token rotated in memory only");
    assert!(f.handle.pairing().devices().await.unwrap().is_empty());
    assert_eq!(f.on_disk().auth.pairing_role.as_str(), "owner");
    // Once saving works again, the same string pairs.
    connect(&f)
        .await
        .authenticate_pairing(&token, "phone")
        .await
        .unwrap();
}

/// Nothing changes, and nobody pairs, without the cross-process lock.
#[tokio::test]
async fn without_the_config_lock_pairing_and_management_fail() {
    let f = setup().await;
    let token = f.pairing_token();
    let lock_path = f.config_path.with_extension("toml.lock");
    std::fs::remove_file(&lock_path).unwrap();
    // A directory where the lock file goes: the lock can't be taken.
    std::fs::create_dir(&lock_path).unwrap();
    let t = connect(&f).await;
    let refused = t.authenticate_pairing(&token, "phone").await.is_err();
    let rotate = f.handle.pairing().rotate_pairing_token().await;
    std::fs::remove_dir(&lock_path).unwrap();

    assert!(refused, "paired without the config lock");
    assert!(
        rotate.is_err(),
        "a management call ran without the config lock"
    );
    assert_eq!(f.pairing_token(), token);
    assert!(f.on_disk().sessions.is_empty());
}

/// `claudette-server regenerate-token` waits for the config lock and its
/// change survives the running server's own saves.
#[tokio::test]
async fn regenerate_token_from_the_cli_takes_the_lock_and_sticks() {
    let f = setup().await;
    let (t, old_session) = pair(&f, "laptop").await;

    // Run the binary once first: the first launch of a freshly built
    // binary can be slow (macOS scans it), which would hide a CLI that
    // didn't wait for the lock.
    let warm = claudette::process::std_command(env!("CARGO_BIN_EXE_claudette-server"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(warm.status.success());

    // Hold the lock as a running server's save would.
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.config_path.with_extension("toml.lock"))
        .unwrap();
    lock.lock().unwrap();
    let logs = tempfile::tempdir().unwrap();
    let mut cli = claudette::process::std_command(env!("CARGO_BIN_EXE_claudette-server"));
    cli.arg("--config")
        .arg(&f.config_path)
        .arg("regenerate-token")
        .env("CLAUDETTE_LOG_DIR", logs.path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cli.spawn().unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    let early = child.try_wait().unwrap();
    drop(lock);
    let status = tokio::task::spawn_blocking(move || child.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        early.is_none(),
        "regenerate-token ran without the config lock"
    );
    assert!(status.success());

    assert_closes(&t, "regenerate-token").await;
    let new_token = f.on_disk().auth.pairing_token;
    // The server's next save keeps the revocation.
    connect(&f)
        .await
        .authenticate_pairing(&new_token, "desktop")
        .await
        .unwrap();
    let on_disk = f.on_disk();
    assert_eq!(on_disk.sessions.len(), 1);
    assert_eq!(on_disk.sessions[0].name, "desktop");
    assert!(
        connect(&f)
            .await
            .authenticate_session(&old_session)
            .await
            .is_err()
    );
}

const LONG_AGO: &str = "2020-01-01T00:00:00Z";

/// Make every device look last seen long ago, so the next authentication
/// has a `last_seen` to save.
fn age_last_seen(f: &Fixture) {
    ServerConfig::edit_file(&f.config_path, |c| {
        for s in &mut c.sessions {
            s.last_seen = LONG_AGO.into();
        }
    })
    .unwrap();
}

/// Hold the config lock the way another process would.
fn hold_lock(f: &Fixture) -> std::fs::File {
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.config_path.with_extension("toml.lock"))
        .unwrap();
    lock.lock().unwrap();
    lock
}

/// Authenticate a returning device and have one request served.
async fn returns_and_is_served(f: &Fixture, token: &str) -> Result<(), String> {
    let t = connect(f).await;
    t.authenticate_session(token).await.map(|_| ())?;
    let resp = t
        .send(json!({"method": "list_repositories", "params": {}}))
        .await?;
    if resp["result"]["ok"] == true {
        Ok(())
    } else {
        Err(resp.to_string())
    }
}

/// A paired device gets in when its `last_seen` can't be saved (#1410).
/// Pairing and management still fail closed.
#[cfg(unix)]
#[tokio::test]
async fn a_returning_device_gets_in_when_last_seen_cannot_be_saved() {
    use std::os::unix::fs::PermissionsExt;
    let f = setup().await;
    let (_t, token) = pair(&f, "phone").await;
    age_last_seen(&f);
    let dir = f.config_path.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let served = returns_and_is_served(&f, &token).await;
    let unknown = returns_and_is_served(&f, "not-a-session").await;
    let paired = connect(&f)
        .await
        .authenticate_pairing(&f.pairing_token(), "laptop")
        .await
        .is_ok();
    let managed = f.handle.pairing().rotate_pairing_token().await.is_ok();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    served.unwrap();
    assert!(unknown.is_err(), "an unknown session got in");
    assert!(!paired, "paired without saving the session");
    assert!(!managed, "a management call succeeded without saving");
    assert_eq!(f.on_disk().sessions[0].last_seen, LONG_AGO);

    // Saved again as soon as saving works.
    returns_and_is_served(&f, &token).await.unwrap();
    assert_ne!(f.on_disk().sessions[0].last_seen, LONG_AGO);
}

/// While another process sits on the config lock, a paired device still
/// gets in, one revoked in the file does not, and everything that has to
/// save fails within a bound instead of waiting for ever (#1410).
#[tokio::test]
async fn a_stuck_config_lock_keeps_no_paired_device_out_and_no_caller_waiting() {
    let f = setup().await;
    let (_a, kept) = pair(&f, "phone").await;
    let (_b, revoked) = pair(&f, "laptop").await;
    age_last_seen(&f);
    let lock = hold_lock(&f);
    let mut edited = f.on_disk();
    assert!(edited.revoke_session(&revoked));
    edited.save(&f.config_path).unwrap();

    tokio::time::timeout(Duration::from_secs(5), returns_and_is_served(&f, &kept))
        .await
        .expect("a returning device waited for the config lock")
        .unwrap();
    assert!(
        returns_and_is_served(&f, &revoked).await.is_err(),
        "a device revoked in the file got in"
    );

    let bound = Duration::from_secs(20);
    let token = f.pairing_token();
    let t = connect(&f).await;
    let pairing = f.handle.pairing();
    let (paired, rotated, listed) = tokio::time::timeout(bound, async {
        tokio::join!(
            t.authenticate_pairing(&token, "tablet"),
            pairing.rotate_pairing_token(),
            pairing.devices(),
        )
    })
    .await
    .expect("a caller waited for the config lock without a bound");
    assert!(paired.is_err(), "paired without the config lock");
    assert!(rotated.is_err() && listed.is_err());
    // The `claudette-server` subcommands too.
    let path = f.config_path.clone();
    let cli = tokio::task::spawn_blocking(move || {
        ServerConfig::edit_file(&path, ServerConfig::regenerate_token).map_err(|e| e.to_string())
    });
    let err = tokio::time::timeout(bound, cli)
        .await
        .expect("a subcommand waited for the config lock without a bound")
        .unwrap()
        .unwrap_err();
    assert!(err.contains("another process is still holding it"), "{err}");

    drop(lock);
    f.handle.pairing().rotate_pairing_token().await.unwrap();
    assert_ne!(f.pairing_token(), token);
}

/// With no readable `server.toml` nothing says a device is still paired, so
/// a returning device is refused rather than let in from memory.
#[tokio::test]
async fn a_returning_device_is_refused_while_the_config_cannot_be_read() {
    let f = setup().await;
    let (_t, token) = pair(&f, "phone").await;
    // The lock stops the running server from writing the file back.
    let lock = hold_lock(&f);
    let saved = std::fs::read(&f.config_path).unwrap();
    std::fs::remove_file(&f.config_path).unwrap();
    let missing = returns_and_is_served(&f, &token).await.unwrap_err();
    std::fs::write(&f.config_path, "not toml [").unwrap();
    let invalid = returns_and_is_served(&f, &token).await.unwrap_err();
    // Not the answer that makes a client ask to pair again.
    assert_eq!(missing, claudette_server::ws::SESSION_UNCHECKED);
    assert_eq!(invalid, claudette_server::ws::SESSION_UNCHECKED);
    assert!(!missing.contains("Authentication failed"));
    std::fs::write(&f.config_path, saved).unwrap();
    drop(lock);
    returns_and_is_served(&f, &token).await.unwrap();
}

/// What can happen to `server.toml` under a running server.
fn damage(f: &Fixture, contents: Option<&[u8]>) {
    match contents {
        Some(bytes) => std::fs::write(&f.config_path, bytes).unwrap(),
        None => std::fs::remove_file(&f.config_path).unwrap(),
    }
}

const DAMAGED: [Option<&[u8]>; 4] = [None, Some(b"not toml ["), Some(b""), Some(b"\xff\xfe")];

/// A missing or invalid `server.toml` is saved back from memory, so a
/// paired device is let in again at once instead of being locked out.
#[tokio::test]
async fn a_returning_device_gets_in_after_the_config_was_lost_or_broken() {
    let f = setup().await;
    let (_t, token) = pair(&f, "phone").await;
    for contents in DAMAGED {
        damage(&f, contents);
        returns_and_is_served(&f, &token)
            .await
            .unwrap_or_else(|e| panic!("{contents:?}: {e}"));
        assert_eq!(f.on_disk().sessions.len(), 1, "{contents:?}");
    }
}

/// The same without any device connecting.
#[tokio::test]
async fn a_running_server_repairs_a_broken_config_by_itself() {
    let f = setup().await;
    let (_t, _) = pair(&f, "phone").await;
    let before = f.on_disk().sessions[0].token.clone();
    for contents in DAMAGED {
        damage(&f, contents);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let text = std::fs::read_to_string(&f.config_path).unwrap_or_default();
                if let Ok(config) = toml::from_str::<ServerConfig>(&text) {
                    assert_eq!(config.sessions[0].token, before);
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never repaired: {contents:?}"));
    }
}

/// Saving the config back restores what the server last knew, revocations
/// and role changes included, whoever made them.
#[tokio::test]
async fn repairing_the_config_brings_back_no_revoked_device_or_old_role() {
    let f = setup().await;
    let (_a, kept) = pair(&f, "laptop").await;
    let (_b, revoked_here) = pair(&f, "lost-phone").await;
    let (c, revoked_by_cli) = pair(&f, "old-tablet").await;
    let id = f.device_id("lost-phone").await;
    f.handle.pairing().revoke_device(&id).await.unwrap();
    let laptop = f.device_id("laptop").await;
    ServerConfig::edit_file(&f.config_path, |config| {
        assert!(config.revoke_session(&revoked_by_cli));
        config.set_device_role(&laptop, Role::Viewer).unwrap();
    })
    .unwrap();
    assert_closes(&c, "a revocation made by the CLI").await;

    for contents in DAMAGED {
        for token in [&revoked_here, &revoked_by_cli] {
            damage(&f, contents);
            let err = returns_and_is_served(&f, token).await.unwrap_err();
            assert!(err.contains("Authentication failed"), "{contents:?}: {err}");
        }
        damage(&f, contents);
        let back = connect(&f).await;
        back.authenticate_session(&kept).await.unwrap();
        let resp = send(&back, "spawn_pty", json!({})).await;
        assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");
        assert_eq!(f.on_disk().sessions.len(), 1);
    }
}

/// `server.toml` without `token`, as someone editing it by hand would
/// leave it (no lock taken).
fn text_without(f: &Fixture, token: &str) -> String {
    let mut config = f.on_disk();
    assert!(config.revoke_session(token));
    toml::to_string_pretty(&config).unwrap()
}

/// A hand edit that also breaks the file never took effect: the last valid
/// version comes back, with the access it gave. Saved again without the
/// mistake, the edit holds, and no later repair undoes it.
#[tokio::test]
async fn a_hand_edit_with_a_syntax_error_takes_effect_once_it_is_valid() {
    let f = setup().await;
    let (_a, kept) = pair(&f, "laptop").await;
    let (_b, removed) = pair(&f, "phone").await;
    let laptop = f.device_id("laptop").await;
    let mut edited = f.on_disk();
    assert!(edited.revoke_session(&removed));
    edited.set_device_role(&laptop, Role::Viewer).unwrap();
    let edited = toml::to_string_pretty(&edited).unwrap();

    std::fs::write(&f.config_path, format!("{edited}\nrole = \"view")).unwrap();
    returns_and_is_served(&f, &removed).await.unwrap();
    assert_eq!(f.on_disk().sessions.len(), 2);

    std::fs::write(&f.config_path, &edited).unwrap();
    f.handle.pairing().sync().await;
    for contents in DAMAGED {
        let err = returns_and_is_served(&f, &removed).await.unwrap_err();
        assert!(err.contains("Authentication failed"), "{contents:?}: {err}");
        damage(&f, contents);
        let back = connect(&f).await;
        back.authenticate_session(&kept).await.unwrap();
        let resp = send(&back, "spawn_pty", json!({})).await;
        assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");
    }
}

/// A file saved in place is empty for a moment. That is not a broken file:
/// saving the old one back over it would undo the edit.
#[tokio::test]
async fn a_file_caught_while_it_is_being_saved_is_not_overwritten() {
    let f = setup().await;
    let (_a, _) = pair(&f, "laptop").await;
    let (_b, removed) = pair(&f, "phone").await;
    let edited = text_without(&f, &removed);
    for half in ["", &edited[..edited.len() / 2]] {
        // One handle throughout, as an editor has it.
        let mut file = std::fs::File::create(&f.config_path).unwrap();
        file.write_all(half.as_bytes()).unwrap();
        let pairing = Arc::clone(f.handle.pairing());
        let sync = tokio::spawn(async move { pairing.sync().await });
        tokio::time::sleep(Duration::from_millis(40)).await;
        file.write_all(&edited.as_bytes()[half.len()..]).unwrap();
        drop(file);
        sync.await.unwrap();
        assert_eq!(f.on_disk().sessions.len(), 1, "{half:?}");
        assert!(returns_and_is_served(&f, &removed).await.is_err());
    }
}

/// A subcommand revokes a device and the file breaks before the server saw
/// that. What the server remembers is older than the last valid file, so it
/// must not be saved back: the device would be paired again.
#[tokio::test]
async fn a_revocation_the_server_never_saw_is_not_undone_by_a_repair() {
    for contents in DAMAGED {
        let f = setup().await;
        let (_a, kept) = pair(&f, "laptop").await;
        let (_b, revoked) = pair(&f, "phone").await;
        ServerConfig::edit_file(&f.config_path, |c| assert!(c.revoke_session(&revoked))).unwrap();
        let valid = std::fs::read(&f.config_path).unwrap();
        damage(&f, contents);
        for _ in 0..2 {
            assert!(
                returns_and_is_served(&f, &revoked).await.is_err(),
                "{contents:?}: a revoked device got in"
            );
            f.handle.pairing().sync().await;
        }
        // Whoever puts the file right again gets everyone else back.
        std::fs::write(&f.config_path, valid).unwrap();
        returns_and_is_served(&f, &kept).await.unwrap();
        let err = returns_and_is_served(&f, &revoked).await.unwrap_err();
        assert!(err.contains("Authentication failed"), "{err}");
    }
}

/// A repair that can't be written yet is tried again, and works as soon as
/// the file can be written: a failed save is not another process's change.
#[cfg(unix)]
#[tokio::test]
async fn a_repair_that_could_not_be_saved_works_later() {
    use std::os::unix::fs::PermissionsExt;
    let f = setup().await;
    let (_t, token) = pair(&f, "phone").await;
    let dir = f.config_path.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    damage(&f, Some(b"not toml ["));
    let refused = returns_and_is_served(&f, &token).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        refused.unwrap_err(),
        claudette_server::ws::SESSION_UNCHECKED
    );
    returns_and_is_served(&f, &token).await.unwrap();
}

/// A valid hand edit counts even when the server can't save its own form of
/// the file: a removed device or a lower role ends the connection, and a
/// repair once saving works again does not bring the old access back.
#[tokio::test]
async fn a_removal_by_hand_counts_while_nothing_can_be_saved() {
    // A directory where the temporary file goes fails every save, for root
    // and on Windows too; a read-only directory is how it really happens.
    for read_only in [false, cfg!(unix)] {
        let f = setup().await;
        let (a, kept) = pair(&f, "laptop").await;
        let (b, removed) = pair(&f, "phone").await;
        let laptop = f.device_id("laptop").await;
        let mut edited = f.on_disk();
        assert!(edited.revoke_session(&removed));
        edited.set_device_role(&laptop, Role::Viewer).unwrap();
        // Not what the server would write itself.
        let edited = format!(
            "# edited by hand\n{}",
            toml::to_string_pretty(&edited).unwrap()
        );
        let block = |on: bool| {
            let dir = f.config_path.parent().unwrap();
            if read_only {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if on { 0o555 } else { 0o755 };
                    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
                }
            } else if on {
                std::fs::create_dir(dir.join("server.toml.tmp")).unwrap();
            } else {
                std::fs::remove_dir(dir.join("server.toml.tmp")).unwrap();
            }
        };
        block(true);
        std::fs::write(&f.config_path, &edited).unwrap();
        let mut ended = Vec::new();
        for t in [&a, &b] {
            let mut closed = t.closed();
            let wait = closed.wait_for(|c| *c);
            ended.push(
                tokio::time::timeout(Duration::from_secs(5), wait)
                    .await
                    .is_ok(),
            );
        }
        let not_saved = std::fs::read_to_string(&f.config_path).unwrap() == edited;
        damage(&f, Some(b"not toml ["));
        let while_broken = returns_and_is_served(&f, &removed).await;
        block(false);
        let after = returns_and_is_served(&f, &removed).await;

        assert_eq!(ended, [true, true], "{read_only}: still connected");
        assert!(while_broken.is_err() && after.is_err(), "{read_only}");
        assert!(not_saved || read_only, "the save was meant to fail");
        assert_eq!(f.on_disk().sessions.len(), 1, "{read_only}");
        let back = connect(&f).await;
        back.authenticate_session(&kept).await.unwrap();
        let resp = send(&back, "spawn_pty", json!({})).await;
        assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");
    }
}

/// While the lock is stuck, a removal made by hand still ends the device's
/// connection, and a repair afterwards does not bring the device back.
#[tokio::test]
async fn a_removal_by_hand_counts_while_the_config_lock_is_stuck() {
    let f = setup().await;
    let (_a, kept) = pair(&f, "laptop").await;
    let (b, removed) = pair(&f, "phone").await;
    let lock = hold_lock(&f);
    std::fs::write(&f.config_path, text_without(&f, &removed)).unwrap();
    // Longer than `sync` waits for the lock, twice.
    let mut closed = b.closed();
    let ended = tokio::time::timeout(Duration::from_secs(15), closed.wait_for(|c| *c)).await;
    damage(&f, Some(b"not toml ["));
    drop(lock);
    let back = returns_and_is_served(&f, &removed).await;
    assert!(back.is_err(), "a repair brought the device back");
    assert!(ended.is_ok(), "the removed device stayed connected");
    returns_and_is_served(&f, &kept).await.unwrap();
}

/// The server refuses a device as soon as it reads a file without it, before
/// its memory takes that file over. A repair right after doesn't bring the
/// device back, or any other that was missing, however the file was lost and
/// even though nothing could wait for the stuck lock.
#[tokio::test]
async fn a_removal_the_server_acted_on_is_not_undone_by_a_repair() {
    for contents in DAMAGED {
        let f = setup().await;
        let (_a, kept) = pair(&f, "laptop").await;
        let (_b, removed) = pair(&f, "phone").await;
        let (_c, silent) = pair(&f, "tablet").await;
        let lock = hold_lock(&f);
        let mut edited = f.on_disk();
        assert!(edited.revoke_session(&removed) && edited.revoke_session(&silent));
        std::fs::write(&f.config_path, toml::to_string_pretty(&edited).unwrap()).unwrap();
        let refused = returns_and_is_served(&f, &removed).await;
        damage(&f, contents);
        drop(lock);
        returns_and_is_served(&f, &kept).await.unwrap();
        assert!(refused.is_err(), "{contents:?}: the removed device got in");
        for token in [&removed, &silent] {
            let err = returns_and_is_served(&f, token).await.unwrap_err();
            assert!(err.contains("Authentication failed"), "{contents:?}: {err}");
        }
    }
}

/// The same when it was a transaction that read the file, and it failed
/// because its save did (a full disk, say).
#[tokio::test]
async fn a_removal_read_by_a_failed_save_is_not_undone_by_a_repair() {
    let f = setup().await;
    let (_a, kept) = pair(&f, "laptop").await;
    let (_b, removed) = pair(&f, "phone").await;
    // A directory where the temporary file goes fails every save.
    let block = f.config_path.with_extension("toml.tmp");
    std::fs::create_dir(&block).unwrap();
    // Not what the server would write itself, so that it tries to save.
    let edited = format!("# edited by hand\n{}", text_without(&f, &removed));
    std::fs::write(&f.config_path, edited).unwrap();
    assert!(f.handle.pairing().devices().await.is_err());
    damage(&f, Some(b"not toml ["));
    std::fs::remove_dir(&block).unwrap();
    returns_and_is_served(&f, &kept).await.unwrap();
    let err = returns_and_is_served(&f, &removed).await.unwrap_err();
    assert!(err.contains("Authentication failed"), "{err}");
    assert_eq!(f.on_disk().sessions.len(), 1);
}

/// Once the server has stopped, a pairing it cut off can't be saved any
/// more: another server may be using the file by then.
#[tokio::test]
async fn a_stopped_server_leaves_no_pairing_that_can_still_be_saved() {
    let mut f = setup().await;
    let t = connect(&f).await;
    let token = f.pairing_token();
    // Right after a sync, so that the next one isn't what the stop waits for.
    damage(&f, Some(b""));
    while std::fs::read(&f.config_path).unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let lock = hold_lock(&f);
    let client = tokio::spawn(async move { t.authenticate_pairing(&token, "phone").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    f.handle.stop_and_wait().await;
    drop(lock);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(client.await.unwrap().is_err());
    assert!(f.on_disk().sessions.is_empty());
}

/// A lower role the server read stays: the higher one doesn't come back.
#[tokio::test]
async fn a_lower_role_the_server_acted_on_is_not_undone_by_a_repair() {
    let f = setup().await;
    let (_a, token) = pair(&f, "laptop").await;
    let id = f.device_id("laptop").await;
    let lock = hold_lock(&f);
    let mut edited = f.on_disk();
    assert_eq!(edited.sessions[0].role.as_str(), "owner");
    edited.set_device_role(&id, Role::Viewer).unwrap();
    std::fs::write(&f.config_path, toml::to_string_pretty(&edited).unwrap()).unwrap();
    returns_and_is_served(&f, &token).await.unwrap();
    damage(&f, Some(b"not toml ["));
    drop(lock);
    let back = connect(&f).await;
    back.authenticate_session(&token).await.unwrap();
    let resp = send(&back, "spawn_pty", json!({})).await;
    assert_eq!(resp["error"]["data"]["role"], "viewer", "{resp}");
    assert_eq!(f.on_disk().sessions[0].role.as_str(), "viewer");
}

/// A pairing token replaced by hand stays replaced: a repair doesn't make a
/// leaked connection string work again.
#[tokio::test]
async fn a_replaced_pairing_token_is_not_undone_by_a_repair() {
    let f = setup().await;
    let (_a, token) = pair(&f, "laptop").await;
    let lock = hold_lock(&f);
    let mut edited = f.on_disk();
    let leaked = edited.auth.pairing_token.clone();
    edited.rotate_pairing_token();
    std::fs::write(&f.config_path, toml::to_string_pretty(&edited).unwrap()).unwrap();
    returns_and_is_served(&f, &token).await.unwrap();
    damage(&f, Some(b"not toml ["));
    drop(lock);
    returns_and_is_served(&f, &token).await.unwrap();
    let paired = connect(&f).await.authenticate_pairing(&leaked, "x").await;
    assert!(paired.is_err());
}

/// Someone who puts a removed device back in the file means it: once the
/// server took that file over, a repair keeps the device. Also when it could
/// only read the file, because the lock was stuck.
#[tokio::test]
async fn a_device_put_back_by_hand_survives_a_repair() {
    for stuck in [false, true] {
        let f = setup().await;
        let (_a, token) = pair(&f, "phone").await;
        let lock = stuck.then(|| hold_lock(&f));
        let with = std::fs::read_to_string(&f.config_path).unwrap();
        std::fs::write(&f.config_path, text_without(&f, &token)).unwrap();
        assert!(returns_and_is_served(&f, &token).await.is_err());
        std::fs::write(&f.config_path, with).unwrap();
        f.handle.pairing().sync().await;
        damage(&f, Some(b"not toml ["));
        drop(lock);
        let back = returns_and_is_served(&f, &token).await;
        assert!(back.is_ok(), "stuck lock: {stuck}: {back:?}");
    }
}

/// Anyone who can connect can send a token nobody has. It is refused from
/// the file alone, so it can't pile up behind a stuck lock.
#[tokio::test]
async fn an_unknown_token_is_refused_without_waiting_for_the_config_lock() {
    let f = setup().await;
    let _lock = hold_lock(&f);
    // Well under the 5 seconds a transaction waits for the lock.
    let refused = tokio::time::timeout(Duration::from_secs(2), async {
        for _ in 0..5 {
            let err = returns_and_is_served(&f, "nobody").await.unwrap_err();
            assert!(err.contains("Authentication failed"), "{err}");
        }
    });
    refused.await.expect("the refusal waited for the lock");
}

/// With `server.toml` gone, a subcommand about one device must not create
/// an empty one: a running server would take it as every device revoked.
#[tokio::test]
async fn a_subcommand_about_a_device_does_not_create_a_config() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("server.toml");
    for args in [&["revoke", "abc"][..], &["set-role", "abc", "viewer"]] {
        let out = claudette::process::std_command(env!("CARGO_BIN_EXE_claudette-server"))
            .arg("--config")
            .arg(&config)
            .args(args)
            .env("CLAUDETTE_LOG_DIR", dir.path().join("logs"))
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {err}");
        assert!(!config.exists(), "{args:?} created a config");
        assert!(err.contains("no server config at"), "{args:?}: {err}");
    }
}

/// A subcommand that fails says what file and what to do, in plain words,
/// and never quotes the file.
#[tokio::test]
async fn a_failing_subcommand_explains_itself() {
    let f = setup().await;
    let config = f._dir.path().join("other.toml");
    std::fs::copy(&f.config_path, &config).unwrap();
    let logs = tempfile::tempdir().unwrap();
    let run = || {
        claudette::process::std_command(env!("CARGO_BIN_EXE_claudette-server"))
            .arg("--config")
            .arg(&config)
            .arg("devices")
            .env("CLAUDETTE_LOG_DIR", logs.path())
            .output()
            .unwrap()
    };
    let lock = std::fs::File::create(config.with_extension("toml.lock")).unwrap();
    lock.lock().unwrap();
    let held = run();
    drop(lock);
    std::fs::write(&config, "[auth]\npairing_token = \"s3cret").unwrap();
    let invalid = run();

    for (out, want) in [
        (held, "another process is still holding it"),
        (invalid, "is not a valid server config (line 2)"),
    ] {
        assert_eq!(out.status.code(), Some(1));
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{err}");
        assert!(err.contains("other.toml"), "{err}");
        assert!(
            !err.contains("Custom {") && !err.contains("s3cret"),
            "{err}"
        );
    }
}
