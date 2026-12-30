//! A relayed session's state through its life, with a fake transport and
//! with a real `RelayTransport` over core's in-process loopback relay.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::commands::{RpcError, rpc};
use crate::state::Route;
use crate::test_support::{FakeTransport, Recorder, Reply, TestClock, env, settle};

const ID: &str = "relay:DEV";

fn spec() -> LinkSpec {
    LinkSpec {
        id: ID.into(),
        route: Route::Relay {
            origin: "https://relay.example.com".into(),
            device_id: "DEV".into(),
        },
        server_name: "Mac".into(),
    }
}

/// A session over `t` that ends with whatever reason is in the cell.
async fn open(
    manager: &ConnectionManager,
    t: &Arc<FakeTransport>,
    sink: &Arc<Recorder>,
) -> Arc<Mutex<Option<String>>> {
    let reason = Arc::new(Mutex::new(None));
    let told = Arc::clone(&reason);
    let session = RelayedSession {
        transport: t.clone(),
        ended_reason: Box::new(move || told.lock().unwrap().clone()),
    };
    let ticket = manager.open_ticket(ID);
    let status = watch(manager, ticket, spec(), session, env(sink.clone()))
        .await
        .unwrap();
    assert_eq!(status.state, LinkState::Connected);
    settle().await;
    reason
}

fn states(sink: &Recorder) -> Vec<LinkState> {
    let all = sink.states.lock().unwrap();
    assert!(all.iter().all(|s| s.connection_id == ID));
    all.iter().map(|s| s.state.clone()).collect()
}

fn ended(reason: Option<SessionEnd>) -> LinkState {
    LinkState::Ended { reason }
}

const LOST: Option<SessionEnd> = Some(SessionEnd::ConnectionLost);

#[tokio::test(start_paused = true)]
async fn an_open_session_is_reported_connected_and_listed_for_a_cold_ui_start() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    open(&manager, &FakeTransport::new(), &sink).await;
    assert_eq!(states(&sink), [LinkState::Connected]);
    assert_eq!(sink.resumed_count(), 0);
    let listed = manager.statuses();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].connection_id, ID);
    assert_eq!(listed[0].state, LinkState::Connected);
}

#[tokio::test(start_paused = true)]
async fn a_dropped_session_ends_once_refuses_requests_and_is_not_reopened() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    open(&manager, &t, &sink).await;
    t.drop_link();
    settle().await;
    assert_eq!(states(&sink), [LinkState::Connected, ended(LOST)]);
    assert!(manager.get(ID).await.is_none());

    let clock = TestClock::new();
    let refused = rpc(&manager, &clock, ID, "m".into(), json!({})).await;
    assert!(matches!(refused, Err(RpcError::Offline(_))), "{refused:?}");
    assert_eq!(t.sends.load(Ordering::SeqCst), 0);

    // Neither time nor the foreground brings it back.
    manager.resume_all();
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(states(&sink).len(), 2);
    assert_eq!(manager.statuses()[0].state, ended(LOST));
}

