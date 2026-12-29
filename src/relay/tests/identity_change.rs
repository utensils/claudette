//! A rewritten account root seen through incremental fetches (§6.6,
//! §6.7, #1149): with a pin of two or more entries the client asks the
//! relay from its pinned head and never sees entry 0, so the rewrite
//! first looks like a fork or a rollback.

use std::time::Duration;

use uuid::Uuid;

use super::client::{Device, add_record, ready_host_a};
use super::fake::FakePhoenix;
use super::{device_a, device_b, device_c, device_mallory};
use crate::relay::RelayClient;
use crate::relay::device_log::{LogEntry, TrustError, VerifiedLog};
use crate::relay::error::RelayError;
use crate::relay::session::{GuestStatus, PeerHead, Signaling};

fn serve(phoenix: &FakePhoenix, account: Uuid, log: &[LogEntry]) {
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(account, log.to_vec());
}

/// A valid log of `len` entries rooted at Mallory's key.
fn rewritten(account: Uuid, len: usize) -> Vec<LogEntry> {
    let m = device_mallory();
    let mut log = vec![add_record(account, &m, &m, 0, [0; 32], "Studio Mac")];
    for (i, d) in [device_b(), device_c()].iter().enumerate().take(len - 1) {
        let prev = log[i].hash();
        log.push(add_record(account, &m, d, i as u64 + 1, prev, "Laptop"));
    }
    log
}

/// Host A, its own account pinned with two entries (A, then C), and the
/// genuine log.
async fn two_entry_own_pin(phoenix: &FakePhoenix) -> (Device, Uuid, Vec<LogEntry>) {
    let (a, account) = ready_host_a(phoenix, "i1i1i1i1i1i1i1i1").await;
    let mut log = a
        .client
        .own_pin()
        .unwrap()
        .unwrap()
        .log()
        .entries()
        .to_vec();
    let prev = log[0].hash();
    log.push(add_record(account, &device_a(), &device_c(), 1, prev, "C"));
    serve(phoenix, account, &log);
    assert_eq!(a.client.refresh_own_log().await.unwrap().head().0, 1);
    (a, account, log)
}

/// Another account rooted at C with B as its second device, pinned on
/// `client` with both entries.
fn pin_other_account(client: &RelayClient, phoenix: &FakePhoenix) -> (Uuid, Vec<LogEntry>) {
    let other = Uuid::parse_str("0190f5a2-0000-7000-8000-00000000c0de").unwrap();
    let c = device_c();
    let e0 = add_record(other, &c, &c, 0, [0; 32], "Kim's Mac");
    let e1 = add_record(other, &c, &device_b(), 1, e0.hash(), "Kim's iPad");
    let log = vec![e0, e1];
    client
        .inner
        .pins
        .pin_first(&VerifiedLog::verify(other, &log).unwrap(), false, None)
        .unwrap();
    serve(phoenix, other, &log);
    (other, log)
}

fn is_change_to_mallory(e: &RelayError, account: Uuid, pinned: &str) -> bool {
    matches!(e, RelayError::Trust(TrustError::IdentityChanged {
        account_id, pinned_fingerprint, served_fingerprint,
    }) if *account_id == account
        && pinned_fingerprint == pinned
        && *served_fingerprint == device_mallory().public_identity().fingerprint)
}

/// The own account's root is rewritten: an identity change with both
/// fingerprints, whether the new log is shorter than the pin (nothing is
/// served from the pinned head), as long, or longer. The pin is kept.
#[tokio::test]
async fn a_rewritten_own_root_is_an_identity_change() {
    let phoenix = FakePhoenix::start().await;
    let (a, account, _) = two_entry_own_pin(&phoenix).await;
    let pin = a.client.own_pin().unwrap().unwrap();
    for len in 1..=3 {
        serve(&phoenix, account, &rewritten(account, len));
        let e = a.client.refresh_own_log().await.unwrap_err();
        assert!(
            is_change_to_mallory(&e, account, &pin.log().account_fingerprint()),
            "{len} entries: {e:?}"
        );
        assert_eq!(e.code(), Some("identity_changed"));
        assert_eq!(a.client.own_pin().unwrap().unwrap(), pin, "pin kept");
    }
    a.client.shutdown().await;
}

