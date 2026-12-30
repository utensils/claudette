use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use claudette::transport::{ServerEvent, Transport};
use tokio::sync::{Notify, broadcast, watch};

use super::*;
use crate::state::ConnectionManager;
use crate::test_support::{
    EPOCH_MS, FakeConnector, FakeTransport, Outcome, Recorder, Reply, env, settle, spec,
};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Supervise "c" starting from `first`, with `script` for later connects.
async fn start(
    first: Arc<FakeTransport>,
    script: Vec<Outcome>,
) -> (ConnectionManager, Arc<FakeConnector>, Arc<Recorder>) {
    let manager = ConnectionManager::default();
    let mut all = vec![Outcome::Connect(first)];
    all.extend(script);
    let connector = FakeConnector::new(all);
    let sink = Arc::new(Recorder::default());
    manager
        .supervise(spec("c"), connector.clone(), env(sink.clone()), None)
        .await
        .expect("first connect");
    (manager, connector, sink)
}

fn gaps(connector: &FakeConnector) -> Vec<Duration> {
    let at = connector.attempts.lock().unwrap();
    at.windows(2).map(|w| w[1] - w[0]).collect()
}

#[test]
fn backoff_doubles_from_the_second_attempt_and_stops_at_the_cap() {
    let b = Backoff::default();
    let full: Vec<u64> = (1..=9).map(|a| b.delay(a, 1.0).as_secs()).collect();
    assert_eq!(full, [0, 1, 2, 4, 8, 16, 30, 30, 30]);
    // Jitter keeps between half and all of the delay, never more.
    assert_eq!(b.delay(4, 0.0), secs(2));
    assert_eq!(b.delay(20, 0.999_999).as_secs(), 29);
    assert!(b.delay(u32::MAX, 1.0) <= b.cap);
    assert!(!b.at_cap(6));
    assert!(b.at_cap(7));
}

#[tokio::test(start_paused = true)]
async fn reconnects_on_the_backoff_schedule_and_resets_after_success() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let unreachable = || Outcome::Fail(ConnectError::Unreachable);
    let (_m, connector, sink) = start(
        t1.clone(),
        vec![
            unreachable(),
            unreachable(),
            unreachable(),
            Outcome::Connect(t2.clone()),
        ],
    )
    .await;

    t1.drop_link();
    tokio::time::sleep(secs(60)).await;
    assert_eq!(connector.count(), 5);
    assert_eq!(
        gaps(&connector)[1..],
        [secs(1), secs(2), secs(4)],
        "first retry at once, then doubling"
    );
    assert_eq!(sink.last_state().unwrap().state, LinkState::Connected);

    // A success resets the schedule: the next drop retries at once, then
    // after the base delay again.
    let dropped_at = tokio::time::Instant::now();
    t2.drop_link();
    tokio::time::sleep(secs(2)).await;
    let at = connector.attempts.lock().unwrap().clone();
    assert_eq!(at.len(), 7);
    assert_eq!(at[5], dropped_at);
    assert_eq!(at[6] - at[5], secs(1));
}

#[tokio::test(start_paused = true)]
async fn reports_each_retry_and_goes_offline_once_the_backoff_is_capped() {
    let t1 = FakeTransport::new();
    let (manager, _connector, sink) = start(t1.clone(), vec![]).await;
    t1.emit("agent-stream");
    settle().await;
    let data_at = manager.statuses()[0].last_data_at;
    assert_eq!(data_at, Some(EPOCH_MS));

    tokio::time::sleep(secs(10)).await;
    let dropped = EPOCH_MS + 10_000;
    t1.drop_link();
    settle().await;
    assert_eq!(
        sink.last_state().unwrap().state,
        LinkState::Reconnecting {
            attempt: 2,
            next_retry_at: dropped + 1_000
        }
    );
    // Attempts 2..=6 wait 1+2+4+8+16 = 31 s; attempt 7 is the first capped one.
    tokio::time::sleep(Duration::from_millis(31_500)).await;
    let status = sink.last_state().unwrap();
    assert_eq!(
        status.state,
        LinkState::Offline {
            since: dropped,
            attempt: 7,
            next_retry_at: dropped + 31_000 + 30_000,
        }
    );
    assert_eq!(status.last_data_at, data_at, "last data survives the drop");
}

