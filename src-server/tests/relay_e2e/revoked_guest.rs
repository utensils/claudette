//! What a guest learns when it is revoked during a session, against a real
//! relay (#1148). The relay closes the revoked device's control socket and
//! its pipes with `4010` before the host has read the new log, so the
//! host's encrypted `session_ended` finds no pipe to travel on. The guest
//! names the reason itself, from its own control socket.

use claudette::relay::channels::SocketLink;
use claudette::relay::control::{RelayControl, RelayPhase};
use claudette::relay::session::{SESSION_ENDED_EVENT, Signaling};

use super::sign_out::{NoHost, wait_status};
use super::*;

/// A laptop is revoked while its session runs. Its session ends as
/// `device_revoked`, by event and by `ended_reason`, though the relay cut
/// the pipe first; and the relay's word changes nothing durable: the pin
/// and the key stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_revoked_guest_learns_why_its_session_ended() {
    let env = env();
    let account = Account::new(&env, "E2E Revoked Guest").await;
    let laptop_device = Device::new("revoked-laptop", &env.origin);
    let laptop = laptop_device.client().await;
    enrol(
        &account.desktop,
        &laptop,
        DeviceKind::Desktop,
        "Laptop",
        false,
    )
    .await;
    laptop.connect().await.unwrap();
    laptop.wait_ready(WAIT).await.expect("laptop joins");
    let session = connect(
        &laptop,
        account.host_id(),
        None,
        "laptop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect("laptop session");
    let mut events = session.event_stream();
    let mut relay_events = laptop.events();
    let pin = laptop.own_pin().unwrap().unwrap().head();
    let key = laptop.device_id();

    account
        .desktop
        .revoke_device(device_id_bytes(&laptop.device_id()), RevokeReason::Lost)
        .await
        .expect("revoke laptop");
    let mut closed = session.closed();
    wait_watch(&mut closed, "the laptop's session closed", |c| *c).await;
    let mut seen = Vec::new();
    while let Ok(e) = events.try_recv() {
        seen.push((e.event, e.payload));
    }
    println!(
        "[relay-e2e] revoked guest: ended_reason {:?}, session events {seen:?}",
        session.ended_reason()
    );
    next_relay_event(&mut relay_events, "device_revoked", |e| match e {
        RelayEvent::DeviceRevoked { device_id } => (device_id == laptop.device_id()).then_some(()),
        _ => None,
    })
    .await;

    assert_eq!(session.ended_reason().as_deref(), Some("device_revoked"));
    assert_eq!(
        seen.iter()
            .filter(|(name, _)| name == SESSION_ENDED_EVENT)
            .map(|(_, payload)| payload.clone())
            .collect::<Vec<_>>(),
        vec![json!({"reason": "device_revoked"})]
    );
    let after = laptop.own_pin().unwrap().expect("the pin stays");
    assert_eq!(after.head(), pin);
    let me = device_id_bytes(&key);
    assert!(after.log().state().active_device(&me).is_some());
    let again = laptop_device.client().await;
    assert_eq!(again.device_id(), key, "the stored key stays");

    laptop.shutdown().await;
    account.stop().await;
}

/// Enrol a laptop on `account` and open a session to its host.
async fn laptop_session(env: &Env, account: &Account) -> (Device, RelayClient, RelayTransport) {
    let device = Device::new("other-laptop", &env.origin);
    let laptop = device.client().await;
    enrol(
        &account.desktop,
        &laptop,
        DeviceKind::Desktop,
        "Laptop",
        false,
    )
    .await;
    laptop.connect().await.unwrap();
    laptop.wait_ready(WAIT).await.expect("laptop joins");
    let session = connect(
        &laptop,
        account.host_id(),
        None,
        "laptop",
        APP_VERSION,
        timings(),
    )
    .await
    .expect("laptop session");
    (device, laptop, session)
}

/// The host is the revoked device. The relay closes the same pipe with the
/// same code, and the guest does not take that for its own removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_guest_of_a_revoked_host_is_not_told_it_was_revoked() {
    let env = env();
    let account = Account::new(&env, "E2E Revoked Host").await;
    let (_device, laptop, session) = laptop_session(&env, &account).await;
    account
        .desktop
        .revoke_device(account.host_id(), RevokeReason::Lost)
        .await
        .expect("revoke the host");
    let mut closed = session.closed();
    wait_watch(&mut closed, "the laptop's session closed", |c| *c).await;
    assert_eq!(session.ended_reason(), None);
    laptop.shutdown().await;
    account.stop().await;
}

