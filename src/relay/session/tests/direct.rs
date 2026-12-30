//! The direct upgrade's building blocks (§11): tokens, the candidate
//! message, the upgrade proof, and the registry's move to a direct
//! transport. End to end over a real listener in
//! `src-server/tests/relay_direct.rs`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use uuid::Uuid;

use super::timings;
use crate::relay::encoding::b64;
use crate::relay::layouts::{direct_upgrade, verify_device_signature};
use crate::relay::session::direct::{
    Candidate, DirectCandidates, MAX_CANDIDATES, TransportPath, UpgradeRefusal, UpgradeRequest,
    UpgradeToken, UpgradeTokens, parse_fingerprint,
};
use crate::relay::session::registry::{AttachSignal, GuestIdentity, SessionRegistry};
use crate::relay::tests::{device_a, device_b};
use crate::remote_access::Role;

fn guest(device: u8) -> GuestIdentity {
    GuestIdentity {
        device_id: [device; 32],
        account_id: Uuid::from_u128(u128::from(device)),
        own_account: true,
        device_name: format!("device {device}"),
        device_fingerprint: String::new(),
        account_fingerprint: String::new(),
        display_name: None,
    }
}

const MINUTE: Duration = Duration::from_secs(60);

#[test]
fn a_token_redeems_once() {
    let tokens = UpgradeTokens::default();
    let s = Uuid::new_v4();
    let t = tokens.mint(s, [1; 32], MINUTE);
    assert_eq!(tokens.redeem(&t.0, &s, &[1; 32]), Ok(()));
    assert_eq!(
        tokens.redeem(&t.0, &s, &[1; 32]),
        Err(UpgradeRefusal::UnknownToken)
    );
    assert!(tokens.is_empty());
}

#[test]
fn a_token_is_bound_to_its_session_and_device_and_burns_on_misuse() {
    let tokens = UpgradeTokens::default();
    let s = Uuid::new_v4();
    let t = tokens.mint(s, [1; 32], MINUTE);
    assert_eq!(
        tokens.redeem(&t.0, &s, &[2; 32]),
        Err(UpgradeRefusal::WrongBinding)
    );
    assert_eq!(
        tokens.redeem(&t.0, &s, &[1; 32]),
        Err(UpgradeRefusal::UnknownToken),
        "consumed by the failed attempt"
    );
    let t = tokens.mint(s, [1; 32], MINUTE);
    assert_eq!(
        tokens.redeem(&t.0, &Uuid::new_v4(), &[1; 32]),
        Err(UpgradeRefusal::WrongBinding)
    );
}

#[test]
fn a_token_expires() {
    let tokens = UpgradeTokens::default();
    let s = Uuid::new_v4();
    let t = tokens.mint(s, [1; 32], Duration::ZERO);
    assert_eq!(
        tokens.redeem(&t.0, &s, &[1; 32]),
        Err(UpgradeRefusal::Expired)
    );
}

#[test]
fn a_new_token_replaces_the_old_and_ending_the_session_revokes_it() {
    let tokens = UpgradeTokens::default();
    let s = Uuid::new_v4();
    let old = tokens.mint(s, [1; 32], MINUTE);
    let new = tokens.mint(s, [1; 32], MINUTE);
    assert_ne!(old, new);
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens.redeem(&old.0, &s, &[1; 32]),
        Err(UpgradeRefusal::UnknownToken)
    );
    tokens.revoke_session(&s);
    assert_eq!(
        tokens.redeem(&new.0, &s, &[1; 32]),
        Err(UpgradeRefusal::UnknownToken)
    );
    // Another session's token is untouched by either.
    let other = Uuid::new_v4();
    let t = tokens.mint(other, [3; 32], MINUTE);
    tokens.revoke_session(&s);
    assert_eq!(tokens.redeem(&t.0, &other, &[3; 32]), Ok(()));
}

