//! One test per §6.3 rule and §6.6 pin check, including the malicious
//! relay that substitutes a device key. Every negative case re-signs the
//! mutated record, so the rule under test is the only one that fails.

use uuid::Uuid;

use super::vectors::vector_log;
use super::{T0, account, device_a, device_b, device_c, device_mallory};
use crate::device_identity::{BindingError, DeviceIdentity};
use crate::relay::device_log::{
    Advance, DeviceKind, DeviceRecord, LogEntry, LogError, Pin, RecordBody, RevokeReason,
    TrustError, VerifiedLog, check_fingerprint,
};
use crate::relay::encoding::EncodingError;
use crate::relay::layouts::SignatureError;

fn add(
    signer: &DeviceIdentity,
    subject: &DeviceIdentity,
    seq: u64,
    prev: [u8; 32],
    name: &str,
) -> DeviceRecord {
    let p = subject.public_identity();
    DeviceRecord {
        account_id: account(),
        seq,
        prev_hash: prev,
        created_at: T0 + seq,
        signer: signer.public_identity().ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Desktop,
            name: name.into(),
        },
    }
}

fn revoke(signer: &DeviceIdentity, subject: [u8; 32], seq: u64, prev: [u8; 32]) -> DeviceRecord {
    DeviceRecord {
        account_id: account(),
        seq,
        prev_hash: prev,
        created_at: T0 + seq,
        signer: signer.public_identity().ed25519_public,
        subject,
        body: RecordBody::Revoke {
            reason: RevokeReason::Lost,
        },
    }
}

/// Raw bytes signed by `signer`, as an entry claiming `seq`.
fn raw(signer: &DeviceIdentity, seq: u64, record: Vec<u8>) -> LogEntry {
    let signature = signer.sign(&record);
    LogEntry {
        seq,
        record,
        signature,
    }
}

fn verify(entries: &[LogEntry]) -> Result<VerifiedLog, LogError> {
    VerifiedLog::verify(account(), entries)
}

fn pk(id: &DeviceIdentity) -> [u8; 32] {
    id.public_identity().ed25519_public
}

#[test]
fn valid_log_with_add_and_revoke_verifies() {
    let (a, b, c) = (device_a(), device_b(), device_c());
    let mut log = vector_log();
    log.push(add(&b, &c, 2, log[1].hash(), "C").sign(&b));
    // A device may revoke itself while others remain.
    log.push(revoke(&a, pk(&a), 3, log[2].hash()).sign(&a));
    let v = verify(&log).unwrap();
    let active: Vec<_> = v.state().active().map(|d| d.device_id).collect();
    assert_eq!(active.len(), 2);
    assert!(v.state().active_device(&pk(&a)).is_none());
    // The account fingerprint stays the root's after the root is revoked.
    assert_eq!(v.account_fingerprint(), a.public_identity().fingerprint);
}

#[test]
fn rule1_wrong_prefix_is_malformed() {
    let a = device_a();
    let mut bytes = add(&a, &a, 0, [0; 32], "A").to_bytes();
    bytes[20] ^= 1; // inside "device-record"
    let err = verify(&[raw(&a, 0, bytes)]).unwrap_err();
    assert_eq!(
        err,
        LogError::Malformed {
            seq: 0,
            error: EncodingError::Prefix {
                label: "device-record"
            }
        }
    );
}

#[test]
fn rule1_trailing_bytes_are_malformed() {
    let a = device_a();
    let mut bytes = add(&a, &a, 0, [0; 32], "A").to_bytes();
    bytes.push(0);
    assert!(matches!(
        verify(&[raw(&a, 0, bytes)]),
        Err(LogError::Malformed {
            error: EncodingError::TrailingBytes { count: 1 },
            ..
        })
    ));
}