#[tokio::test(start_paused = true)]
async fn the_reason_the_other_side_gave_is_reported_as_a_code() {
    use SessionEnd::*;
    for (told, reported) in [
        ("device_revoked", Some(DeviceRevoked)),
        ("access_revoked", Some(AccessRevoked)),
        ("device_log_rollback", Some(DeviceLogRollback)),
        ("device_log_unavailable", Some(DeviceLogUnavailable)),
        ("ended_by_host", Some(EndedByHost)),
        // Unknown, and one that names this phone's own finding.
        ("<b>call 555-0100</b>", None),
        ("connection_lost", None),
    ] {
        let (manager, sink) = (ConnectionManager::default(), Arc::default());
        let t = FakeTransport::new();
        let reason = open(&manager, &t, &sink).await;
        *reason.lock().unwrap() = Some(told.to_string());
        t.drop_link();
        settle().await;
        let status = sink.last_state().unwrap();
        assert_eq!(status.state, ended(reported), "{told}");
        let wire = serde_json::to_value(&status).unwrap();
        assert_eq!(wire["state"], "ended");
        assert_eq!(wire["connection_id"], ID);
        match reported {
            Some(_) => assert_eq!(wire["reason"], told),
            None => assert!(wire["reason"].is_null(), "{wire}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_foreground_check_ends_a_session_that_no_longer_answers() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    open(&manager, &t, &sink).await;
    manager.resume_all();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(states(&sink), [LinkState::Connected], "it answered");

    t.set_reply(Reply::Hang);
    manager.resume_all();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(states(&sink), [LinkState::Connected, ended(LOST)]);
}

/// The relay closed the pipe: requests fail at once, the reason comes 2 s
/// later, and only then does the transport report itself closed.
#[tokio::test(start_paused = true)]
async fn a_check_while_the_pipe_closes_still_learns_the_reason() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    let reason = open(&manager, &t, &sink).await;
    t.close_quietly();
    manager.resume_all();
    settle().await;
    assert_eq!(states(&sink), [LinkState::Connected, ended(LOST)]);
    assert!(manager.get(ID).await.is_none());
    assert_eq!(
        t.closes.load(Ordering::SeqCst),
        0,
        "closing hides the reason"
    );

    tokio::time::sleep(Duration::from_secs(2)).await;
    *reason.lock().unwrap() = Some("device_revoked".into());
    t.drop_link();
    settle().await;
    let revoked = ended(Some(SessionEnd::DeviceRevoked));
    assert_eq!(states(&sink)[1..], [ended(LOST), revoked.clone()]);
    assert_eq!(manager.statuses()[0].state, revoked);
}

#[tokio::test(start_paused = true)]
async fn a_transport_that_never_closes_is_given_up_after_a_short_wait() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    open(&manager, &t, &sink).await;
    t.close_quietly();
    manager.resume_all();
    settle().await;
    assert_eq!(states(&sink), [LinkState::Connected, ended(LOST)]);
    tokio::time::sleep(REASON_WAIT + Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(t.closes.load(Ordering::SeqCst), 1);
    assert_eq!(states(&sink).len(), 2, "said once");
}

#[tokio::test(start_paused = true)]
async fn a_removed_session_reports_nothing_more() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    open(&manager, &t, &sink).await;
    manager.remove(ID).await.unwrap();
    t.drop_link();
    settle().await;
    assert_eq!(states(&sink), [LinkState::Connected]);
    assert_eq!(manager.statuses(), []);
}

#[tokio::test(start_paused = true)]
async fn an_ended_session_can_be_opened_again() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let t = FakeTransport::new();
    open(&manager, &t, &sink).await;
    t.drop_link();
    settle().await;
    open(&manager, &FakeTransport::new(), &sink).await;
    assert_eq!(
        states(&sink),
        [LinkState::Connected, ended(LOST), LinkState::Connected]
    );
    assert_eq!(sink.resumed_count(), 0, "the state change says it");
}

/// The id is reused, so the old session's end must not reach the new one.
#[tokio::test(start_paused = true)]
async fn a_replaced_session_is_closed_and_cannot_end_the_new_one() {
    let (manager, sink) = (ConnectionManager::default(), Arc::default());
    let (old, new) = (FakeTransport::new(), FakeTransport::new());
    open(&manager, &old, &sink).await;
    open(&manager, &new, &sink).await;
    assert_eq!(old.closes.load(Ordering::SeqCst), 1);
    old.drop_link();
    settle().await;
    assert_eq!(states(&sink), [LinkState::Connected, LinkState::Connected]);
    assert_eq!(sink.resumed_count(), 1, "the webview refetches");
    assert!(manager.get(ID).await.unwrap().transport.is_connected());
}

#[test]
fn a_failed_open_never_repeats_an_unknown_reason() {
    assert_eq!(ended_message("<b>x</b>"), "The session ended.");
    assert_ne!(ended_message("device_revoked"), ended_message("nope"));
}
