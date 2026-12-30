//! Sign out against a real relay (#1421). The relay revokes a revoked
//! device's tokens and closes its sockets as part of the append, which the
//! in-process fakes did not do, so this runs the desktop's own
//! [`RelayControl`] against the relay from `relay/`.

use claudette::relay::channels::{ConnectionState, StopReason};
use claudette::relay::control::{RelayControl, RelayControlHooks, RelayPhase, RelayStatus};
use claudette::relay::http::{HttpBackend, HttpRequest, Method, Secret};
use claudette::relay::tokens::token_account;

use super::*;

pub(super) struct NoHost;

#[async_trait::async_trait]
impl RelayControlHooks for NoHost {
    async fn start_host(&self, _client: Arc<RelayClient>) -> Result<(), String> {
        Ok(())
    }
    async fn stop_host(&self) {}
    fn status_changed(&self, _status: &RelayStatus) {}
}

pub(super) async fn wait_status(
    control: &RelayControl,
    what: &str,
    pred: impl Fn(&RelayStatus) -> bool,
) -> RelayStatus {
    let deadline = Instant::now() + WAIT;
    loop {
        let status = control.status();
        if pred(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: phase {:?}, connection {:?}, error {:?}",
            status.phase,
            status.connection,
            status.error
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The access token in the device's keychain. Never printed.
fn stored_access_token(device: &Device, origin: &RelayOrigin) -> Secret {
    let item = token_account(&format!("e2e-{}", device.name), origin);
    let stored = device.store.get(&item).unwrap().expect("stored tokens");
    let stored: Value = serde_json::from_slice(&stored).unwrap();
    Secret::new(stored["access_token"].as_str().expect("access token"))
}

/// The status of `GET /api/v1/account` with `token`.
async fn account_status(env: &Env, token: &Secret) -> u16 {
    ReqwestBackend::new()
        .unwrap()
        .send(HttpRequest {
            method: Method::Get,
            url: format!("{}/api/v1/account", env.origin.as_str()),
            bearer: Some(token.clone()),
            body: None,
            binary: None,
            limits: Default::default(),
        })
        .await
        .expect("account request")
        .status
}

/// The relay closes the socket of a device that revokes itself, after the
/// reply (§6.5). This client is never shut down here, unlike one that signs
/// out through [`RelayControl`], so only the relay can end its connection;
/// it then refuses to open another.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn the_relay_closes_the_socket_of_a_device_that_revokes_itself() {
    let env = env();
    let first_device = Device::new("close-first", &env.origin);
    let first = sign_in_root(&env, &first_device, "E2E Socket Close").await;
    let second_device = Device::new("close-second", &env.origin);
    let second = second_device.client().await;
    enrol(&first, &second, DeviceKind::Desktop, "Second", false).await;
    second.connect().await.expect("connect");
    second
        .wait_ready(WAIT)
        .await
        .expect("the second device joins");
    let mut state = second.connection_state().await.expect("a socket");
    assert_eq!(*state.borrow_and_update(), ConnectionState::Connected);

    second
        .revoke_device(device_id_bytes(&second.device_id()), RevokeReason::Retired)
        .await
        .expect("the reply comes before the close");

    wait_watch(&mut state, "the relay closed the socket", |s| {
        *s == ConnectionState::Stopped(StopReason::DeviceRevoked)
    })
    .await;
    second.shutdown().await;
    first.shutdown().await;
}

/// A second device signs out. The relay closes its socket on the revoke;
/// the device still leaves the account and replaces its key, and the
/// first device keeps working.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn sign_out_wipes_the_device_when_the_relay_closes_its_socket() {
    let env = env();
    let first_device = Device::new("signout-first", &env.origin);
    let first = sign_in_root(&env, &first_device, "E2E Sign Out").await;
    let second_device = Arc::new(Device::new("signout-second", &env.origin));
    let enrolling = second_device.client().await;
    enrol(&first, &enrolling, DeviceKind::Desktop, "Second", false).await;
    let old_id = enrolling.device_id();
    let account = first.own_account().expect("enrolled");
    enrolling.shutdown().await;

    // The second device as the desktop app runs it.
    let deps_device = Arc::clone(&second_device);
    let control = RelayControl::new(
        second_device.db_path(),
        "Second".into(),
        Arc::new(move || Ok(deps_device.deps())),
        Arc::new(NoHost),
    )
    .expect("control");
    control.start_if_enrolled().await.expect("start");
    wait_status(&control, "the second device ready", |s| {
        s.phase == RelayPhase::Enrolled && s.ready
    })
    .await;

    let old_access = stored_access_token(&second_device, &env.origin);
    assert_eq!(account_status(&env, &old_access).await, 200);

    control.sign_out().await.expect("sign out");

    // Wiped locally: no account, no own pin, a new device key.
    let status = wait_status(&control, "the second device signed out", |s| {
        s.phase == RelayPhase::SignedOut
    })
    .await;
    assert!(status.account.is_none());
    assert!(status.error.is_none(), "{:?}", status.error);
    assert!(status.stop_reason.is_none(), "{:?}", status.stop_reason);
    assert!(!status.local_account);
    let new_id = status.device_id.expect("a new key");
    assert_ne!(new_id, old_id, "the revoked key is replaced");
    let own_pins = Database::open(&second_device.db_path())
        .unwrap()
        .relay_own_pins()
        .unwrap();
    assert!(own_pins.is_empty(), "{own_pins:?}");
    // The state holds: a late `device_revoked` push changes nothing.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = control.status();
    assert_eq!(later.phase, RelayPhase::SignedOut);
    assert!(later.error.is_none(), "{:?}", later.error);

    // The relay refuses the tokens the device held before.
    assert_eq!(account_status(&env, &old_access).await, 401);

    // The first device sees the revocation in its verified log and still
    // works: it reads the log and can enrol another device.
    let pin = first.refresh_own_log().await.expect("first still reads");
    assert_eq!(pin.account_id(), account);
    assert!(
        pin.log()
            .state()
            .active_device(&device_id_bytes(&old_id))
            .is_none(),
        "the second device is revoked in the log"
    );
    assert!(
        pin.log()
            .state()
            .active_device(&device_id_bytes(&first.device_id()))
            .is_some()
    );
    first
        .create_enrol_ticket(false)
        .await
        .expect("the first device still works");

    control.shutdown().await;
    first.shutdown().await;
}
