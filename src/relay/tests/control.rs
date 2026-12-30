//! [`RelayControl`] against the fake relay: nothing runs for a disabled
//! or unenrolled relay at launch, invite sign-in, code enrolment with the
//! account fingerprint comparison, approval and refusal, tickets, revoke
//! and sign-out, settings that restart the client, and the OIDC poll.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::fake::FakePhoenix;
use super::leave_keychain::StubbornStore;
use crate::db::Database;
use crate::device_identity::SecretStore;
use crate::relay::RelayClient;
use crate::relay::channels::ChannelsConfig;
use crate::relay::client::{RelayDeps, SETTING_ENABLED, SETTING_URL};
use crate::relay::control::{
    ConnectionView, DepsFactory, RelayControl, RelayControlHooks, RelayPhase, RelayStatus, code,
    parse_revoke_reason,
};
use crate::relay::device_log::{RevokeReason, VerifiedLog};
use crate::relay::encoding::{b64, b64_decode_fixed};
use crate::relay::enrol::UserConfirmed;
use crate::relay::identities::origin_account;
use crate::relay::tokens::token_account;

#[derive(Default)]
pub(super) struct Hooks {
    started: Mutex<u32>,
    stopped: Mutex<u32>,
    last: Mutex<Option<RelayStatus>>,
}

#[async_trait::async_trait]
impl RelayControlHooks for Hooks {
    async fn start_host(&self, _client: Arc<RelayClient>) -> Result<(), String> {
        *self.started.lock().unwrap() += 1;
        Ok(())
    }
    async fn stop_host(&self) {
        *self.stopped.lock().unwrap() += 1;
    }
    fn status_changed(&self, status: &RelayStatus) {
        *self.last.lock().unwrap() = Some(status.clone());
    }
}

fn db_with(dir: &Path, enabled: Option<&str>, url: &str) -> PathBuf {
    let path = dir.join("claudette.db");
    let db = Database::open(&path).unwrap();
    if let Some(v) = enabled {
        db.set_app_setting(SETTING_ENABLED, v).unwrap();
    }
    db.set_app_setting(SETTING_URL, url).unwrap();
    path
}

pub(super) fn channels() -> ChannelsConfig {
    ChannelsConfig {
        heartbeat: Duration::from_secs(2),
        reply_timeout: Duration::from_secs(3),
        connect_timeout: Duration::from_secs(3),
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        ..ChannelsConfig::default()
    }
}

fn panicking_deps() -> DepsFactory {
    Arc::new(|| panic!("dependencies must not be built"))
}

pub(super) struct Device {
    _dir: tempfile::TempDir,
    pub(super) db_path: PathBuf,
    pub(super) store: Arc<StubbornStore>,
    pub(super) identity_account: String,
    pub(super) control: Arc<RelayControl>,
    hooks: Arc<Hooks>,
}

pub(super) fn device(phoenix: &FakePhoenix, instance: &str, name: &str) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), phoenix.relay.origin.as_str());
    let relay = phoenix.relay.clone();
    let store = Arc::new(StubbornStore::default());
    let db_path = path.clone();
    let account = format!("relay-device-identity:{instance}");
    let identity_account = account.clone();
    let deps_store = Arc::clone(&store);
    let deps: DepsFactory = Arc::new(move || {
        deps_store.open()?;
        Ok(RelayDeps {
            http: Arc::new(relay.clone()),
            store: Arc::clone(&deps_store) as _,
            identity_account: account.clone(),
            db_path: db_path.clone(),
            app_version: "0.31.0-test".into(),
            channels: channels(),
            clock: None,
        })
    });
    let hooks = Arc::new(Hooks::default());
    let control =
        RelayControl::new(path.clone(), name.into(), deps, Arc::clone(&hooks) as _).unwrap();
    Device {
        _dir: dir,
        db_path: path,
        store,
        identity_account,
        control,
        hooks,
    }
}

impl Device {
    /// The keychain item holding this device's key for the fake relay.
    pub(super) fn stored_key(&self, phoenix: &FakePhoenix) -> Vec<u8> {
        let item = origin_account(&self.identity_account, &phoenix.relay.origin);
        self.store.get(&item).unwrap().expect("a key").to_vec()
    }
}

pub(super) async fn wait_for(
    control: &RelayControl,
    what: &str,
    f: impl Fn(&RelayStatus) -> bool,
) -> RelayStatus {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let s = control.status();
            if f(&s) {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}: {:?}", control.status()))
}

/// D52: at launch, a disabled relay, or an enabled one on a device that
/// is not enrolled, builds no dependency (no keychain, no network).
#[tokio::test]
async fn launch_touches_nothing_unless_enrolled() {
    for enabled in [None, Some("false"), Some("true")] {
        let dir = tempfile::tempdir().unwrap();
        let path = db_with(dir.path(), enabled, "https://relay.example.com");
        let hooks = Arc::new(Hooks::default());
        let control =
            RelayControl::new(path, "Mac".into(), panicking_deps(), hooks.clone()).unwrap();
        control.start_if_enrolled().await.unwrap();
        let status = control.status();
        let expected = if enabled == Some("true") {
            RelayPhase::NotStarted
        } else {
            RelayPhase::Off
        };
        assert_eq!(status.phase, expected);
        assert!(status.device_fingerprint.is_none());
        assert_eq!(*hooks.started.lock().unwrap(), 0);
        // Pages (#1283) start nothing either: the list is empty and
        // unavailable, and publishing fails before any dependency is built.
        let pages = control.pages().await.unwrap();
        assert!(!pages.available && !pages.synced && pages.pages.is_empty());
        let e = control
            .page_publish("doc", None, "private_link", false, None)
            .await
            .unwrap_err();
        assert!(
            e.code == code::RELAY_DISABLED || e.code == code::NOT_CONNECTED,
            "{e:?}"
        );
        let e = control
            .page_publish("doc", None, "public", false, None)
            .await
            .unwrap_err();
        assert_eq!(e.code, crate::relay::control::CONFIRMATION_REQUIRED);
        assert!(control.page_unpublish("x").await.is_err());
        assert!(
            control
                .page_republish("x", None, None, false, None)
                .await
                .is_err()
        );
        assert_eq!(*hooks.started.lock().unwrap(), 0);
        assert_eq!(control.status().phase, expected, "pages changed the status");
    }
}