#[test]
fn rule1_unknown_record_type_is_malformed() {
    let a = device_a();
    let mut bytes = add(&a, &a, 0, [0; 32], "A").to_bytes();
    bytes[33] = 9; // record_type follows the 33-byte prefix
    assert!(matches!(
        verify(&[raw(&a, 0, bytes)]),
        Err(LogError::Malformed {
            error: EncodingError::UnknownValue {
                field: "record_type",
                ..
            },
            ..
        })
    ));
}

#[test]
fn rule1_name_limits_and_utf8_are_enforced() {
    let a = device_a();
    let too_long = add(&a, &a, 0, [0; 32], &"x".repeat(65)).to_bytes();
    assert!(matches!(
        verify(&[raw(&a, 0, too_long)]),
        Err(LogError::Malformed {
            error: EncodingError::Text { field: "name" },
            ..
        })
    ));
    let mut bad_utf8 = add(&a, &a, 0, [0; 32], "ab").to_bytes();
    let n = bad_utf8.len();
    bad_utf8[n - 1] = 0xff;
    assert!(matches!(
        verify(&[raw(&a, 0, bad_utf8)]),
        Err(LogError::Malformed {
            error: EncodingError::Text { field: "name" },
            ..
        })
    ));
}

#[test]
fn json_seq_must_equal_record_seq() {
    let a = device_a();
    let mut e = add(&a, &a, 0, [0; 32], "A").sign(&a);
    e.seq = 5;
    assert_eq!(
        verify(&[e]).unwrap_err(),
        LogError::SeqFieldMismatch { json: 5, record: 0 }
    );
}

#[test]
fn rule2_other_account_is_refused() {
    let a = device_a();
    let mut rec = add(&a, &a, 0, [0; 32], "A");
    rec.account_id = Uuid::new_v4();
    assert_eq!(
        verify(&[rec.sign(&a)]).unwrap_err(),
        LogError::WrongAccount { seq: 0 }
    );
}

#[test]
fn rule2_seq_must_be_the_index() {
    let (a, b) = (device_a(), device_b());
    let log = vector_log();
    let skipped = add(&a, &b, 2, log[0].hash(), "B").sign(&a);
    assert_eq!(
        verify(&[log[0].clone(), skipped]).unwrap_err(),
        LogError::WrongSeq {
            expected: 1,
            found: 2
        }
    );
}

#[test]
fn rule3_prev_hash_must_chain() {
    let (a, b) = (device_a(), device_b());
    let log = vector_log();
    let unchained = add(&a, &b, 1, [7; 32], "B").sign(&a);
    assert_eq!(
        verify(&[log[0].clone(), unchained]).unwrap_err(),
        LogError::PrevHashMismatch { seq: 1 }
    );
    let nonzero_root = add(&a, &a, 0, [1; 32], "A").sign(&a);
    assert_eq!(
        verify(&[nonzero_root]).unwrap_err(),
        LogError::PrevHashMismatch { seq: 0 }
    );
}

#[test]
fn rule4_signature_must_verify_under_signer() {
    let (a, b) = (device_a(), device_b());
    // Claims A as signer, signed by B.
    let forged = raw(&b, 0, add(&a, &a, 0, [0; 32], "A").to_bytes());
    assert_eq!(
        verify(&[forged]).unwrap_err(),
        LogError::BadSignature {
            seq: 0,
            error: SignatureError::Invalid
        }
    );
}

#[test]
fn rule4_small_order_signer_is_refused() {
    let a = device_a();
    let mut rec = add(&a, &a, 0, [0; 32], "A");
    // The identity point (y = 1) has small order.
    let mut weak = [0u8; 32];
    weak[0] = 1;
    rec.signer = weak;
    rec.subject = weak;
    assert_eq!(
        verify(&[raw(&a, 0, rec.to_bytes())]).unwrap_err(),
        LogError::BadSignature {
            seq: 0,
            error: SignatureError::WeakKey
        }
    );
}

#[test]
fn rule5_root_must_be_an_add() {
    let a = device_a();
    let rec = revoke(&a, pk(&a), 0, [0; 32]);
    assert_eq!(verify(&[rec.sign(&a)]).unwrap_err(), LogError::RootNotAdd);
}