/// Revoking every token of the account (5.1) closes the laptop's control
/// socket with `4010` too, but not its pipe: the session goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn revoked_tokens_leave_a_session_running() {
    let env = env();
    let account = Account::new(&env, "E2E Revoked Tokens").await;
    let (_device, laptop, session) = laptop_session(&env, &account).await;
    let mut link = laptop.control_link().await.unwrap().socket;
    link.mark_unchanged();
    account.desktop.revoke_all_tokens().await.expect("revoke");
    // Seen as it happens: a reopened socket replaces the code.
    let code = tokio::time::timeout(WAIT, async {
        loop {
            link.changed().await.unwrap();
            if let SocketLink::Down(code) = *link.borrow_and_update() {
                return code;
            }
        }
    })
    .await
    .expect("the laptop's socket closed");
    assert_eq!(code, Some(4010));
    rpc(&session, "load_initial_data", json!({})).await;
    assert!(session.is_connected());
    assert_eq!(session.ended_reason(), None);
    session.close().await.unwrap();
    laptop.shutdown().await;
    account.stop().await;
}

/// A second desktop run as the app runs it, with a session to the host.
async fn app_session(
    env: &Env,
    account: &Account,
    name: &'static str,
) -> (
    Arc<RelayControl>,
    RelayTransport,
    broadcast::Receiver<claudette::transport::ServerEvent>,
) {
    let device = Arc::new(Device::new(name, &env.origin));
    let enrolling = device.client().await;
    enrol(
        &account.desktop,
        &enrolling,
        DeviceKind::Desktop,
        "App",
        false,
    )
    .await;
    enrolling.shutdown().await;
    let db_path = device.db_path();
    let control = RelayControl::new(
        db_path,
        "App".into(),
        Arc::new(move || Ok(device.deps())),
        Arc::new(NoHost),
    )
    .expect("control");
    control.start_if_enrolled().await.expect("start");
    wait_status(&control, "the app ready", |s| {
        s.phase == RelayPhase::Enrolled && s.ready
    })
    .await;
    let host = account.relay_host.client().device_id();
    let (session, _) = control.connect_to(&host).await.expect("app session");
    let events = session.event_stream();
    (control, session, events)
}

/// The reasons in the `relay-session-ended` events, once `session` closed.
async fn told(
    session: &RelayTransport,
    events: &mut broadcast::Receiver<claudette::transport::ServerEvent>,
) -> Vec<Value> {
    let mut closed = session.closed();
    wait_watch(&mut closed, "the app's session closed", |c| *c).await;
    let mut told = Vec::new();
    while let Ok(e) = events.try_recv() {
        if e.event == SESSION_ENDED_EVENT {
            told.push(e.payload["reason"].clone());
        }
    }
    told
}

/// The app goes offline on the push while its session ends. The session
/// still says why, and the app stays enrolled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_revoked_apps_session_says_why() {
    let env = env();
    let account = Account::new(&env, "E2E Revoked App").await;
    let (control, session, mut events) = app_session(&env, &account, "revoked-app").await;
    let me = control.status().device_id.expect("a key");
    account
        .desktop
        .revoke_device(device_id_bytes(&me), RevokeReason::Lost)
        .await
        .expect("revoke the app");
    assert_eq!(
        told(&session, &mut events).await,
        vec![json!("device_revoked")]
    );
    let status = wait_status(&control, "the app told", |s| {
        s.error.as_ref().is_some_and(|e| e.code == "device_revoked")
    })
    .await;
    assert_eq!(status.phase, RelayPhase::Enrolled);
    control.shutdown().await;
    account.stop().await;
}

/// The user signs the app out with a session open. The relay cuts it off
/// like any revoked device; the session does not call that a removal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn signing_out_is_not_reported_as_a_removal() {
    let env = env();
    let account = Account::new(&env, "E2E Leaving App").await;
    let (control, session, mut events) = app_session(&env, &account, "leaving-app").await;
    control.sign_out().await.expect("sign out");
    assert_eq!(told(&session, &mut events).await, Vec::<Value>::new());
    assert_eq!(session.ended_reason(), None);
    assert!(control.status().error.is_none());
    control.shutdown().await;
    account.stop().await;
}