#[tokio::test]
async fn settings_are_validated_and_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), None, "");
    let control = RelayControl::new(
        path.clone(),
        "Mac".into(),
        panicking_deps(),
        Arc::new(Hooks::default()),
    )
    .unwrap();
    assert!(
        control.status().direct_connections,
        "direct is on by default"
    );
    let err = control
        .set_url("http://relay.example.com")
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_URL);
    // Disabled: saving the URL starts nothing.
    control.set_url("https://Relay.Example.com/").await.unwrap();
    control.set_direct_connections(false).await.unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(
        db.get_app_setting(SETTING_URL).unwrap().as_deref(),
        Some("https://relay.example.com")
    );
    assert_eq!(
        db.get_app_setting(crate::relay::SETTING_DIRECT)
            .unwrap()
            .as_deref(),
        Some("false")
    );
    assert_eq!(control.status().phase, RelayPhase::Off);
}

/// Settings shows direct connections exactly as the host and guest paths
/// read them: only `false` or `0` turns them off.
#[test]
fn the_direct_toggle_reads_the_setting_like_the_runtime() {
    for (value, on) in [
        ("false", false),
        ("0", false),
        (" FALSE ", false),
        ("true", true),
        ("1", true),
        ("yes", true),
        ("", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = db_with(dir.path(), None, "");
        let db = Database::open(&path).unwrap();
        db.set_app_setting(crate::relay::SETTING_DIRECT, value)
            .unwrap();
        let control = RelayControl::new(
            path.clone(),
            "Mac".into(),
            panicking_deps(),
            Arc::new(Hooks::default()),
        )
        .unwrap();
        assert_eq!(control.status().direct_connections, on, "{value:?}");
        assert_eq!(
            crate::relay::direct_connections_enabled(&db),
            on,
            "{value:?}"
        );
    }
}

/// A signs in with an invite and becomes the root; B enrols with A's
/// code, compares the account fingerprint, and is enrolled. A sees B.
#[tokio::test]
async fn invite_sign_in_and_code_enrolment() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());

    let a = device(&phoenix, "aaaaaaaaaaaaaaaa", "Studio Mac");
    a.control.start().await.unwrap();
    let s = a.control.status();
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert!(s.relay.as_ref().is_some_and(|d| d.features.invite_codes));
    assert!(s.device_fingerprint.is_some());

    a.control
        .sign_in_with_invite("abcd-2345", "Sean")
        .await
        .unwrap();
    let s = wait_for(&a.control, "A enrolled and connected", |s| {
        s.phase == RelayPhase::Enrolled && s.connection == ConnectionView::Connected && s.ready
    })
    .await;
    assert_eq!(*a.hooks.started.lock().unwrap(), 1);
    let account = s.account.clone().expect("account");
    assert_eq!(account.display_name.as_deref(), Some("Sean"));
    assert!(
        s.devices
            .iter()
            .any(|d| d.is_self && d.name == "Studio Mac")
    );

    let ticket = a.control.create_ticket(false).await.unwrap();
    assert!(a.control.status().ticket.is_some());

    let b = device(&phoenix, "bbbbbbbbbbbbbbbb", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&ticket.ticket.code).await.unwrap();
    assert_eq!(b.control.status().phase, RelayPhase::AwaitingApproval);

    let s = wait_for(&a.control, "A sees the request", |s| !s.requests.is_empty()).await;
    let request = &s.requests[0];
    assert_eq!(
        Some(&request.device_fingerprint),
        b.control.status().device_fingerprint.as_ref()
    );
    a.control
        .approve_request(
            &request.enrolment_id.to_string(),
            &b64(&request.device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap();
    assert!(
        a.control.status().ticket.is_none(),
        "a used ticket is spent"
    );

    let s = wait_for(&b.control, "B asked to confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    assert_eq!(
        s.enrolment.and_then(|e| e.account_fingerprint),
        Some(account.fingerprint.clone())
    );
    b.control
        .confirm_account(Some(UserConfirmed::fingerprints_match()))
        .await
        .unwrap();
    wait_for(&b.control, "B enrolled", |s| {
        s.phase == RelayPhase::Enrolled
    })
    .await;
    wait_for(&a.control, "A lists B", |s| {
        s.devices.iter().any(|d| d.name == "Laptop" && !d.is_self)
    })
    .await;

    // Turning the relay off stops the host and forgets the live state.
    a.control.set_enabled(false).await.unwrap();
    let s = a.control.status();
    assert_eq!(s.phase, RelayPhase::Off);
    assert!(s.devices.is_empty());
    assert!(*a.hooks.stopped.lock().unwrap() >= 1);
    b.control.shutdown().await;
}

/// A user who says the account fingerprints differ is not enrolled.
#[tokio::test]
async fn refusing_the_account_fingerprint_enrols_nothing() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = device(&phoenix, "cccccccccccccccc", "Studio Mac");
    a.control.start().await.unwrap();
    a.control
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    wait_for(&a.control, "A ready", |s| s.ready).await;
    let ticket = a.control.create_ticket(false).await.unwrap();

    let b = device(&phoenix, "dddddddddddddddd", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    a.control
        .approve_request(
            &s.requests[0].enrolment_id.to_string(),
            &b64(&s.requests[0].device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap();
    wait_for(&b.control, "confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    let err = b.control.confirm_account(None).await.unwrap_err();
    assert_eq!(err.code, "identity_changed");
    let s = b.control.status();
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert!(s.account.is_none());
    assert_eq!(*b.hooks.started.lock().unwrap(), 0);
    a.control.shutdown().await;
}

/// Denying a request removes it and the new device learns it.
#[tokio::test]
async fn denied_enrolment_is_reported() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = device(&phoenix, "eeeeeeeeeeeeeeee", "Studio Mac");
    a.control.start().await.unwrap();
    a.control
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    wait_for(&a.control, "A ready", |s| s.ready).await;
    let ticket = a.control.create_ticket(false).await.unwrap();

    let b = device(&phoenix, "ffffffffffffffff", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    a.control
        .deny_request(
            &s.requests[0].enrolment_id.to_string(),
            &b64(&s.requests[0].device_id),
        )
        .await
        .unwrap();
    let s = a.control.status();
    assert!(s.requests.is_empty());
    assert!(s.ticket.is_none(), "an answered request spends its ticket");
    let s = wait_for(&b.control, "denied", |s| s.error.is_some()).await;
    assert_eq!(s.error.unwrap().code, code::ENROLMENT_DENIED);
    assert_eq!(s.phase, RelayPhase::SignedOut);
    a.control.shutdown().await;
}

/// The device id bytes of `status`.
pub(super) fn device_bytes(status: &RelayStatus) -> [u8; 32] {
    b64_decode_fixed::<32>("device_id", status.device_id.as_deref().unwrap()).unwrap()
}

/// A signs in with an invite and becomes the account's root device.
pub(super) async fn root(phoenix: &FakePhoenix, instance: &str) -> Device {
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = device(phoenix, instance, "Studio Mac");
    a.control.start().await.unwrap();
    a.control
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    wait_for(&a.control, "A ready", |s| s.ready).await;
    a
}

/// `name` joins A's account with a fresh ticket.
pub(super) async fn join(phoenix: &FakePhoenix, a: &Device, instance: &str, name: &str) -> Device {
    let b = device(phoenix, instance, name);
    b.control.start().await.unwrap();
    enrol_with_code(a, &b.control).await;
    b
}

/// `b`, a started control, joins A's account with a fresh ticket.
pub(super) async fn enrol_with_code(a: &Device, b: &Arc<RelayControl>) {
    let ticket = a.control.create_ticket(false).await.unwrap();
    b.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    let r = &s.requests[0];
    a.control
        .approve_request(
            &r.enrolment_id.to_string(),
            &b64(&r.device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap();
    wait_for(b, "confirm", |s| s.phase == RelayPhase::ConfirmAccount).await;
    b.confirm_account(Some(UserConfirmed::fingerprints_match()))
        .await
        .unwrap();
    wait_for(b, "joined", |s| s.ready).await;
}

/// A `device_revoked` push is only the relay's word. While the verified
/// log still lists this device as active, the account and its pin stay;
/// the device goes offline and says why.
#[tokio::test]
async fn a_revoked_push_alone_keeps_the_pin() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "1111111111111111").await;
    let before = a.control.status();
    let me = device_bytes(&before);
    assert!(phoenix.push_to(
        &me,
        "device_revoked",
        serde_json::json!({"device_id": b64(&me)})
    ));
    let s = wait_for(&a.control, "offline with the reason", |s| {
        s.error.as_ref().is_some_and(|e| e.code == "device_revoked")
            && s.connection == ConnectionView::Offline
    })
    .await;
    assert_eq!(s.phase, RelayPhase::Enrolled, "still enrolled here");
    assert_eq!(
        s.account.map(|a| a.fingerprint),
        before.account.map(|a| a.fingerprint),
        "the pin survives"
    );
    assert!(*a.hooks.stopped.lock().unwrap() >= 1, "stopped serving");
}

/// The relay's word alone never counts as a revoke: an active device's
/// verified pin does not show it revoked.
#[tokio::test]
async fn only_the_verified_pin_says_revoked() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5555555555555555").await;
    let client = a.control.client_for_test().unwrap();
    assert!(!crate::relay::control::revoked_in_pin(&client));
    a.control.shutdown().await;
}

/// D63, the real relay's revoke: A removes B, and the relay refuses B's
/// tokens and closes its socket, so B cannot read the log that shows it.
/// B keeps its pin, Sign out fails and forgets nothing, and "Remove relay
/// from this device" works locally: not enrolled afterwards, relay
/// settings reset, and the next start makes a new key. Only this relay's
/// key, tokens and pins go: each relay has its own key (#1176), so another
/// relay's enrolment here is left alone.
#[tokio::test]
async fn a_refused_device_removes_the_relay_locally() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "6666666666666666").await;
    let b = join(&phoenix, &a, "7777777777777777", "Laptop").await;
    let before = b.control.status();
    let b_id = device_bytes(&before);
    let origin = phoenix.relay.origin.clone();
    let key_here = origin_account(&b.identity_account, &origin);
    let old_key = b.store.get(&key_here).unwrap().unwrap().to_vec();

    // B is enrolled with a second relay too, with that relay's own key and
    // tokens: they stay (#1176). Another instance's key and tokens in the
    // same keychain must stay; another account's pin on this relay goes
    // with this relay's data (#1227 P2-B).
    let second =
        crate::relay::encoding::RelayOrigin::parse("https://second-relay.example.com").unwrap();
    let other_instance = "relay-device-identity:another-data-dir";
    let tokens_here = token_account(&b.identity_account, &origin);
    let tokens_second = token_account(&b.identity_account, &second);
    let key_second = origin_account(&b.identity_account, &second);
    let tokens_other = token_account(other_instance, &origin);
    // A real pin of another account: a third device signs in on its own.
    let other = root(&phoenix, "8888888888888888").await;
    let other_account = other.control.status().account.unwrap().account_id;
    let other_pin = Database::open(&other.db_path)
        .unwrap()
        .relay_pin_load(origin.as_str(), &other_account)
        .unwrap()
        .unwrap();
    other.control.shutdown().await;
    {
        let db = Database::open(&b.db_path).unwrap();
        let own_account = before.account.as_ref().unwrap().account_id.clone();
        let own = db
            .relay_pin_load(origin.as_str(), &own_account)
            .unwrap()
            .unwrap();
        db.relay_pin_insert(&crate::db::RelayPinRow {
            relay_origin: second.as_str().into(),
            ..own.clone()
        })
        .unwrap();
        db.relay_pin_insert(&crate::db::RelayPinRow {
            is_own: false,
            ..other_pin
        })
        .unwrap();
        // What teams decided about that account, and a quarantined team.
        db.relay_trust_set_refused(origin.as_str(), &other_account, Some("refused"))
            .unwrap();
        db.relay_quarantine_add(origin.as_str(), "0190f5a6-0000-7000-8000-000000000001")
            .unwrap();
        db.relay_unconfirmed_leave_add(origin.as_str(), "0190f5a6-0000-7000-8000-000000000001")
            .unwrap();
    }
    assert!(
        b.store.get(&tokens_here).unwrap().is_some(),
        "B holds tokens"
    );
    b.store.set(&tokens_second, b"second-relay-tokens").unwrap();
    b.store.set(&key_second, b"second-relay-key").unwrap();
    b.store.set(other_instance, b"another-key").unwrap();
    b.store.set(&tokens_other, b"another-tokens").unwrap();

    a.control
        .revoke_device(&b64(&b_id), RevokeReason::Retired)
        .await
        .unwrap();
    wait_for(&b.control, "B offline", |s| {
        s.connection != ConnectionView::Connected
    })
    .await;

    let err = b.control.sign_out().await.unwrap_err();
    assert!(
        [code::NOT_CONNECTED, code::CLOSED, "device_revoked"].contains(&err.code.as_str()),
        "{err:?}"
    );
    let s = b.control.status();
    assert_eq!(
        s.phase,
        RelayPhase::Enrolled,
        "a failed sign-out forgets nothing"
    );
    assert!(s.account.is_some());
    assert!(s.local_account);

    // The removal stays available with the relay off (no client at all).
    b.control.set_enabled(false).await.unwrap();
    let s = b.control.status();
    assert_eq!(s.phase, RelayPhase::Off);
    assert!(s.local_account, "own data is still here");

    b.control.remove_here().await.unwrap();
    let s = b.control.status();
    assert!(s.account.is_none());
    assert_ne!(s.phase, RelayPhase::Enrolled);
    assert!(!s.enabled);
    assert!(
        b.store.get(&key_here).unwrap().is_none(),
        "the old key is deleted"
    );
    let db = Database::open(&b.db_path).unwrap();
    assert_eq!(db.get_app_setting(SETTING_URL).unwrap(), None);
    assert_eq!(db.get_app_setting(SETTING_ENABLED).unwrap(), None);
    assert_eq!(
        db.relay_own_pins()
            .unwrap()
            .into_iter()
            .map(|(o, _)| o)
            .collect::<Vec<_>>(),
        vec![second.as_str().to_string()],
        "this relay's own pin is gone; the second relay's stays"
    );
    // Other accounts' pins go too (#1227 P2-B): one left behind would be
    // read as a teammate's when this device later enrols into that account.
    assert!(
        db.relay_pin_accounts(origin.as_str()).unwrap().is_empty(),
        "another account's pin is gone"
    );
    assert_eq!(
        db.relay_trust_load(origin.as_str(), &other_account)
            .unwrap(),
        None,
        "and what teams decided about it"
    );
    assert!(
        db.relay_quarantine_list(origin.as_str())
            .unwrap()
            .is_empty(),
        "and quarantined teams"
    );
    assert!(
        db.relay_unconfirmed_leaves_list(origin.as_str())
            .unwrap()
            .is_empty(),
        "and unconfirmed leaves"
    );
    assert!(
        b.store.get(&tokens_here).unwrap().is_none(),
        "tokens deleted"
    );
    assert_eq!(
        b.store.get(&tokens_second).unwrap().unwrap().to_vec(),
        b"second-relay-tokens".to_vec(),
        "the second relay's tokens stay"
    );
    assert_eq!(
        b.store.get(&key_second).unwrap().unwrap().to_vec(),
        b"second-relay-key".to_vec(),
        "and its key"
    );
    assert_eq!(
        b.store.get(other_instance).unwrap().unwrap().to_vec(),
        b"another-key".to_vec(),
        "another instance's key stays"
    );
    assert!(
        b.store.get(&tokens_other).unwrap().is_some(),
        "and its tokens"
    );
    // No relay URL is saved now, so any relay's enrolment counts.
    assert!(
        s.local_account,
        "the second relay's enrolment is still here"
    );

    // Enabling the relay again starts a client with a new key.
    b.control
        .set_url(phoenix.relay.origin.as_str())
        .await
        .unwrap();
    b.control.set_enabled(true).await.unwrap();
    let s = wait_for(&b.control, "B restarted", |s| s.device_id.is_some()).await;
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert_ne!(s.device_id, before.device_id, "a new key");
    assert_ne!(b.store.get(&key_here).unwrap().unwrap().to_vec(), old_key);
    a.control.shutdown().await;
    b.control.shutdown().await;
}

/// The same device's data, launched again: a new control over the same
/// database and keychain, as at the next app start.
pub(super) fn relaunch(phoenix: &FakePhoenix, d: &Device, name: &str) -> Arc<RelayControl> {
    let relay = phoenix.relay.clone();
    let store = Arc::clone(&d.store);
    let account = d.identity_account.clone();
    let db_path = d.db_path.clone();
    let deps: DepsFactory = Arc::new(move || {
        store.open()?;
        Ok(RelayDeps {
            http: Arc::new(relay.clone()),
            store: Arc::clone(&store) as _,
            identity_account: account.clone(),
            db_path: db_path.clone(),
            app_version: "0.31.0-test".into(),
            channels: channels(),
            clock: None,
        })
    });
    RelayControl::new(
        d.db_path.clone(),
        name.into(),
        deps,
        Arc::new(Hooks::default()) as _,
    )
    .unwrap()
}

/// #1227 P2-B: a device that pinned account W as a teammate, was removed
/// here, and then enrols into W is enrolled after a restart: the stale
/// teammate pin neither survives the removal nor shadows the own pin.
#[tokio::test]
async fn enrolling_into_a_former_teammate_account_survives_a_restart() {
    let phoenix = FakePhoenix::start().await;
    let w = root(&phoenix, "9a9a9a9a9a9a9a9a").await;
    let w_account = w.control.status().account.unwrap().account_id;
    let origin = phoenix.relay.origin.clone();
    let w_pin = Database::open(&w.db_path)
        .unwrap()
        .relay_pin_load(origin.as_str(), &w_account)
        .unwrap()
        .unwrap();

    // D, on its own account, pinned W as a teammate.
    let d = root_with(&phoenix, "9b9b9b9b9b9b9b9b", "KQMX2399", "Dana").await;
    Database::open(&d.db_path)
        .unwrap()
        .relay_pin_insert(&crate::db::RelayPinRow {
            is_own: false,
            ..w_pin
        })
        .unwrap();
    d.control.set_enabled(false).await.unwrap();
    d.control.remove_here().await.unwrap();
    d.control.set_url(origin.as_str()).await.unwrap();
    d.control.set_enabled(true).await.unwrap();
    wait_for(&d.control, "D signed out", |s| {
        s.phase == RelayPhase::SignedOut && s.device_id.is_some()
    })
    .await;

    // D enrols into W.
    let ticket = w.control.create_ticket(false).await.unwrap();
    d.control.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(&w.control, "request", |s| !s.requests.is_empty()).await;
    let r = &s.requests[0];
    w.control
        .approve_request(
            &r.enrolment_id.to_string(),
            &b64(&r.device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap();
    wait_for(&d.control, "confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    d.control
        .confirm_account(Some(UserConfirmed::fingerprints_match()))
        .await
        .unwrap();
    wait_for(&d.control, "joined W", |s| s.ready).await;
    d.control.shutdown().await;

    let again = relaunch(&phoenix, &d, "Dana's Mac");
    again.start().await.unwrap();
    let s = wait_for(&again, "D enrolled after the restart", |s| {
        s.phase == RelayPhase::Enrolled && s.ready
    })
    .await;
    assert_eq!(s.account.unwrap().account_id, w_account);
    let own: Vec<_> = Database::open(&d.db_path)
        .unwrap()
        .relay_own_pins()
        .unwrap();
    assert_eq!(own.len(), 1, "{own:?}");
    again.shutdown().await;
    w.control.shutdown().await;
}

/// Revoking a device in the log, then the relay's push, makes the revoked
/// device forget its account; signing out revokes this device in the log.
/// The relay here does not cut B off, so B can still fetch the log that
/// confirms the push; `a_device_revoked_by_another_keeps_its_account` has
/// the relay that does.
#[tokio::test]
async fn revoke_device_and_sign_out() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().revokes_without_cut_off = true;
    let a = root(&phoenix, "2222222222222222").await;
    let b = join(&phoenix, &a, "3333333333333333", "Laptop").await;
    let c = join(&phoenix, &a, "4444444444444444", "Server").await;
    let b_id = device_bytes(&b.control.status());
    let c_id = device_bytes(&c.control.status());
    let account = uuid::Uuid::parse_str(&a.control.status().account.unwrap().account_id).unwrap();
    let active = |d: &[u8; 32]| {
        let log = phoenix.relay.lock().accounts[&account].1.clone();
        VerifiedLog::verify(account, &log)
            .unwrap()
            .state()
            .active_device(d)
            .is_some()
    };

    a.control
        .revoke_device(&b64(&b_id), RevokeReason::Retired)
        .await
        .unwrap();
    assert!(!active(&b_id), "B is revoked in the log");
    // The relay tells B; B's own check of the log confirms it.
    assert!(phoenix.push_to(
        &b_id,
        "device_revoked",
        serde_json::json!({"device_id": b64(&b_id)})
    ));
    let s = wait_for(&b.control, "B forgot its account", |s| {
        s.phase == RelayPhase::SignedOut
    })
    .await;
    assert!(s.account.is_none());
    assert_eq!(s.error.unwrap().code, "device_revoked");

    c.control.sign_out().await.unwrap();
    assert!(!active(&c_id), "signing out revokes C in the log");
    let s = c.control.status();
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert!(s.account.is_none());
    a.control.shutdown().await;
}

/// How the relay cuts B off in [`keeps_its_account`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cut {
    /// A revoked B; the relay acts on it as the real one does.
    Revoked,
    /// The same push, close and refused tokens, but nobody revoked B.
    Lie,
    /// A lie with the `4010` close and refused tokens only, no push.
    LieUnannounced,
}

/// Cut B off, then check it is offline with the reason while its pin and
/// its key are untouched.
async fn keeps_its_account(cut: Cut) {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "9191919191919191").await;
    let b = join(&phoenix, &a, "9292929292929292", "Laptop").await;
    let before = b.control.status();
    let client = b.control.client_for_test().unwrap();
    let key_item = origin_account(&b.identity_account, &phoenix.relay.origin);
    let key = b.store.get(&key_item).unwrap().unwrap().to_vec();
    let pins = || {
        Database::open(&b.db_path)
            .unwrap()
            .relay_own_pins()
            .unwrap()
            .len()
    };
    assert_eq!(pins(), 1);

    let b_id = device_bytes(&before);
    match cut {
        Cut::Revoked => a
            .control
            .revoke_device(&b64(&b_id), RevokeReason::Lost)
            .await
            .unwrap(),
        Cut::Lie => phoenix.relay.lock().cut_off(&b_id),
        Cut::LieUnannounced => phoenix.relay.lock().cut_off_unannounced(&b_id),
    }
    let s = wait_for(&b.control, "offline as revoked", |s| {
        s.connection == ConnectionView::Offline
            && (s.error.as_ref().is_some_and(|e| e.code == "device_revoked")
                || s.stop_reason == Some(crate::relay::control::StopView::DeviceRevoked))
    })
    .await;

    assert_eq!(s.phase, RelayPhase::Enrolled, "still enrolled here");
    assert_eq!(s.account, before.account);
    assert_eq!(s.device_id, before.device_id);
    assert!(!crate::relay::control::revoked_in_pin(&client));
    assert_eq!(pins(), 1, "the pin stays");
    assert_eq!(
        b.store.get(&key_item).unwrap().unwrap().to_vec(),
        key,
        "the key stays"
    );
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// A removes B, and the relay cuts B off before B can read the log that
/// shows it (§6.5). B goes offline with the reason and keeps its account.
#[tokio::test]
async fn a_device_revoked_by_another_keeps_its_account() {
    keeps_its_account(Cut::Revoked).await;
}

/// A `4010` close with everything the relay can say around it is still only
/// its word (§6.5, D99): it wipes no key, forgets no pin and marks nothing
/// revoked.
#[tokio::test]
async fn a_relay_that_lies_about_a_revocation_costs_only_the_connection() {
    keeps_its_account(Cut::Lie).await;
    keeps_its_account(Cut::LieUnannounced).await;
}

/// The relay's push for this device's own sign-out can overtake the
/// sign-out. It is not shown as a removal by someone else.
#[tokio::test]
async fn a_revoked_push_during_the_own_sign_out_is_no_error() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "9393939393939393").await;
    let b = join(&phoenix, &a, "9494949494949494", "Laptop").await;
    let b_id = device_bytes(&b.control.status());
    let client = b.control.client_for_test().unwrap();
    client.channels().await.unwrap().link().set_leaving();
    phoenix.relay.lock().cut_off(&b_id);
    // Handled once the client's socket is gone.
    tokio::time::timeout(Duration::from_secs(20), async {
        while client.channels().await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the push is handled");
    let s = b.control.status();
    assert!(s.error.is_none(), "{:?}", s.error);
    b.control.shutdown().await;
    a.control.shutdown().await;
}

#[test]
fn revoke_reasons_parse_and_unknown_ones_are_refused() {
    assert_eq!(
        parse_revoke_reason("retired").unwrap(),
        RevokeReason::Retired
    );
    assert_eq!(parse_revoke_reason("lost").unwrap(), RevokeReason::Lost);
    assert_eq!(
        parse_revoke_reason("compromised").unwrap(),
        RevokeReason::Compromised
    );
    for bad in ["", "Retired", "stolen"] {
        assert_eq!(
            parse_revoke_reason(bad).unwrap_err().code,
            code::INVALID_REQUEST,
            "{bad:?}"
        );
    }
}

/// The relay can't swap a request between the comparison and the click:
/// approval names the device shown, and a re-push of a known id for
/// another device withdraws it.
#[tokio::test]
async fn an_approval_is_bound_to_the_device_compared() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5555555555555555").await;

    let t1 = a.control.create_ticket(false).await.unwrap();
    let b = device(&phoenix, "6666666666666666", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&t1.ticket.qr_url).await.unwrap();
    let s = wait_for(&a.control, "B's request", |s| s.requests.len() == 1).await;
    let b_request = s.requests[0].clone();

    // A second device asks with a second ticket.
    let t2 = a.control.create_ticket(false).await.unwrap();
    let c = device(&phoenix, "7777777777777777", "Intruder");
    c.control.start().await.unwrap();
    c.control.redeem(&t2.ticket.qr_url).await.unwrap();
    let s = wait_for(&a.control, "C's request", |s| s.requests.len() == 2).await;
    let c_request = s
        .requests
        .iter()
        .find(|r| r.name == "Intruder")
        .unwrap()
        .clone();

    // Approving B's id with C's device (what a swapped screen would send)
    // is refused and approves nothing.
    let err = a
        .control
        .approve_request(
            &b_request.enrolment_id.to_string(),
            &b64(&c_request.device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::REQUEST_CHANGED);
    assert_eq!(a.control.status().requests.len(), 2);

    a.control.clear_error();
    // The relay re-pushes B's id carrying C's genuine request.
    let mut forged = phoenix
        .relay
        .lock()
        .enrol_pushes
        .iter()
        .find(|p| p["ticket_id"] == serde_json::json!(t2.ticket.ticket_id.to_string()))
        .unwrap()
        .clone();
    forged["enrolment_id"] = serde_json::json!(b_request.enrolment_id.to_string());
    let a_id = device_bytes(&a.control.status());
    assert!(phoenix.push_to(&a_id, "enrol_request", forged));
    let s = wait_for(&a.control, "B's request withdrawn", |s| {
        s.error
            .as_ref()
            .is_some_and(|e| e.code == code::REQUEST_CHANGED)
    })
    .await;
    assert!(
        s.requests
            .iter()
            .all(|r| r.enrolment_id != b_request.enrolment_id),
        "the changed request can't be approved"
    );
    a.control.shutdown().await;
}

/// A ticket carries an absolute expiry and is forgotten when it passes:
/// hidden, and its secret dropped so a late request is refused.
#[tokio::test]
async fn an_expired_ticket_is_forgotten() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "8888888888888888").await;
    phoenix.relay.lock().ticket_expires_in = Some(1);
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let t = a.control.create_ticket(false).await.unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    // Stamped between `before` and `after`, however long the round trip took.
    assert!(
        (before + 1000..=after + 1000).contains(&t.expires_at_ms),
        "{} not in {}..={}",
        t.expires_at_ms,
        before + 1000,
        after + 1000
    );
    assert_eq!(
        a.control.status().ticket.map(|v| v.expires_at_ms),
        Some(t.expires_at_ms)
    );
    wait_for(&a.control, "ticket gone", |s| s.ticket.is_none()).await;

    let b = device(&phoenix, "9999999999999999", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&t.ticket.code).await.unwrap();
    let s = wait_for(&a.control, "late request refused", |s| s.error.is_some()).await;
    assert!(s.requests.is_empty(), "{:?}", s.error);
    a.control.shutdown().await;
}