/// The same for another account's log. A live session of one of its
/// devices is no longer covered by a verified identity (§11.5).
#[tokio::test]
async fn a_rewritten_root_of_another_account_is_an_identity_change() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "i2i2i2i2i2i2i2i2").await;
    let (other, _) = pin_other_account(&a.client, &phoenix);
    let guest = device_b().public_identity().ed25519_public;
    assert_eq!(
        Signaling::guest_status(&a.client, other, guest).await,
        GuestStatus::Active
    );
    let pinned = device_c().public_identity().fingerprint.clone();
    for len in 1..=3 {
        serve(&phoenix, other, &rewritten(other, len));
        let e = a.client.check_account(other).await.unwrap_err();
        assert!(is_change_to_mallory(&e, other, &pinned), "{len}: {e:?}");
        assert_eq!(
            Signaling::guest_status(&a.client, other, guest).await,
            GuestStatus::IdentityChanged
        );
    }
    let pin = a.client.pin(other).unwrap().unwrap();
    assert_eq!(pin.root(), device_c().public_identity().ed25519_public);
    a.client.shutdown().await;
}

/// The full fetch only ever explains a refusal: what it cannot prove to be
/// another root stays the fork or rollback it was.
#[tokio::test]
async fn only_a_verified_other_root_is_an_identity_change() {
    let phoenix = FakePhoenix::start().await;
    let (a, account, log) = two_entry_own_pin(&phoenix).await;
    let rollback = RelayError::Trust(TrustError::Rollback {
        pinned_seq: 1,
        served_seq: None,
    });
    let fork = RelayError::Trust(TrustError::Fork { seq: 1 });

    // The same root, shortened or forked.
    serve(&phoenix, account, &log[..1]);
    assert_eq!(a.client.refresh_own_log().await.unwrap_err(), rollback);
    let forked = add_record(account, &device_a(), &device_b(), 1, log[0].hash(), "B");
    serve(&phoenix, account, &[log[0].clone(), forked]);
    assert_eq!(a.client.refresh_own_log().await.unwrap_err(), fork);

    // Another root in a log that does not verify: a root record whose
    // signature is broken, and a good root with a bad entry after it.
    let mut unsigned = rewritten(account, 2);
    unsigned[0].signature[0] ^= 1;
    serve(&phoenix, account, &unsigned);
    assert_eq!(a.client.refresh_own_log().await.unwrap_err(), fork);
    let mut broken = rewritten(account, 2);
    broken[1].signature[0] ^= 1;
    serve(&phoenix, account, &broken);
    assert_eq!(a.client.refresh_own_log().await.unwrap_err(), fork);
    a.client.shutdown().await;
}

/// A guest reports a head the relay answers with another root: told apart
/// from a rollback, and from an account that is simply not pinned.
#[tokio::test]
async fn a_hello_head_answered_with_another_root_is_a_root_change() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = ready_host_a(&phoenix, "i4i4i4i4i4i4i4i4").await;
    let (other, log) = pin_other_account(&a.client, &phoenix);
    let c = device_c();
    let newer = add_record(other, &c, &device_a(), 2, log[1].hash(), "New");
    serve(&phoenix, other, &rewritten(other, 3));
    let r = Signaling::check_peer_head(&a.client, other, 2, newer.hash()).await;
    assert!(matches!(r, PeerHead::RootChanged(_)), "{r:?}");
    assert!(!r.allows_session());
    assert_eq!(r.refusal_reason(), Some("access_revoked"));
    a.client.shutdown().await;
}

/// The own log's problem reaches the UI as `identity_changed`.
#[tokio::test]
async fn the_client_is_not_ready_while_the_own_root_is_rewritten() {
    let phoenix = FakePhoenix::start().await;
    let (a, account, log) = two_entry_own_pin(&phoenix).await;
    serve(&phoenix, account, &rewritten(account, 2));
    phoenix.drop_all();
    let mut ready = a.client.ready();
    tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|r| !*r))
        .await
        .unwrap()
        .unwrap();
    super::client::wait_until(|| phoenix.relay.lock().connections >= 2).await;
    assert_eq!(
        a.client.wait_ready(Duration::from_millis(800)).await,
        Err(RelayError::Timeout)
    );
    // The genuine log again: the pin never moved, so it still holds.
    serve(&phoenix, account, &log);
    phoenix.drop_all();
    a.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    a.client.shutdown().await;
}
