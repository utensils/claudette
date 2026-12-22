//! Enrolment checks on both sides (§6.4).

use uuid::Uuid;

use super::vectors::vector_log;
use super::{T0, account, device_a, device_b, device_c, device_mallory, origin};
use crate::relay::device_log::{DeviceKind, LogEntry, VerifiedLog, WireEntry};
use crate::relay::encoding::{b64, b64_decode};
use crate::relay::enrol::{
    AccountCheck, ApprovedLog, EnrolQr, EnrolRequestPush, EnrolTarget, IssuedTicket, UserConfirmed,
    build_enrol_request, normalise_code, root_entry,
};
use crate::relay::error::RelayError;
use crate::relay::layouts::SignatureError;

fn own_log() -> VerifiedLog {
    // Approver A's account: just A.
    VerifiedLog::verify(account(), &vector_log()[..1]).unwrap()
}

fn ticket() -> IssuedTicket {
    IssuedTicket {
        ticket_id: Uuid::parse_str("0190f5a5-0000-7000-8000-00000000000a").unwrap(),
        code: normalise_code("K7QM-2XPA-9DRT"),
        secret: [0x5e; 32],
    }
}

fn push_for(target: EnrolTarget, via: &str) -> EnrolRequestPush {
    let req = build_enrol_request(
        &device_b(),
        &origin(),
        &target,
        DeviceKind::Mobile,
        "Pixel",
        T0,
    )
    .unwrap();
    EnrolRequestPush {
        enrolment_id: "0190f5a5-0000-7000-8000-00000000000b".into(),
        via: via.into(),
        ticket_id: Some(ticket().ticket_id.to_string()),
        device: req.device,
        request: req.request,
        signature: req.signature,
        expires_in: 600,
    }
}

fn verify(push: &EnrolRequestPush) -> Result<crate::relay::enrol::PendingEnrolment, RelayError> {
    crate::relay::enrol::verify_enrol_request(push, &origin(), &own_log(), Some(&ticket()))
}

#[test]
fn code_normalisation_maps_crockford_aliases() {
    assert_eq!(normalise_code(" k7qm-2xpa 9drt "), "K7QM2XPA9DRT");
    assert_eq!(normalise_code("O1L-I"), "0111");
    assert_eq!(
        normalise_code("k7qmu-2xpa-9drt"),
        "K7QM2XPA9DRT",
        "U is dropped"
    );
}

#[test]
fn qr_link_parses_and_rejects_other_versions() {
    let url = format!(
        "https://relay.example.com/enrol#v=1&s={}&d={}",
        b64(&[7; 32]),
        device_a().public_identity().device_id()
    );
    let qr = EnrolQr::parse(&url).unwrap();
    assert_eq!(qr.origin, origin());
    assert_eq!(qr.secret, [7; 32]);
    assert_eq!(qr.approver, device_a().public_identity().ed25519_public);
    assert!(EnrolQr::parse(&url.replace("v=1", "v=2")).is_err());
    assert!(EnrolQr::parse(&url.replace("/enrol", "/other")).is_err());
}

#[test]
fn approver_accepts_a_genuine_ticket_request_by_code_or_secret() {
    let p = verify(&push_for(
        EnrolTarget::Code("k7qm-2xpa-9drt".into()),
        "ticket",
    ))
    .unwrap();
    assert_eq!(
        p.device_fingerprint,
        device_b().public_identity().fingerprint
    );
    assert_eq!(
        p.account_fingerprint,
        device_a().public_identity().fingerprint
    );
    verify(&push_for(EnrolTarget::Secret([0x5e; 32]), "ticket")).unwrap();
}

#[test]
fn approver_refuses_a_request_for_another_ticket() {
    let err = verify(&push_for(
        EnrolTarget::Code("AAAA-BBBB-CCCC".into()),
        "ticket",
    ))
    .unwrap_err();
    assert_eq!(err, RelayError::Mismatch("enrolment ticket hash"));
}

/// The `device` the relay shows must carry the keys the request signed,
/// even when its binding is valid (the device's own second binding).
#[test]
fn approver_refuses_a_device_whose_keys_differ_from_the_request() {
    let mut push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    let b = device_b();
    let other_x = device_c().public_identity().x25519_public;
    let binding = b.sign(&crate::device_identity::binding_message(
        &b.public_identity().ed25519_public,
        &other_x,
    ));
    push.device.x25519_pub = b64(&other_x);
    push.device.binding_sig = b64(&binding);
    assert_eq!(
        verify(&push).unwrap_err(),
        RelayError::Mismatch("enrolment request keys")
    );
}

/// A relay that swaps the new device's published key for its own (keeping
/// the genuine signed request) is caught by the request binding.
#[test]
fn approver_refuses_a_substituted_device_key() {
    let mut push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    let m = device_mallory();
    push.device.device_id = m.public_identity().device_id();
    push.device.x25519_pub = b64(&m.public_identity().x25519_public);
    push.device.binding_sig = b64(&m.public_identity().binding_signature);
    assert_eq!(
        verify(&push).unwrap_err(),
        RelayError::Signature(SignatureError::Invalid)
    );
    // Re-signing the request as Mallory passes the checks the approver can
    // make alone; only the fingerprint comparison catches it, which is why
    // `approve` needs `UserConfirmed` and the shown fingerprint is
    // Mallory's, not B's.
    let forged = build_enrol_request(
        &m,
        &origin(),
        &EnrolTarget::Code("K7QM2XPA9DRT".into()),
        DeviceKind::Mobile,
        "Pixel",
        T0,
    )
    .unwrap();
    push.device = forged.device;
    push.request = forged.request;
    push.signature = forged.signature;
    let p = verify(&push).unwrap();
    assert_ne!(
        p.device_fingerprint,
        device_b().public_identity().fingerprint
    );
}