/// Connecting to this device, or to one not in the account, is refused
/// before anything is sent.
#[tokio::test]
async fn connect_refuses_self_and_strangers() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "aaaabbbbccccdddd").await;
    let me = a.control.status().device_id.unwrap();
    let err = a.control.connect_to(&me).await.err().unwrap();
    assert_eq!(err.code, code::UNKNOWN_DEVICE);
    let err = a.control.connect_to(&b64(&[9; 32])).await.err().unwrap();
    assert_eq!(err.code, code::UNKNOWN_DEVICE);
    a.control.shutdown().await;
}

/// Turning the relay off stops the host; on again goes live again. A new
/// URL tears the client down and starts one for the new relay.
#[tokio::test]
async fn settings_stop_and_restart_the_client() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "eeeeffff00001111").await;
    assert_eq!(*a.hooks.started.lock().unwrap(), 1);

    a.control.set_enabled(false).await.unwrap();
    let s = a.control.status();
    assert_eq!(s.phase, RelayPhase::Off);
    assert_eq!(s.connection, ConnectionView::Offline);
    assert_eq!(*a.hooks.stopped.lock().unwrap(), 1);
    a.control.set_enabled(true).await.unwrap();
    wait_for(&a.control, "live again", |s| s.ready).await;
    assert_eq!(*a.hooks.started.lock().unwrap(), 2);

    // Direct connections restart the live host so its listener follows
    // the setting now; saving the same value does nothing.
    a.control.set_direct_connections(false).await.unwrap();
    assert_eq!(*a.hooks.stopped.lock().unwrap(), 2, "the host stopped");
    wait_for(&a.control, "live after the toggle", |s| s.ready).await;
    assert_eq!(*a.hooks.started.lock().unwrap(), 3, "and started again");
    assert!(!a.control.status().direct_connections);
    a.control.set_direct_connections(false).await.unwrap();
    assert_eq!(*a.hooks.stopped.lock().unwrap(), 2);

    let origin = phoenix.relay.origin.as_str().to_string();
    let _ = a.control.set_url("https://other-relay.example.com").await;
    assert_eq!(
        *a.hooks.stopped.lock().unwrap(),
        3,
        "the old client stopped"
    );
    let s = a.control.status();
    assert_eq!(s.url, "https://other-relay.example.com");
    assert_ne!(s.phase, RelayPhase::Enrolled);
    a.control.set_url(&origin).await.unwrap();
    wait_for(&a.control, "back on the first relay", |s| {
        s.phase == RelayPhase::Enrolled && s.ready
    })
    .await;
    assert_eq!(*a.hooks.started.lock().unwrap(), 4);
    a.control.shutdown().await;
}