#[test]
fn rule5_root_must_be_self_signed() {
    let (a, b) = (device_a(), device_b());
    let rec = add(&b, &a, 0, [0; 32], "A");
    assert_eq!(
        verify(&[rec.sign(&b)]).unwrap_err(),
        LogError::RootNotSelfSigned
    );
}

#[test]
fn rule6_signer_must_be_active() {
    let (b, c) = (device_b(), device_c());
    let log = vector_log();
    // C was never added; it cannot sign.
    let rec = add(&c, &c, 2, log[1].hash(), "C");
    assert_eq!(
        verify(&[log[0].clone(), log[1].clone(), rec.sign(&c)]).unwrap_err(),
        LogError::SignerNotActive {
            seq: 2,
            signer: pk(&c)
        }
    );
    // A revoked device cannot sign either.
    let a = device_a();
    let r = revoke(&a, pk(&b), 2, log[1].hash()).sign(&a);
    let after = add(&b, &c, 3, r.hash(), "C").sign(&b);
    assert!(matches!(
        verify(&[log[0].clone(), log[1].clone(), r, after]),
        Err(LogError::SignerNotActive { seq: 3, .. })
    ));
}

#[test]
fn rule7_a_revoked_key_cannot_return() {
    let (a, b) = (device_a(), device_b());
    let log = vector_log();
    let r = revoke(&a, pk(&b), 2, log[1].hash()).sign(&a);
    let again = add(&a, &b, 3, r.hash(), "B again").sign(&a);
    assert_eq!(
        verify(&[log[0].clone(), log[1].clone(), r, again]).unwrap_err(),
        LogError::SubjectReused { seq: 3 }
    );
}

#[test]
fn rule7_binding_must_cover_the_x25519_key() {
    let (a, b, m) = (device_a(), device_b(), device_mallory());
    let log = vector_log();
    let mut rec = add(&a, &b, 1, log[0].hash(), "B");
    if let RecordBody::Add { x25519_pub, .. } = &mut rec.body {
        *x25519_pub = m.public_identity().x25519_public;
    }
    assert_eq!(
        verify(&[log[0].clone(), rec.sign(&a)]).unwrap_err(),
        LogError::BadBinding {
            seq: 1,
            error: BindingError::BadSignature
        }
    );
}

#[test]
fn rule7_low_order_x25519_key_is_refused() {
    let a = device_a();
    let mut rec = add(&a, &a, 0, [0; 32], "A");
    if let RecordBody::Add { x25519_pub, .. } = &mut rec.body {
        *x25519_pub = [0; 32];
    }
    assert_eq!(
        verify(&[rec.sign(&a)]).unwrap_err(),
        LogError::BadBinding {
            seq: 0,
            error: BindingError::WeakX25519Key
        }
    );
}

#[test]
fn rule8_revoke_needs_an_active_subject() {
    let (a, c) = (device_a(), device_c());
    let log = vector_log();
    let r = revoke(&a, pk(&c), 2, log[1].hash()).sign(&a);
    assert_eq!(
        verify(&[log[0].clone(), log[1].clone(), r]).unwrap_err(),
        LogError::RevokeSubjectNotActive { seq: 2 }
    );
}

#[test]
fn rule8_revoke_cannot_leave_no_device() {
    let a = device_a();
    let log = vector_log();
    let r = revoke(&a, pk(&a), 1, log[0].hash()).sign(&a);
    assert_eq!(
        verify(&[log[0].clone(), r]).unwrap_err(),
        LogError::RevokeLeavesNoDevice { seq: 1 }
    );
}

#[test]
fn empty_log_is_invalid() {
    assert_eq!(verify(&[]).unwrap_err(), LogError::Empty);
}

// ---- Pins (§6.6) ----

fn pinned_vector_log() -> Pin {
    Pin::new(verify(&vector_log()).unwrap(), true)
}