#[tokio::test(start_paused = true)]
async fn an_auth_failure_stops_retrying_even_on_resume() {
    let t1 = FakeTransport::new();
    let (manager, connector, sink) = start(
        t1.clone(),
        vec![Outcome::Fail(ConnectError::Auth(AuthFailure::Rejected))],
    )
    .await;
    t1.drop_link();
    tokio::time::sleep(secs(600)).await;
    manager.resume_all();
    tokio::time::sleep(secs(600)).await;

    assert_eq!(connector.count(), 2);
    assert_eq!(
        sink.last_state().unwrap().state,
        LinkState::AuthFailed {
            reason: AuthFailure::Rejected
        }
    );
    assert_eq!(
        manager.link_state("c"),
        Some(LinkState::AuthFailed {
            reason: AuthFailure::Rejected
        })
    );
}

#[tokio::test(start_paused = true)]
async fn resume_skips_the_backoff_timer() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let unreachable = || Outcome::Fail(ConnectError::Unreachable);
    let (manager, connector, sink) = start(
        t1.clone(),
        vec![unreachable(), unreachable(), unreachable(), unreachable()],
    )
    .await;
    t1.drop_link();
    // Attempts 1-4 fail by 7 s; attempt 5 is due 8 s later.
    tokio::time::sleep(Duration::from_millis(7_500)).await;
    assert_eq!(connector.count(), 5);
    connector.push(Outcome::Connect(t2));

    manager.resume_all();
    settle().await;
    assert_eq!(
        connector.count(),
        6,
        "retried without waiting out the timer"
    );
    assert_eq!(sink.last_state().unwrap().state, LinkState::Connected);
    assert_eq!(sink.resumed_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn resume_reconnects_a_link_that_no_longer_answers_and_keeps_one_that_does() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let (manager, connector, sink) = start(t1.clone(), vec![Outcome::Connect(t2.clone())]).await;

    // Still answering: checked, kept.
    manager.resume_all();
    tokio::time::sleep(secs(5)).await;
    assert_eq!(t1.sends.load(Ordering::SeqCst), 1, "probed once");
    assert_eq!(connector.count(), 1);
    assert_eq!(sink.resumed_count(), 0);

    // Looks open but nothing answers (iOS suspended the socket).
    t1.set_reply(Reply::Hang);
    manager.resume_all();
    tokio::time::sleep(secs(5)).await;
    assert_eq!(connector.count(), 2);
    assert_eq!(t1.closes.load(Ordering::SeqCst), 1, "dead link closed");
    assert_eq!(sink.resumed.lock().unwrap().as_slice(), ["c"]);
    assert!(Arc::ptr_eq(
        &manager.get("c").await.unwrap().transport,
        &(t2 as Arc<dyn Transport>)
    ));
}

#[tokio::test(start_paused = true)]
async fn exactly_one_forwarder_after_many_reconnects() {
    let first = FakeTransport::new();
    let (manager, connector, sink) = start(first.clone(), vec![]).await;
    let mut all = vec![first];
    for _ in 0..5 {
        let next = FakeTransport::new();
        connector.push(Outcome::Connect(next.clone()));
        all.last().unwrap().drop_link();
        tokio::time::sleep(secs(1)).await;
        all.push(next);
    }
    assert_eq!(sink.resumed_count(), 5, "one resumed event per reconnect");

    for t in &all {
        t.emit("agent-stream");
    }
    settle().await;
    assert_eq!(sink.event_count(), 1, "only the live transport forwards");

    all.last().unwrap().emit("agent-stream");
    settle().await;
    assert_eq!(sink.event_count(), 2, "and forwards each event once");
    assert_eq!(manager.list().await.len(), 1);
}

