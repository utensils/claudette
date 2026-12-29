//! A device whose key reached an account's log without this device ever
//! pinning that account (#1160): the relay refuses to enrol the key again
//! (`device_known`, §6.4), and "Remove relay from this device" is the way
//! out, so it must be offered.

use std::sync::Arc;

use super::control::{Device, device, relaunch, root, wait_for};
use super::fake::FakePhoenix;
use crate::relay::control::{RelayControl, RelayPhase};
use crate::relay::encoding::b64;
use crate::relay::enrol::UserConfirmed;

/// A shows a code, B redeems it on `control`, and A approves B.
async fn redeem_and_approve(a: &Device, b: &Arc<RelayControl>) {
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
}

/// Another try is refused with `device_known`, and the refusal offers the
/// removal.
async fn assert_refused_and_offered(a: &Device, b: &Arc<RelayControl>) {
    let ticket = a.control.create_ticket(false).await.unwrap();
    let err = b.redeem(&ticket.ticket.code).await.unwrap_err();
    assert_eq!(err.code, "device_known", "{err:?}");
    let s = b.status();
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert!(s.account.is_none());
    assert!(s.local_account, "the removal is offered");
}

/// B quits after A approved it and before its user confirmed the account.
/// After the restart B joins again: refused, removed here, and then it
/// joins with a new key.
#[tokio::test]
async fn an_approved_device_that_quit_before_confirming_can_start_over() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "a1a1a1a1a1a1a1a1").await;
    let b = device(&phoenix, "b1b1b1b1b1b1b1b1", "Laptop");
    b.control.start().await.unwrap();
    redeem_and_approve(&a, &b.control).await;
    wait_for(&b.control, "confirm", |s| {
        s.phase == RelayPhase::ConfirmAccount
    })
    .await;
    b.control.shutdown().await;

    let again = relaunch(&phoenix, &b, "Laptop");
    again.start().await.unwrap();
    let before = again.status();
    assert_eq!(before.phase, RelayPhase::SignedOut);
    assert!(!before.local_account, "nothing was refused yet");
    assert_refused_and_offered(&a, &again).await;

    // Turning the relay off and on keeps the key, so it keeps the offer.
    again.set_enabled(false).await.unwrap();
    assert!(again.status().local_account);

    again.remove_here().await.unwrap();
    assert!(!again.status().local_account);
    again.set_url(phoenix.relay.origin.as_str()).await.unwrap();
    again.set_enabled(true).await.unwrap();
    let s = again.status();
    assert_ne!(s.device_id, before.device_id, "a new key");
    redeem_and_approve(&a, &again).await;
    wait_for(&again, "confirm", |s| s.phase == RelayPhase::ConfirmAccount).await;
    again
        .confirm_account(Some(UserConfirmed::fingerprints_match()))
        .await
        .unwrap();
    wait_for(&again, "joined", |s| s.ready).await;
    again.shutdown().await;
    a.control.shutdown().await;
}

/// The other ways to the same place: the user cancelled or refused the
/// account fingerprint after the approval. The offer belongs to that relay
/// only.
#[tokio::test]
async fn a_refused_account_leaves_a_known_key_and_a_way_out() {
    for cancel in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let a = root(&phoenix, "a2a2a2a2a2a2a2a2").await;
        let b = device(&phoenix, "b2b2b2b2b2b2b2b2", "Laptop");
        b.control.start().await.unwrap();
        redeem_and_approve(&a, &b.control).await;
        wait_for(&b.control, "confirm", |s| {
            s.phase == RelayPhase::ConfirmAccount
        })
        .await;
        if cancel {
            b.control.cancel_flow().await;
        } else {
            b.control.confirm_account(None).await.unwrap_err();
        }
        assert_refused_and_offered(&a, &b.control).await;

        b.control.set_enabled(false).await.unwrap();
        b.control
            .set_url("https://other.example.com")
            .await
            .unwrap();
        assert!(
            !b.control.status().local_account,
            "another relay has its own key"
        );
        b.control.shutdown().await;
        a.control.shutdown().await;
    }
}