#[test]
fn pin_accepts_the_same_log_and_extensions_from_since_seq() {
    let (b, c) = (device_b(), device_c());
    let pin = pinned_vector_log();
    assert_eq!(pin.advance(&vector_log()).unwrap(), Advance::Unchanged);
    let log = vector_log();
    let e2 = add(&b, &c, 2, log[1].hash(), "C").sign(&b);
    // `since_seq = head_seq` page: the head entry plus the new one.
    let Advance::Extended(next) = pin.advance(&[log[1].clone(), e2.clone()]).unwrap() else {
        panic!("expected extension")
    };
    assert_eq!(next.head(), (2, e2.hash()));
    assert!(next.require_active(&pk(&c)).is_ok());
    // `since_seq = head_seq + 1` page chains through prev_hash.
    assert!(matches!(
        pin.advance(std::slice::from_ref(&e2)).unwrap(),
        Advance::Extended(_)
    ));
}

#[test]
fn pin_detects_rollback() {
    let pin = pinned_vector_log();
    assert_eq!(
        pin.advance(&vector_log()[..1]).unwrap_err(),
        TrustError::Rollback {
            pinned_seq: 1,
            served_seq: Some(0)
        }
    );
    assert_eq!(
        pin.advance(&[]).unwrap_err(),
        TrustError::Rollback {
            pinned_seq: 1,
            served_seq: None
        }
    );
    assert_eq!(pin.advance(&[]).unwrap_err().code(), "device_log_rollback");
}

#[test]
fn pin_detects_fork() {
    let (a, c) = (device_a(), device_c());
    let pin = pinned_vector_log();
    let log = vector_log();
    // A validly signed but different entry 1 (adds C instead of B).
    let other = add(&a, &c, 1, log[0].hash(), "C").sign(&a);
    // The alternative history is valid on its own...
    assert!(verify(&[log[0].clone(), other.clone()]).is_ok());
    // ...but contradicts the pin.
    let err = pin.advance(&[log[0].clone(), other]).unwrap_err();
    assert_eq!(err, TrustError::Fork { seq: 1 });
    assert_eq!(err.code(), "device_log_rollback");
}

#[test]
fn pin_detects_identity_change() {
    let m = device_mallory();
    let pin = pinned_vector_log();
    let fake_root = add(&m, &m, 0, [0; 32], "Studio Mac").sign(&m);
    let err = pin.advance(&[fake_root]).unwrap_err();
    assert!(matches!(err, TrustError::IdentityChanged { .. }), "{err:?}");
    assert_eq!(err.code(), "identity_changed");
}

#[test]
fn pin_refuses_a_gap() {
    let (b, c) = (device_b(), device_c());
    let pin = pinned_vector_log();
    let log = vector_log();
    let e2 = add(&b, &c, 2, log[1].hash(), "C").sign(&b);
    let e3 = revoke(&b, pk(&c), 3, e2.hash()).sign(&b);
    assert_eq!(
        pin.advance(&[e3]).unwrap_err(),
        TrustError::Gap {
            pinned_seq: 1,
            first_served: 3
        }
    );
}

/// A relay-chosen seq at u64::MAX is refused, never an overflow panic.
#[test]
fn pin_refuses_seqs_that_would_overflow() {
    let pin = pinned_vector_log();
    let mut e = vector_log()[1].clone();
    e.seq = u64::MAX;
    let err = pin.advance(&[e.clone(), e]).unwrap_err();
    assert!(matches!(
        err,
        TrustError::Invalid(LogError::WrongSeq {
            expected: u64::MAX,
            ..
        })
    ));
}

