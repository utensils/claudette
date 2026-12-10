//! Relay phase 1 end to end against a real relay (#1123): the Phoenix
//! relay from `relay/` on a throwaway Postgres database, real HTTPS-shaped
//! API calls, the real control socket and the real blind pipe. No
//! loopback relay (that is `relay_sessions.rs`).
//!
//! Run it with `make relay-e2e`, which starts the relay
//! (`scripts/relay-e2e.sh`) and passes it here through the environment.
//! The tests are `#[ignore]`d so `cargo test` never needs a relay, and they
//! panic (not skip) when the environment is missing, so a run that was
//! meant to test something cannot pass empty.
//!
//! Every device is a separate [`RelayClient`] with its own data directory
//! (SQLite pins and settings) and its own in-memory keychain
//! ([`MemoryStore`]); the user's keychain is never touched. The host is the
//! headless server's own relay host ([`start_relay_host_with_direct`]) serving a
//! real [`StandaloneHost`], so `load_initial_data` reads the host's
//! database.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use claudette::db::Database;
use claudette::device_identity::{DeviceIdentity, MemoryStore, SecretStore};
use claudette::model::Repository;
use claudette::relay::channels::ChannelsConfig;
use claudette::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, LogError, RecordBody, RevokeReason, TrustError,
};
use claudette::relay::encoding::{RelayOrigin, b64_decode_fixed};
use claudette::relay::enrol::{EnrolQr, UserConfirmed, root_entry};
use claudette::relay::http::ReqwestBackend;
use claudette::relay::session::{
    RelayTransport, SessionError, SessionTimings, TransportPath, connect,
};
use claudette::relay::signaling::RelayEvent;
use claudette::relay::{
    EnrolmentStatus, EnrolmentWaiter, RelayClient, RelayDeps, RelayError, RelaySettings,
    SETTING_DIRECT, SETTING_ENABLED, SETTING_URL, TicketInput,
};
use claudette::remote_access::{AuthorizedCall, Role};
use claudette::transport::Transport;
use claudette_server::relay::{RelayHost, start_relay_host_on, start_relay_host_with_direct};
use claudette_server::relay_direct::DirectListenerConfig;
use claudette_server::ws::ServerState;
use claudette_server::{RpcHost, StandaloneHost};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use uuid::Uuid;

const APP_VERSION: &str = "0.0.0-e2e";
/// Upper bound on any single condition wait. Generous: CI runners are slow
/// and nothing here should take more than a couple of seconds locally.
const WAIT: Duration = Duration::from_secs(20);

// ---- Environment (set by scripts/relay-e2e.sh) ----

struct Env {
    origin: RelayOrigin,
    invite: String,
    database_url: String,
    psql: String,
}

fn env() -> Env {
    let var = |k: &str| {
        std::env::var(k).unwrap_or_else(|_| {
            panic!("{k} is not set: run this suite with `make relay-e2e`, which starts a relay")
        })
    };
    Env {
        origin: RelayOrigin::parse(&var("RELAY_E2E_URL")).expect("RELAY_E2E_URL"),
        invite: var("RELAY_E2E_INVITE"),
        database_url: var("RELAY_E2E_DATABASE_URL"),
        psql: std::env::var("RELAY_E2E_PSQL").unwrap_or_else(|_| "psql".into()),
    }
}

// ---- A host that records what reached it ----

/// The real standalone host, plus a record of every call that reached it
/// (method and the caller's role), so tests can assert what the relayed
/// session did and that refused sessions reached nothing.
struct RecordingHost {
    inner: StandaloneHost,
    calls: Mutex<Vec<(String, Role)>>,
}

impl RecordingHost {
    fn calls(&self) -> Vec<(String, Role)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl RpcHost for RecordingHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        self.calls
            .lock()
            .unwrap()
            .push((call.method().to_string(), call.caller().role));
        self.inner.dispatch(call).await
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.inner.subscribe()
    }

    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool> {
        self.inner.session_bypasses_approval(chat_session_id).await
    }

    // Scoped callers (person grants) look workspaces up here.
    fn db_path(&self) -> Option<PathBuf> {
        self.inner.db_path()
    }
}

// ---- Devices ----

/// One device: a data directory and a keychain of its own.
struct Device {
    name: &'static str,
    dir: tempfile::TempDir,
    store: Arc<MemoryStore>,
}

impl Device {
    fn new(name: &'static str, origin: &RelayOrigin) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        db.set_app_setting(SETTING_ENABLED, "true").unwrap();
        db.set_app_setting(SETTING_URL, origin.as_str()).unwrap();
        Self {
            name,
            dir,
            store: Arc::new(MemoryStore::new()),
        }
    }

    fn db_path(&self) -> PathBuf {
        self.dir.path().join("claudette.db")
    }

    /// Real HTTP and sockets, this device's own keychain and data dir.
    fn deps(&self) -> RelayDeps {
        let store: Arc<dyn SecretStore> = self.store.clone();
        RelayDeps {
            http: Arc::new(ReqwestBackend::new().unwrap()),
            store,
            identity_account: format!("e2e-{}", self.name),
            db_path: self.db_path(),
            app_version: APP_VERSION.into(),
            channels: ChannelsConfig {
                backoff_min: Duration::from_millis(100),
                backoff_max: Duration::from_secs(2),
                ..ChannelsConfig::default()
            },
            clock: None,
        }
    }

    async fn client(&self) -> RelayClient {
        let settings = {
            let db = Database::open(&self.db_path()).unwrap();
            RelaySettings::from_db(&db).unwrap().expect("relay enabled")
        };
        RelayClient::start(settings, self.deps())
            .await
            .expect("client starts")
    }
}

