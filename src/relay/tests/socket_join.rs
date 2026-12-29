//! Actions taken while the control socket is still joining (#1361): the
//! control waits for the joins instead of failing with `not_connected`,
//! and does not wait where waiting cannot help.

use std::time::Duration;

use super::control::{device, device_bytes, join, relaunch, root, wait_for};
use super::fake::FakePhoenix;
use crate::relay::control::{ConnectionView, RelayPhase, code};
use crate::relay::device_log::RevokeReason;
use crate::relay::encoding::b64;
use crate::relay::enrol::UserConfirmed;

const JOIN_DELAY: Duration = Duration::from_millis(400);

#[tokio::test]
async fn a_ticket_asked_for_right_after_sign_in_waits_for_the_joins() {
    let phoenix = FakePhoenix::start().await;
    {
        let mut st = phoenix.relay.lock();
        st.invites.insert("ABCD2345".into());
        st.join_delay = Some(JOIN_DELAY);
    }
    let a = device(&phoenix, "c1c1c1c1c1c1c1c1", "Studio Mac");
    a.control.start().await.unwrap();
    a.control
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    assert!(!a.control.status().ready, "still joining");

    a.control.create_ticket(false).await.unwrap();

    assert!(a.control.status().error.is_none());
    a.control.shutdown().await;
}

/// The same at the next launch, for every other kind of action that goes
/// over the socket.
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
    phoenix.relay.lock().join_delay = Some(JOIN_DELAY);

    // Connecting asks the relay, which answers that B is offline.
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();
    assert!(!again.status().ready, "still joining");
    let Err(err) = again.connect_to(&b_id).await else {
        panic!("B is offline");
    };
    assert_eq!(err.code, "device_offline", "{err:?}");
    again.shutdown().await;

    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();
    assert!(!again.status().ready, "still joining");
    again
        .revoke_device(&b_id, RevokeReason::Retired)
        .await
        .unwrap();
    again.shutdown().await;

    // Sign out would otherwise look refused and offer the local removal.
    let again = relaunch(&phoenix, &c, "Tablet");
    again.start_if_enrolled().await.unwrap();
    assert!(!again.status().ready, "still joining");
    again.sign_out().await.unwrap();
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
    let r = &s.requests[0];

    phoenix.relay.lock().join_delay = Some(JOIN_DELAY);
    phoenix.drop_all();
    wait_for(&a.control, "A rejoining", |s| !s.ready).await;
    a.control
        .approve_request(
            &r.enrolment_id.to_string(),
            &b64(&r.device_id),
            UserConfirmed::fingerprints_match(),
        )
        .await
        .unwrap();

    wait_for(&b.control, "confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// A socket the relay stopped for good never joins: the answer is
/// immediate, with the same codes as before.
#[tokio::test]
async fn a_stopped_socket_is_not_waited_for() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c4c4c4c4c4c4c4c4").await;
    let b = join(&phoenix, &a, "d4d4d4d4d4d4d4d4", "Laptop").await;
    let b_id = b64(&device_bytes(&b.control.status()));
    a.control
        .revoke_device(&b_id, RevokeReason::Lost)
        .await
        .unwrap();
    wait_for(&b.control, "B stopped", |s| {
        s.connection == ConnectionView::Offline
    })
    .await;

    let asked = tokio::time::Instant::now();
    let err = b.control.create_ticket(false).await.unwrap_err();
    assert!(
        [code::NOT_CONNECTED, code::CLOSED].contains(&err.code.as_str()),
        "{err:?}"
    );
    assert!(asked.elapsed() < Duration::from_secs(2), "it waited");
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// Joins that never complete: the wait ends and the action reports its own
/// error.
#[tokio::test]
async fn the_wait_for_the_joins_is_bounded() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "c5c5c5c5c5c5c5c5").await;
    a.control.shutdown().await;
    phoenix.relay.lock().join_delay = Some(Duration::from_secs(60));
    let again = relaunch(&phoenix, &a, "Studio Mac");
    again.start_if_enrolled().await.unwrap();

    let err = tokio::time::timeout(Duration::from_secs(10), again.create_ticket(false))
        .await
        .expect("bounded")
        .unwrap_err();
    assert_eq!(err.code, code::NOT_CONNECTED, "{err:?}");
    again.shutdown().await;
}
