//! [`RelayClient`] lifecycle and flows against the fake relay: the
//! disabled path touches nothing; sign-in, root and QR enrolment, presence,
//! connect signalling, and a malicious relay serving a substituted key.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::broadcast;

use super::fake::FakePhoenix;
use super::{device_a, device_c, device_mallory};
use crate::db::Database;
use crate::device_identity::MemoryStore;
use crate::relay::channels::ChannelsConfig;
use crate::relay::client::{RelayDeps, RelaySettings, SETTING_ENABLED, SETTING_URL};
use crate::relay::device_log::{DeviceKind, DeviceRecord, LogError, RecordBody, TrustError};
use crate::relay::enrol::{EnrolQr, UserConfirmed};
use crate::relay::error::RelayError;
use crate::relay::layouts::ConnectDecision;
use crate::relay::signaling::{ConnectOutcome, RelayEvent};
use crate::relay::{EnrolmentStatus, RelayClient, TicketInput};

pub(super) fn db_with(dir: &Path, enabled: Option<&str>, url: &str) -> PathBuf {
    let path = dir.join("claudette.db");
    let db = Database::open(&path).unwrap();
    if let Some(v) = enabled {
        db.set_app_setting(SETTING_ENABLED, v).unwrap();
    }
    db.set_app_setting(SETTING_URL, url).unwrap();
    path
}

/// B13 / acceptance: with the relay disabled, starting builds no
/// dependency at all, so no keychain store, HTTP client or socket exists.
#[tokio::test]
async fn disabled_relay_builds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    for enabled in [None, Some("false"), Some("0"), Some("")] {
        let path = db_with(dir.path(), enabled, "https://relay.example.com");
        let started = RelayClient::start_if_enabled(&path, || {
            panic!("dependencies must not be built for a disabled relay")
        })
        .await
        .unwrap();
        assert!(started.is_none());
    }
}

#[test]
fn settings_parse_the_url_only_when_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), "https://Relay.Example.com/");
    let db = Database::open(&path).unwrap();
    assert_eq!(
        RelaySettings::from_db(&db)
            .unwrap()
            .unwrap()
            .origin
            .as_str(),
        "https://relay.example.com"
    );
    db.set_app_setting(SETTING_URL, "http://relay.example.com")
        .unwrap();
    assert!(matches!(
        RelaySettings::from_db(&db),
        Err(RelayError::InvalidUrl(_))
    ));
    db.set_app_setting(SETTING_ENABLED, "false").unwrap();
    assert_eq!(RelaySettings::from_db(&db).unwrap(), None);
}

pub(super) struct Device {
    pub(super) _dir: tempfile::TempDir,
    pub(super) client: RelayClient,
    pub(super) events: broadcast::Receiver<RelayEvent>,
}

async fn start_device(phoenix: &FakePhoenix, instance: &str) -> Device {
    start_device_with(phoenix, instance, MemoryStore::new()).await
}

/// Start a device whose identity is test device A (§19), so tests can sign
/// log records as it.
async fn start_device_a_with(
    phoenix: &FakePhoenix,
    instance: &str,
    channels: ChannelsConfig,
) -> Device {
    let store = store_with_a(phoenix, instance);
    let d = start_device_channels(phoenix, instance, store, channels).await;
    assert_eq!(
        d.client.device_id(),
        device_a().public_identity().device_id()
    );
    d
}

/// A key store in which `instance` is test device A.
pub(super) fn store_with_a(phoenix: &FakePhoenix, instance: &str) -> MemoryStore {
    let store = MemoryStore::new();
    let mut item = vec![1u8];
    item.extend(0u8..32);
    item.extend((0u8..32).map(|i| 0x20 + i));
    crate::device_identity::SecretStore::set(
        &store,
        &crate::relay::identities::origin_account(
            &format!("relay-device-identity:{instance}"),
            &phoenix.relay.origin,
        ),
        &item,
    )
    .unwrap();
    store
}

pub(super) async fn start_device_with(
    phoenix: &FakePhoenix,
    instance: &str,
    store: MemoryStore,
) -> Device {
    start_device_channels(phoenix, instance, store, client_config()).await
}

pub(super) async fn start_device_channels(
    phoenix: &FakePhoenix,
    instance: &str,
    store: MemoryStore,
    channels: ChannelsConfig,
) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), phoenix.relay.origin.as_str());
    let relay = phoenix.relay.clone();
    let db_path = path.clone();
    let instance = format!("relay-device-identity:{instance}");
    let client = RelayClient::start_if_enabled(&path, move || {
        Ok(RelayDeps {
            http: Arc::new(relay),
            store: Arc::new(store),
            identity_account: instance,
            db_path,
            app_version: "0.31.0-test".into(),
            channels,
            clock: None,
        })
    })
    .await
    .unwrap()
    .unwrap();
    let events = client.events();
    Device {
        _dir: dir,
        client,
        events,
    }
}

