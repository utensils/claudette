//! Actions taken while the control socket is still joining (#1361): the
//! control waits for the joins instead of failing with `not_connected`,
//! and does not wait where waiting cannot help.
//!
//! No test depends on wall-clock time: the fake holds the joins behind a
//! gate, and where the wait itself is measured the clock is paused.

use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use futures_util::poll;
use tokio::sync::watch;

use super::control::{device, device_bytes, join, relaunch, root, wait_for};
use super::fake::FakePhoenix;
use crate::relay::RelayError;
use crate::relay::channels::{ConnectionState, StopReason};
use crate::relay::control::{RelayControl, RelayPhase, code};
use crate::relay::device_log::RevokeReason;
use crate::relay::encoding::b64;
use crate::relay::enrol::UserConfirmed;

/// `JOIN_WAIT` of `control/joined.rs`.
const JOIN_WAIT: Duration = Duration::from_secs(5);

/// Hold every join from now on, until the sender says true.
fn hold_joins(phoenix: &FakePhoenix) -> watch::Sender<bool> {
    let (open, gate) = watch::channel(false);
    phoenix.relay.lock().join_gate = Some(gate);
    open
}

/// Run `action` with the joins held: it must still be waiting after a push
/// made later was refused, so it sent nothing itself. Then let the joins
/// through and return its result.
async fn through_the_joins<T>(
    control: &RelayControl,
    open: &watch::Sender<bool>,
    action: impl Future<Output = T>,
) -> T {
    let mut action = pin!(action);
    assert!(poll!(action.as_mut()).is_pending());
    // The socket task handles pushes in order.
    let client = control.client_for_test().unwrap();
    assert_eq!(
        client.push("probe", serde_json::json!({})).await,
        Err(RelayError::NotConnected),
        "still joining"
    );
    assert!(poll!(action.as_mut()).is_pending(), "it did not wait");
    open.send_replace(true);
    action.await
}

#[tokio::test]
async fn a_ticket_asked_for_right_after_sign_in_waits_for_the_joins() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let open = hold_joins(&phoenix);
    let a = device(&phoenix, "c1c1c1c1c1c1c1c1", "Studio Mac");
    a.control.start().await.unwrap();
    a.control
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();

    through_the_joins(&a.control, &open, a.control.create_ticket(false))
        .await
        .unwrap();

    assert!(a.control.status().error.is_none());
    a.control.shutdown().await;
}

/// The same at the next launch, for other actions that go over the socket.
#[tokio::test]
async fn actions_right_after_a_launch_wait_for_the_joins() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c2c2c2c2c2c2c2c2").await;
    let b = join(&phoenix, &a, "d2d2d2d2d2d2d2d2", "Laptop").await;
    let c = join(&phoenix, &a, "d3d3d3d3d3d3d3d3", "Tablet").await;
    let b_id = b64(&device_bytes(&b.control.status()));
    let c_id = b64(&device_bytes(&c.control.status()));
    b.control.shutdown().await;
    c.control.shutdown().await;
    a.control.shutdown().await;

    // Connecting asks the relay, which answers that B is offline.
    phoenix.relay.lock().sockets.clear();
    let open = hold_joins(&phoenix);
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();
    let Err(err) = through_the_joins(&again, &open, again.connect_to(&b_id)).await else {
        panic!("B is offline");
    };
    assert_eq!(err.code, "device_offline", "{err:?}");
    again.shutdown().await;

    let open = hold_joins(&phoenix);
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();
    let revoke = again.revoke_device(&b_id, RevokeReason::Retired);
    through_the_joins(&again, &open, revoke).await.unwrap();
    again.shutdown().await;

    // Sign out would otherwise look refused and offer the local removal.
    let open = hold_joins(&phoenix);
    let again = relaunch(&phoenix, &c, "Tablet");
    again.start_if_enrolled().await.unwrap();
    through_the_joins(&again, &open, again.sign_out())
        .await
        .unwrap();
    assert_ne!(again.status().device_id.as_deref(), Some(c_id.as_str()));
    again.shutdown().await;
}

