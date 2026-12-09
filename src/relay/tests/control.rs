//! [`RelayControl`] against the fake relay: nothing runs for a disabled
//! or unenrolled relay at launch, invite sign-in, code enrolment with the
//! account fingerprint comparison, approval and refusal.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::fake::FakePhoenix;
use crate::db::Database;
use crate::device_identity::MemoryStore;
use crate::relay::RelayClient;
use crate::relay::channels::ChannelsConfig;
use crate::relay::client::{RelayDeps, SETTING_ENABLED, SETTING_URL};
use crate::relay::control::{
    ConnectionView, DepsFactory, RelayControl, RelayControlHooks, RelayPhase, RelayStatus,
    SETTING_DIRECT_CONNECTIONS, code,
};
use crate::relay::enrol::UserConfirmed;

#[derive(Default)]
struct Hooks {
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

fn channels() -> ChannelsConfig {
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

struct Device {
    _dir: tempfile::TempDir,
    control: Arc<RelayControl>,
    hooks: Arc<Hooks>,
}

fn device(phoenix: &FakePhoenix, instance: &str, name: &str) -> Device {
    let dir = tempfile::tempdir().unwrap();
    let path = db_with(dir.path(), Some("true"), phoenix.relay.origin.as_str());
    let relay = phoenix.relay.clone();
    let store = Arc::new(MemoryStore::new());
    let db_path = path.clone();
    let account = format!("relay-device-identity:{instance}");
    let deps: DepsFactory = Arc::new(move || {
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
    let hooks = Arc::new(Hooks::default());
    let control = RelayControl::new(path, name.into(), deps, Arc::clone(&hooks) as _).unwrap();
    Device {
        _dir: dir,
        control,
        hooks,
    }
}

async fn wait_for(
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
    control.set_direct_connections(false).unwrap();
    let db = Database::open(&path).unwrap();
    assert_eq!(
        db.get_app_setting(SETTING_URL).unwrap().as_deref(),
        Some("https://relay.example.com")
    );
    assert_eq!(
        db.get_app_setting(SETTING_DIRECT_CONNECTIONS)
            .unwrap()
            .as_deref(),
        Some("false")
    );
    assert_eq!(control.status().phase, RelayPhase::Off);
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
    b.control.redeem(&ticket.code).await.unwrap();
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
    b.control.redeem(&ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    a.control
        .approve_request(
            &s.requests[0].enrolment_id.to_string(),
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
    b.control.redeem(&ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    a.control
        .deny_request(&s.requests[0].enrolment_id.to_string())
        .await
        .unwrap();
    assert!(a.control.status().requests.is_empty());
    let s = wait_for(&b.control, "denied", |s| s.error.is_some()).await;
    assert_eq!(s.error.unwrap().code, code::ENROLMENT_DENIED);
    assert_eq!(s.phase, RelayPhase::SignedOut);
    a.control.shutdown().await;
}