/// Channels timings for flow tests: quick backoff, but a heartbeat slow
/// enough that a loaded test runner does not trip the missed-reply
/// reconnect (which would drop the fake's fire-and-forget pushes).
pub(super) fn client_config() -> ChannelsConfig {
    ChannelsConfig {
        heartbeat: Duration::from_secs(2),
        reply_timeout: Duration::from_secs(3),
        connect_timeout: Duration::from_secs(3),
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        ..ChannelsConfig::default()
    }
}

pub(super) async fn next_event(
    rx: &mut broadcast::Receiver<RelayEvent>,
    pred: impl Fn(&RelayEvent) -> bool,
) -> RelayEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = rx.recv().await.unwrap();
            if pred(&e) {
                return e;
            }
        }
    })
    .await
    .expect("relay event")
}

pub(super) async fn wait_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}

async fn wait_self_online(client: &RelayClient) {
    let mut presence = client.presence();
    wait_until(|| {
        presence
            .borrow_and_update()
            .iter()
            .any(|d| d.is_self && d.online.is_some())
    })
    .await;
}

/// Presence published while nobody watched is kept: a screen that
/// subscribes after the client connected (the devices list opening later)
/// sees the current list, not an empty one. Found by the relay end-to-end
/// harness (#1123).
#[tokio::test]
async fn presence_is_kept_for_late_subscribers() {
    let phoenix = FakePhoenix::start().await;
    phoenix
        .relay
        .lock()
        .invites
        .insert("7K3M9Q2XJ4PRAV8W".into());
    let a = start_device(&phoenix, "aaaaaaaaaaaaaaaa").await;
    a.client
        .sign_in_with_invite("7k3m-9q2x-j4pr-av8w", "Sean")
        .await
        .unwrap();
    a.client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    a.client.connect().await.unwrap();
    // Ready follows the own-log resync, which publishes presence while
    // nobody is subscribed to it.
    a.client.wait_ready(Duration::from_secs(10)).await.unwrap();
    let devices = a.client.presence().borrow().clone();
    assert_eq!(devices.len(), 1, "{devices:?}");
    assert!(devices[0].is_self);
    assert_eq!(devices[0].name, "Studio Mac");
}

/// Forgetting the own account clears presence, so a screen that
/// subscribes afterwards does not list the forgotten account's devices.
#[tokio::test]
async fn forgetting_the_own_account_clears_presence() {
    let phoenix = FakePhoenix::start().await;
    phoenix
        .relay
        .lock()
        .invites
        .insert("7K3M9Q2XJ4PRAV8W".into());
    let a = start_device(&phoenix, "aaaaaaaaaaaaaaaa").await;
    a.client
        .sign_in_with_invite("7k3m-9q2x-j4pr-av8w", "Sean")
        .await
        .unwrap();
    a.client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    a.client.connect().await.unwrap();
    a.client.wait_ready(Duration::from_secs(10)).await.unwrap();
    assert_eq!(a.client.presence().borrow().len(), 1);
    let account = a.client.own_account().unwrap();
    a.client.close().await;
    a.client.forget_account(account).await.unwrap();
    let devices = a.client.presence().borrow().clone();
    assert!(devices.is_empty(), "{devices:?}");
}

