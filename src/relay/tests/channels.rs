//! The Phoenix Channels client against [`FakePhoenix`], which speaks v2
//! frames and authenticates sockets per §7.2.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::{Message, protocol::CloseFrame};
use uuid::Uuid;

use super::fake::FakePhoenix;
use super::vectors::vector_log;
use super::{account, device_b};
use crate::device_identity::DeviceIdentity;
use crate::relay::channels::{
    AuthFailure, ChannelEvent, ChannelsClient, ChannelsConfig, ConnectionState, SocketAuth,
    SocketLink, SocketTarget, StopReason,
};
use crate::relay::encoding::{b64, b64_decode_fixed};
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::http::{HttpBackend, HttpRequest, Method, Secret};
use crate::relay::layouts::socket_auth;
use crate::relay::refusals::MAX_SAME_REFUSALS;

/// The real interval: the tests that wait for it pause the clock.
const REFUSED_RETRY: Duration = Duration::from_secs(15 * 60);

pub(crate) fn fast_config() -> ChannelsConfig {
    ChannelsConfig {
        heartbeat: Duration::from_millis(300),
        reply_timeout: Duration::from_millis(800),
        connect_timeout: Duration::from_secs(2),
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        refused_retry: REFUSED_RETRY,
        max_frame_bytes: 1_048_576,
    }
}

struct TestAuth {
    phoenix_url: String,
    relay: super::fake::FakeRelay,
    id: DeviceIdentity,
    account: Uuid,
    token: Secret,
    prepared: AtomicU32,
    /// Fail one attempt without a refusal, once the relay refused this
    /// many.
    blip: Mutex<Option<(usize, Blip)>>,
}

/// An attempt that fails before the relay can refuse it.
#[derive(Clone, Copy)]
enum Blip {
    /// No nonce (the relay's HTTPS API did not answer).
    Prepare,
    /// The socket's address does not answer.
    Connect,
}

#[async_trait::async_trait]
impl SocketAuth for TestAuth {
    async fn prepare(&self, _attempt: u32) -> Result<SocketTarget, AuthFailure> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        let refused = self.relay.lock().socket_rejections.len();
        let blip = self.blip.lock().unwrap().take_if(|(at, _)| *at == refused);
        let phoenix_url = match blip {
            Some((_, Blip::Prepare)) => return Err(AuthFailure::Retry("no nonce".into())),
            // Port 1: nothing listens there.
            Some((_, Blip::Connect)) => "ws://127.0.0.1:1/socket",
            None => &self.phoenix_url,
        };
        let resp = self
            .relay
            .send(HttpRequest {
                method: Method::Post,
                url: self.relay.origin.http_url("/api/v1/socket/nonce"),
                bearer: Some(self.token.clone()),
                body: None,
                binary: None,
                limits: Default::default(),
            })
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&resp.body).unwrap();
        let nonce = b64_decode_fixed::<32>("n", v["nonce"].as_str().unwrap()).unwrap();
        let me = self.id.public_identity();
        let sig = self.id.sign(&socket_auth(
            &self.relay.origin,
            &nonce,
            &self.account,
            &me.ed25519_public,
        ));
        Ok(SocketTarget {
            url: format!(
                "{}?vsn=2.0.0&device_id={}&nonce={}&sig={}",
                phoenix_url,
                me.device_id(),
                b64(&nonce),
                b64(&sig)
            ),
            token: self.token.clone(),
        })
    }

    async fn rejected(&self, _status: u16, code: Option<ErrorCode>, _t: &Secret) -> AuthFailure {
        match code {
            Some(ErrorCode::DeviceRevoked) => AuthFailure::Fatal(RelayError::DeviceRevoked),
            other => AuthFailure::Retry(format!("{other:?}")),
        }
    }
}

struct Rig {
    phoenix: FakePhoenix,
    auth: Arc<TestAuth>,
    client: ChannelsClient,
    events: broadcast::Receiver<ChannelEvent>,
    topic: String,
}

async fn rig() -> Rig {
    rig_with(fast_config()).await
}