#[test]
fn approver_refuses_a_bad_binding_or_wrong_origin() {
    let mut push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    push.device.x25519_pub = b64(&device_c().public_identity().x25519_public);
    assert_eq!(
        verify(&push).unwrap_err(),
        RelayError::Mismatch("enrolment binding signature")
    );
    let req = build_enrol_request(
        &device_b(),
        &crate::relay::encoding::RelayOrigin::parse("https://evil.example.com").unwrap(),
        &EnrolTarget::Code("K7QM2XPA9DRT".into()),
        DeviceKind::Mobile,
        "Pixel",
        T0,
    )
    .unwrap();
    let mut push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    push.request = req.request;
    push.signature = req.signature;
    assert_eq!(
        verify(&push).unwrap_err(),
        RelayError::Mismatch("enrolment request relay origin")
    );
}

#[test]
fn approver_checks_the_account_for_sign_in_requests() {
    verify(&push_for(EnrolTarget::Account(account()), "sign_in")).unwrap();
    let err = verify(&push_for(EnrolTarget::Account(Uuid::new_v4()), "sign_in")).unwrap_err();
    assert_eq!(err, RelayError::Mismatch("sign-in enrolment account"));
}

#[test]
fn approver_refuses_a_device_the_account_already_knows() {
    let log = VerifiedLog::verify(account(), &vector_log()).unwrap();
    let push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    let err = crate::relay::enrol::verify_enrol_request(&push, &origin(), &log, Some(&ticket()))
        .unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("device is already known to this account")
    );
}

#[test]
fn approval_builds_the_next_valid_add_record() {
    let push = push_for(EnrolTarget::Code("K7QM2XPA9DRT".into()), "ticket");
    let pending = verify(&push).unwrap();
    let entry = pending
        .approve(
            UserConfirmed::fingerprints_match(),
            &device_a(),
            &own_log(),
            T0 + 60_000,
        )
        .unwrap();
    let mut log = vector_log()[..1].to_vec();
    log.push(entry);
    let v = VerifiedLog::verify(account(), &log).unwrap();
    assert!(
        v.state()
            .active_device(&device_b().public_identity().ed25519_public)
            .is_some()
    );
}

fn wire(log: &[LogEntry]) -> Vec<WireEntry> {
    log.iter().map(LogEntry::to_wire).collect()
}

#[test]
fn new_device_requires_the_log_to_end_with_itself() {
    let err = ApprovedLog::verify(
        &device_c(),
        account(),
        &wire(&vector_log()),
        AccountCheck::UserConfirmsFingerprint,
    )
    .unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("log does not end with this device")
    );
}

/// A malicious relay hands the new device a log of its own making (its
/// own root, which adds B). The QR approver check refuses it; without a QR
/// the account fingerprint differs, and only the user's confirmation pins.
#[test]
fn new_device_refuses_a_fake_account_from_the_relay() {
    let (b, m) = (device_b(), device_mallory());
    let root = root_entry(&m, account(), DeviceKind::Desktop, "Studio Mac", T0).unwrap();
    let state = VerifiedLog::verify(account(), std::slice::from_ref(&root)).unwrap();
    let pending = crate::relay::enrol::PendingEnrolment {
        enrolment_id: Uuid::nil(),
        device_id: b.public_identity().ed25519_public,
        x25519_pub: b.public_identity().x25519_public,
        binding_sig: b.public_identity().binding_signature,
        kind: DeviceKind::Mobile,
        name: "Pixel".into(),
        device_fingerprint: String::new(),
        account_fingerprint: String::new(),
    };
    let add = pending
        .approve(UserConfirmed::fingerprints_match(), &m, &state, T0)
        .unwrap();
    let fake = wire(&[root, add]);

    let qr = ApprovedLog::verify(
        &b,
        account(),
        &fake,
        AccountCheck::QrApprover(device_a().public_identity().ed25519_public),
    )
    .unwrap();
    assert!(matches!(
        qr.authenticate(None),
        Err(RelayError::Trust(
            crate::relay::device_log::TrustError::FingerprintMismatch { .. }
        ))
    ));

    let code =
        ApprovedLog::verify(&b, account(), &fake, AccountCheck::UserConfirmsFingerprint).unwrap();
    assert_ne!(
        code.account_fingerprint(),
        device_a().public_identity().fingerprint
    );
    assert_eq!(
        code.authenticate(None).unwrap_err(),
        RelayError::NotConfirmed
    );
}

#[test]
fn new_device_accepts_the_genuine_account() {
    let b = device_b();
    let genuine = wire(&vector_log());
    let qr = ApprovedLog::verify(
        &b,
        account(),
        &genuine,
        AccountCheck::QrApprover(device_a().public_identity().ed25519_public),
    )
    .unwrap();
    assert_eq!(qr.authenticate(None).unwrap().head().0, 1);
    let code = ApprovedLog::verify(
        &b,
        account(),
        &genuine,
        AccountCheck::UserConfirmsFingerprint,
    )
    .unwrap();
    assert_eq!(
        code.account_fingerprint(),
        "80550 84038 13966 57820 24000 48639"
    );
    code.authenticate(Some(UserConfirmed::fingerprints_match()))
        .unwrap();
    // The request bytes decode as the documented layout.
    let req = build_enrol_request(
        &b,
        &origin(),
        &EnrolTarget::Code("K7QM2XPA9DRT".into()),
        DeviceKind::Mobile,
        "Pixel",
        1_765_300_030_000,
    )
    .unwrap();
    assert_eq!(
        b64_decode("r", &req.request).unwrap().len(),
        180,
        "enrol_request is 180 bytes"
    );
}