/// Host A signs in with an invite and becomes the root; B enrols by QR
/// through A; both connect; B asks A for a session and A accepts.
#[tokio::test]
async fn sign_in_enrol_presence_and_connect_signalling() {
    let phoenix = FakePhoenix::start().await;
    phoenix
        .relay
        .lock()
        .invites
        .insert("7K3M9Q2XJ4PRAV8W".into());

    // Host A: invite sign-in, root enrolment, control socket.
    let mut a = start_device(&phoenix, "aaaaaaaaaaaaaaaa").await;
    assert_eq!(a.client.discovery().unwrap().version, 1);
    let account = a
        .client
        .sign_in_with_invite("7k3m-9q2x-j4pr-av8w", "Sean")
        .await
        .unwrap();
    assert!(account.created);
    let pin = a
        .client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    assert_eq!(pin.head().0, 0);
    a.client.connect().await.unwrap();
    let mut presence = a.client.presence();
    wait_until(|| {
        presence
            .borrow_and_update()
            .iter()
            .any(|d| d.is_self && d.online.is_some())
    })
    .await;
    // Presence comes from the `user:` topic alone; pushes need the
    // `device:` join too, which `connect` does not wait for.
    a.client.wait_ready(Duration::from_secs(10)).await.unwrap();

    // A creates a ticket; B redeems it by QR.
    let ticket = a.client.create_enrol_ticket(false).await.unwrap();
    let mut b = start_device(&phoenix, "bbbbbbbbbbbbbbbb").await;
    let qr = EnrolQr::parse(&ticket.qr_url).unwrap();
    let waiter = b
        .client
        .redeem_ticket(&TicketInput::Qr(qr), DeviceKind::Mobile, "Pixel")
        .await
        .unwrap();
    assert!(matches!(
        b.client.poll_enrolment(&waiter).await.unwrap(),
        EnrolmentStatus::Pending
    ));

    // A reviews (fingerprint shown) and approves.
    let RelayEvent::EnrolRequest(push) =
        next_event(&mut a.events, |e| matches!(e, RelayEvent::EnrolRequest(_))).await
    else {
        unreachable!()
    };
    let pending = a.client.review_enrol_request(&push).await.unwrap();
    assert_eq!(pending.device_fingerprint, b.client.device_fingerprint());
    a.client
        .approve_enrolment(&pending, UserConfirmed::fingerprints_match())
        .await
        .unwrap();

    // B: approved; the QR approver check authenticates the account.
    let EnrolmentStatus::Approved(approved) = b.client.poll_enrolment(&waiter).await.unwrap()
    else {
        panic!("expected approval")
    };
    assert_eq!(
        approved.account_fingerprint(),
        a.client.device_fingerprint(),
        "account fingerprint is the root's"
    );
    let b_pin = b.client.finish_enrolment(*approved, None).await.unwrap();
    assert_eq!(b_pin.head().0, 1);
    b.client.connect().await.unwrap();

    // A sees B online, named from the verified log.
    wait_until(|| {
        presence
            .borrow_and_update()
            .iter()
            .any(|d| d.name == "Pixel" && d.online.is_some() && d.device_id == b.client.device_id())
    })
    .await;
    // A seeing B online says the relay handled B's `user:` join, not that
    // B's client has its joins: B's pushes fail with NotConnected until then.
    b.client.wait_ready(Duration::from_secs(10)).await.unwrap();

    // B asks A for a session; A verifies and accepts; B verifies.
    a.client.set_connectable(true).await.unwrap();
    let host_id: [u8; 32] =
        crate::relay::encoding::b64_decode_fixed("d", &a.client.device_id()).unwrap();
    let request = b.client.send_connect_request(host_id, None).await.unwrap();
    let RelayEvent::ConnectOffer(offer) =
        next_event(&mut a.events, |e| matches!(e, RelayEvent::ConnectOffer(_))).await
    else {
        unreachable!()
    };
    let verified = a.client.verify_offer(&offer).await.unwrap();
    assert!(verified.own_account);
    assert_eq!(verified.guest.name, "Pixel");
    // The same offer again is a replay.
    assert_eq!(
        a.client.verify_offer(&offer).await.unwrap_err(),
        RelayError::Replay
    );
    let session_id = uuid::Uuid::new_v4();
    a.client
        .respond_to_offer(&verified, ConnectDecision::Accept { session_id })
        .await
        .unwrap();
    let RelayEvent::ConnectAnswer(answer) =
        next_event(&mut b.events, |e| matches!(e, RelayEvent::ConnectAnswer(_))).await
    else {
        unreachable!()
    };
    assert_eq!(
        b.client.verify_connect_answer(&answer, &request).unwrap(),
        ConnectOutcome::Accepted { session_id }
    );

    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Acceptance (§6.7, §17.2): the relay serves the own log with a device
/// key that no active device signed. The client refuses with the typed
/// error and keeps its pin.
#[tokio::test]
async fn malicious_relay_substituted_key_is_refused_by_the_client() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = start_device(&phoenix, "cccccccccccccccc").await;
    let account = a
        .client
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    let pin = a
        .client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    a.client.connect().await.unwrap();
    // The user topic is joined (and the own log refreshed) once A shows
    // itself online.
    wait_self_online(&a.client).await;
    // `refresh_own_log` pushes on the `device:` topic, which showing
    // online (the `user:` topic) says nothing about.
    a.client.wait_ready(Duration::from_secs(10)).await.unwrap();

    let m = device_mallory();
    let pm = m.public_identity();
    let account_id = uuid::Uuid::parse_str(&account.account_id).unwrap();
    let substituted = DeviceRecord {
        account_id,
        seq: 1,
        prev_hash: pin.head().1,
        created_at: 1,
        signer: pm.ed25519_public,
        subject: pm.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: pm.x25519_public,
            binding_sig: pm.binding_signature,
            kind: DeviceKind::Desktop,
            name: "Laptop".into(),
        },
    }
    .sign(&m);
    let mut served = pin.log().entries().to_vec();
    served.push(substituted);
    phoenix.relay.lock().served_logs.insert(account_id, served);

    let err = a.client.refresh_own_log().await.unwrap_err();
    assert_eq!(
        err,
        RelayError::Trust(TrustError::Invalid(LogError::SignerNotActive {
            seq: 1,
            signer: pm.ed25519_public
        }))
    );
    assert_eq!(err.code(), Some("device_log_invalid"));
    assert_eq!(a.client.own_pin().unwrap().unwrap().head(), pin.head());
    a.client.shutdown().await;
}

