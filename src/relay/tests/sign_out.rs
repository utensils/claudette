//! Sign out against a relay that, like the real one, refuses a revoked
//! device's tokens and closes its socket with the append (§6.5, #1421).
//! The device leaves only on what it verified itself: the relay's reply
//! naming the entry it signed, which extends its pin.

use std::sync::Arc;
use std::time::Duration;

use super::control::{Device, device_bytes, join, relaunch, root, wait_for};
use super::fake::{FakePhoenix, SelfRevoke};
use super::fake_pages::ListGate;
use crate::db::Database;
use crate::relay::control::{ConnectionView, RelayPhase, RemovalOffer, StopView, revoked_in_pin};
use crate::relay::device_log::{RevokeReason, VerifiedLog};
use crate::relay::encoding::b64;

fn log_len(phoenix: &FakePhoenix, d: &Device) -> usize {
    let account = uuid::Uuid::parse_str(&d.control.status().account.unwrap().account_id).unwrap();
    phoenix.relay.lock().accounts[&account].1.len()
}

/// Whether the relay's log lists `device` as active in `a`'s account.
fn active(phoenix: &FakePhoenix, a: &Device, device: &[u8; 32]) -> bool {
    let account = uuid::Uuid::parse_str(&a.control.status().account.unwrap().account_id).unwrap();
    let log = phoenix.relay.lock().accounts[&account].1.clone();
    VerifiedLog::verify(account, &log)
        .unwrap()
        .state()
        .active_device(device)
        .is_some()
}

/// The pushes a device sent on its own topic.
fn pushes_from(phoenix: &FakePhoenix, device: &[u8; 32]) -> usize {
    let topic = format!("device:{}", b64(device));
    let st = phoenix.relay.lock();
    st.pushes.iter().filter(|(t, _, _)| *t == topic).count()
}

fn own_pins(d: &Device) -> usize {
    Database::open(&d.db_path)
        .unwrap()
        .relay_own_pins()
        .unwrap()
        .len()
}

/// The device left its account and replaced its key, and a late
/// `device_revoked` push does not disturb that.
async fn assert_signed_out(d: &Device, old_device_id: &str) {
    for settle in [Duration::ZERO, Duration::from_millis(300)] {
        tokio::time::sleep(settle).await;
        let s = d.control.status();
        assert_eq!(s.phase, RelayPhase::SignedOut, "{s:?}");
        assert!(s.account.is_none());
        assert!(s.error.is_none(), "{:?}", s.error);
        assert!(s.stop_reason.is_none(), "{:?}", s.stop_reason);
        assert!(!s.local_account);
        assert_ne!(
            s.device_id.as_deref(),
            Some(old_device_id),
            "the key is replaced"
        );
        assert!(s.device_id.is_some());
    }
    assert_eq!(own_pins(d), 0);
}

