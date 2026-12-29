//! Persisted pins: storage round trip, re-verification on load, and the
//! compare-and-set that keeps a pin from moving backwards under
//! concurrent writers.

use std::sync::{Arc, Barrier};

use super::vectors::vector_log;
use super::{T0, account, device_a, device_b, device_c, device_mallory, origin};
use crate::db::Database;
use crate::device_identity::DeviceIdentity;
use crate::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, RecordBody, TrustError, VerifiedLog,
};
use crate::relay::error::RelayError;
use crate::relay::pins::{PinCheck, PinStore};

fn store() -> (tempfile::TempDir, PinStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    Database::open(&path).unwrap();
    (dir, PinStore::new(path, origin()))
}

fn add(signer: &DeviceIdentity, subject: &DeviceIdentity, seq: u64, prev: [u8; 32]) -> LogEntry {
    let p = subject.public_identity();
    DeviceRecord {
        account_id: account(),
        seq,
        prev_hash: prev,
        created_at: T0,
        signer: signer.public_identity().ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Server,
            name: "n".into(),
        },
    }
    .sign(signer)
}

#[test]
fn unpinned_log_is_only_verified_then_pin_first_persists() {
    let (_d, s) = store();
    let log = vector_log();
    let PinCheck::Unpinned(v) = s.check(account(), &log).unwrap() else {
        panic!("not pinned yet")
    };
    assert!(s.load(account()).unwrap().is_none(), "check must not pin");
    let pin = s.pin_first(&v, false, Some("Sean")).unwrap();
    assert_eq!(s.load(account()).unwrap().unwrap(), pin);
}

#[test]
fn check_extends_and_persists_the_pin() {
    let (_d, s) = store();
    let log = vector_log();
    s.pin_first(&VerifiedLog::verify(account(), &log).unwrap(), true, None)
        .unwrap();
    let e2 = add(&device_b(), &device_c(), 2, log[1].hash());
    let PinCheck::Pinned(p) = s.check(account(), &[log[1].clone(), e2.clone()]).unwrap() else {
        panic!()
    };
    assert_eq!(p.head(), (2, e2.hash()));
    assert_eq!(s.load(account()).unwrap().unwrap().head(), (2, e2.hash()));
    // A later rollback to the vector log is refused and the pin is kept.
    let err = s.check(account(), &log).unwrap_err();
    assert_eq!(
        err,
        RelayError::Trust(TrustError::Rollback {
            pinned_seq: 2,
            served_seq: Some(1)
        })
    );
    assert_eq!(s.load(account()).unwrap().unwrap().head().0, 2);
}

#[test]
fn a_tampered_stored_pin_is_refused_on_load() {
    let (dir, s) = store();
    let log = vector_log();
    s.pin_first(&VerifiedLog::verify(account(), &log).unwrap(), true, None)
        .unwrap();
    let conn = rusqlite::Connection::open(dir.path().join("claudette.db")).unwrap();
    conn.execute(
        "UPDATE relay_pin_entries SET record = X'00' WHERE seq = 1",
        [],
    )
    .unwrap();
    assert!(matches!(s.load(account()), Err(RelayError::Db(m)) if m.contains("corrupt")));
}

#[test]
fn first_pin_race_cannot_replace_an_existing_root() {
    let (_d, s) = store();
    let log = vector_log();
    s.pin_first(&VerifiedLog::verify(account(), &log).unwrap(), true, None)
        .unwrap();
    let m = device_mallory();
    let fake = VerifiedLog::verify(account(), &[add(&m, &m, 0, [0; 32])]).unwrap();
    assert!(matches!(
        s.pin_first(&fake, true, None),
        Err(RelayError::Trust(TrustError::IdentityChanged { .. }))
    ));
    assert_eq!(
        s.load(account()).unwrap().unwrap().root(),
        device_a().public_identity().ed25519_public
    );
}