/// A restarted client finds its own pin and recovers tokens with its
/// device key when the stored ones are gone (§5.4).
#[tokio::test]
async fn restart_restores_the_own_account_and_recovers_lost_tokens() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), phoenix.relay.origin.as_str());
    let store = Arc::new(MemoryStore::new());
    let deps = |store: Arc<MemoryStore>| {
        let relay = phoenix.relay.clone();
        let db_path = path.clone();
        move || {
            Ok(RelayDeps {
                http: Arc::new(relay),
                store,
                identity_account: "relay-device-identity:dddddddddddddddd".into(),
                db_path,
                app_version: "t".into(),
                channels: client_config(),
                clock: None,
            })
        }
    };
    let first = RelayClient::start_if_enabled(&path, deps(store.clone()))
        .await
        .unwrap()
        .unwrap();
    first.client_sign_in_and_root().await;
    let account = first.own_account().unwrap();
    first.shutdown().await;

    // Lose the tokens but keep the identity (a restored keychain).
    let token_account = crate::relay::tokens::token_account(
        "relay-device-identity:dddddddddddddddd",
        &phoenix.relay.origin,
    );
    crate::device_identity::SecretStore::delete(store.as_ref(), &token_account).unwrap();

    let second = RelayClient::start_if_enabled(&path, deps(store.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second.own_account(), Some(account));
    second.connect().await.unwrap();
    let state = second.connection_state().await.unwrap();
    wait_until(|| *state.borrow() == crate::relay::channels::ConnectionState::Connected).await;
    assert_eq!(phoenix.relay.lock().token_device_calls, 1);
    second.shutdown().await;
}

impl RelayClient {
    async fn client_sign_in_and_root(&self) {
        self.sign_in_with_invite("ABCD2345", "Sean").await.unwrap();
        self.enrol_as_root(DeviceKind::Desktop, "Mac")
            .await
            .unwrap();
    }
}

/// TODO(#1123): the end-to-end harness fills this in against the real
/// relay in `relay/`. Run with
/// `CLAUDETTE_RELAY_E2E_URL=http://localhost:4000 CLAUDETTE_RELAY_E2E_INVITE=<code>
/// cargo test -p claudette relay::tests::client::e2e_against_real_relay -- --ignored`.
#[tokio::test]
#[ignore = "needs a running relay (#1123)"]
async fn e2e_against_real_relay() {
    let (Ok(url), Ok(invite)) = (
        std::env::var("CLAUDETTE_RELAY_E2E_URL"),
        std::env::var("CLAUDETTE_RELAY_E2E_INVITE"),
    ) else {
        panic!("set CLAUDETTE_RELAY_E2E_URL and CLAUDETTE_RELAY_E2E_INVITE to run this test");
    };
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), &url);
    let db_path = path.clone();
    let client = RelayClient::start_if_enabled(&path, move || {
        Ok(RelayDeps {
            http: Arc::new(crate::relay::http::ReqwestBackend::new().map_err(RelayError::Network)?),
            store: Arc::new(MemoryStore::new()),
            identity_account: "relay-device-identity:e2e0e2e0e2e0e2e0".into(),
            db_path,
            app_version: "e2e".into(),
            channels: Default::default(),
            clock: None,
        })
    })
    .await
    .unwrap()
    .unwrap();
    client.sign_in_with_invite(&invite, "e2e").await.unwrap();
    client
        .enrol_as_root(DeviceKind::Desktop, "e2e")
        .await
        .unwrap();
    client.connect().await.unwrap();
    client.wait_ready(Duration::from_secs(10)).await.unwrap();
    client.refresh_own_log().await.unwrap();
    client.shutdown().await;
}

/// A call rejected with a token error rotates once and is retried.
#[tokio::test]
async fn an_expired_access_token_is_refreshed_once_and_the_call_retried() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = start_device(&phoenix, "eeeeeeeeeeeeeeee").await;
    a.client
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    phoenix.relay.lock().expire_access_tokens();
    let info = a.client.account().await.unwrap();
    assert_eq!(info.display_name, "Sean");
    assert_eq!(phoenix.relay.lock().refresh_calls, 1);
}