#[tokio::test]
async fn sign_out_completes_when_the_relay_closes_the_socket() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5151515151515151").await;
    let b = join(&phoenix, &a, "5252525252525252", "Laptop").await;
    let before = b.control.status();
    let b_id = device_bytes(&before);

    b.control.sign_out().await.unwrap();

    assert!(!active(&phoenix, &a, &b_id), "B is revoked in the log");
    assert_signed_out(&b, before.device_id.as_deref().unwrap()).await;
    // The other device still works.
    a.control.create_ticket(false).await.unwrap();
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// The entry was acknowledged and pinned but the wipe never began, and
/// the client is still running. The relay refuses the device by now, so
/// signing out again must finish from the pin alone and must not append
/// again. A wipe that began and failed is in `leave_keychain`.
#[tokio::test]
async fn a_half_finished_sign_out_finishes_without_the_relay() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5353535353535353").await;
    let b = join(&phoenix, &a, "5454545454545454", "Laptop").await;
    let before = b.control.status();
    let b_id = device_bytes(&before);

    // The first half only: the append and its acknowledgement.
    let client = b.control.client_for_test().unwrap();
    client
        .revoke_device(b_id, RevokeReason::Retired)
        .await
        .unwrap();
    assert!(revoked_in_pin(&client));
    drop(client);
    let s = wait_for(&b.control, "B offline", |s| {
        s.connection != ConnectionView::Connected
    })
    .await;
    assert_eq!(s.phase, RelayPhase::Enrolled, "nothing is wiped yet");
    assert_eq!(own_pins(&b), 1);
    assert!(phoenix.relay.lock().revoked_devices.contains(&b_id));
    let appended = log_len(&phoenix, &a);
    let pushes = pushes_from(&phoenix, &b_id);

    b.control.sign_out().await.unwrap();

    assert_signed_out(&b, before.device_id.as_deref().unwrap()).await;
    assert_eq!(log_len(&phoenix, &a), appended);
    assert_eq!(
        pushes_from(&phoenix, &b_id),
        pushes,
        "the refused device asked the relay nothing"
    );
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// After a restart the client takes no own account from a pin that shows
/// this device revoked, so there is nothing to sign out of and the pin and
/// the retired key stay. The key cannot join the account again (§6.3 rule
/// 7), so the removal is offered outright; it runs only when the user
/// confirms, and then the device can join.
#[tokio::test]
async fn after_a_restart_an_acknowledged_sign_out_offers_the_removal() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5858585858585858").await;
    let b = join(&phoenix, &a, "5959595959595959", "Laptop").await;
    let before = b.control.status();
    let client = b.control.client_for_test().unwrap();
    client
        .revoke_device(device_bytes(&before), RevokeReason::Retired)
        .await
        .unwrap();
    drop(client);
    b.control.shutdown().await;

    let again = relaunch(&phoenix, &b, "Laptop");
    again.start_if_enrolled().await.unwrap();
    let s = again.status();
    assert_eq!(s.phase, RelayPhase::SignedOut);
    assert!(s.local_account);
    assert_eq!(s.removal_offer, Some(RemovalOffer::SignOutUnfinished));
    assert_eq!(
        s.device_id, before.device_id,
        "the retired key is still here"
    );
    assert_eq!(own_pins(&b), 1);

    // What joining again does before the removal: the relay refuses the key.
    let ticket = a.control.create_ticket(false).await.unwrap();
    let err = again.redeem(&ticket.ticket.code).await.unwrap_err();
    assert_eq!(err.code, "device_known", "{err:?}");
    assert_eq!(own_pins(&b), 1, "nothing is deleted without the user");

    again.remove_here().await.unwrap();
    let s = again.status();
    assert!(!s.local_account);
    assert_eq!(s.removal_offer, None);
    assert!(s.error.is_none(), "{:?}", s.error);
    assert_eq!(own_pins(&b), 0);
    again.set_url(phoenix.relay.origin.as_str()).await.unwrap();
    again.set_enabled(true).await.unwrap();
    assert_ne!(again.status().device_id, before.device_id, "a new key");
    let ticket = a.control.create_ticket(false).await.unwrap();
    again.redeem(&ticket.ticket.code).await.unwrap();
    again.shutdown().await;
    a.control.shutdown().await;
}

/// The revoke was appended and its reply lost, then the app restarted. The
/// pin still lists this device, so the client is enrolled, and the relay
/// refuses it. That is the relay's word only: the removal is offered, and
/// key, pin and account stay until the user confirms.
#[tokio::test]
async fn after_a_restart_an_unanswered_sign_out_offers_the_removal() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5c5c5c5c5c5c5c5c").await;
    let b = join(&phoenix, &a, "5d5d5d5d5d5d5d5d", "Laptop").await;
    let before = b.control.status();
    assert_eq!(before.removal_offer, None);
    phoenix.relay.lock().self_revoke = SelfRevoke::Unacked;
    b.control.sign_out().await.unwrap_err();
    // In the same run, too.
    wait_for(&b.control, "the offer", |s| {
        s.removal_offer == Some(RemovalOffer::Refused)
    })
    .await;
    b.control.shutdown().await;

    let again = relaunch(&phoenix, &b, "Laptop");
    again.start_if_enrolled().await.unwrap();
    let s = wait_for(&again, "refused as revoked", |s| {
        s.stop_reason == Some(StopView::DeviceRevoked)
    })
    .await;
    assert_eq!(s.phase, RelayPhase::Enrolled);
    assert_eq!(s.removal_offer, Some(RemovalOffer::Refused));
    assert_eq!(s.device_id, before.device_id);
    assert_eq!(own_pins(&b), 1);

    // Joining again with the kept key is refused.
    let ticket = a.control.create_ticket(false).await.unwrap();
    let err = again.redeem(&ticket.ticket.code).await.unwrap_err();
    assert_eq!(err.code, "device_known", "{err:?}");

    again.remove_here().await.unwrap();
    assert_eq!(own_pins(&b), 0);
    assert_eq!(again.status().removal_offer, None);
    again.shutdown().await;
    a.control.shutdown().await;
}