/// #1169: a relay that keeps refusing the socket shows as its own
/// connection state. The device keeps its account and tokens, and turning the relay
/// off and on, as the message says, connects again.
#[tokio::test]
async fn a_socket_refused_over_and_over_says_so_and_can_be_retried() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "a1a1a1a100001169").await;
    let before = a.control.status().account.unwrap();
    let tokens = token_account(&a.identity_account, &phoenix.relay.origin);
    assert!(a.store.get(&tokens).unwrap().is_some());

    phoenix.relay.lock().refuse_sockets = Some(("signature_invalid", u32::MAX));
    phoenix.drop_all();
    let s = wait_for(&a.control, "the refusal", |s| {
        s.connection == ConnectionView::Refused
    })
    .await;
    assert_eq!(s.stop_reason, None, "nothing stopped");
    assert!(!s.ready);
    assert_eq!(s.phase, RelayPhase::Enrolled);
    assert_eq!(s.account, Some(before.clone()));
    assert!(a.store.get(&tokens).unwrap().is_some(), "tokens kept");

    phoenix.relay.lock().refuse_sockets = None;
    a.control.set_enabled(false).await.unwrap();
    assert_eq!(a.control.status().connection, ConnectionView::Offline);
    a.control.set_enabled(true).await.unwrap();
    let s = wait_for(&a.control, "connected again", |s| s.ready).await;
    assert_eq!(s.stop_reason, None);
    assert_eq!(s.account, Some(before));
    a.control.shutdown().await;
}