// ---- Trust checks at the client level ----

/// Host A (test device A): signed in, root, connected and ready.
pub(super) async fn ready_host_a(phoenix: &FakePhoenix, instance: &str) -> (Device, uuid::Uuid) {
    ready_host_a_with(phoenix, instance, client_config()).await
}

pub(super) async fn ready_host_a_with(
    phoenix: &FakePhoenix,
    instance: &str,
    channels: ChannelsConfig,
) -> (Device, uuid::Uuid) {
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = start_device_a_with(phoenix, instance, channels).await;
    let account = a
        .client
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    a.client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    a.client.connect().await.unwrap();
    a.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    (a, uuid::Uuid::parse_str(&account.account_id).unwrap())
}

/// An add record for `subject`, signed by `signer`, at `seq`.
pub(super) fn add_record(
    account_id: uuid::Uuid,
    signer: &crate::device_identity::DeviceIdentity,
    subject: &crate::device_identity::DeviceIdentity,
    seq: u64,
    prev: [u8; 32],
    name: &str,
) -> crate::relay::device_log::LogEntry {
    let p = subject.public_identity();
    DeviceRecord {
        account_id,
        seq,
        prev_hash: prev,
        created_at: crate::relay::encoding::now_ms(),
        signer: signer.public_identity().ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Desktop,
            name: name.into(),
        },
    }
    .sign(signer)
}

/// Append to the fake relay's copy of `account`'s log.
fn relay_append(phoenix: &FakePhoenix, account: uuid::Uuid, e: crate::relay::device_log::LogEntry) {
    phoenix
        .relay
        .lock()
        .accounts
        .get_mut(&account)
        .unwrap()
        .1
        .push(e);
}

#[tokio::test]
async fn ready_flips_only_after_both_joins() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "r1r1r1r1r1r1r1r1").await;
    assert!(*a.client.ready().borrow());
    // A push straight after `wait_ready` works (no NotConnected race).
    a.client.set_connectable(true).await.unwrap();
    phoenix.drop_all();
    let mut ready = a.client.ready();
    tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|r| !*r))
        .await
        .unwrap()
        .unwrap();
    a.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    a.client.shutdown().await;
}

/// `ready` stays false after a rejoin while the relay serves an own log
/// that fails the pin checks, and comes back once a good log is served.
#[tokio::test]
async fn ready_requires_the_own_log_to_check_out() {
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "r5r5r5r5r5r5r5r5").await;
    let pin = a.client.own_pin().unwrap().unwrap();
    relay_append(
        &phoenix,
        account,
        add_record(account, &device_a(), &device_c(), 1, pin.head().1, "C"),
    );
    let pin = a.client.refresh_own_log().await.unwrap();
    {
        let mut st = phoenix.relay.lock();
        st.served_logs
            .insert(account, pin.log().entries()[..1].to_vec());
        st.ignore_since = true;
    }
    phoenix.drop_all();
    let mut ready = a.client.ready();
    tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|r| !*r))
        .await
        .unwrap()
        .unwrap();
    // Rejoined (the fake saw both joins again) but the log is rolled back.
    wait_until(|| phoenix.relay.lock().connections >= 2).await;
    assert_eq!(
        a.client.wait_ready(Duration::from_millis(800)).await,
        Err(RelayError::Timeout)
    );
    // The relay serves the real log again and announces it.
    {
        let mut st = phoenix.relay.lock();
        st.served_logs.remove(&account);
        st.ignore_since = false;
    }
    let me = device_a().public_identity().ed25519_public;
    let (seq, hash) = pin.head();
    assert!(phoenix.send_raw(
        &me,
        serde_json::json!([null, null, format!("user:{account}"), "device_log_updated",
            {"account_id": account.to_string(),
             "head": {"seq": seq, "hash": crate::relay::encoding::b64(&hash)}}]),
    ));
    a.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    a.client.shutdown().await;
}