async fn rig_with(config: ChannelsConfig) -> Rig {
    let phoenix = FakePhoenix::start().await;
    let b = device_b();
    let token = {
        let mut st = phoenix.relay.lock();
        st.accounts.insert(account(), ("Sean".into(), vector_log()));
        let v = st.issue(account(), Some(b.public_identity().ed25519_public), None);
        Secret::new(v["access_token"].as_str().unwrap())
    };
    let topic = format!("device:{}", b.public_identity().device_id());
    let auth = Arc::new(TestAuth {
        phoenix_url: phoenix.ws_url(),
        relay: phoenix.relay.clone(),
        id: b,
        account: account(),
        token,
        prepared: AtomicU32::new(0),
        blip: Mutex::new(None),
    });
    let client = ChannelsClient::start(config, auth.clone());
    let events = client.subscribe();
    wait_state(&client, |s| *s == ConnectionState::Connected).await;
    Rig {
        phoenix,
        auth,
        client,
        events,
        topic,
    }
}

async fn wait_state(client: &ChannelsClient, pred: impl Fn(&ConnectionState) -> bool) {
    let mut rx = client.state();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if pred(&rx.borrow_and_update()) {
                return;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("state reached");
}

async fn wait_event(
    rx: &mut broadcast::Receiver<ChannelEvent>,
    pred: impl Fn(&ChannelEvent) -> bool,
) -> ChannelEvent {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let e = rx.recv().await.unwrap();
            if pred(&e) {
                return e;
            }
        }
    })
    .await
    .expect("event arrived")
}

async fn join(r: &Rig) {
    r.client.join(&r.topic, json!({})).await.unwrap();
}

#[tokio::test]
async fn socket_auth_uses_the_phoenix_subprotocol_encoding() {
    let r = rig().await;
    let seen = r.phoenix.relay.lock().seen_protocols.clone();
    let expected = format!(
        "phoenix, base64url.bearer.phx.{}",
        STANDARD_NO_PAD.encode(r.auth.token.expose())
    );
    assert_eq!(seen, vec![expected]);
}

#[tokio::test]
async fn join_push_and_error_replies() {
    let r = rig().await;
    join(&r).await;
    let ok = r
        .client
        .push(&r.topic, "presence_update", json!({"connectable": true}))
        .await
        .unwrap();
    assert_eq!(ok, json!({}));
    let err = r
        .client
        .push(&r.topic, "bogus", json!({}))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RelayError::Remote(e) if e.code == ErrorCode::InvalidRequest),
        "{err:?}"
    );
    // Pushing on a topic that is not joined fails locally.
    assert_eq!(
        r.client.push("user:x", "e", json!({})).await.unwrap_err(),
        RelayError::NotConnected
    );
}

#[tokio::test]
async fn join_error_forgets_the_topic() {
    let mut r = rig().await;
    let err = r
        .client
        .join("user:someone-else", json!({}))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, RelayError::Remote(e) if e.code == ErrorCode::UnauthorizedTopic),
        "{err:?}"
    );
    wait_event(&mut r.events, |e| {
        matches!(e, ChannelEvent::JoinFailed { .. })
    })
    .await;
}

#[tokio::test]
async fn messages_with_a_stale_join_ref_are_dropped() {
    let mut r = rig().await;
    join(&r).await;
    let me = device_b().public_identity().ed25519_public;
    r.phoenix
        .send_raw(&me, json!(["999", null, r.topic, "stale_event", {}]));
    r.phoenix.push_to(&me, "fresh_event", json!({"k": 1}));
    let e = wait_event(&mut r.events, |e| matches!(e, ChannelEvent::Message { .. })).await;
    assert!(
        matches!(&e, ChannelEvent::Message { event, .. } if event == "fresh_event"),
        "{e:?}"
    );
}