/// The acceptance test (§6.7, §17.2): a relay that substitutes a device
/// key makes the client refuse, with a typed error, whether or not the
/// account is pinned.
#[test]
fn malicious_relay_substituting_a_device_key_is_refused() {
    let (a, m) = (device_a(), device_mallory());
    let log = vector_log();
    let pin = pinned_vector_log();

    // 1. The relay swaps B's key for its own inside A's add record. It
    //    cannot re-sign as A, so A's signature breaks.
    let mut swapped = DeviceRecord::parse(&log[1].record).unwrap();
    swapped.subject = pk(&m);
    if let RecordBody::Add {
        x25519_pub,
        binding_sig,
        ..
    } = &mut swapped.body
    {
        *x25519_pub = m.public_identity().x25519_public;
        *binding_sig = m.public_identity().binding_signature;
    }
    let tampered = LogEntry {
        seq: 1,
        record: swapped.to_bytes(),
        signature: log[1].signature,
    };
    assert_eq!(
        verify(&[log[0].clone(), tampered.clone()]).unwrap_err(),
        LogError::BadSignature {
            seq: 1,
            error: SignatureError::Invalid
        }
    );
    assert_eq!(
        pin.advance(&[log[0].clone(), tampered]).unwrap_err(),
        TrustError::Fork { seq: 1 }
    );

    // 2. The relay appends its own key, signed by itself: not signed by
    //    an active device of the pinned chain.
    let injected = add(&m, &m, 2, log[1].hash(), "Pixel").sign(&m);
    assert_eq!(
        pin.advance(&[log[1].clone(), injected.clone()])
            .unwrap_err(),
        TrustError::Invalid(LogError::SignerNotActive {
            seq: 2,
            signer: pk(&m)
        })
    );

    // 3. The relay re-roots the account at its own key.
    let fake_root = add(&m, &m, 0, [0; 32], "Studio Mac").sign(&m);
    let fake_add_b = add(&m, &device_b(), 1, fake_root.hash(), "Pixel").sign(&m);
    assert!(matches!(
        pin.advance(&[fake_root, fake_add_b]).unwrap_err(),
        TrustError::IdentityChanged { .. }
    ));
    let _ = a;
}

#[test]
fn reported_heads_are_checked_against_the_pin() {
    let pin = pinned_vector_log();
    let log = vector_log();
    assert_eq!(pin.check_reported_head(0, &log[0].hash()), Ok(false));
    assert_eq!(
        pin.check_reported_head(1, &[9; 32]),
        Err(TrustError::Fork { seq: 1 })
    );
    assert_eq!(pin.check_reported_head(5, &[9; 32]), Ok(true));
}

#[test]
fn fingerprint_check_ignores_spacing_but_not_digits() {
    let fp = "80550 84038 13966 57820 24000 48639";
    check_fingerprint("805508403813966578202400048639", fp).unwrap();
    assert!(matches!(
        check_fingerprint("805508403813966578202400048638", fp),
        Err(TrustError::FingerprintMismatch { .. })
    ));
    assert!(check_fingerprint("", fp).is_err());
}

/// #1149: another subject in entry 0 is an identity change only when the
/// whole served log verifies under it. What does not verify is an invalid
/// log, for a pin of one entry as for a longer one.
#[test]
fn an_unverified_foreign_root_is_no_identity_change() {
    let m = device_mallory();
    let root = add(&m, &m, 0, [0; 32], "Studio Mac").sign(&m);
    let next = add(&m, &device_b(), 1, root.hash(), "Pixel").sign(&m);
    let broken = |e: &LogEntry| {
        let mut e = e.clone();
        e.signature[0] ^= 1;
        e
    };
    let log = vector_log();
    let one_entry = Pin::new(verify(&log[..1]).unwrap(), true);
    for pin in [one_entry, pinned_vector_log()] {
        for served in [
            vec![broken(&root)],
            vec![broken(&root), next.clone()],
            vec![root.clone(), broken(&next)],
        ] {
            let err = pin.advance(&served).unwrap_err();
            assert!(matches!(err, TrustError::Invalid(_)), "{err:?}");
            assert_eq!(err.code(), "device_log_invalid");
        }
        let err = pin.advance(&[root.clone(), next.clone()]).unwrap_err();
        assert!(matches!(err, TrustError::IdentityChanged { .. }), "{err:?}");
    }
}