#[test]
fn candidates_round_trip_and_bad_ones_are_refused() {
    let offer = DirectCandidates {
        candidates: vec![
            Candidate {
                host: "192.168.1.20".into(),
                port: 7683,
            },
            Candidate {
                host: "fd12:3456::20".into(),
                port: 7683,
            },
        ],
        cert_fingerprint: [0xb0; 32],
        token: UpgradeToken([0x55; 32]),
        expires_in: 120,
    };
    let control = offer.to_control();
    assert_eq!(control["type"], "direct_candidates");
    assert_eq!(control["cert_fingerprint"], hex::encode([0xb0; 32]));
    assert_eq!(control["upgrade_token"], b64(&[0x55; 32]));
    assert_eq!(DirectCandidates::parse(&control).unwrap(), offer);

    let mut too_many = control.clone();
    too_many["candidates"] = json!(vec![
        json!({"host": "10.0.0.1", "port": 1});
        MAX_CANDIDATES + 1
    ]);
    assert!(DirectCandidates::parse(&too_many).is_err());
    for (field, value) in [
        ("cert_fingerprint", json!("abcd")),
        ("upgrade_token", json!("short")),
        ("candidates", json!([{"host": "a b", "port": 1}])),
        ("candidates", json!([{"host": "h", "port": 0}])),
        ("candidates", json!([])),
    ] {
        let mut bad = control.clone();
        bad[field] = value;
        assert!(DirectCandidates::parse(&bad).is_err(), "{field}");
    }
}

#[test]
fn nothing_secret_shows_in_debug_output() {
    let token = UpgradeToken([0x55; 32]);
    let secret = b64(&[0x55; 32]);
    let offer = DirectCandidates {
        candidates: vec![],
        cert_fingerprint: [0; 32],
        token: token.clone(),
        expires_in: 120,
    };
    assert!(!format!("{offer:?}").contains(&secret));
    assert!(!format!("{offer:?}").contains("85, 85"));
    let req = UpgradeRequest::sign(&device_b(), &token, Uuid::new_v4(), &[1; 32], &[2; 32]);
    let shown = format!("{req:?}");
    assert!(
        !shown.contains(&secret) && !shown.contains("85, 85"),
        "{shown}"
    );
}

/// The proof is the §11.2 layout signed by the guest's device key, and
/// it covers the fingerprint: another one does not verify.
#[test]
fn the_upgrade_proof_signs_the_layout_and_the_fingerprint() {
    let guest = device_b();
    let host = device_a().public_identity().ed25519_public;
    let token = UpgradeToken([7; 32]);
    let session = Uuid::new_v4();
    let fp = [9; 32];
    let req = UpgradeRequest::sign(&guest, &token, session, &host, &fp);
    let gid = guest.public_identity().ed25519_public;
    assert_eq!(req.device_id, gid);
    let msg = direct_upgrade(&token.0, &session, &gid, &host, &fp);
    assert!(verify_device_signature(&gid, &msg, &req.signature).is_ok());
    let other = direct_upgrade(&token.0, &session, &gid, &host, &[8; 32]);
    assert!(verify_device_signature(&gid, &other, &req.signature).is_err());
    assert_eq!(UpgradeRequest::parse(&req.to_params()), Ok(req.clone()));
    let mut wrong_version = req.to_params();
    wrong_version["v"] = json!(2);
    assert_eq!(
        UpgradeRequest::parse(&wrong_version),
        Err(UpgradeRefusal::Malformed)
    );
}

#[test]
fn fingerprints_are_64_hex_digits() {
    assert_eq!(parse_fingerprint(&"ab".repeat(32)), Some([0xab; 32]));
    assert_eq!(parse_fingerprint(&"AB".repeat(32)), Some([0xab; 32]));
    assert_eq!(parse_fingerprint("ab"), None);
    assert_eq!(parse_fingerprint(&"zz".repeat(32)), None);
}

/// Moving to a direct transport tells the attached one `Moved`, offers
/// it a handoff for its event subscription, and records the path. A
/// session ending is visible to every transport, including one whose
/// attach signal went away with the move.
#[tokio::test]
async fn attaching_directly_moves_the_session_and_ending_reaches_every_transport() {
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let pipe = reg.attach(&s).unwrap();
    assert_eq!(s.transport_path(), TransportPath::Pipe);
    let mut ended = s.ended_signal();
    let (direct, handoff) = reg.attach_direct(&s).unwrap();
    assert_eq!(*pipe.signal.borrow(), AttachSignal::Moved);
    assert_eq!(*direct.signal.borrow(), AttachSignal::Live);
    assert!(direct.generation > pipe.generation);
    assert_eq!(s.transport_path(), TransportPath::Direct);
    assert_eq!(reg.list()[0].transport, TransportPath::Direct);
    let tx = s.take_handoff().expect("handoff waiting");
    let (events_tx, events) = tokio::sync::broadcast::channel(4);
    let _ = events_tx.send(json!({"event": "x"}));
    tx.send(crate::relay::session::EventHandoff { events, dropped: 2 })
        .unwrap();
    let mut got = handoff.unwrap().await.unwrap();
    assert_eq!(got.dropped, 2);
    assert_eq!(got.events.recv().await.unwrap()["event"], "x");
    // The old transport's detach does not start a grace period.
    reg.detach(&s, pipe.generation);
    assert!(s.is_attached());
    assert!(reg.end(&s, crate::relay::session::end_reason::DEVICE_REVOKED));
    ended.changed().await.unwrap();
    assert_eq!(
        *ended.borrow(),
        Some(crate::relay::session::end_reason::DEVICE_REVOKED)
    );
    assert!(reg.attach_direct(&s).is_none());
}