/// §6.6: a pinned own log served shorter than the pin is a rollback.
#[tokio::test]
async fn client_refuses_a_rolled_back_own_log() {
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "r2r2r2r2r2r2r2r2").await;
    let pin = a.client.own_pin().unwrap().unwrap();
    relay_append(
        &phoenix,
        account,
        add_record(account, &device_a(), &device_c(), 1, pin.head().1, "C"),
    );
    let pin = a.client.refresh_own_log().await.unwrap();
    assert_eq!(pin.head().0, 1);
    let e0 = pin.log().entries()[0].clone();
    phoenix.relay.lock().served_logs.insert(account, vec![e0]);
    // Asked from the pinned head, the shortened log yields nothing at all.
    assert_eq!(
        a.client.refresh_own_log().await.unwrap_err(),
        RelayError::Trust(TrustError::Rollback {
            pinned_seq: 1,
            served_seq: None
        })
    );
    // Served from 0 regardless of `since_seq`, it ends below the pin.
    phoenix.relay.lock().ignore_since = true;
    assert_eq!(
        a.client.refresh_own_log().await.unwrap_err(),
        RelayError::Trust(TrustError::Rollback {
            pinned_seq: 1,
            served_seq: Some(0)
        })
    );
    assert_eq!(a.client.own_pin().unwrap().unwrap().head(), pin.head());
    a.client.shutdown().await;
}

/// §6.6: a different entry at a pinned seq is a fork, even if it is
/// validly signed by an active device.
#[tokio::test]
async fn client_refuses_a_forked_own_log() {
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "r3r3r3r3r3r3r3r3").await;
    let pin = a.client.own_pin().unwrap().unwrap();
    let h0 = pin.head().1;
    relay_append(
        &phoenix,
        account,
        add_record(account, &device_a(), &device_c(), 1, h0, "C"),
    );
    let pin = a.client.refresh_own_log().await.unwrap();
    let mut forked = pin.log().entries()[..1].to_vec();
    forked.push(add_record(
        account,
        &device_a(),
        &device_mallory(),
        1,
        h0,
        "C",
    ));
    phoenix.relay.lock().served_logs.insert(account, forked);
    assert_eq!(
        a.client.refresh_own_log().await.unwrap_err(),
        RelayError::Trust(TrustError::Fork { seq: 1 })
    );
    assert_eq!(a.client.own_pin().unwrap().unwrap().head(), pin.head());
    a.client.shutdown().await;
}

/// §6.6: the relay pages `device_log_get`; the client keeps asking until
/// the last entry reaches the reported head.
#[tokio::test]
async fn device_log_get_pages_until_the_head() {
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "r4r4r4r4r4r4r4r4").await;
    let mut prev = a.client.own_pin().unwrap().unwrap().head().1;
    let extra = [
        device_c(),
        device_mallory(),
        device_b_identity(),
        device_d(),
    ];
    for (i, d) in extra.iter().enumerate() {
        let e = add_record(account, &device_a(), d, i as u64 + 1, prev, "X");
        prev = e.hash();
        relay_append(&phoenix, account, e);
    }
    {
        let mut st = phoenix.relay.lock();
        st.log_page_size = Some(2);
        st.log_get_calls = 0;
    }
    let pin = a.client.refresh_own_log().await.unwrap();
    assert_eq!(pin.head().0, 4);
    // since 0: [0,1], then [2,3], then [4].
    assert_eq!(phoenix.relay.lock().log_get_calls, 3);
    a.client.shutdown().await;
}

fn device_b_identity() -> crate::device_identity::DeviceIdentity {
    super::device_b()
}

fn device_d() -> crate::device_identity::DeviceIdentity {
    super::identity([0xd1; 32], [0xd2; 32])
}

/// Another account (guest G, root device C) whose log the fake serves.
fn guest_account(
    phoenix: &FakePhoenix,
    root: &crate::device_identity::DeviceIdentity,
) -> uuid::Uuid {
    let g = uuid::Uuid::parse_str("0190f5a2-0000-7000-8000-00000000c0de").unwrap();
    let e0 = add_record(g, root, root, 0, [0; 32], "Guest laptop");
    phoenix
        .relay
        .lock()
        .accounts
        .insert(g, ("Guest".into(), vec![e0]));
    g
}

/// Deliver a connect offer from `guest` (account `g`) to host A.
fn deliver_offer(
    phoenix: &FakePhoenix,
    guest: &crate::device_identity::DeviceIdentity,
    g: uuid::Uuid,
) {
    let host = device_a().public_identity().ed25519_public;
    let (payload, _) = crate::relay::signaling::build_connect_request(
        guest,
        &phoenix.relay.origin,
        g,
        host,
        None,
        crate::relay::encoding::now_ms(),
    );
    assert!(phoenix.push_to(
        &host,
        "connect_offer",
        serde_json::json!({"request": payload["request"], "signature": payload["signature"],
                           "guest": {"account_id": g.to_string(), "display_name": "Guest"}}),
    ));
}

async fn next_offer(a: &mut Device) -> crate::relay::signaling::ConnectOffer {
    let RelayEvent::ConnectOffer(o) =
        next_event(&mut a.events, |e| matches!(e, RelayEvent::ConnectOffer(_))).await
    else {
        unreachable!()
    };
    o
}

