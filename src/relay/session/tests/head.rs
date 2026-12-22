//! The log head in `hello` (§6.6, §10.5): it must name the peer's
//! account; a newer head makes the receiver fetch the log, and a head the
//! relay will not serve is a rollback.

use std::sync::Arc;

use serde_json::{Value, json};
use uuid::Uuid;

use super::account_log;
use crate::relay::device_log::{LogEntry, RevokeReason, VerifiedLog};
use crate::relay::encoding::b64;
use crate::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use crate::relay::session::{PeerHead, SessionError, Signaling, verify_peer_head};
use crate::relay::tests::{device_a, device_b, device_c, origin};

struct World {
    relay: Arc<LoopbackRelay>,
    account: Uuid,
    host: Arc<LoopbackDevice>,
}

/// Host A with B and C in one account; the host pins the log as it is.
fn world() -> World {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(
        account,
        account_log(account, &device_a(), &[&device_b(), &device_c()]),
    );
    let host = relay.device(device_a(), account).unwrap();
    World {
        relay,
        account,
        host,
    }
}

/// Revoke C, signed by the root, on the relay.
fn revoke_c(w: &World) {
    let state = VerifiedLog::verify(w.account, &w.relay.log(w.account)).unwrap();
    let entry = crate::relay::enrol::revoke_entry(
        &device_a(),
        state.state(),
        device_c().public_identity().ed25519_public,
        RevokeReason::Lost,
        10,
    )
    .unwrap();
    w.relay.append_log(w.account, entry);
}

fn hello_with(account: Uuid, entry: &LogEntry) -> Value {
    json!({"type": "hello", "v": 1, "head": {
        "account_id": account.to_string(),
        "seq": entry.seq,
        "hash": b64(&entry.hash()),
    }})
}

fn last(w: &World) -> LogEntry {
    w.relay.log(w.account).last().unwrap().clone()
}

#[tokio::test]
async fn a_hello_head_must_name_the_peers_account() {
    let w = world();
    let other = Uuid::new_v4();
    let r = verify_peer_head(&*w.host, w.account, &hello_with(other, &last(&w))).await;
    assert!(matches!(r, Err(SessionError::Protocol(_))), "{r:?}");
    let r = verify_peer_head(&*w.host, w.account, &json!({"type": "hello", "v": 1})).await;
    assert!(
        matches!(r, Err(SessionError::Protocol(_))),
        "no head: {r:?}"
    );
    let r = verify_peer_head(&*w.host, w.account, &hello_with(w.account, &last(&w))).await;
    assert_eq!(r.unwrap(), PeerHead::Current);
}

#[tokio::test]
async fn a_newer_head_advances_the_pin() {
    let w = world();
    revoke_c(&w);
    let head = last(&w);
    assert_ne!(w.host.pinned_head(w.account).unwrap().0, head.seq);
    let r = verify_peer_head(&*w.host, w.account, &hello_with(w.account, &head)).await;
    assert_eq!(r.unwrap(), PeerHead::Advanced);
    assert_eq!(w.host.pinned_head(w.account), Some((head.seq, head.hash())));
}

#[tokio::test]
async fn a_head_the_relay_will_not_serve_is_a_rollback() {
    let w = world();
    let served = w.relay.log(w.account).len();
    w.relay
        .withhold_log(w.host.device_id(), w.account, served, None);
    revoke_c(&w);
    let r = verify_peer_head(&*w.host, w.account, &hello_with(w.account, &last(&w))).await;
    let r = r.unwrap();
    assert!(matches!(r, PeerHead::Rollback(_)), "{r:?}");
    assert!(!r.allows_session());
    assert_eq!(
        r.refusal_reason(),
        Some(crate::relay::session::end_reason::DEVICE_LOG_ROLLBACK)
    );
}

#[tokio::test]
async fn another_entry_at_a_pinned_seq_is_a_rollback() {
    let w = world();
    let mut forged = last(&w);
    // Same seq, different content: a hash the pin does not hold.
    forged.signature[0] ^= 1;
    let r = verify_peer_head(&*w.host, w.account, &hello_with(w.account, &forged)).await;
    assert!(matches!(r.unwrap(), PeerHead::Rollback(_)));
}

/// A newer head whose log cannot be fetched (the relay stopped answering)
/// is `device_log_unavailable`, not a rollback: the fetch never said what
/// the log holds.
#[tokio::test]
async fn a_head_whose_log_cannot_be_fetched_is_unavailable() {
    let w = world();
    let served = w.relay.log(w.account).len();
    w.relay
        .withhold_then_fail(w.host.device_id(), w.account, served, 0);
    revoke_c(&w);
    let r = verify_peer_head(&*w.host, w.account, &hello_with(w.account, &last(&w))).await;
    let r = r.unwrap();
    assert!(matches!(r, PeerHead::Unavailable(_)), "{r:?}");
    assert_eq!(
        r.refusal_reason(),
        Some(crate::relay::session::end_reason::DEVICE_LOG_UNAVAILABLE)
    );
}