/// The OIDC poll waits the relay's interval, adds 5 s on `slow_down`, and
/// ends the flow on `denied`.
#[tokio::test(start_paused = true)]
async fn oidc_poll_slows_down_and_ends_on_denial() {
    let phoenix = FakePhoenix::start().await;
    phoenix
        .relay
        .lock()
        .oidc_script
        .extend(["slow_down", "pending", "denied"]);
    let a = device(&phoenix, "0000111122223333", "Studio Mac");
    a.control.start().await.unwrap();
    let started = tokio::time::Instant::now();
    let view = a.control.start_oidc().await.unwrap();
    assert_eq!(view.user_code, "482-913");
    assert_eq!(a.control.status().phase, RelayPhase::SigningIn);
    // Polls at 5, 15 and 25 s: longer than `wait_for` allows.
    let s = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let s = a.control.status();
            if s.error.is_some() {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .expect("the sign-in ends");
    assert_eq!(s.error.unwrap().code, code::LOGIN_DENIED);
    assert_eq!(s.phase, RelayPhase::SignedOut);
    let polls = phoenix.relay.lock().oidc_polls.clone();
    assert_eq!(polls.len(), 3);
    let secs = |a: tokio::time::Instant, b: tokio::time::Instant| (b - a).as_secs();
    assert_eq!(secs(started, polls[0]), 5, "the relay's interval");
    assert_eq!(secs(polls[0], polls[1]), 10, "slow_down adds 5 s");
    assert_eq!(secs(polls[1], polls[2]), 10, "and keeps it");
}

/// A root device of its own account, signed in with `code`.
pub(super) async fn root_with(
    phoenix: &FakePhoenix,
    instance: &str,
    code: &str,
    name: &str,
) -> Device {
    phoenix.relay.lock().invites.insert(code.into());
    let d = device(phoenix, instance, &format!("{name}'s Mac"));
    d.control.start().await.unwrap();
    d.control.sign_in_with_invite(code, name).await.unwrap();
    wait_for(&d.control, "ready", |s| s.ready).await;
    d
}

/// Teams through the control (#1125): the status carries the teams
/// snapshot, the invite link is returned once and never appears in a
/// status or error, and bad input is refused before reaching the relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teams_through_the_control_keep_the_link_secret_out_of_status() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().discovery["features"]["teams"] = serde_json::json!(true);
    let a = root_with(&phoenix, "c1c1c1c1c1c1c1c1", "KQMX2345", "Sean").await;
    let b = root_with(&phoenix, "c2c2c2c2c2c2c2c2", "KQMX2346", "Kim").await;

    let team = a.control.team_create("Platform").await.unwrap();
    wait_for(&a.control, "the team", |s| s.teams.teams.len() == 1).await;
    a.control.team_share_device(&team, true).await.unwrap();

    let err = a
        .control
        .team_invite_link(&team, Some("superuser"))
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_REQUEST);
    let err = a
        .control
        .team_invite_link("not-a-team", None)
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_REQUEST);

    let invite = a
        .control
        .team_invite_link(&team, Some("viewer"))
        .await
        .unwrap();
    let url = invite.url.clone().unwrap();
    let k = url
        .split("&k=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();

    let joined = b.control.team_redeem_link(&url).await.unwrap();
    assert!(joined.inviter_verified);
    assert_eq!(joined.team_id.to_string(), team);
    let s = wait_for(&b.control, "Sean's device", |s| {
        s.teams.teams.iter().any(|t| !t.devices.is_empty())
    })
    .await;
    assert_eq!(s.teams.teams[0].devices[0].name, "Sean's Mac");

    // Sean has pinned Kim on first use and compares the fingerprint
    // through the control.
    let s = wait_for(&a.control, "Kim pinned", |s| {
        s.teams
            .contacts
            .first()
            .is_some_and(|c| c.status == crate::relay::teams::ContactStatus::Pinned)
    })
    .await;
    let kim = &s.teams.contacts[0];
    let fp = kim.fingerprint.clone().unwrap();
    let account = kim.account_id.to_string();
    assert!(
        a.control
            .contact_compare_fingerprint(&account, &fp)
            .unwrap()
    );
    assert!(
        !a.control
            .contact_compare_fingerprint(&account, "00000 00000 00000 00000 00000 00000")
            .unwrap()
    );

    // A second redeem of the spent link is refused; its error and every
    // status leave the secret out.
    let err = b.control.team_redeem_link(&url).await.unwrap_err();
    assert!(!err.message.contains(&k));
    for d in [&a, &b] {
        let json = serde_json::to_string(&d.control.status()).unwrap();
        assert!(!json.contains(&k), "status holds the invite secret");
        let last = d.hooks.last.lock().unwrap().clone().unwrap();
        assert!(!serde_json::to_string(&last).unwrap().contains(&k));
    }
    a.control.shutdown().await;
    b.control.shutdown().await;
    assert!(
        a.control.status().teams.teams.is_empty(),
        "cleared on shutdown"
    );
}
