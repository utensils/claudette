//! Presence, connect request / answer verification and the replay cache
//! (§7.5, §8).

use std::sync::{Arc, Barrier};

use serde_json::json;
use uuid::Uuid;

use super::vectors::vector_log;
use super::{account, device_a, device_b, device_c, device_mallory, origin};
use crate::relay::device_log::{
    DeviceRecord, Pin, RecordBody, RevokeReason, TrustError, VerifiedLog,
};
use crate::relay::encoding::b64;
use crate::relay::error::RelayError;
use crate::relay::layouts::{ConnectDecision, DenyReason, SignatureError};
use crate::relay::signaling::{
    ConnectAnswer, ConnectOffer, ConnectOutcome, OfferGuest, PipeReady, PresenceTracker,
    REPLAY_WINDOW, ReplayCache, build_connect_request, build_connect_response, preverify_offer,
    verify_connect_answer,
};

const NOW: u64 = 1_765_300_120_000;

fn pin() -> Pin {
    Pin::new(VerifiedLog::verify(account(), &vector_log()).unwrap(), true)
}

fn host_id() -> [u8; 32] {
    device_a().public_identity().ed25519_public
}

fn offer_from(
    guest: &crate::device_identity::DeviceIdentity,
    issued_at: u64,
) -> (ConnectOffer, crate::relay::signaling::PendingConnect) {
    let (payload, pending) =
        build_connect_request(guest, &origin(), account(), host_id(), None, issued_at);
    (
        ConnectOffer {
            request: payload["request"].as_str().unwrap().into(),
            signature: payload["signature"].as_str().unwrap().into(),
            guest: OfferGuest {
                account_id: account().to_string(),
                display_name: "Sean".into(),
                head: None,
            },
        },
        pending,
    )
}

#[test]
fn host_accepts_a_genuine_offer_from_an_active_own_device() {
    let (offer, _) = offer_from(&device_b(), NOW);
    let pre = preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW).unwrap();
    let v = pre.with_guest_log(&pin()).unwrap();
    assert!(v.own_account);
    assert_eq!(v.guest.name, "Pixel");
    assert_eq!(
        v.guest_account_fingerprint,
        "80550 84038 13966 57820 24000 48639"
    );
}

#[test]
fn host_rejects_a_replayed_request_id() {
    let (offer, _) = offer_from(&device_b(), NOW);
    let replay = ReplayCache::new();
    preverify_offer(&offer, &host_id(), &origin(), &replay, NOW).unwrap();
    assert_eq!(
        preverify_offer(&offer, &host_id(), &origin(), &replay, NOW + 1000).unwrap_err(),
        RelayError::Replay
    );
}

#[test]
fn host_rejects_a_forged_or_misdirected_offer() {
    let (mut offer, _) = offer_from(&device_b(), NOW);
    // Signature by another key (the relay forging B's request).
    let m = device_mallory();
    offer.signature =
        b64(&m.sign(&crate::relay::encoding::b64_decode("r", &offer.request).unwrap()));
    assert_eq!(
        preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW).unwrap_err(),
        RelayError::Signature(SignatureError::Invalid)
    );
    // Addressed to another host.
    let (offer, _) = offer_from(&device_b(), NOW);
    assert_eq!(
        preverify_offer(&offer, &[9; 32], &origin(), &ReplayCache::new(), NOW).unwrap_err(),
        RelayError::Mismatch("connect request host device")
    );
    // Relay-supplied guest account differs from the signed one.
    let (mut offer, _) = offer_from(&device_b(), NOW);
    offer.guest.account_id = Uuid::new_v4().to_string();
    assert_eq!(
        preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW).unwrap_err(),
        RelayError::Mismatch("connect offer guest account")
    );
}

#[test]
fn host_rejects_an_offer_outside_the_clock_window() {
    let (offer, _) = offer_from(&device_b(), NOW - 121_000);
    assert!(matches!(
        preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW),
        Err(RelayError::ClockSkew { .. })
    ));
}