/// Wait for `pred` on a watch, bounded by [`WAIT`]. On timeout the panic
/// shows the last value.
async fn wait_watch<T: std::fmt::Debug>(
    rx: &mut tokio::sync::watch::Receiver<T>,
    what: &str,
    pred: impl FnMut(&T) -> bool,
) {
    let waited = tokio::time::timeout(WAIT, rx.wait_for(pred))
        .await
        .map(|r| r.is_ok());
    match waited {
        Ok(true) => {}
        Ok(false) => panic!("{what}: watch closed"),
        Err(_) => panic!(
            "timed out waiting for {what}; last value: {:#?}",
            *rx.borrow()
        ),
    }
}

/// The next event matching `pick`, bounded by [`WAIT`].
async fn next_relay_event<T>(
    rx: &mut broadcast::Receiver<RelayEvent>,
    what: &str,
    mut pick: impl FnMut(RelayEvent) -> Option<T>,
) -> T {
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(e) => {
                    if let Some(t) = pick(e) {
                        return t;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => panic!("{what}: event stream closed"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Sign in with the invite (a new account) and enrol as its root.
async fn sign_in_root(env: &Env, device: &Device, display_name: &str) -> RelayClient {
    let client = device.client().await;
    let discovery = client.discovery().expect("relay reachable");
    assert!(
        discovery.features.pipe,
        "relay must run with RELAY_FEATURE_PIPE"
    );
    let account = client
        .sign_in_with_invite(&env.invite, display_name)
        .await
        .expect("invite sign-in");
    let pin = client
        .enrol_as_root(DeviceKind::Desktop, device.name)
        .await
        .expect("root enrolment");
    assert_eq!(pin.head().0, 0, "a root log has one entry");
    assert_eq!(
        client.own_account().map(|a| a.to_string()),
        Some(account.account_id.clone())
    );
    client.connect().await.unwrap();
    client
        .wait_ready(WAIT)
        .await
        .expect("root joins its topics");
    client
}

/// Enrol `new` through a ticket `approver` creates, comparing fingerprints
/// on both sides the way the two screens do. `qr` scans the ticket's QR
/// (which checks the approver itself) instead of typing its code.
async fn enrol(approver: &RelayClient, new: &RelayClient, kind: DeviceKind, name: &str, qr: bool) {
    let mut events = approver.events();
    let ticket = approver
        .create_enrol_ticket(kind == DeviceKind::Server)
        .await
        .expect("ticket");
    let input = if qr {
        TicketInput::Qr(EnrolQr::parse(&ticket.qr_url).expect("QR link"))
    } else {
        TicketInput::Code(ticket.code.clone())
    };
    let waiter = new
        .redeem_ticket(&input, kind, name)
        .await
        .expect("redeem ticket");
    let push = next_relay_event(&mut events, "enrol_request", |e| match e {
        RelayEvent::EnrolRequest(p) => Some(p),
        _ => None,
    })
    .await;
    let pending = approver
        .review_enrol_request(&push)
        .await
        .expect("enrol request verifies");
    // The approving screen shows the new device's fingerprint; the new
    // device shows its own. The user confirms they match.
    assert_eq!(pending.device_fingerprint, new.device_fingerprint());
    assert_eq!(pending.name, name);
    approver
        .approve_enrolment(&pending, UserConfirmed::fingerprints_match())
        .await
        .expect("approve");
    let approved = poll_until_decided(new, &waiter).await;
    // The new device shows the account fingerprint; the approver showed
    // the same one beside the device fingerprint.
    assert_eq!(approved.account_fingerprint(), pending.account_fingerprint);
    let confirmed = (!qr).then(UserConfirmed::fingerprints_match);
    let pin = new
        .finish_enrolment(approved, confirmed)
        .await
        .expect("finish enrolment");
    assert_eq!(new.own_account(), approver.own_account());
    assert_eq!(
        pin.log().account_fingerprint(),
        approver
            .own_pin()
            .unwrap()
            .unwrap()
            .log()
            .account_fingerprint()
    );
}

/// Poll an approved enrolment until the relay reports it decided. The
/// approval has already committed, so this normally returns on the first
/// poll; the loop only covers the push racing the commit.
async fn poll_until_decided(
    new: &RelayClient,
    waiter: &EnrolmentWaiter,
) -> claudette::relay::ApprovedEnrolment {
    let deadline = Instant::now() + WAIT;
    loop {
        match new.poll_enrolment(waiter).await.expect("poll enrolment") {
            EnrolmentStatus::Approved(a) => return *a,
            EnrolmentStatus::Denied => panic!("enrolment denied"),
            EnrolmentStatus::Pending => {
                assert!(Instant::now() < deadline, "enrolment never approved");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

/// A host data directory with one repository, so `load_initial_data`
/// returns something recognisable.
fn seed_host(device: &Device) -> (Arc<RecordingHost>, String) {
    let repo_name = format!("e2e-repo-{}", Uuid::new_v4().simple());
    let repo = Repository {
        id: Uuid::new_v4().to_string(),
        name: repo_name.clone(),
        // Missing on purpose: `path_valid` is false and no git runs.
        path: device
            .dir
            .path()
            .join("no-such-repo")
            .to_string_lossy()
            .into(),
        path_slug: repo_name.clone(),
        icon: None,
        created_at: "0".into(),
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
        path_valid: false,
    };
    Database::open(&device.db_path())
        .unwrap()
        .insert_repository(&repo)
        .unwrap();
    let worktrees = device.dir.path().join("workspaces");
    std::fs::create_dir_all(&worktrees).unwrap();
    let state = Arc::new(ServerState::new(device.db_path(), worktrees));
    (
        Arc::new(RecordingHost {
            inner: StandaloneHost { state },
            calls: Mutex::new(Vec::new()),
        }),
        repo_name,
    )
}

/// Start the headless host the way `claudette-server` does at launch
/// (enabled and enrolled, read from its database), with this device's
/// test keychain in place of the OS one. Its direct listener (#1120) uses
/// a certificate in the device's temporary directory, never the user's
/// config directory, and offers only 127.0.0.1.
async fn start_host(device: &Device, host: Arc<RecordingHost>) -> RelayHost {
    let deps = device.deps();
    let relay_host = start_relay_host_with_direct(
        &device.db_path(),
        host,
        "e2e-host".into(),
        APP_VERSION,
        move || Ok(deps),
        DirectListenerConfig {
            tls_dir: device.dir.path().join("tls"),
            candidates: Some(vec!["127.0.0.1".parse().unwrap()]),
            ..DirectListenerConfig::default()
        },
    )
    .await
    .expect("relay host starts")
    .expect("enabled and enrolled");
    relay_host
        .client()
        .wait_ready(WAIT)
        .await
        .expect("host joins its topics");
    relay_host
}

fn device_id_bytes(id: &str) -> [u8; 32] {
    b64_decode_fixed::<32>("device_id", id).unwrap()
}

async fn rpc(t: &RelayTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .unwrap_or_else(|e| panic!("{method}: {e}"))
}

fn timings() -> SessionTimings {
    SessionTimings {
        connect: Duration::from_secs(15),
        ..SessionTimings::default()
    }
}

/// An enrolled account: a desktop root and a headless host.
struct Account {
    desktop: RelayClient,
    host_device: Device,
    host: Arc<RecordingHost>,
    relay_host: RelayHost,
    repo_name: String,
    _desktop_device: Device,
}

impl Account {
    async fn new(env: &Env, display_name: &str) -> Self {
        let desktop_device = Device::new("desktop", &env.origin);
        let host_device = Device::new("host", &env.origin);

        // 1. Sign-in with an invite code; the desktop becomes the root.
        let t = Instant::now();
        let desktop = sign_in_root(env, &desktop_device, display_name).await;
        println!("[relay-e2e] sign-in and root enrolment: {:?}", t.elapsed());

        // 2. The headless server enrols by a server ticket (typed code),
        //    with both fingerprints confirmed. Its enrolment client then
        //    exits, as the CLI's would, and the server starts from its
        //    database.
        let t = Instant::now();
        {
            let host_enrol = host_device.client().await;
            enrol(&desktop, &host_enrol, DeviceKind::Server, "e2e-host", false).await;
            host_enrol.shutdown().await;
        }
        println!("[relay-e2e] headless server enrolment: {:?}", t.elapsed());

        let (host, repo_name) = seed_host(&host_device);
        let relay_host = start_host(&host_device, host.clone()).await;
        Self {
            desktop,
            host_device,
            host,
            relay_host,
            repo_name,
            _desktop_device: desktop_device,
        }
    }

    fn host_id(&self) -> [u8; 32] {
        device_id_bytes(&self.relay_host.client().device_id())
    }

    async fn stop(self) {
        self.relay_host.stop().await;
        self.desktop.shutdown().await;
        drop(self.host_device);
    }
}

/// Phase 1, end to end: sign-in, enrolment of two more devices (a server by
/// code, a laptop by QR), presence, a relayed session as Owner calling a
/// real method, and a revocation that ends a live session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn relay_phase1_end_to_end() {
    let env = env();
    let account = Account::new(&env, "E2E Owner").await;
    let host_id = account.host_id();
    let host_device_id = account.relay_host.client().device_id();

    // A third device, a laptop, enrols by scanning the desktop's QR.
    let laptop_device = Device::new("laptop", &env.origin);
    let laptop = laptop_device.client().await;
    enrol(
        &account.desktop,
        &laptop,
        DeviceKind::Desktop,
        "e2e-laptop",
        true,
    )
    .await;
    laptop.connect().await.unwrap();
    laptop.wait_ready(WAIT).await.expect("laptop joins");
    let log = account.desktop.refresh_own_log().await.unwrap();
    assert_eq!(log.head().0, 2, "root, server and laptop");

    // 3. Presence: the desktop sees the host online and accepting
    //    connections, and the laptop online.
    let mut presence = account.desktop.presence();
    let laptop_id = laptop.device_id();
    wait_watch(&mut presence, "host and laptop online", |devices| {
        let online = |id: &str| {
            devices
                .iter()
                .find(|d| d.device_id == id)
                .and_then(|d| d.online.clone())
        };
        online(&host_device_id).is_some_and(|o| o.connectable) && online(&laptop_id).is_some()
    })
    .await;
    let host_entry = presence
        .borrow()
        .iter()
        .find(|d| d.device_id == host_device_id)
        .cloned()
        .unwrap();
    assert_eq!(host_entry.name, "e2e-host", "named from the verified log");
    assert_eq!(host_entry.kind, DeviceKind::Server);
    assert_eq!(
        host_entry
            .online
            .as_ref()
            .and_then(|o| o.app_version.as_deref()),
        Some(APP_VERSION)
    );

    // 4. A relayed session from the desktop: the host grants its own
    //    devices Owner, and a real `load_initial_data` reads the host's
    //    database through the blind pipe.
    let t = Instant::now();
    let session = connect(
        &account.desktop,
        host_id,
        None,
        "e2e-desktop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect("relayed session");
    let first = rpc(&session, "load_initial_data", json!({})).await;
    let first_rpc = t.elapsed();
    println!("[relay-e2e] time to first RPC over the pipe: {first_rpc:?}");
    assert_eq!(*session.role().borrow(), Some(Role::Owner));
    assert_eq!(session.server_name(), "e2e-host");
    let repos = first["result"]["repositories"]
        .as_array()
        .unwrap_or_else(|| panic!("no repositories in {first}"));
    assert!(
        repos
            .iter()
            .any(|r| r["name"] == account.repo_name.as_str()),
        "the host's repository came back: {first}"
    );
    assert_eq!(
        account.host.calls(),
        vec![("load_initial_data".to_string(), Role::Owner)]
    );
    let listed = account.relay_host.sessions().list();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        listed[0].device_name, "desktop",
        "named from the verified log"
    );
    assert_eq!(listed[0].role, Role::Owner);

    // An Owner-only method too: the role is enforced on the host, per call.
    let setting = rpc(&session, "get_app_setting", json!({"key": "relay_url"})).await;
    assert!(
        setting.get("error").is_none(),
        "Owner may read settings: {setting}"
    );

    // The laptop opens its own session.
    let laptop_session = connect(&laptop, host_id, None, "e2e-laptop", APP_VERSION, timings())
        .await
        .expect("laptop session");
    assert!(
        rpc(&laptop_session, "load_initial_data", json!({}))
            .await
            .get("error")
            .is_none()
    );
    assert_eq!(account.relay_host.sessions().list().len(), 2);

    // Revocation: the desktop revokes the laptop. The relay revokes the
    // laptop's tokens, tells it `device_revoked`, closes its sockets and
    // pipes (close code 4010) and announces the new log; the host re-checks
    // the log and ends the laptop's logical session at once, with no grace
    // period. The desktop's session is untouched.
    //
    // The relay closes the laptop's pipe before the host's `session_ended`
    // can reach it, so the laptop learns why from its own control socket
    // (`device_revoked`), not from the session.
    let mut laptop_relay_events = laptop.events();
    let t = Instant::now();
    account
        .desktop
        .revoke_device(device_id_bytes(&laptop_id), RevokeReason::Lost)
        .await
        .expect("revoke laptop");
    let mut closed = laptop_session.closed();
    wait_watch(&mut closed, "the laptop's session closed", |c| *c).await;
    let revoked = next_relay_event(&mut laptop_relay_events, "device_revoked", |e| match e {
        RelayEvent::DeviceRevoked { device_id } => Some(device_id),
        _ => None,
    })
    .await;
    assert_eq!(revoked, laptop_id);
    // A dropped transport alone would keep the logical session for the
    // grace period, longer than this wait: it goes now because the host
    // saw the revocation in the verified log.
    assert!(SessionTimings::default().grace > WAIT);
    let deadline = Instant::now() + WAIT;
    while account
        .relay_host
        .sessions()
        .list()
        .iter()
        .any(|s| s.guest_device_id == laptop_id)
    {
        assert!(
            Instant::now() < deadline,
            "the host kept the revoked laptop's session"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    println!(
        "[relay-e2e] revocation to the host ending the session: {:?}",
        t.elapsed()
    );
    assert_eq!(
        account.relay_host.sessions().list().len(),
        1,
        "the desktop's session is left"
    );
    // Anything the laptop still had in flight fails rather than hangs.
    let late = laptop_session
        .send(json!({"method": "load_initial_data", "params": {}}))
        .await;
    assert!(late.is_err(), "a closed session answered: {late:?}");
    assert!(
        rpc(&session, "load_initial_data", json!({}))
            .await
            .get("error")
            .is_none(),
        "the desktop's session survives the laptop's revocation"
    );
    // The revoked laptop cannot open a new session.
    assert!(
        connect(&laptop, host_id, None, "e2e-laptop", APP_VERSION, timings())
            .await
            .is_err(),
        "a revoked device is refused"
    );

    // Direct upgrade (#1120): the relay advertises `direct_wss`, the host
    // offers its listener inside the Noise session, and a new session from
    // the desktop moves to a direct WSS connection, still the same logical
    // session serving calls under the same role. The sessions above stayed
    // on the pipe: guests never probe loopback without the test allowance.
    assert!(
        account
            .desktop
            .discovery()
            .expect("relay reachable")
            .features
            .direct_wss,
        "relay must run with RELAY_FEATURE_DIRECT_WSS"
    );
    assert!(
        account.relay_host.direct_listener().is_some(),
        "direct connections are on by default"
    );
    assert_eq!(*session.path().borrow(), TransportPath::Pipe);
    let loopback = LoopbackCandidates::allow();
    let direct = connect(
        &account.desktop,
        host_id,
        None,
        "e2e-desktop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect("relayed session");
    let t = Instant::now();
    let mut path = direct.path();
    tokio::time::timeout(WAIT, path.wait_for(|p| *p == TransportPath::Direct))
        .await
        .expect("the session moved direct in time")
        .expect("path watch open");
    println!(
        "[relay-e2e] time to upgrade (session open to direct): {:?}",
        t.elapsed()
    );
    let listed = account.relay_host.sessions().list();
    let entry = listed
        .iter()
        .find(|s| s.session_id == direct.session_id().to_string())
        .expect("the same logical session");
    assert_eq!(entry.transport, TransportPath::Direct);
    assert_eq!(entry.role, Role::Owner);
    let before = account.host.calls().len();
    let t = Instant::now();
    let first = rpc(&direct, "load_initial_data", json!({})).await;
    println!(
        "[relay-e2e] first RPC over the direct path: {:?}",
        t.elapsed()
    );
    assert!(
        first["result"]["repositories"]
            .as_array()
            .is_some_and(|r| r.iter().any(|r| r["name"] == account.repo_name.as_str())),
        "the host's repository came back: {first}"
    );
    let setting = rpc(&direct, "get_app_setting", json!({"key": "relay_url"})).await;
    assert!(
        setting.get("error").is_none(),
        "Owner may read settings: {setting}"
    );
    assert_eq!(
        account.host.calls()[before..],
        [
            ("load_initial_data".to_string(), Role::Owner),
            ("get_app_setting".to_string(), Role::Owner),
        ]
    );
    assert_eq!(*direct.role().borrow(), Some(Role::Owner));
    assert_eq!(*direct.path().borrow(), TransportPath::Direct);
    drop(direct);
    drop(loopback);

    // ---- Placeholders for work being built in parallel ----
    // Invite with role (phase 2, #1129): another account's device invited
    // as a Collaborator connects with that role and is refused an Owner
    // method. Phase 1 grants only own devices (acceptor: `own_account`),
    // so there is nothing to exercise yet.
    println!("[relay-e2e] SKIPPED invite with role: phase 2 (#1129)");

    drop(session);
    laptop.shutdown().await;
    account.stop().await;
}

/// Lets guests probe the host's 127.0.0.1 candidate while alive. The
/// other tests run without it, so their sessions stay on the pipe even
/// though the host offers candidates.
struct LoopbackCandidates;

impl LoopbackCandidates {
    fn allow() -> Self {
        claudette::relay::session::direct::allow_loopback_candidates(true);
        Self
    }
}

impl Drop for LoopbackCandidates {
    fn drop(&mut self) {
        claudette::relay::session::direct::allow_loopback_candidates(false);
    }
}

/// A device of another account has no grant in phase 1. Its own verified
/// log does not list the host, so its client refuses to ask: the check is
/// client-side and nothing reaches the relay's signalling or the host.
/// The host-side refusal of a request sent anyway (`no_access`) is covered
/// in-process by `relay_sessions.rs`; cross-account grants arrive with
/// invite with role (#1129).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn another_accounts_device_gets_no_session() {
    let env = env();
    let account = Account::new(&env, "E2E Host Owner").await;
    let other_device = Device::new("stranger", &env.origin);
    let stranger = sign_in_root(&env, &other_device, "E2E Stranger").await;
    assert_ne!(stranger.own_account(), account.desktop.own_account());
    let err = connect(
        &stranger,
        account.host_id(),
        None,
        "stranger",
        APP_VERSION,
        timings(),
    )
    .await
    .expect_err("no grant");
    // Its own verified log does not list the host as an active device.
    assert!(
        matches!(
            err,
            SessionError::Relay(RelayError::Trust(TrustError::DeviceNotActive { .. }))
        ),
        "{err:?}"
    );
    assert!(account.host.calls().is_empty());
    assert!(account.relay_host.sessions().list().is_empty());
    stranger.shutdown().await;
    account.stop().await;
}

/// The desktop start path (the shared client, as `relay_host.rs` uses it)
/// opens a direct listener when direct connections are on, and none when
/// the setting is off (#1150).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn the_desktop_host_opens_a_direct_listener_only_when_on() {
    let env = env();
    for (name, setting, expected) in [("desk-on", None, true), ("desk-off", Some("false"), false)] {
        let device = Device::new(name, &env.origin);
        if let Some(value) = setting {
            Database::open(&device.db_path())
                .unwrap()
                .set_app_setting(SETTING_DIRECT, value)
                .unwrap();
        }
        let client = Arc::new(sign_in_root(&env, &device, "E2E Desktop").await);
        let (host, _) = seed_host(&device);
        let relay_host = start_relay_host_on(
            Arc::clone(&client),
            &device.db_path(),
            host,
            "e2e-desktop".into(),
            APP_VERSION,
            DirectListenerConfig {
                tls_dir: device.dir.path().join("tls"),
                candidates: Some(vec!["127.0.0.1".parse().unwrap()]),
                ..DirectListenerConfig::default()
            },
            None,
        )
        .await
        .expect("desktop host starts");
        assert_eq!(
            relay_host.direct_listener().is_some(),
            expected,
            "{name}: setting {setting:?}"
        );
        relay_host.stop().await;
        drop(relay_host);
        drop(client);
    }
}

/// Key substitution against the real relay (§6.7, the protocol's
/// acceptance test): a compromised relay database gains an add record for
/// an attacker's key, signed by the attacker rather than an active device.
/// The relay serves it as is; the devices refuse the log, and no session
/// reaches the host.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_key_substituted_in_the_relay_database_is_refused() {
    let env = env();
    let account = Account::new(&env, "E2E Substituted").await;
    let account_id = account.desktop.own_account().unwrap();

    // Sanity: before tampering, the desktop connects.
    let before = connect(
        &account.desktop,
        account.host_id(),
        None,
        "e2e-desktop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect("session before tampering");
    drop(before);
    let calls_before = account.host.calls().len();

    let mallory = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "mallory").unwrap();
    let pin = account.desktop.own_pin().unwrap().unwrap();
    let (head_seq, head_hash) = pin.head();
    let p = mallory.public_identity();
    let forged = DeviceRecord {
        account_id,
        seq: head_seq + 1,
        prev_hash: head_hash,
        created_at: claudette::relay::encoding::now_ms(),
        signer: p.ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Desktop,
            name: "e2e-desktop".into(),
        },
    }
    .sign(&mallory);
    insert_log_entry(&env, account_id, &forged).await;

    // The guest fetches the log before asking and refuses it.
    let err = connect(
        &account.desktop,
        account.host_id(),
        None,
        "e2e-desktop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect_err("substituted log refused");
    assert!(
        matches!(
            err,
            SessionError::Relay(RelayError::Trust(TrustError::Invalid(
                LogError::SignerNotActive { .. }
            )))
        ),
        "{err:?}"
    );
    // The host refuses it too.
    let host_err = account
        .relay_host
        .client()
        .refresh_own_log()
        .await
        .expect_err("host refuses the substituted log");
    assert!(
        matches!(
            host_err,
            RelayError::Trust(TrustError::Invalid(LogError::SignerNotActive { .. }))
        ),
        "{host_err:?}"
    );
    // The pins did not move.
    assert_eq!(
        account.desktop.own_pin().unwrap().unwrap().head().0,
        head_seq
    );
    assert_eq!(
        account
            .relay_host
            .client()
            .own_pin()
            .unwrap()
            .unwrap()
            .head()
            .0,
        head_seq
    );
    assert_eq!(
        account.host.calls().len(),
        calls_before,
        "nothing reached the host"
    );
    println!("[relay-e2e] key substitution refused: {err}");
    account.stop().await;
}

/// Run one SQL statement on the relay's database, as a compromised relay
/// could, and return its tuples-only output.
async fn psql(env: &Env, sql: &str) -> String {
    let out = claudette::process::command(&env.psql)
        .arg(&env.database_url)
        .args(["-v", "ON_ERROR_STOP=1", "-q", "-t", "-A", "-c", sql])
        .output()
        .await
        .expect("psql runs");
    assert!(
        out.status.success(),
        "psql failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Append a row to the relay's device log directly, as a compromised relay
/// would (`Devices.append` without its checks).
async fn insert_log_entry(env: &Env, account_id: Uuid, entry: &LogEntry) {
    let mut joined = entry.record.clone();
    joined.extend_from_slice(&entry.signature);
    let entry_hash = Sha256::digest(&joined);
    let sql = format!(
        "INSERT INTO device_log_entries (account_id, epoch, seq, record, signature, entry_hash, inserted_at) \
         SELECT id, log_epoch, {}, '\\x{}', '\\x{}', '\\x{}', now() FROM accounts WHERE id = '{account_id}' \
         RETURNING seq",
        entry.seq,
        hex::encode(&entry.record),
        hex::encode(entry.signature),
        hex::encode(entry_hash),
    );
    assert_eq!(
        psql(env, &sql).await,
        entry.seq.to_string(),
        "one row inserted for the account"
    );
}

/// Key substitution of the whole account: the relay's database swaps the
/// account's log for one rooted at an attacker's key, one entry longer
/// than the pinned log. Both devices refuse it and nothing reaches the
/// host; a full fetch shows the root itself changed (§6.7).
///
/// Known gap (#1149): devices fetch from their pinned head, so today they
/// report the swap as `TrustError::Fork`, not `IdentityChanged`. This test
/// pins that current behaviour; once #1149 is fixed the two `Fork`
/// assertions flip to `IdentityChanged`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_root_rewritten_in_the_relay_database_is_an_identity_change() {
    let env = env();
    let account = Account::new(&env, "E2E Rewritten").await;
    let account_id = account.desktop.own_account().unwrap();
    let pinned = account.desktop.own_pin().unwrap().unwrap();
    let pinned_head = pinned.head().0;
    let pinned_fingerprint = pinned.log().account_fingerprint();
    let calls_before = account.host.calls().len();

    let forger = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "forger").unwrap();
    let mut forged = vec![
        root_entry(
            &forger,
            account_id,
            DeviceKind::Desktop,
            "desktop",
            claudette::relay::encoding::now_ms(),
        )
        .unwrap(),
    ];
    while (forged.len() as u64) <= pinned_head + 1 {
        let extra = DeviceIdentity::load_or_create_in(&MemoryStore::new(), "extra").unwrap();
        let p = extra.public_identity();
        let prev = forged.last().unwrap();
        forged.push(
            DeviceRecord {
                account_id,
                seq: forged.len() as u64,
                prev_hash: prev.hash(),
                created_at: claudette::relay::encoding::now_ms(),
                signer: forger.public_identity().ed25519_public,
                subject: p.ed25519_public,
                body: RecordBody::Add {
                    x25519_pub: p.x25519_public,
                    binding_sig: p.binding_signature,
                    kind: DeviceKind::Server,
                    name: "e2e-host".into(),
                },
            }
            .sign(&forger),
        );
    }
    psql(
        &env,
        &format!("DELETE FROM device_log_entries WHERE account_id = '{account_id}'"),
    )
    .await;
    for entry in &forged {
        insert_log_entry(&env, account_id, entry).await;
    }

    let err = connect(
        &account.desktop,
        account.host_id(),
        None,
        "e2e-desktop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect_err("rewritten root refused");
    assert!(
        matches!(
            err,
            SessionError::Relay(RelayError::Trust(TrustError::Fork { .. }))
        ),
        "{err:?}"
    );
    let host_err = account
        .relay_host
        .client()
        .refresh_own_log()
        .await
        .expect_err("host refuses the rewritten log");
    assert!(
        matches!(host_err, RelayError::Trust(TrustError::Fork { .. })),
        "{host_err:?}"
    );
    // Fetched in full, the change is the account's root.
    let change = account
        .desktop
        .identity_change(account_id)
        .await
        .expect("full log fetched")
        .expect("the root changed");
    assert!(change.is_own);
    assert_eq!(change.pinned_fingerprint, pinned_fingerprint);
    assert_ne!(change.new_fingerprint, pinned_fingerprint);
    assert_eq!(
        account.desktop.own_pin().unwrap().unwrap().head().0,
        pinned_head
    );
    assert_eq!(
        account.host.calls().len(),
        calls_before,
        "nothing reached the host"
    );
    println!(
        "[relay-e2e] root rewrite refused: {err}; identity changed to {}",
        change.new_fingerprint
    );
    account.stop().await;
}

// ---- Teams and person grants (#1125, #1126) ----

/// Two workspaces on the host: `alpha` in the seeded repository, and one
/// named `SECRET-B` in another. Returns their ids and alpha's chat.
fn seed_two_workspaces(account: &Account) -> (String, String, String) {
    let db = Database::open(&account.host_device.db_path()).unwrap();
    let repo_a = db
        .list_repositories()
        .unwrap()
        .into_iter()
        .find(|r| r.name == account.repo_name)
        .unwrap();
    let mut repo_b = repo_a.clone();
    repo_b.id = Uuid::new_v4().to_string();
    repo_b.name = "SECRET-B-repo".into();
    repo_b.path_slug = "SECRET-B-repo".into();
    repo_b.path = account
        .host_device
        .dir
        .path()
        .join("SECRET-B-repo")
        .to_string_lossy()
        .into();
    db.insert_repository(&repo_b).unwrap();
    let ws = |id: &str, repo: &str, name: &str| claudette::model::Workspace {
        id: id.into(),
        repository_id: repo.into(),
        name: name.into(),
        branch_name: format!("{name}-branch"),
        worktree_path: Some(
            account
                .host_device
                .dir
                .path()
                .join(name)
                .to_string_lossy()
                .into_owned(),
        ),
        status: claudette::model::WorkspaceStatus::Active,
        agent_status: claudette::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
    };
    let (wa, wb) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    db.insert_workspace(&ws(&wa, &repo_a.id, "alpha")).unwrap();
    db.insert_workspace(&ws(&wb, &repo_b.id, "SECRET-B"))
        .unwrap();
    let chat_a = db.default_session_id_for_workspace(&wa).unwrap().unwrap();
    (wa, wb, chat_a)
}

/// Phase 2 over the real relay: Kim (another account) joins Sean's team
/// through a link invite, Sean's headless host shares itself with the
/// team and pins Kim through it, Sean grants Kim one workspace, and Kim
/// connects to the host as a contact. Kim is a Viewer of that workspace
/// and sees nothing of the other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_teammate_connects_to_a_scoped_grant() {
    use claudette::relay::grants::{GrantScope, GrantTarget};
    use claudette::relay::session::{ConnectOptions, connect_to_contact};
    use claudette::relay::teams::InviteLink;
    use claudette::remote_access::FORBIDDEN_RPC_CODE;

    let env = env();
    let account = Account::new(&env, "E2E Sean").await;
    let sean = account.desktop.own_account().unwrap();
    let (wa, wb, chat_a) = seed_two_workspaces(&account);
    let kim_device = Device::new("kim", &env.origin);
    let kim = sign_in_root(&env, &kim_device, "E2E Kim").await;
    let kim_account = kim.own_account().unwrap();
    let host = account.relay_host.client();

    // Sean's team; the host shares itself; Kim redeems Sean's link.
    // `RELAY_FEATURE_TEAMS=false make relay-e2e` runs against a relay
    // without teams: there is nothing to test here then.
    let team = match account.desktop.create_team("E2E Platform").await {
        Ok(team) => team,
        Err(claudette::relay::RelayError::FeatureDisabled(_)) => {
            eprintln!("teams are off at this relay: skipped");
            return;
        }
        Err(e) => panic!("create_team: {e}"),
    };
    host.share_device_with_team(team, true).await.unwrap();
    let invite = account
        .desktop
        .create_link_invite(team, Some(Role::Viewer))
        .await
        .unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = kim.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified, "the link's fingerprint matched");
    assert!(kim.pin(sean).unwrap().is_some());

    // The host pins Kim through the team (trust on first use, §6.7).
    let deadline = Instant::now() + WAIT;
    while host.pin(kim_account).unwrap().is_none() {
        assert!(Instant::now() < deadline, "the host never pinned Kim");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let kim_fp = kim.own_pin().unwrap().unwrap().log().account_fingerprint();

    // Before any grant: no access.
    let options = ConnectOptions { direct_wss: false };
    let err = connect_to_contact(
        &kim,
        sean,
        account.host_id(),
        None,
        "kim",
        APP_VERSION,
        timings(),
        options,
    )
    .await
    .expect_err("no grant yet");
    assert!(matches!(err, SessionError::Denied(_)), "{err:?}");

    account
        .relay_host
        .grants()
        .grant(
            kim_account,
            &kim_fp,
            Role::Viewer,
            GrantScope::Targets {
                targets: vec![GrantTarget::Workspace(wa.clone())],
            },
            Some("Kim".into()),
            None,
        )
        .unwrap();
    let t = connect_to_contact(
        &kim,
        sean,
        account.host_id(),
        None,
        "kim",
        APP_VERSION,
        timings(),
        options,
    )
    .await
    .expect("Kim connects to the granted host");
    assert_eq!(*t.role().borrow(), Some(Role::Viewer));
    let listed = account.relay_host.sessions().list();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].own_account);

    let init = rpc(&t, "load_initial_data", json!({})).await;
    assert!(!init.to_string().contains("SECRET-B"), "{init}");
    let workspaces = init["result"]["workspaces"].as_array().unwrap();
    assert_eq!(workspaces.len(), 1, "{init}");
    assert_eq!(workspaces[0]["id"], json!(wa));
    // The other workspace is refused before it reaches the host, and a
    // Viewer cannot write to the granted one.
    let v = rpc(&t, "list_chat_sessions", json!({"workspace_id": wb})).await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    let v = rpc(
        &t,
        "send_chat_message",
        json!({"chat_session_id": chat_a, "content": "hi"}),
    )
    .await;
    assert_eq!(v["error"]["code"], FORBIDDEN_RPC_CODE, "{v}");
    let calls = account.host.calls();
    assert!(
        calls.iter().all(|(m, role)| *role == Role::Viewer
            && m != "send_chat_message"
            && m != "list_chat_sessions"),
        "{calls:?}"
    );

    let _ = t.close().await;
    kim.shutdown().await;
    account.stop().await;
}

// ---- Push wake (#1132) ----

/// What the relay's push test sender recorded (`RELAY_PUSH_ADAPTER=test`,
/// a development-only route), filtered to one token.
async fn push_deliveries(env: &Env, token: &str) -> Vec<Value> {
    use claudette::relay::http::{HttpBackend, HttpRequest, Method};
    let response = ReqwestBackend::new()
        .unwrap()
        .send(HttpRequest {
            method: Method::Get,
            url: format!("{}/dev/push/deliveries", env.origin.as_str()),
            bearer: None,
            body: None,
        })
        .await
        .expect("deliveries");
    assert_eq!(
        response.status, 200,
        "the relay must run with RELAY_PUSH_ADAPTER=test"
    );
    let body: Value = serde_json::from_slice(&response.body).unwrap();
    body["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["token"] == token)
        .cloned()
        .collect()
}

/// A phone of the account registers its push token and goes offline; an
/// agent on the host asks a question; the relay sends the phone one
/// content-free wake (through the test sender: nothing leaves the
/// machine). A phone of another account is not woken. Revoking the phone
/// deletes its token on the relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_host_wakes_its_own_offline_phone_with_a_content_free_push() {
    use claudette::relay::push::PushRegistration;

    let env = env();
    let account = Account::new(&env, "E2E Push Owner").await;
    // `RELAY_FEATURE_PUSH=false make relay-e2e` (or an older relay under
    // RELAY_DIR) has no push: there is nothing to test here then. With this
    // checkout's relay and push on, the script sets RELAY_E2E_EXPECT_PUSH=1
    // and a relay without push is a failure, not a skip.
    if !account.relay_host.client().push_enabled() {
        assert!(
            std::env::var("RELAY_E2E_EXPECT_PUSH").as_deref() != Ok("1"),
            "RELAY_E2E_EXPECT_PUSH=1 but the relay does not offer push"
        );
        eprintln!("push is off at this relay: skipped");
        account.stop().await;
        return;
    }

    // The phone enrols by QR, registers for push, then goes offline.
    let phone_device = Device::new("phone", &env.origin);
    let phone = phone_device.client().await;
    enrol(
        &account.desktop,
        &phone,
        DeviceKind::Mobile,
        "e2e-phone",
        true,
    )
    .await;
    phone.connect().await.unwrap();
    phone
        .wait_ready(WAIT)
        .await
        .expect("phone joins its topics");
    let token = hex::encode(Uuid::new_v4().as_bytes()).repeat(2);
    phone
        .register_push(&PushRegistration::parse("apns", &token, Some("sandbox")).unwrap())
        .await
        .expect("push_register");
    let phone_id = phone.device_id();
    let rows = psql(
        &env,
        &format!(
            "SELECT count(*) FROM push_registrations WHERE device_id = '\\x{}'",
            hex::encode(device_id_bytes(&phone_id))
        ),
    )
    .await;
    assert_eq!(rows, "1", "the relay stored the phone's token");
    phone.shutdown().await;

    // A stranger's phone registers too; it must never be woken by this host.
    let stranger_device = Device::new("stranger-phone", &env.origin);
    let stranger = sign_in_root(&env, &stranger_device, "E2E Push Stranger").await;
    let stranger_token = hex::encode(Uuid::new_v4().as_bytes()).repeat(2);
    stranger
        .register_push(&PushRegistration::parse("fcm", &stranger_token, None).unwrap())
        .await
        .expect("stranger push_register");
    stranger.shutdown().await;

    let mut presence = account.desktop.presence();
    wait_watch(&mut presence, "the phone offline", |devices| {
        devices
            .iter()
            .any(|d| d.device_id == phone_id && d.online.is_none())
    })
    .await;

    // An agent on the host asks a question.
    account.host.inner.state.emit(json!({
        "event": "agent-permission-prompt",
        "payload": {"workspace_id": "w-secret", "chat_session_id": "c-secret",
                    "tool_use_id": "t", "tool_name": "AskUserQuestion",
                    "input": {"question": "Ship the secret project?"}}
    }));

    let deadline = Instant::now() + WAIT;
    let delivery = loop {
        if let Some(d) = push_deliveries(&env, &token).await.into_iter().next() {
            break d;
        }
        assert!(Instant::now() < deadline, "the phone was never woken");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(delivery["platform"], "apns");
    assert_eq!(delivery["environment"], "sandbox");
    assert_eq!(delivery["body"], r#"{"aps":{"content-available":1}}"#);
    assert_eq!(delivery["headers"]["apns-push-type"], "background");
    let wire = delivery.to_string();
    for secret in [
        "w-secret",
        "c-secret",
        "Ship the secret project",
        "E2E Push Owner",
        "e2e-phone",
        phone_id.as_str(),
    ] {
        assert!(!wire.contains(secret), "the push carries {secret}");
    }
    assert!(
        push_deliveries(&env, &stranger_token).await.is_empty(),
        "another account's phone was woken"
    );
    println!("[relay-e2e] content-free wake delivered to the test sender");

    // Revoking the phone deletes its token.
    account
        .desktop
        .revoke_device(device_id_bytes(&phone_id), RevokeReason::Lost)
        .await
        .expect("revoke the phone");
    let rows = psql(
        &env,
        &format!(
            "SELECT count(*) FROM push_registrations WHERE device_id = '\\x{}'",
            hex::encode(device_id_bytes(&phone_id))
        ),
    )
    .await;
    assert_eq!(rows, "0", "a revoked phone's token is deleted");

    drop(stranger_device);
    drop(phone_device);
    account.stop().await;
}