/// The forwarder passes every event on by name, whatever the name: one a
/// newer host adds reaches the webview (which ignores names it has no
/// listener for) rather than being dropped or stopping the stream.
#[tokio::test(start_paused = true)]
async fn events_with_unknown_names_are_forwarded() {
    let first = FakeTransport::new();
    let (_manager, _connector, sink) = start(first.clone(), vec![]).await;
    first.emit("inbox-from-the-future");
    first.emit("agent-stream");
    settle().await;
    assert_eq!(
        *sink.events.lock().unwrap(),
        [
            ("c".to_string(), "inbox-from-the-future".to_string()),
            ("c".to_string(), "agent-stream".to_string()),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn resume_racing_the_timer_connects_once() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let (manager, connector, sink) = start(
        t1.clone(),
        vec![
            Outcome::Fail(ConnectError::Unreachable),
            Outcome::Connect(t2.clone()),
        ],
    )
    .await;
    t1.drop_link();
    settle().await;
    assert_eq!(connector.count(), 2, "waiting 1 s before attempt 2");

    // The timer and two resumes all fire together.
    manager.resume_all();
    manager.resume_all();
    tokio::time::advance(secs(1)).await;
    tokio::time::sleep(secs(10)).await;

    assert_eq!(connector.count(), 3);
    assert_eq!(sink.resumed_count(), 1);
    t2.emit("agent-stream");
    settle().await;
    assert_eq!(sink.event_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn removing_a_connection_stops_its_reconnects() {
    let t1 = FakeTransport::new();
    let (manager, connector, _sink) = start(t1.clone(), vec![]).await;
    manager.remove("c").await.unwrap();
    // The socket closing after a disconnect is not a drop.
    t1.drop_link();
    tokio::time::sleep(secs(600)).await;
    assert_eq!(connector.count(), 1);
    assert!(manager.statuses().is_empty());
}

#[tokio::test(start_paused = true)]
async fn removing_during_a_reconnect_installs_nothing() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let gate = Arc::new(Notify::new());
    let (manager, connector, sink) =
        start(t1.clone(), vec![Outcome::Gated(gate.clone(), t2.clone())]).await;
    t1.drop_link();
    settle().await;
    assert_eq!(connector.count(), 2, "reconnect in flight");

    manager.remove("c").await;
    gate.notify_one();
    tokio::time::sleep(secs(600)).await;

    assert!(manager.get("c").await.is_none());
    assert!(manager.link_state("c").is_none());
    assert_eq!(connector.count(), 2);
    t2.emit("agent-stream");
    settle().await;
    assert_eq!(sink.event_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn supervising_one_id_twice_at_once_leaves_one_connection() {
    let manager = ConnectionManager::default();
    let sink = Arc::new(Recorder::default());
    let (a, b) = (FakeTransport::new(), FakeTransport::new());
    let ca = FakeConnector::new([Outcome::Connect(a.clone())]);
    let cb = FakeConnector::new([Outcome::Connect(b.clone())]);
    let (ra, rb) = tokio::join!(
        manager.supervise(spec("c"), ca, env(sink.clone()), None),
        manager.supervise(spec("c"), cb, env(sink.clone()), None),
    );
    // One of them may report its first connect as lost to the other.
    assert!(ra.is_ok() || rb.is_ok());
    settle().await;

    assert_eq!(manager.list().await.len(), 1);
    assert_eq!(manager.statuses().len(), 1);
    a.emit("agent-stream");
    b.emit("agent-stream");
    settle().await;
    assert_eq!(sink.event_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn connecting_again_during_an_outage_keeps_the_reconnect_loop() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let (manager, connector, sink) = start(
        t1.clone(),
        vec![
            Outcome::Fail(ConnectError::Unreachable),
            Outcome::Connect(t2.clone()),
        ],
    )
    .await;
    t1.drop_link();
    settle().await;
    assert_eq!(connector.count(), 2, "waiting 1 s before attempt 2");

    // The user taps the server again; a fresh one-shot connect would fail.
    let fresh = FakeConnector::new([Outcome::Fail(ConnectError::Unreachable)]);
    let result = manager
        .ensure_supervised(spec("c"), fresh.clone(), env(sink.clone()))
        .await;
    assert!(
        matches!(
            result.map(|s| s.state),
            Ok(LinkState::Reconnecting { attempt: 2, .. })
        ),
        "reports the dead link as reconnecting, not connected"
    );
    settle().await;
    assert_eq!(fresh.count(), 0, "the running supervisor was kept");
    assert_eq!(connector.count(), 3, "and retried at once");
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));

    // Connected: tapping again only checks the link.
    manager
        .ensure_supervised(spec("c"), fresh.clone(), env(sink.clone()))
        .await
        .unwrap();
    tokio::time::sleep(secs(5)).await;
    assert_eq!((fresh.count(), connector.count()), (0, 3));
    assert_eq!(sink.resumed_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_replaced_supervisor_can_change_nothing() {
    let t = FakeTransport::new();
    let (manager, _connector, _sink) = start(t.clone(), vec![]).await;
    let stale = u64::MAX;
    let other = FakeTransport::new();
    manager
        .install(
            stale,
            crate::state::Connection {
                id: "c".into(),
                route: spec("c").route,
                server_name: "Mac".into(),
                transport: other.clone(),
                event_forwarder: None,
            },
        )
        .await;
    manager.detach("c", stale).await;
    assert!(
        manager
            .set_link_state("c", stale, LinkState::Connecting)
            .is_none()
    );

    let live = manager.get("c").await.expect("still installed");
    assert!(Arc::ptr_eq(&live.transport, &(t as Arc<dyn Transport>)));
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));
}

#[tokio::test(start_paused = true)]
async fn a_first_connect_that_cannot_authenticate_ends_in_auth_failed_and_never_retries() {
    for reason in [
        AuthFailure::Rejected,
        AuthFailure::CertificateChanged,
        AuthFailure::CredentialsMissing,
    ] {
        let manager = ConnectionManager::default();
        let connector = FakeConnector::new([Outcome::Fail(ConnectError::Auth(reason))]);
        let sink = Arc::new(Recorder::default());
        let result = manager
            .supervise(spec("c"), connector.clone(), env(sink.clone()), None)
            .await;
        assert_eq!(result, Err(SuperviseError::Auth(reason)));
        let terminal = LinkState::AuthFailed { reason };
        assert_eq!(sink.last_state().unwrap().state, terminal, "terminal event");
        assert_eq!(
            manager.statuses()[0].state,
            terminal,
            "listed for a cold UI"
        );

        manager.resume_all();
        tokio::time::sleep(secs(600)).await;
        assert_eq!(connector.count(), 1, "{reason:?} retried");
    }
}

#[tokio::test(start_paused = true)]
async fn a_cold_start_without_network_recovers_on_its_own_and_on_resume() {
    // On its own: offline, then the network returns at a retry.
    let manager = ConnectionManager::default();
    let t = FakeTransport::new();
    let unreachable = || Outcome::Fail(ConnectError::Unreachable);
    let connector = FakeConnector::new([
        unreachable(),
        unreachable(),
        unreachable(),
        Outcome::Connect(t.clone()),
    ]);
    let sink = Arc::new(Recorder::default());
    let first = manager
        .supervise(spec("c"), connector.clone(), env(sink.clone()), None)
        .await
        .unwrap();
    assert_eq!(
        first.state,
        LinkState::Reconnecting {
            attempt: 2,
            next_retry_at: EPOCH_MS + 1_000
        },
        "a network failure is supervised, not returned as an error"
    );
    assert_eq!(
        sink.last_state().unwrap().state,
        first.state,
        "terminal event"
    );
    assert_eq!(manager.statuses().len(), 1);
    tokio::time::sleep(secs(60)).await;
    assert_eq!(connector.count(), 4);
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));
    assert_eq!(sink.resumed.lock().unwrap().as_slice(), ["c"]);

    // On resume: a long wait is cut short.
    let manager = ConnectionManager::default();
    let t = FakeTransport::new();
    let connector = FakeConnector::new((0..6).map(|_| unreachable()));
    let sink = Arc::new(Recorder::default());
    manager
        .supervise(spec("c"), connector.clone(), env(sink.clone()), None)
        .await
        .unwrap();
    tokio::time::sleep(secs(32)).await;
    assert!(matches!(
        manager.link_state("c"),
        Some(LinkState::Offline { .. })
    ));
    let before = connector.count();
    connector.push(Outcome::Connect(t));
    manager.resume_all();
    settle().await;
    assert_eq!(connector.count(), before + 1);
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));
    assert_eq!(sink.resumed_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_server_that_closes_right_after_authenticating_is_backed_off() {
    let manager = ConnectionManager::default();
    let sink = Arc::new(Recorder::default());
    let mut e = env(sink.clone());
    e.backoff = Backoff::default(); // stable after 10 s
    // Each link is gone as soon as it is installed.
    let flapping: Vec<_> = (0..6)
        .map(|_| {
            let t = FakeTransport::new();
            t.drop_link();
            t
        })
        .collect();
    let connector = FakeConnector::new(flapping.iter().map(|t| Outcome::Connect(t.clone())));
    manager
        .supervise(spec("c"), connector.clone(), e, None)
        .await
        .unwrap();
    tokio::time::sleep(secs(50)).await;
    assert_eq!(
        gaps(&connector),
        [secs(1), secs(2), secs(4), secs(8), secs(16)],
        "each brief link counts as a failure"
    );
    assert_eq!(sink.resumed_count(), 5);
}

#[tokio::test(start_paused = true)]
async fn a_connect_that_loses_the_race_with_forget_never_supervises() {
    // `connect_saved` read the record, then `forget_connection` finished,
    // then `connect_saved` got to supervise.
    let manager = ConnectionManager::default();
    let sink = Arc::new(Recorder::default());
    let connector = FakeConnector::new([Outcome::Connect(FakeTransport::new())]);
    manager.forget("c").await;
    let result = manager
        .ensure_supervised(spec("c"), connector.clone(), env(sink.clone()))
        .await;
    assert_eq!(result, Err(SuperviseError::Forgotten));
    tokio::time::sleep(secs(600)).await;
    assert_eq!(connector.count(), 0);
    assert!(manager.statuses().is_empty() && manager.get("c").await.is_none());
    assert!(
        sink.states.lock().unwrap().is_empty(),
        "no event for a forgotten id"
    );

    // Forgotten while its first connect is in flight.
    let manager = ConnectionManager::default();
    let sink = Arc::new(Recorder::default());
    let gate = Arc::new(Notify::new());
    let t = FakeTransport::new();
    let connector = FakeConnector::new([Outcome::Gated(gate.clone(), t.clone())]);
    let connecting = tokio::spawn({
        let (manager, sink) = (manager.clone(), sink.clone());
        async move {
            manager
                .supervise(spec("c"), connector, env(sink), None)
                .await
        }
    });
    settle().await;
    manager.forget("c").await;
    gate.notify_one();
    assert_eq!(connecting.await.unwrap(), Err(SuperviseError::Forgotten));
    let before = sink.states.lock().unwrap().len();
    t.emit("agent-stream");
    tokio::time::sleep(secs(600)).await;
    assert!(manager.statuses().is_empty() && manager.get("c").await.is_none());
    assert_eq!(sink.states.lock().unwrap().len(), before);
    assert_eq!(sink.event_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn offline_since_is_the_current_outage_not_an_earlier_one() {
    let t1 = FakeTransport::new();
    let t2 = FakeTransport::new();
    let (manager, _connector, sink) = start(
        t1.clone(),
        vec![
            Outcome::Fail(ConnectError::Unreachable),
            Outcome::Connect(t2.clone()),
        ],
    )
    .await;
    t1.drop_link(); // first outage, at 0 s; back at 1 s
    tokio::time::sleep(secs(100)).await;
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));
    t2.drop_link(); // second outage, at 100 s
    tokio::time::sleep(Duration::from_millis(31_500)).await;
    match sink.last_state().unwrap().state {
        LinkState::Offline { since, .. } => assert_eq!(since, EPOCH_MS + 100_000),
        other => panic!("expected offline, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn starting_from_a_paired_transport_does_not_connect_again() {
    let manager = ConnectionManager::default();
    let connector = FakeConnector::new([]);
    let sink = Arc::new(Recorder::default());
    let t = FakeTransport::new();
    manager
        .supervise(spec("c"), connector.clone(), env(sink.clone()), Some(t))
        .await
        .unwrap();
    assert_eq!(connector.count(), 0);
    assert_eq!(manager.link_state("c"), Some(LinkState::Connected));
    assert_eq!(sink.resumed_count(), 0, "pairing is not a reconnect");
}

#[test]
fn the_state_event_payload_is_flat() {
    let status = ConnectionStatus {
        connection_id: "c".into(),
        state: LinkState::Reconnecting {
            attempt: 2,
            next_retry_at: 5,
        },
        last_data_at: Some(4),
    };
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        serde_json::json!({
            "connection_id": "c",
            "state": "reconnecting",
            "attempt": 2,
            "next_retry_at": 5,
            "last_data_at": 4,
        })
    );
    let failed = ConnectionStatus {
        connection_id: "c".into(),
        state: LinkState::AuthFailed {
            reason: AuthFailure::CertificateChanged,
        },
        last_data_at: None,
    };
    assert_eq!(
        serde_json::to_value(&failed).unwrap(),
        serde_json::json!({
            "connection_id": "c",
            "state": "auth_failed",
            "reason": "certificate_changed",
            "last_data_at": null,
        })
    );
}

/// Answers every request with one fixed reply.
struct Replies {
    reply: Result<serde_json::Value, String>,
    closed: watch::Sender<bool>,
    events: broadcast::Sender<ServerEvent>,
}

impl Replies {
    fn new(reply: Result<serde_json::Value, String>) -> Self {
        Self {
            reply,
            closed: watch::channel(false).0,
            events: broadcast::channel(1).0,
        }
    }
}

#[async_trait::async_trait]
impl Transport for Replies {
    async fn send(&self, _r: serde_json::Value) -> Result<serde_json::Value, String> {
        self.reply.clone()
    }
    fn event_stream(&self) -> broadcast::Receiver<ServerEvent> {
        self.events.subscribe()
    }
    async fn close(&self) -> Result<(), String> {
        Ok(())
    }
    fn is_connected(&self) -> bool {
        true
    }
    fn closed(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }
}

#[tokio::test]
async fn only_a_refused_authenticate_is_an_auth_failure() {
    let ok = Replies::new(Ok(serde_json::json!({"result": {"server_name": "Mac"}})));
    assert_eq!(authenticate_session(&ok, "tok").await, Ok(()));

    let refused = Replies::new(Ok(
        serde_json::json!({"error": {"code": -2, "message": "Authentication failed (1/3)"}}),
    ));
    assert_eq!(
        authenticate_session(&refused, "tok").await,
        Err(ConnectError::Auth(AuthFailure::Rejected))
    );

    // A socket that closed under the request, or a transport error, is
    // retried, never taken as a revoked session.
    for reply in [
        Ok(serde_json::json!({"error": {"code": -3, "message": "Connection closed"}})),
        Err("Connection closed".to_string()),
        Ok(serde_json::json!({})),
    ] {
        assert_eq!(
            authenticate_session(&Replies::new(reply), "tok").await,
            Err(ConnectError::Unreachable)
        );
    }
}

#[tokio::test]
async fn a_closed_before_reply_envelope_is_not_a_live_link() {
    let closed = Replies::new(Ok(serde_json::json!({"error": {"code": -3}})));
    assert!(!probe(&closed, secs(1)).await);
    let unknown_method = Replies::new(Ok(
        serde_json::json!({"error": {"code": -32601, "message": "Unknown method: version"}}),
    ));
    assert!(probe(&unknown_method, secs(1)).await);
}
