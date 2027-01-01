//! The own-log check after the topics joined (#1488): one that failed for a
//! moment is repeated while the socket stays up, and what it found reaches
//! the status however long the joins took.

use std::time::Duration;

use uuid::Uuid;

use super::client::{client_config, next_event, ready_host_a, ready_host_a_with, wait_until};
use super::control;
use super::device_a;
use super::fake::FakePhoenix;
use super::identity_change::{rewritten, serve};
use crate::relay::signaling::RelayEvent;

/// One lost reply: ready comes back on the same socket and joins.
#[tokio::test]
async fn a_lost_reply_does_not_leave_the_client_not_ready() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "o1o1o1o1o1o1o1o1").await;
    let (connections, joins) = {
        let mut st = phoenix.relay.lock();
        st.drop_log_replies = 1;
        (st.connections, st.joins.len())
    };
    phoenix.drop_all();
    wait_until(|| phoenix.relay.lock().drop_log_replies == 0).await;
    assert!(!*a.client.ready().borrow());
    a.client.wait_ready(Duration::from_secs(8)).await.unwrap();
    {
        let st = phoenix.relay.lock();
        assert_eq!(st.connections, connections + 1);
        assert_eq!(st.joins.len(), joins + 2, "no topic joined again");
    }
    a.client.shutdown().await;
}

/// The joins come long after the socket. What the check finds then is still
/// shown.
#[tokio::test]
async fn a_problem_found_after_slow_joins_is_shown() {
    let phoenix = FakePhoenix::start().await;
    let a = control::root(&phoenix, "o2o2o2o2o2o2o2o2").await;
    let id = Uuid::parse_str(&a.control.status().account.unwrap().account_id).unwrap();
    serve(&phoenix, id, &rewritten(id, 2));
    let (open, gate) = tokio::sync::watch::channel(false);
    let before = {
        let mut st = phoenix.relay.lock();
        st.join_gate = Some(gate);
        st.connections
    };
    phoenix.drop_all();
    wait_until(|| phoenix.relay.lock().connections > before).await;
    tokio::time::sleep(Duration::from_millis(900)).await;
    open.send(true).unwrap();
    let s = control::wait_for(&a.control, "the problem", |s| s.log_problem.is_some()).await;
    assert_eq!(s.log_problem.unwrap().code, "identity_changed");
    a.control.shutdown().await;
}

/// A refusal is not a passing trouble: the log is not asked for again until
/// something says that it changed.
#[tokio::test]
async fn a_refused_log_is_not_asked_for_again() {
    let phoenix = FakePhoenix::start().await;
    let (a, account) = ready_host_a(&phoenix, "o3o3o3o3o3o3o3o3").await;
    let error = a.client.own_log_error();
    serve(&phoenix, account, &rewritten(account, 2));
    phoenix.drop_all();
    wait_until(|| error.borrow().is_some()).await;
    let calls = phoenix.relay.lock().log_get_calls;
    // Many times the longest backoff of `client_config`.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(phoenix.relay.lock().log_get_calls, calls);
    assert!(!*a.client.ready().borrow());
    a.client.shutdown().await;
}

/// A relay that asks for patience is asked again, but not at once and not in
/// a tight loop, and the client is ready as soon as it answers.
#[tokio::test]
async fn a_busy_relay_is_asked_again_with_backoff() {
    let phoenix = FakePhoenix::start().await;
    let mut config = client_config();
    config.backoff_min = Duration::from_millis(400);
    config.backoff_max = Duration::from_millis(400);
    let (a, _) = ready_host_a_with(&phoenix, "o4o4o4o4o4o4o4o4", config).await;
    let before = {
        let mut st = phoenix.relay.lock();
        st.log_get_error = Some("rate_limited");
        st.log_get_calls
    };
    phoenix.drop_all();
    wait_until(|| phoenix.relay.lock().log_get_calls > before + 1).await;
    let calls = phoenix.relay.lock().log_get_calls;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let more = phoenix.relay.lock().log_get_calls - calls;
    // Ten on average; without the wait it would be thousands.
    assert!((1..60).contains(&more), "{more}");
    assert!(!*a.client.ready().borrow());
    phoenix.relay.lock().log_get_error = None;
    a.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    assert_eq!(*a.client.own_log_error().borrow(), None);
    a.client.shutdown().await;
}

/// While a check hangs or waits for its next try, other events still arrive.
#[tokio::test]
async fn a_retry_does_not_hold_up_other_events() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "o5o5o5o5o5o5o5o5").await;
    let error = a.client.own_log_error();
    phoenix.relay.lock().drop_log_replies = usize::MAX;
    phoenix.drop_all();
    wait_until(|| error.borrow().is_some()).await;
    // The next one is asked by the retry, and never answered.
    let calls = phoenix.relay.lock().log_get_calls;
    wait_until(|| phoenix.relay.lock().log_get_calls > calls).await;
    let mut events = a.client.events();
    let sent = std::time::Instant::now();
    let me = device_a().public_identity().ed25519_public;
    assert!(phoenix.push_to(&me, "something_new", serde_json::json!({})));
    next_event(
        &mut events,
        |e| matches!(e, RelayEvent::Other { event, .. } if event == "something_new"),
    )
    .await;
    assert!(sent.elapsed() < client_config().reply_timeout / 2);
    a.client.shutdown().await;
}

/// Whoever acts on pushes hears that some may have been missed.
#[tokio::test]
async fn a_new_socket_is_reported_once_its_topics_are_joined() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "o6o6o6o6o6o6o6o6").await;
    let mut events = a.client.events();
    phoenix.drop_all();
    next_event(&mut events, |e| matches!(e, RelayEvent::Joined)).await;
    a.client.refresh_own_log().await.expect("requests work now");
    a.client.shutdown().await;
}

/// Each failure doubles the wait for the next try.
#[tokio::test]
async fn a_check_that_keeps_failing_is_repeated_less_and_less() {
    let phoenix = FakePhoenix::start().await;
    let mut config = client_config();
    config.backoff_min = Duration::from_millis(1);
    config.backoff_max = Duration::from_secs(60);
    let (a, _) = ready_host_a_with(&phoenix, "o7o7o7o7o7o7o7o7", config).await;
    let before = {
        let mut st = phoenix.relay.lock();
        st.log_get_error = Some("rate_limited");
        st.log_get_calls
    };
    phoenix.drop_all();
    wait_until(|| phoenix.relay.lock().log_get_calls > before).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let calls = phoenix.relay.lock().log_get_calls - before;
    // About a dozen; with pauses of 1 ms it would be hundreds.
    assert!((2..60).contains(&calls), "{calls}");
    a.client.shutdown().await;
}