/// §6.7 cross-account first contact: an unpinned guest account is
/// refused with its fingerprint; once accepted, its next offer verifies.
#[tokio::test]
async fn cross_account_first_contact_then_trust() {
    let phoenix = FakePhoenix::start().await;
    let (mut a, _) = ready_host_a(&phoenix, "f1f1f1f1f1f1f1f1").await;
    let c = device_c();
    let g = guest_account(&phoenix, &c);

    deliver_offer(&phoenix, &c, g);
    let offer = next_offer(&mut a).await;
    let RelayError::FirstContact(contact) = a.client.verify_offer(&offer).await.unwrap_err() else {
        panic!("expected first contact")
    };
    assert_eq!(contact.account_id, g);
    assert_eq!(contact.account_fingerprint, c.public_identity().fingerprint);
    assert_eq!(contact.display_name.as_deref(), Some("Guest"));
    assert!(matches!(
        a.client.check_account(g).await.unwrap(),
        crate::relay::AccountStatus::FirstContact(_)
    ));

    // A fingerprint an invite link bound to this account holds here too.
    let digits = crate::relay::device_log::fingerprint_digits;
    a.client
        .inner
        .pins
        .expect_fingerprint(g, &digits(&device_mallory().public_identity().fingerprint))
        .unwrap();
    assert!(a.client.trust_on_first_use(&contact).is_err());
    assert!(a.client.pin(g).unwrap().is_none());
    // A bound fingerprint is never replaced (D72); without one, the
    // user's acceptance pins.
    rusqlite::Connection::open(a.client.inner.pins.db_path())
        .unwrap()
        .execute("DELETE FROM relay_contact_trust", [])
        .unwrap();
    a.client.trust_on_first_use(&contact).unwrap();
    assert_eq!(
        a.client.inner.pins.trust(g).unwrap().verified_by.as_deref(),
        Some("compared")
    );
    deliver_offer(&phoenix, &c, g);
    let offer = next_offer(&mut a).await;
    let verified = a.client.verify_offer(&offer).await.unwrap();
    assert!(!verified.own_account);
    assert_eq!(verified.guest.name, "Guest laptop");
    a.client.shutdown().await;
}

/// The relay swaps the guest log between the prompt and the accept:
/// accepting pins the log the user saw, so the swapped root is then
/// refused as an identity change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn relay_swapping_the_log_between_prompt_and_accept_is_refused() {
    let phoenix = FakePhoenix::start().await;
    let (mut a, _) = ready_host_a(&phoenix, "f2f2f2f2f2f2f2f2").await;
    let c = device_c();
    let g = guest_account(&phoenix, &c);
    deliver_offer(&phoenix, &c, g);
    let offer = next_offer(&mut a).await;
    let RelayError::FirstContact(contact) = a.client.verify_offer(&offer).await.unwrap_err() else {
        panic!("expected first contact")
    };

    // After the prompt, the relay serves a log rooted in its own key.
    let m = device_mallory();
    let swapped = vec![add_record(g, &m, &m, 0, [0; 32], "Guest laptop")];
    phoenix.relay.lock().served_logs.insert(g, swapped);

    let pin = a.client.trust_on_first_use(&contact).unwrap();
    assert_eq!(pin.log().account_fingerprint(), contact.account_fingerprint);
    assert_eq!(pin.root(), c.public_identity().ed25519_public);

    deliver_offer(&phoenix, &m, g);
    let offer = next_offer(&mut a).await;
    assert!(matches!(
        a.client.verify_offer(&offer).await.unwrap_err(),
        RelayError::Trust(TrustError::IdentityChanged { .. })
    ));

    // Out-of-band re-verification path: the change is described, and only
    // an explicit replace pins the new root.
    let change = a.client.identity_change(g).await.unwrap().unwrap();
    assert_eq!(change.new_fingerprint, m.public_identity().fingerprint);
    assert!(!change.is_own);
    let pin = a
        .client
        .replace_pin_after_reverification(&change, None)
        .await
        .unwrap();
    assert_eq!(pin.root(), m.public_identity().ed25519_public);
    a.client.forget_account(g).await.unwrap();
    assert!(matches!(
        a.client.check_account(g).await.unwrap(),
        crate::relay::AccountStatus::FirstContact(_)
    ));
    a.client.shutdown().await;
}