/// The cut after a self-revoke waits for that device's own reply, whatever
/// other sockets push meanwhile, and the other devices then hear of the new
/// log without asking.
#[tokio::test]
async fn another_devices_push_does_not_cut_a_device_before_its_reply() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5e5e5e5e5e5e5e5e").await;
    let b = join(&phoenix, &a, "5f5f5f5f5f5f5f5f", "Laptop").await;
    let before = b.control.status();
    let gate = Arc::new(ListGate::default());
    phoenix.relay.lock().reply_gate = Some(("device_log_append", Arc::clone(&gate)));

    let leaving = tokio::spawn({
        let control = Arc::clone(&b.control);
        async move { control.sign_out().await }
    });
    gate.arrived.notified().await;
    a.control.create_ticket(false).await.unwrap();
    assert!(
        !phoenix
            .relay
            .lock()
            .revoked_devices
            .contains(&device_bytes(&before))
    );
    assert_eq!(a.control.status().devices.len(), 2, "A knows nothing yet");
    gate.release.notify_one();

    leaving.await.unwrap().unwrap();
    assert_signed_out(&b, before.device_id.as_deref().unwrap()).await;
    wait_for(&a.control, "A told that B left", |s| s.devices.len() == 1).await;
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// The relay's word is not evidence. It closes the socket and refuses the
/// device, but the device holds no reply naming the entry it signed, so
/// its verified log does not show the revocation: the account, the pin
/// and the key stay, on the first try and on a retry.
#[tokio::test]
async fn a_relay_that_only_says_revoked_keeps_the_account() {
    for mode in [
        SelfRevoke::Unacked,
        SelfRevoke::WrongHead,
        SelfRevoke::WrongSeq,
        SelfRevoke::Pretended,
    ] {
        let phoenix = FakePhoenix::start().await;
        let a = root(&phoenix, "5555555555555555").await;
        let b = join(&phoenix, &a, "5656565656565656", "Laptop").await;
        let before = b.control.status();
        let b_id = device_bytes(&before);
        let client = b.control.client_for_test().unwrap();
        phoenix.relay.lock().self_revoke = mode;

        for attempt in 0..2 {
            let err = b.control.sign_out().await.unwrap_err();
            let s = wait_for(&b.control, "B offline", |s| {
                s.connection != ConnectionView::Connected
            })
            .await;
            let at = format!("{mode:?}, attempt {attempt}: {err:?}");
            assert_eq!(s.phase, RelayPhase::Enrolled, "{at}");
            assert!(s.account.is_some(), "{at}");
            assert!(s.local_account, "{at}");
            assert_eq!(s.device_id, before.device_id, "the key stays ({at})");
            assert_eq!(own_pins(&b), 1, "{at}");
            assert!(!revoked_in_pin(&client), "{at}");
        }
        assert!(phoenix.relay.lock().revoked_devices.contains(&b_id));
        // Only `Pretended` appended nothing.
        assert_eq!(
            active(&phoenix, &a, &b_id),
            mode == SelfRevoke::Pretended,
            "{mode:?}"
        );
        b.control.shutdown().await;
        a.control.shutdown().await;
    }
}

/// The accepted limit of §6.5: the reply is the relay's claim. A relay
/// that names the entry this device signed without appending it gets the
/// device to sign out while the account still lists it. The key is
/// destroyed, so the cost is a stale active device that another device
/// can revoke. Pinned here so a change to this is deliberate.
#[tokio::test]
async fn a_relay_that_acknowledges_without_appending_still_signs_the_device_out() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5a5a5a5a5a5a5a5a").await;
    let b = join(&phoenix, &a, "5b5b5b5b5b5b5b5b", "Laptop").await;
    let before = b.control.status();
    let b_id = device_bytes(&before);
    phoenix.relay.lock().self_revoke = SelfRevoke::AckedUnappended;

    b.control.sign_out().await.unwrap();

    assert_signed_out(&b, before.device_id.as_deref().unwrap()).await;
    assert!(active(&phoenix, &a, &b_id), "the account still lists B");
    b.control.shutdown().await;
    a.control.shutdown().await;
}

/// §6.3 rule 8 (#1416): the last active device cannot revoke itself. The
/// relay refuses the entry and nothing is forgotten.
#[tokio::test]
async fn the_only_device_cannot_sign_out() {
    let phoenix = FakePhoenix::start().await;
    let a = root(&phoenix, "5757575757575757").await;
    let before = a.control.status();
    let a_id = device_bytes(&before);

    let err = a.control.sign_out().await.unwrap_err();

    assert_eq!(err.code, "device_log_invalid", "{err:?}");
    let s = a.control.status();
    assert_eq!(s.phase, RelayPhase::Enrolled);
    assert_eq!(s.device_id, before.device_id);
    assert_eq!(own_pins(&a), 1);
    assert!(active(&phoenix, &a, &a_id));
    assert!(!phoenix.relay.lock().revoked_devices.contains(&a_id));
    a.control.shutdown().await;
}