#[test]
fn host_rejects_a_guest_that_is_not_active_in_its_log() {
    // C is not in the log at all.
    let (offer, _) = offer_from(&device_c(), NOW);
    let pre = preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW).unwrap();
    assert!(matches!(
        pre.with_guest_log(&pin()),
        Err(RelayError::Trust(TrustError::DeviceNotActive { .. }))
    ));
    // B, revoked.
    let a = device_a();
    let mut log = vector_log();
    log.push(
        DeviceRecord {
            account_id: account(),
            seq: 2,
            prev_hash: log[1].hash(),
            created_at: NOW,
            signer: host_id(),
            subject: device_b().public_identity().ed25519_public,
            body: RecordBody::Revoke {
                reason: RevokeReason::Lost,
            },
        }
        .sign(&a),
    );
    let revoked = Pin::new(VerifiedLog::verify(account(), &log).unwrap(), true);
    let (offer, _) = offer_from(&device_b(), NOW);
    let pre = preverify_offer(&offer, &host_id(), &origin(), &ReplayCache::new(), NOW).unwrap();
    assert!(matches!(
        pre.with_guest_log(&revoked),
        Err(RelayError::Trust(TrustError::DeviceNotActive { .. }))
    ));
}

fn answer_for(
    pending: &crate::relay::signaling::PendingConnect,
    decision: ConnectDecision,
    issued_at: u64,
    signer: &crate::device_identity::DeviceIdentity,
) -> ConnectAnswer {
    let v = build_connect_response(signer, &origin(), &pending.request, decision, issued_at);
    serde_json::from_value(v).unwrap()
}

#[test]
fn guest_accepts_a_genuine_answer() {
    let (_, pending) = offer_from(&device_b(), NOW);
    let session_id = Uuid::new_v4();
    let a = answer_for(
        &pending,
        ConnectDecision::Accept { session_id },
        NOW,
        &device_a(),
    );
    let host = pin().require_active(&host_id()).unwrap().clone();
    assert_eq!(
        verify_connect_answer(&a, &pending, &host, &origin(), NOW).unwrap(),
        ConnectOutcome::Accepted { session_id }
    );
    let d = answer_for(
        &pending,
        ConnectDecision::Deny(DenyReason::Busy),
        NOW,
        &device_a(),
    );
    assert_eq!(
        verify_connect_answer(&d, &pending, &host, &origin(), NOW).unwrap(),
        ConnectOutcome::Denied(DenyReason::Busy)
    );
}

#[test]
fn guest_rejects_an_answer_the_relay_forged() {
    let (_, pending) = offer_from(&device_b(), NOW);
    let forged = answer_for(
        &pending,
        ConnectDecision::Deny(DenyReason::NoAccess),
        NOW,
        &device_mallory(),
    );
    let host = pin().require_active(&host_id()).unwrap().clone();
    assert_eq!(
        verify_connect_answer(&forged, &pending, &host, &origin(), NOW).unwrap_err(),
        RelayError::Signature(SignatureError::Invalid)
    );
}

#[test]
fn guest_rejects_an_answer_to_another_request_or_out_of_window() {
    let (_, pending) = offer_from(&device_b(), NOW);
    let (_, other) = offer_from(&device_b(), NOW);
    let host = pin().require_active(&host_id()).unwrap().clone();
    let a = answer_for(
        &other,
        ConnectDecision::Accept {
            session_id: Uuid::new_v4(),
        },
        NOW,
        &device_a(),
    );
    assert_eq!(
        verify_connect_answer(&a, &pending, &host, &origin(), NOW).unwrap_err(),
        RelayError::Mismatch("connect response request id")
    );
    let late = answer_for(
        &pending,
        ConnectDecision::Accept {
            session_id: Uuid::new_v4(),
        },
        NOW + 200_000,
        &device_a(),
    );
    assert!(matches!(
        verify_connect_answer(&late, &pending, &host, &origin(), NOW),
        Err(RelayError::ClockSkew { .. })
    ));
}

#[test]
fn guest_requires_the_same_session_on_resume() {
    let resume = Uuid::new_v4();
    let (payload, pending) = build_connect_request(
        &device_b(),
        &origin(),
        account(),
        host_id(),
        Some(resume),
        NOW,
    );
    assert!(payload["request"].is_string());
    let host = pin().require_active(&host_id()).unwrap().clone();
    let other = answer_for(
        &pending,
        ConnectDecision::Accept {
            session_id: Uuid::new_v4(),
        },
        NOW,
        &device_a(),
    );
    assert_eq!(
        verify_connect_answer(&other, &pending, &host, &origin(), NOW).unwrap_err(),
        RelayError::Mismatch("resumed session id")
    );
}