#[tokio::test]
async fn reconnects_with_a_fresh_nonce_and_rejoins_after_the_relay_drops() {
    let mut r = rig().await;
    join(&r).await;
    r.phoenix.drop_all();
    wait_event(&mut r.events, |e| *e == ChannelEvent::Disconnected).await;
    wait_event(
        &mut r.events,
        |e| matches!(e, ChannelEvent::Joined { topic, .. } if *topic == r.topic),
    )
    .await;
    let st = r.phoenix.relay.lock();
    assert_eq!(st.connections, 2);
    // Each attempt fetched and spent its own nonce (§7.1).
    assert_eq!(st.socket_nonce_calls, 2);
    assert!(st.socket_nonces.is_empty());
    assert_eq!(st.joins.iter().filter(|(t, _)| *t == r.topic).count(), 2);
    assert_eq!(r.auth.prepared.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn heartbeats_are_sent_and_a_missed_reply_reconnects() {
    let mut r = rig().await;
    join(&r).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        r.phoenix
            .relay
            .lock()
            .frames
            .iter()
            .any(|f| f[2] == "phoenix" && f[3] == "heartbeat" && f[0].is_null())
    );
    r.phoenix.relay.lock().ignore_heartbeats = true;
    wait_event(&mut r.events, |e| *e == ChannelEvent::Disconnected).await;
    r.phoenix.relay.lock().ignore_heartbeats = false;
    wait_event(&mut r.events, |e| matches!(e, ChannelEvent::Joined { .. })).await;
    assert!(r.phoenix.relay.lock().connections >= 2);
}

#[tokio::test]
async fn leave_sends_phx_leave_and_the_topic_is_not_rejoined() {
    let r = rig().await;
    join(&r).await;
    r.client.leave(&r.topic).unwrap();
    poll_until(|| {
        r.phoenix
            .relay
            .lock()
            .frames
            .iter()
            .any(|f| f[2] == r.topic.as_str() && f[3] == "phx_leave" && f[0].is_string())
    })
    .await;
    r.phoenix.drop_all();
    poll_until(|| r.phoenix.relay.lock().connections >= 2).await;
    wait_state(&r.client, |s| *s == ConnectionState::Connected).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let joins = r
        .phoenix
        .relay
        .lock()
        .joins
        .iter()
        .filter(|(t, _)| *t == r.topic)
        .count();
    assert_eq!(joins, 1, "a left topic is not rejoined");
    assert_eq!(
        r.client
            .push(&r.topic, "ping", json!({}))
            .await
            .unwrap_err(),
        RelayError::NotConnected
    );
}

async fn poll_until(mut f: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}

/// A reply slower than the heartbeat period but within `reply_timeout`
/// is not a missed heartbeat (no spurious reconnect after a stall).
#[tokio::test]
async fn a_slow_heartbeat_reply_within_the_timeout_keeps_the_socket() {
    let r = rig().await;
    join(&r).await;
    // Heartbeat every 300 ms; replies take 500 ms, under the 800 ms timeout.
    r.phoenix.relay.lock().heartbeat_delay = Some(Duration::from_millis(500));
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let st = r.phoenix.relay.lock();
    assert_eq!(st.connections, 1, "the socket was never dropped");
    assert!(
        st.frames
            .iter()
            .filter(|f| f[2] == "phoenix" && f[3] == "heartbeat")
            .count()
            >= 2
    );
}

#[tokio::test]
async fn device_revoked_at_upgrade_stops_reconnecting() {
    let r = rig().await;
    r.phoenix
        .relay
        .lock()
        .revoked_devices
        .insert(device_b().public_identity().ed25519_public);
    r.phoenix.drop_all();
    wait_state(&r.client, |s| {
        *s == ConnectionState::Stopped(StopReason::DeviceRevoked)
    })
    .await;
    let prepared = r.auth.prepared.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(r.auth.prepared.load(Ordering::SeqCst), prepared);
    assert_eq!(
        r.phoenix.relay.lock().socket_rejections,
        vec!["device_revoked".to_string()]
    );
}

/// The close code of a revocation stays readable while the socket is down,
/// a plain drop gives none, and a new socket clears it.
#[tokio::test]
async fn the_link_keeps_the_close_code_until_a_socket_opens() {
    let wait = Duration::from_secs(20);
    // The next attempt is too far away to clear the code.
    let r = rig_with(ChannelsConfig {
        backoff_min: Duration::from_secs(36_000),
        backoff_max: Duration::from_secs(36_000),
        ..fast_config()
    })
    .await;
    let mut link = r.client.link().socket;
    tokio::time::timeout(wait, link.wait_for(|l| *l == SocketLink::Open))
        .await
        .unwrap()
        .unwrap();
    {
        let me = device_b().public_identity().ed25519_public;
        let st = r.phoenix.relay.lock();
        let close = CloseFrame {
            code: 4010.into(),
            reason: "token_revoked".into(),
        };
        st.sockets[&me].send(Message::Close(Some(close))).unwrap();
    }
    tokio::time::timeout(wait, link.wait_for(|l| *l == SocketLink::Down(Some(4010))))
        .await
        .unwrap()
        .unwrap();

    let r = rig().await;
    let mut link = r.client.link().socket;
    tokio::time::timeout(wait, link.wait_for(|l| *l == SocketLink::Open))
        .await
        .unwrap()
        .unwrap();
    link.mark_unchanged();
    r.phoenix.drop_all();
    tokio::time::timeout(wait, link.changed())
        .await
        .unwrap()
        .unwrap();
    assert!(!matches!(
        *link.borrow_and_update(),
        SocketLink::Down(Some(4010))
    ));
    tokio::time::timeout(wait, link.wait_for(|l| *l == SocketLink::Open))
        .await
        .unwrap()
        .unwrap();
}

/// The socket was down when the device was revoked, so no close said why.
/// The relay refusing the next one does.
#[tokio::test]
async fn the_link_says_when_the_relay_refuses_a_revoked_device() {
    let r = rig().await;
    let me = device_b().public_identity().ed25519_public;
    r.phoenix.relay.lock().revoked_devices.insert(me);
    r.phoenix.drop_all();
    wait_state(&r.client, |s| {
        *s == ConnectionState::Stopped(StopReason::DeviceRevoked)
    })
    .await;
    assert_eq!(*r.client.link().socket.borrow(), SocketLink::Refused);
}

/// Leaving holds until a socket opens again; a failed attempt takes it back
/// at once only while the socket is open.
#[tokio::test]
async fn leaving_lasts_until_a_socket_opens() {
    let r = rig().await;
    let link = r.client.link();
    link.set_leaving();
    assert!(r.client.link().is_leaving());
    link.leaving_failed();
    assert!(!link.is_leaving(), "still connected: nothing happened");

    link.set_leaving();
    let mut socket = link.socket.clone();
    socket.mark_unchanged();
    r.phoenix.drop_all();
    tokio::time::timeout(Duration::from_secs(20), async {
        // Down, then open again. Either may be seen first.
        socket.changed().await.unwrap();
        socket.wait_for(|l| *l == SocketLink::Open).await.unwrap();
    })
    .await
    .unwrap();
    assert!(!link.is_leaving(), "the relay took this device back");
}

#[tokio::test]
async fn phx_error_rejoins_and_phx_close_forgets() {
    let r = rig().await;
    join(&r).await;
    let me = device_b().public_identity().ed25519_public;
    let join_ref = r
        .phoenix
        .relay
        .lock()
        .frames
        .iter()
        .rev()
        .find(|f| f[3] == "phx_join" && f[2] == r.topic)
        .map(|f| f[0].clone())
        .unwrap();
    let mut events = r.client.subscribe();
    r.phoenix
        .send_raw(&me, json!([join_ref, join_ref, r.topic, "phx_error", {}]));
    wait_event(&mut events, |e| matches!(e, ChannelEvent::Joined { .. })).await;
    let joins = r.phoenix.relay.lock().joins.len();
    assert_eq!(joins, 2, "rejoined after phx_error");

    let join_ref = r
        .phoenix
        .relay
        .lock()
        .frames
        .iter()
        .rev()
        .find(|f| f[3] == "phx_join")
        .map(|f| f[0].clone())
        .unwrap();
    r.phoenix
        .send_raw(&me, json!([join_ref, join_ref, r.topic, "phx_close", {}]));
    wait_event(&mut events, |e| {
        matches!(e, ChannelEvent::TopicClosed { .. })
    })
    .await;
    assert_eq!(
        r.client
            .push(&r.topic, "presence_update", json!({}))
            .await
            .unwrap_err(),
        RelayError::NotConnected
    );
}

#[tokio::test]
async fn a_push_without_a_reply_times_out() {
    let r = rig().await;
    join(&r).await;
    assert_eq!(
        r.client
            .push(&r.topic, "black_hole", json!({}))
            .await
            .unwrap_err(),
        RelayError::Timeout
    );
}

#[tokio::test]
async fn shutdown_stops_the_task_and_closes_the_socket() {
    let r = rig().await;
    join(&r).await;
    let state = r.client.state();
    r.client.shutdown().await;
    assert_eq!(
        *state.borrow(),
        ConnectionState::Stopped(StopReason::ShutDown)
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(r.phoenix.relay.lock().sockets.is_empty());
}

/// Wait for the slow retry and return its delay.
async fn wait_refused(client: &ChannelsClient, expected: &str) -> Duration {
    wait_state(client, |s| matches!(s, ConnectionState::Refused { .. })).await;
    match client.state().borrow().clone() {
        ConnectionState::Refused { code, delay_ms } => {
            assert_eq!(code, expected);
            Duration::from_millis(delay_ms)
        }
        other => panic!("{other:?}"),
    }
}

/// Let `by` pass on the paused clock, and every task that is due run.
async fn pass(by: Duration) {
    tokio::time::advance(by).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

/// #1169: a refusal that does not fix itself is retried about every 15
/// minutes after [`MAX_SAME_REFUSALS`] attempts, and not once in between.
/// The state keeps saying why, during an attempt too.
#[tokio::test]
async fn the_same_refusal_over_and_over_is_retried_slowly() {
    for code in ["signature_invalid", "nonce_invalid"] {
        let r = rig().await;
        r.phoenix.relay.lock().refuse_sockets = Some((code, u32::MAX));
        r.phoenix.drop_all();
        let mut delay = wait_refused(&r.client, code).await;
        let rejections = || r.phoenix.relay.lock().socket_rejections.clone();
        assert_eq!(
            rejections(),
            vec![code.to_string(); MAX_SAME_REFUSALS as usize]
        );
        let mut state = r.client.state();
        state.mark_unchanged();
        for retry in 1..=2 {
            assert!(
                delay >= REFUSED_RETRY.mul_f64(0.8) && delay <= REFUSED_RETRY.mul_f64(1.2),
                "{delay:?}"
            );
            let prepared = r.auth.prepared.load(Ordering::SeqCst);
            // Only the clock passes: nothing waits on a real socket here.
            tokio::time::pause();
            pass(delay - Duration::from_secs(10)).await;
            assert_eq!(r.auth.prepared.load(Ordering::SeqCst), prepared);
            pass(Duration::from_secs(11)).await;
            assert_eq!(r.auth.prepared.load(Ordering::SeqCst), prepared + 1);
            tokio::time::resume();
            tokio::time::timeout(Duration::from_secs(5), state.changed())
                .await
                .expect("the attempt ended")
                .unwrap();
            assert!(
                matches!(&*state.borrow_and_update(), ConnectionState::Refused { .. }),
                "no other state in between"
            );
            assert_eq!(rejections().len() as u32, MAX_SAME_REFUSALS + retry);
            delay = wait_refused(&r.client, code).await;
        }
    }
}

/// The first slow retry that succeeds ends the slow retry: the next drop is
/// reconnected with the usual backoff, and the count starts at zero.
#[tokio::test]
async fn a_success_during_the_slow_retry_restores_the_backoff() {
    let r = rig().await;
    r.phoenix.relay.lock().refuse_sockets = Some(("nonce_invalid", MAX_SAME_REFUSALS));
    r.phoenix.drop_all();
    let delay = wait_refused(&r.client, "nonce_invalid").await;
    tokio::time::pause();
    pass(delay + Duration::from_secs(1)).await;
    tokio::time::resume();
    wait_state(&r.client, |s| *s == ConnectionState::Connected).await;

    let almost = MAX_SAME_REFUSALS - 1;
    r.phoenix.relay.lock().refuse_sockets = Some(("nonce_invalid", almost));
    r.phoenix.drop_all();
    // In real time, so 15 minutes would not pass.
    poll_until(|| r.phoenix.relay.lock().connections == 3).await;
    wait_state(&r.client, |s| *s == ConnectionState::Connected).await;
}

/// A device revoked while its socket is only retried slowly still learns it:
/// the next slow retry gets `device_revoked` and stops for good.
#[tokio::test]
async fn a_revocation_during_the_slow_retry_stops_the_client() {
    let r = rig().await;
    r.phoenix.relay.lock().refuse_sockets = Some(("signature_invalid", u32::MAX));
    r.phoenix.drop_all();
    let delay = wait_refused(&r.client, "signature_invalid").await;
    r.phoenix
        .relay
        .lock()
        .revoked_devices
        .insert(device_b().public_identity().ed25519_public);
    tokio::time::pause();
    pass(delay + Duration::from_secs(1)).await;
    tokio::time::resume();
    wait_state(&r.client, |s| {
        *s == ConnectionState::Stopped(StopReason::DeviceRevoked)
    })
    .await;
}

/// The user turns the relay off, or signs out, while the socket is only
/// retried slowly: no attempt follows.
#[tokio::test]
async fn a_shutdown_ends_the_slow_retry() {
    let r = rig().await;
    r.phoenix.relay.lock().refuse_sockets = Some(("signature_invalid", u32::MAX));
    r.phoenix.drop_all();
    let delay = wait_refused(&r.client, "signature_invalid").await;
    let state = r.client.state();
    let prepared = r.auth.prepared.load(Ordering::SeqCst);
    r.client.shutdown().await;
    assert_eq!(
        *state.borrow(),
        ConnectionState::Stopped(StopReason::ShutDown)
    );
    tokio::time::pause();
    pass(delay * 2).await;
    assert_eq!(r.auth.prepared.load(Ordering::SeqCst), prepared);
}

/// Wait for the `n`th failure in a row and return its delay.
async fn wait_reconnecting(client: &ChannelsClient, n: u32) -> Duration {
    let nth = |s: &ConnectionState| matches!(s, ConnectionState::Reconnecting { attempt, .. } if *attempt == n);
    wait_state(client, nth).await;
    match client.state().borrow().clone() {
        ConnectionState::Reconnecting { delay_ms, .. } => Duration::from_millis(delay_ms),
        other => panic!("{other:?}"),
    }
}

/// A relay whose database is down lets the socket open and closes it with
/// `1013` on the join (§7.3). An open socket alone does not end the backoff:
/// it grows until every topic joined, and only then starts again. It never
/// becomes the slow retry, which is for a refused socket (#1169).
#[tokio::test]
async fn the_backoff_grows_until_the_joins_succeed() {
    let mut r = rig_with(ChannelsConfig {
        backoff_min: Duration::from_secs(1),
        backoff_max: Duration::from_secs(60),
        ..fast_config()
    })
    .await;
    join(&r).await;
    // Another topic, which joins all along.
    let user = format!("user:{}", account());
    r.client.join(&user, json!({})).await.unwrap();
    r.phoenix.relay.lock().joins_unavailable = Some("device:");
    r.phoenix.drop_all();
    let rounds = 2 * MAX_SAME_REFUSALS;
    for n in 1..=rounds {
        let delay = wait_reconnecting(&r.client, n).await;
        let ceiling = Duration::from_secs(60.min(1 << (n - 1).min(6)));
        assert!(delay <= ceiling, "failure {n}: {delay:?}");
        assert_eq!(r.phoenix.relay.lock().connections as u32, n);
        if n == rounds {
            r.phoenix.relay.lock().joins_unavailable = None;
            while r.events.try_recv().is_ok() {}
        }
        // Only the clock passes: no socket is open here.
        tokio::time::pause();
        pass(delay + Duration::from_millis(1)).await;
        tokio::time::resume();
    }
    for _ in 0..2 {
        wait_event(&mut r.events, |e| matches!(e, ChannelEvent::Joined { .. })).await;
    }
    r.phoenix.drop_all();
    let delay = wait_reconnecting(&r.client, 1).await;
    assert!(delay <= Duration::from_secs(1), "{delay:?}");
}

/// A `403` with a code this client does not know keeps the usual backoff.
#[tokio::test]
async fn an_unknown_refusal_is_not_retried_slowly() {
    let r = rig().await;
    let refusals = 3 * MAX_SAME_REFUSALS;
    r.phoenix.relay.lock().refuse_sockets = Some(("from_a_later_relay", refusals));
    r.phoenix.drop_all();
    poll_until(|| r.phoenix.relay.lock().connections == 2).await;
    assert_eq!(
        r.phoenix.relay.lock().socket_rejections.len() as u32,
        refusals
    );
}

/// One refusal fewer recovers by itself, and a socket that opened starts
/// the count again.
#[tokio::test]
async fn refusals_that_end_before_the_bound_recover() {
    let r = rig().await;
    for round in 1..=2 {
        let almost = MAX_SAME_REFUSALS - 1;
        r.phoenix.relay.lock().refuse_sockets = Some(("nonce_invalid", almost));
        r.phoenix.drop_all();
        poll_until(|| {
            let st = r.phoenix.relay.lock();
            st.socket_rejections.len() as u32 == round * almost && st.connections as u32 > round
        })
        .await;
        wait_state(&r.client, |s| *s == ConnectionState::Connected).await;
    }
}

/// An attempt that failed for another reason in between starts the count
/// again: the refusals may have the same passing cause.
#[tokio::test]
async fn another_failure_in_between_starts_the_count_again() {
    for blip in [Blip::Prepare, Blip::Connect] {
        let r = rig().await;
        let almost = MAX_SAME_REFUSALS - 1;
        *r.auth.blip.lock().unwrap() = Some((almost as usize, blip));
        r.phoenix.relay.lock().refuse_sockets = Some(("nonce_invalid", 2 * almost));
        r.phoenix.drop_all();
        poll_until(|| r.phoenix.relay.lock().connections == 2).await;
        assert!(r.auth.blip.lock().unwrap().is_none(), "the blip happened");
        assert_eq!(
            r.phoenix.relay.lock().socket_rejections.len() as u32,
            2 * almost
        );
    }
}