/// A QR link for another relay is refused before anything is sent.
#[tokio::test]
async fn a_qr_link_for_another_relay_is_refused() {
    let phoenix = FakePhoenix::start().await;
    let b = start_device(&phoenix, "q1q1q1q1q1q1q1q1").await;
    let url = format!(
        "https://evil.example.com/enrol#v=1&s={}&d={}",
        crate::relay::encoding::b64(&[7; 32]),
        device_a().public_identity().device_id()
    );
    let qr = EnrolQr::parse(&url).unwrap();
    assert_eq!(
        b.client
            .redeem_ticket(&TicketInput::Qr(qr), DeviceKind::Mobile, "Pixel")
            .await
            .unwrap_err(),
        RelayError::Mismatch("enrolment link is for another relay")
    );
    assert!(phoenix.relay.lock().enrolments.is_empty());
    b.client.shutdown().await;
}

/// An unreachable relay starts the client degraded, with local state;
/// discovery is retried in the background.
#[tokio::test]
async fn an_unreachable_relay_starts_degraded_and_recovers() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().unreachable = true;
    let d = start_device(&phoenix, "o1o1o1o1o1o1o1o1").await;
    assert!(d.client.discovery().is_none());
    assert!(matches!(
        d.client
            .sign_in_with_invite("ABCD2345", "x")
            .await
            .unwrap_err(),
        RelayError::Network(_)
    ));
    phoenix.relay.lock().unreachable = false;
    wait_until(|| d.client.discovery().is_some()).await;
    d.client.shutdown().await;
}

/// OIDC: a `browser_url` off the relay origin is refused (§5.3).
#[tokio::test]
async fn oidc_browser_url_must_be_on_the_relay_origin() {
    let phoenix = FakePhoenix::start().await;
    let d = start_device(&phoenix, "o2o2o2o2o2o2o2o2").await;
    let origin = phoenix.relay.origin.as_str().to_string();
    for (url, ok) in [
        (format!("{origin}/login/oidc/x"), true),
        (format!("{origin}.evil.example/login"), false),
        ("https://evil.example.com/login".to_string(), false),
    ] {
        phoenix.relay.lock().oidc_browser_url = Some(url.clone());
        let r = d.client.start_oidc("Mac").await;
        assert_eq!(r.is_ok(), ok, "{url}: {r:?}");
        if !ok {
            assert!(matches!(r.unwrap_err(), RelayError::Protocol(_)));
        }
    }
    d.client.shutdown().await;
}

/// The `hello` head check through the real client (§6.6, §10.5): a head
/// at the pin is current; a newer head the relay withholds is a rollback
/// and leaves the pin alone; once the relay serves it, the pin advances;
/// an account with no pin is refused.
/// §10.5: no head either way, but a pin that cannot be read is not a
/// device that is not enrolled.
#[tokio::test]
async fn an_unreadable_own_pin_is_not_reported_as_not_enrolled() {
    use crate::relay::session::{SessionError, hello_head};
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "h1h1h1h1h1h1h1h1").await;
    hello_head(&a.client).unwrap();
    rusqlite::Connection::open(a.client.inner.pins.db_path())
        .unwrap()
        .execute("ALTER TABLE relay_pins RENAME TO relay_pins_gone", [])
        .unwrap();
    let e = hello_head(&a.client).unwrap_err();
    assert!(matches!(e, SessionError::Relay(RelayError::Db(_))), "{e:?}");
}

#[tokio::test]
async fn the_client_checks_a_hello_head_against_its_pin() {
    use crate::relay::session::{PeerHead, Signaling};
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "h1h1h1h1h1h1h1h1").await;
    let pin = a.client.own_pin().unwrap().unwrap();
    let (seq0, hash0) = pin.head();
    assert_eq!(
        Signaling::check_peer_head(&a.client, account, seq0, hash0).await,
        PeerHead::Current
    );

    let e1 = add_record(account, &device_a(), &device_c(), 1, hash0, "C");
    relay_append(&phoenix, account, e1.clone());
    // The relay withholds the new entry from this device.
    let e0 = pin.log().entries()[0].clone();
    phoenix.relay.lock().served_logs.insert(account, vec![e0]);
    let r = Signaling::check_peer_head(&a.client, account, 1, e1.hash()).await;
    assert!(matches!(r, PeerHead::Rollback(_)), "{r:?}");
    assert_eq!(
        Signaling::pinned_head(&a.client, account),
        Some((seq0, hash0))
    );

    // Served again: the pin advances to the reported head.
    phoenix.relay.lock().served_logs.remove(&account);
    assert_eq!(
        Signaling::check_peer_head(&a.client, account, 1, e1.hash()).await,
        PeerHead::Advanced
    );
    assert_eq!(
        Signaling::pinned_head(&a.client, account),
        Some((1, e1.hash()))
    );

    let stranger = uuid::Uuid::new_v4();
    assert!(matches!(
        Signaling::check_peer_head(&a.client, stranger, 0, [0; 32]).await,
        PeerHead::IdentityChanged(_)
    ));
    a.client.shutdown().await;
}