/// With no transport attached there is nothing to hand over.
#[tokio::test]
async fn attaching_directly_to_a_detached_session_has_no_handoff() {
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(2),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let (_direct, handoff) = reg.attach_direct(&s).unwrap();
    assert!(handoff.is_none());
    let reg = Arc::clone(&reg);
    let token = reg.upgrade_tokens().mint(s.id, [2; 32], MINUTE);
    reg.end_by_host(&s.id);
    assert!(
        reg.upgrade_tokens()
            .redeem(&token.0, &s.id, &[2; 32])
            .is_err(),
        "an ended session's token is gone"
    );
}

#[test]
fn direct_connections_default_on_and_only_false_turns_them_off() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(&dir.path().join("t.db")).unwrap();
    assert!(crate::relay::direct_connections_enabled(&db));
    for (v, on) in [
        ("false", false),
        (" FALSE ", false),
        ("0", false),
        ("true", true),
        ("x", true),
    ] {
        db.set_app_setting(crate::relay::SETTING_DIRECT, v).unwrap();
        assert_eq!(crate::relay::direct_connections_enabled(&db), on, "{v}");
    }
}

#[test]
fn a_guest_probes_no_address_that_cannot_be_another_machine() {
    use crate::relay::session::direct::probe_targets;
    let c = |host: &str| Candidate {
        host: host.into(),
        port: 443,
    };
    let offered = vec![
        c("127.0.0.1"),
        c("127.0.0.2"),
        c("::1"),
        c("169.254.10.1"),
        c("fe80::1"),
        c("0.0.0.0"),
        c("::"),
        c("224.0.0.251"),
        c("ff02::fb"),
        c("::ffff:127.0.0.1"),
        c("::ffff:169.254.1.1"),
        c("localhost"),
        c("LocalHost."),
        c("api.localhost"),
        c("192.168.1.20"),
        c("10.0.0.5"),
        c("fd00::5"),
        c("studio.local"),
    ];
    let hosts = |v: Vec<Candidate>| v.into_iter().map(|c| c.host).collect::<Vec<_>>();
    assert_eq!(
        hosts(probe_targets(&offered, false)),
        ["192.168.1.20", "10.0.0.5", "fd00::5", "studio.local"]
    );
    // The test allowance admits 127.0.0.1 and nothing else.
    assert_eq!(
        hosts(probe_targets(&offered, true)),
        [
            "127.0.0.1",
            "192.168.1.20",
            "10.0.0.5",
            "fd00::5",
            "studio.local"
        ]
    );
}

#[test]
fn only_unexpired_tokens_count_as_live() {
    let tokens = UpgradeTokens::default();
    assert!(!tokens.any_live());
    tokens.mint(Uuid::new_v4(), [1; 32], Duration::from_millis(30));
    assert!(tokens.any_live());
    std::thread::sleep(Duration::from_millis(60));
    assert!(!tokens.any_live());
    assert!(tokens.is_empty(), "expired tokens are dropped");
}

#[tokio::test]
async fn only_an_attached_direct_transport_counts_as_a_direct_attachment() {
    let (registry, _cleanup) = SessionRegistry::new(timings());
    let session = registry.create(
        guest(1),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let pipe = registry.attach(&session).unwrap();
    assert!(!registry.has_direct_attachment());
    let (direct, _handoff) = registry.attach_direct(&session).unwrap();
    drop(pipe);
    assert!(registry.has_direct_attachment());
    registry.detach(&session, direct.generation);
    assert!(!registry.has_direct_attachment());
}