/// Two writers race to advance the same pin with conflicting entries:
/// exactly one wins, the other re-reads, sees the fork, and the stored
/// head is the winner's.
#[test]
fn concurrent_pin_updates_never_regress_or_fork_the_pin() {
    let (_d, s) = store();
    let log = vector_log();
    s.pin_first(&VerifiedLog::verify(account(), &log).unwrap(), true, None)
        .unwrap();
    let a = device_a();
    let branches: Vec<LogEntry> = vec![
        add(&a, &device_c(), 2, log[1].hash()),
        add(&a, &device_mallory(), 2, log[1].hash()),
    ];
    let barrier = Arc::new(Barrier::new(2));
    let handles: Vec<_> = branches
        .iter()
        .cloned()
        .map(|e| {
            let s = s.clone();
            let barrier = Arc::clone(&barrier);
            let head = log[1].clone();
            std::thread::spawn(move || {
                barrier.wait();
                s.check(account(), &[head, e])
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let wins = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(wins, 1, "{results:?}");
    let loser = results.iter().find(|r| r.is_err()).unwrap();
    assert_eq!(
        loser.as_ref().unwrap_err(),
        &RelayError::Trust(TrustError::Fork { seq: 2 })
    );
    let stored = s.load(account()).unwrap().unwrap();
    assert_eq!(stored.head().0, 2);
    assert!(branches.iter().any(|b| b.hash() == stored.head().1));
}

/// Replacing after re-verification keeps the stored `is_own`: another
/// account's change cannot become the own pin, nor the reverse.
#[test]
fn replacement_cannot_change_whether_a_pin_is_own() {
    let (_d, s) = store();
    let m = device_mallory();
    let new_root = [add(&m, &m, 0, [0; 32])];

    s.pin_first(
        &VerifiedLog::verify(account(), &vector_log()).unwrap(),
        true,
        None,
    )
    .unwrap();
    let change = s.identity_change(account(), &new_root).unwrap().unwrap();
    assert!(change.is_own);
    assert_eq!(
        s.replace_other_after_reverification(&change, None)
            .unwrap_err(),
        RelayError::Mismatch("identity change is for the own account")
    );
    let pin = s.replace_own_after_reverification(&change).unwrap();
    assert!(pin.is_own);

    s.forget(account()).unwrap();
    s.pin_first(
        &VerifiedLog::verify(account(), &vector_log()).unwrap(),
        false,
        None,
    )
    .unwrap();
    let change = s.identity_change(account(), &new_root).unwrap().unwrap();
    assert!(!change.is_own);
    assert_eq!(
        s.replace_own_after_reverification(&change).unwrap_err(),
        RelayError::Mismatch("identity change is not for the own account")
    );
    assert!(
        !s.replace_other_after_reverification(&change, None)
            .unwrap()
            .is_own
    );
    // The same root is not a change.
    assert!(s.identity_change(account(), &new_root).unwrap().is_none());
}

/// #1227 P2-B: an own enrolment into an account pinned as a teammate turns
/// that pin into the own pin (its log extends it), and a reload says so;
/// a teammate's first pin never demotes an own one.
#[test]
fn an_own_enrolment_promotes_a_teammate_pin() {
    let (_d, s) = store();
    let log = vector_log();
    let teammate = VerifiedLog::verify(account(), &log[..1]).unwrap();
    assert!(!s.pin_first(&teammate, false, Some("Sean")).unwrap().is_own);
    let full = VerifiedLog::verify(account(), &log).unwrap();
    let pin = s.pin_first(&full, true, None).unwrap();
    assert!(pin.is_own);
    let stored = s.load(account()).unwrap().unwrap();
    assert!(stored.is_own, "the stored pin is the own pin now");
    assert_eq!(stored.head().0, 1);
    assert!(s.pin_first(&full, false, None).unwrap().is_own);
    assert!(s.load(account()).unwrap().unwrap().is_own);
}

/// D74: rebinding after an accepted key change, and forgetting a binding,
/// never lift a refusal. Only the typed comparison (`trust_compared`) does.
#[test]
fn only_a_typed_comparison_lifts_a_refusal() {
    let (_dir, s) = store();
    let a = account();
    s.expect_fingerprint(a, &"1".repeat(30)).unwrap();
    s.refuse(a, "fingerprint mismatch").unwrap();

    s.rebind_confirmed(a, &"2".repeat(30)).unwrap();
    let t = s.trust(a).unwrap();
    assert_eq!(
        t.expected_fingerprint.as_deref(),
        Some("2".repeat(30).as_str())
    );
    assert!(t.expected_confirmed);
    assert!(t.refused_reason.is_some(), "a rebind keeps the refusal");

    assert!(s.forget_binding(a).unwrap());
    let t = s.trust(a).unwrap();
    assert_eq!(t.expected_fingerprint, None);
    assert!(t.refused_reason.is_some(), "forgetting keeps the refusal");

    s.trust_compared(a, &"3".repeat(30)).unwrap();
    let t = s.trust(a).unwrap();
    assert_eq!(
        t.expected_fingerprint.as_deref(),
        Some("3".repeat(30).as_str())
    );
    assert!(t.expected_confirmed);
    assert_eq!(t.refused_reason, None);
}