/// A click while the socket is reconnecting: the request the user answers
/// is not used up by a push that could not be sent.
#[tokio::test]
async fn approving_while_the_socket_rejoins_waits_for_it() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c6c6c6c6c6c6c6c6").await;
    let ticket = a.control.create_ticket(false).await.unwrap();
    let b = device(&phoenix, "d6d6d6d6d6d6d6d6", "Laptop");
    b.control.start().await.unwrap();
    b.control.redeem(&ticket.ticket.code).await.unwrap();
    let s = wait_for(&a.control, "request", |s| !s.requests.is_empty()).await;
    let (enrolment, asking) = (
        s.requests[0].enrolment_id.to_string(),
        b64(&s.requests[0].device_id),
    );

    let open = hold_joins(&phoenix);
    phoenix.drop_all();
    wait_for(&a.control, "A rejoining", |s| !s.ready).await;
    let approve =
        a.control
            .approve_request(&enrolment, &asking, UserConfirmed::fingerprints_match());
    through_the_joins(&a.control, &open, approve).await.unwrap();

    wait_for(&b.control, "confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// The relay is turned off, or off and on again, while an action waits:
/// the action does not run, and its error reaches its caller only.
#[tokio::test]
async fn an_action_whose_relay_went_away_leaves_no_error_behind() {
    for (on_again, expected) in [(false, code::RELAY_DISABLED), (true, code::NOT_CONNECTED)] {
        let phoenix = FakePhoenix::start().await;
        let a = root(&phoenix, "c7c7c7c7c7c7c7c7").await;
        a.control.shutdown().await;
        let open = hold_joins(&phoenix);
        let again = relaunch(&phoenix, &a, "Studio Mac");
        again.start_if_enrolled().await.unwrap();
        let mut action = pin!(again.create_ticket(false));
        assert!(poll!(action.as_mut()).is_pending());

        again.set_enabled(false).await.unwrap();
        if on_again {
            again.set_enabled(true).await.unwrap();
        }
        let err = action.await.unwrap_err();

        assert_eq!(err.code, expected, "{err:?}");
        let s = again.status();
        assert!(s.error.is_none(), "{:?}", s.error);
        assert!(s.ticket.is_none());
        open.send_replace(true);
        again.shutdown().await;
    }
}

/// A socket the relay stopped for good never joins, so nothing waits for
/// it: the paused clock, which only moves on by waiting, stands still.
#[tokio::test]
async fn a_stopped_socket_is_not_waited_for() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c4c4c4c4c4c4c4c4").await;
    // Unannounced: after a `device_revoked` push the control drops the
    // socket itself, and there would be none to find stopped.
    phoenix
        .relay
        .lock()
        .cut_off_unannounced(&device_bytes(&a.control.status()));
    wait_for(&a.control, "A stopped", |s| {
        s.stop_reason.is_some() && !s.ready
    })
    .await;
    let client = a.control.client_for_test().unwrap();
    let state = client.connection_state().await.expect("a socket");
    assert_eq!(
        *state.borrow(),
        ConnectionState::Stopped(StopReason::DeviceRevoked)
    );

    tokio::time::pause();
    let asked = tokio::time::Instant::now();
    let err = a.control.create_ticket(false).await.unwrap_err();
    assert!(asked.elapsed() < JOIN_WAIT, "it waited");
    tokio::time::resume();

    assert!(
        [code::NOT_CONNECTED, code::CLOSED].contains(&err.code.as_str()),
        "{err:?}"
    );
    a.control.shutdown().await;
}

/// Joins that never complete: the wait ends and the action reports its own
/// error.
#[tokio::test]
async fn the_wait_for_the_joins_is_bounded() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c5c5c5c5c5c5c5c5").await;
    a.control.shutdown().await;
    let open = hold_joins(&phoenix);
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();

    tokio::time::pause();
    let asked = tokio::time::Instant::now();
    let err = again.create_ticket(false).await.unwrap_err();
    assert!(asked.elapsed() >= JOIN_WAIT, "it gave up early");
    tokio::time::resume();

    assert_eq!(err.code, code::NOT_CONNECTED, "{err:?}");
    open.send_replace(true);
    again.shutdown().await;
}

/// Input that can be checked here is refused without waiting.
#[tokio::test]
async fn bad_input_is_refused_before_the_wait() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c8c8c8c8c8c8c8c8").await;
    a.control.shutdown().await;
    let open = hold_joins(&phoenix);
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();
    let good = "0190f5a6-0000-7000-8000-000000000001";

    // One poll each: an action that waited would still be pending.
    macro_rules! refused_at_once {
        ($action:expr) => {{
            let answer = poll!(pin!($action));
            let std::task::Poll::Ready(Err(e)) = answer else {
                panic!("{} waited", stringify!($action));
            };
            assert_eq!(e.code, code::INVALID_REQUEST, stringify!($action));
        }};
    }
    refused_at_once!(again.team_rename("x", "n"));
    refused_at_once!(again.team_leave("x"));
    refused_at_once!(again.team_remove_member(good, "x"));
    refused_at_once!(again.team_share_device("x", true));
    refused_at_once!(again.team_invite_link(good, Some("king")));
    refused_at_once!(again.team_invite_account(good, "x", None));
    refused_at_once!(again.team_accept_invite("x"));
    refused_at_once!(again.team_decline_invite("x"));
    refused_at_once!(again.contact_reverify("x", "1"));
    refused_at_once!(again.contact_forget_binding("x", "1"));
    let link = poll!(pin!(again.team_redeem_link("not a link")));
    assert!(matches!(link, std::task::Poll::Ready(Err(_))));
    open.send_replace(true);
    again.shutdown().await;
}