/// Exactly-once: of many concurrent sightings of one request id, exactly
/// one is first.
#[test]
fn replay_cache_admits_a_request_id_exactly_once_under_concurrency() {
    let cache = Arc::new(ReplayCache::new());
    let id = Uuid::new_v4();
    let barrier = Arc::new(Barrier::new(16));
    let firsts: usize = (0..16)
        .map(|_| {
            let (cache, barrier) = (cache.clone(), barrier.clone());
            std::thread::spawn(move || {
                barrier.wait();
                cache.first_sighting(id, NOW)
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|h| h.join().unwrap() as usize)
        .sum();
    assert_eq!(firsts, 1);
    // After the window the id is forgotten.
    let later = NOW + REPLAY_WINDOW.as_millis() as u64 + 1;
    assert!(cache.first_sighting(Uuid::new_v4(), later));
    assert!(cache.first_sighting(id, later));
}

#[test]
fn presence_tracks_state_and_diffs_and_buffers_early_diffs() {
    let a = device_a().public_identity().device_id();
    let b = device_b().public_identity().device_id();
    let mut t = PresenceTracker::default();
    // A diff before the first state is held back.
    t.apply_diff(&json!({"joins": {b.clone(): {"metas": [{"phx_ref": "2", "device_id": b, "connectable": true}]}}, "leaves": {}}));
    assert!(t.online().is_empty());
    t.apply_state(
        &json!({a.clone(): {"metas": [{"phx_ref": "1", "device_id": a, "online_at": 5}]},
                          "not-a-key": {"metas": [{"phx_ref": "x", "device_id": "not-a-key"}]}}),
    );
    let online = t.online();
    assert_eq!(online.len(), 2);
    assert!(online.iter().any(|d| d.device_id == b && d.connectable));
    t.apply_diff(
        &json!({"joins": {}, "leaves": {b.clone(): {"metas": [{"phx_ref": "2", "device_id": b}]}}}),
    );
    assert_eq!(t.online().len(), 1);
    assert_eq!(t.online()[0].device_id, a);
}

/// A relay flooding presence cannot grow the tracker without bound.
#[test]
fn presence_buffer_devices_and_metas_are_capped() {
    use crate::relay::signaling::{MAX_BUFFERED_DIFFS, MAX_METAS_PER_DEVICE, MAX_PRESENCE_DEVICES};
    let id = |i: u16| {
        let mut k = [0u8; 32];
        k[..2].copy_from_slice(&i.to_be_bytes());
        crate::relay::encoding::b64(&k)
    };
    let mut t = PresenceTracker::default();
    for i in 0..(MAX_BUFFERED_DIFFS as u16 + 10) {
        t.apply_diff(&json!({"joins": {id(i): {"metas": [{"phx_ref": "r", "device_id": id(i)}]}}}));
    }
    assert_eq!(t.buffered_diffs(), MAX_BUFFERED_DIFFS);
    t.apply_state(&json!({}));
    assert_eq!(t.buffered_diffs(), 0);
    for i in 0..(MAX_PRESENCE_DEVICES as u16 + 50) {
        t.apply_diff(&json!({"joins": {id(i): {"metas": [{"phx_ref": "r", "device_id": id(i)}]}}}));
    }
    assert_eq!(t.online().len(), MAX_PRESENCE_DEVICES);
    let a = id(0);
    for r in 0..(MAX_METAS_PER_DEVICE + 5) {
        t.apply_diff(&json!({"joins": {a.clone(): {"metas": [{"phx_ref": format!("m{r}"), "device_id": a}]}}}));
    }
    // The newest metas are kept; the device stays online.
    assert!(t.online().iter().any(|d| d.device_id == a));
    let metas = t.metas_for_test(&a);
    assert_eq!(metas, MAX_METAS_PER_DEVICE);
}

#[test]
fn pipe_ticket_must_point_at_this_relay() {
    let mut p: PipeReady = serde_json::from_value(json!({
        "request_id": "0190f5a3-0000-7000-8000-000000000001",
        "pipe_id": "0190f5a3-0000-7000-8000-000000000003",
        "url": "wss://relay.example.com/pipe/v1",
        "ticket": "dGlja2V0", "role": "initiator", "expires_in": 60
    }))
    .unwrap();
    assert!(p.validate(&origin(), 1).is_ok());
    assert!(!format!("{p:?}").contains("dGlja2V0"), "ticket is secret");
    p.url = "wss://evil.example.com/pipe/v1".into();
    assert_eq!(
        p.validate(&origin(), 1).unwrap_err(),
        RelayError::Mismatch("pipe URL is not on this relay")
    );
}
