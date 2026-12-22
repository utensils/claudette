//! The Noise session: handshake binding, frame integrity, chunking,
//! rekeying, keepalive and liveness. One test per invariant.

use std::time::Duration;

use serde_json::json;
use uuid::Uuid;

use super::{End, binding, message, secure_pair, timings};
use crate::relay::session::frame::{
    MAX_BODY, MAX_MESSAGE, RPC_FINAL, RPC_MORE, Reassembler, chunk_message,
};
use crate::relay::session::loopback::{Tamper, relayed_pipe};
use crate::relay::session::noise::{Side, handshake};
use crate::relay::session::{EndReason, SessionError, memory_pipe};
use crate::relay::tests::{device_a, device_b, device_mallory};

/// The guest holds a key for the host that is not the host's (a log the
/// relay substituted, or a stale one): the handshake fails on both sides.
#[tokio::test]
async fn handshake_with_a_wrong_static_key_fails() {
    let (mut g, mut h) = memory_pipe();
    let b = binding(Uuid::new_v4());
    let host = tokio::spawn(async move {
        let a = device_a();
        let b_x = device_b().public_identity().x25519_public;
        handshake(
            &mut h,
            &a,
            &b_x,
            &b,
            Side::Responder,
            Duration::from_secs(5),
        )
        .await
    });
    let wrong = device_mallory().public_identity().x25519_public;
    let guest = handshake(
        &mut g,
        &device_b(),
        &wrong,
        &b,
        Side::Initiator,
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(
        host.await.unwrap(),
        Err(SessionError::Handshake(_))
    ));
    // The host dropped its end on failure, so the guest is not left
    // waiting for a second message.
    assert!(matches!(guest, Err(SessionError::PipeClosed)));
}

/// A relay that cross-wires two connects (here: a different pipe id on
/// each side) breaks the prologue, and the handshake fails.
#[tokio::test]
async fn handshake_with_a_different_prologue_fails() {
    let (mut g, mut h) = memory_pipe();
    let guest_binding = binding(Uuid::new_v4());
    let host_binding = crate::relay::session::SessionBinding {
        pipe_id: Uuid::new_v4(),
        ..guest_binding
    };
    let host = tokio::spawn(async move {
        let b_x = device_b().public_identity().x25519_public;
        handshake(
            &mut h,
            &device_a(),
            &b_x,
            &host_binding,
            Side::Responder,
            Duration::from_secs(5),
        )
        .await
    });
    let a_x = device_a().public_identity().x25519_public;
    let guest = handshake(
        &mut g,
        &device_b(),
        &a_x,
        &guest_binding,
        Side::Initiator,
        Duration::from_secs(5),
    )
    .await;
    assert!(matches!(
        host.await.unwrap(),
        Err(SessionError::Handshake(_))
    ));
    assert!(guest.is_err());
}

/// A handshake the peer never answers times out (`handshake_timeout`).
#[tokio::test]
async fn handshake_times_out_without_an_answer() {
    let (mut g, _h, _c) = relayed_pipe(Tamper::None);
    let a_x = device_a().public_identity().x25519_public;
    let r = handshake(
        &mut g,
        &device_b(),
        &a_x,
        &binding(Uuid::new_v4()),
        Side::Initiator,
        Duration::from_millis(200),
    )
    .await;
    assert_eq!(r.err(), Some(SessionError::HandshakeTimeout));
}

/// A frame the relay delivers twice fails to decrypt (the nonce moved
/// on), and the session ends.
#[tokio::test]
async fn a_replayed_frame_ends_the_session() {
    // Guest frames: 0 handshake, 1 hello, 2 the first message.
    let tamper = Tamper::Duplicate {
        from_guest: true,
        index: 2,
    };
    let (guest, mut host, _c) = secure_pair(tamper, timings(), true).await;
    guest.channel.send_json(&json!({"id": 1})).await.unwrap();
    assert_eq!(message(host.next().await), json!({"id": 1}));
    assert_eq!(host.ended().await, EndReason::Decrypt);
}

/// Frames the relay reorders fail to decrypt, and the session ends
/// without delivering either.
#[tokio::test]
async fn reordered_frames_end_the_session() {
    let tamper = Tamper::Swap {
        from_guest: true,
        index: 2,
    };
    let (guest, host, _c) = secure_pair(tamper, timings(), true).await;
    guest.channel.send_json(&json!({"id": 1})).await.unwrap();
    guest.channel.send_json(&json!({"id": 2})).await.unwrap();
    assert_eq!(host.ended().await, EndReason::Decrypt);
    let mut host = host;
    assert!(host.inbound.recv().await.is_none(), "nothing was delivered");
}

/// A message larger than one frame is chunked and arrives whole; a
/// control message interleaved with it does not disturb it.
#[tokio::test]
async fn a_chunked_large_event_round_trips() {
    let (guest, mut host, _c) = secure_pair(Tamper::None, timings(), true).await;
    let big = "x".repeat(3 * MAX_BODY + 123);
    let event = json!({"event": "agent-stream", "payload": {"text": big}});
    assert!(
        chunk_message(&serde_json::to_vec(&event).unwrap())
            .unwrap()
            .len()
            >= 4
    );
    host.channel.send_json(&event).await.unwrap();
    let mut guest = guest;
    assert_eq!(message(guest.next().await), event);
    // And the other way.
    guest.channel.send_json(&event).await.unwrap();
    assert_eq!(message(host.next().await), event);
}

/// The 16 MiB cap holds while reassembling, before the buffer passes it,
/// and a sender refuses to queue a larger message.
#[tokio::test]
async fn a_message_over_16_mib_is_refused() {
    let mut r = Reassembler::default();
    let chunk = vec![b'x'; MAX_BODY];
    let full_chunks = MAX_MESSAGE / MAX_BODY;
    for _ in 0..full_chunks {
        assert_eq!(r.push(false, &chunk).unwrap(), None);
    }
    let rest = MAX_MESSAGE - full_chunks * MAX_BODY;
    assert_eq!(
        r.push(false, &vec![b'x'; rest + 1]),
        Err(SessionError::MessageTooLarge)
    );
    // Exactly the cap is fine.
    let mut r = Reassembler::default();
    for _ in 0..full_chunks {
        r.push(false, &chunk).unwrap();
    }
    assert_eq!(
        r.push(true, &vec![b'x'; rest]).unwrap().map(|m| m.len()),
        Some(MAX_MESSAGE)
    );

    let (guest, _host, _c) = secure_pair(Tamper::None, timings(), true).await;
    let too_big = json!("y".repeat(MAX_MESSAGE));
    assert_eq!(
        guest.channel.send_json(&too_big).await,
        Err(SessionError::MessageTooLarge)
    );
    assert!(guest.channel.is_open());
}

/// Frame plaintexts carry their type; chunk boundaries are as specified.
#[test]
fn chunks_are_more_then_final() {
    let msg = vec![b'z'; MAX_BODY * 2 + 1];
    let chunks = chunk_message(&msg).unwrap();
    let kinds: Vec<u8> = chunks.iter().map(|c| c[0]).collect();
    assert_eq!(kinds, vec![RPC_MORE, RPC_MORE, RPC_FINAL]);
    assert!(chunks.iter().all(|c| c.len() <= MAX_BODY + 1));
    assert!(matches!(
        crate::relay::session::frame::Frame::parse(&[0x7f]),
        Err(SessionError::UnknownFrame(Some(0x7f)))
    ));
}

/// Rekeying every few messages keeps both directions in step.
#[tokio::test]
async fn rekeying_keeps_both_directions_working() {
    let t = crate::relay::session::SessionTimings {
        rekey_messages: 3,
        ..timings()
    };
    let (mut guest, mut host, _c) = secure_pair(Tamper::None, t, true).await;
    for i in 0..25 {
        guest.channel.send_json(&json!({"id": i})).await.unwrap();
        host.channel
            .send_json(&json!({"event": "e", "n": i}))
            .await
            .unwrap();
    }
    for i in 0..25 {
        assert_eq!(message(host.next().await), json!({"id": i}));
        assert_eq!(message(guest.next().await), json!({"event": "e", "n": i}));
    }
    assert!(guest.channel.is_open() && host.channel.is_open());
}

/// An idle session stays up: each side sends `keepalive` before the
/// peer's liveness timeout runs out.
#[tokio::test]
async fn keepalive_prevents_an_idle_close() {
    let t = crate::relay::session::SessionTimings {
        keepalive_after: Duration::from_millis(100),
        liveness: Duration::from_millis(600),
        ..timings()
    };
    let (mut guest, host, _c) = secure_pair(Tamper::None, t, true).await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert!(
        guest.channel.is_open(),
        "guest closed: {:?}",
        *guest.channel.ended().borrow()
    );
    assert!(
        host.channel.is_open(),
        "host closed: {:?}",
        *host.channel.ended().borrow()
    );
    host.channel.send_json(&json!({"id": 1})).await.unwrap();
    assert_eq!(message(guest.next().await), json!({"id": 1}));
}

/// A relay that keeps both sockets open but forwards nothing (a dead
/// peer) is detected: liveness counts only decrypted frames.
#[tokio::test]
async fn liveness_detects_a_dead_peer() {
    let t = crate::relay::session::SessionTimings {
        keepalive_after: Duration::from_millis(100),
        liveness: Duration::from_millis(500),
        ..timings()
    };
    let (guest, host, control) = secure_pair(Tamper::None, t, true).await;
    control.stall();
    assert_eq!(guest.ended().await, EndReason::Dead);
    assert_eq!(host.ended().await, EndReason::Dead);
}

/// The side that notices a dead peer second still reports `Dead`: the
/// stalled relay keeps its socket open after the first side gave up. The
/// host hears from the guest last at the hello, the guest from the host
/// 50 ms later, so the host's liveness runs out first.
#[tokio::test]
async fn a_dead_peer_is_dead_to_the_side_that_notices_second() {
    let t = crate::relay::session::SessionTimings {
        keepalive_after: Duration::from_millis(100),
        liveness: Duration::from_millis(500),
        ..timings()
    };
    let (mut guest, host, control) = secure_pair(Tamper::None, t, true).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    host.channel.send_json(&json!({"id": 1})).await.unwrap();
    assert_eq!(message(guest.next().await), json!({"id": 1}));
    control.stall();
    assert_eq!(host.ended().await, EndReason::Dead);
    assert_eq!(guest.ended().await, EndReason::Dead);
}

/// RPC traffic before the peer's hello is a protocol violation.
#[tokio::test]
async fn rpc_before_hello_is_refused() {
    let (guest, host, _c) = secure_pair(Tamper::None, timings(), false).await;
    guest.channel.send_json(&json!({"id": 1})).await.unwrap();
    assert!(matches!(host.ended().await, EndReason::Protocol(_)));
}

/// A cut pipe ends both sessions, and queued sends then fail.
#[tokio::test]
async fn a_cut_pipe_ends_both_sides() {
    let (guest, host, control) = secure_pair(Tamper::None, timings(), true).await;
    control.cut();
    assert_eq!(guest.ended().await, EndReason::PeerClosed);
    assert_eq!(host.ended().await, EndReason::PeerClosed);
    assert_eq!(
        guest.channel.send_json(&json!({"id": 1})).await,
        Err(SessionError::Closed)
    );
}

// Keep the End helper's fields used in every configuration.
#[allow(dead_code)]
fn _uses(e: End) -> End {
    e
}

/// A session that ends on a protocol error still delivers the frames it
/// had already encrypted, then the `error` control: nonces are
/// sequential, so dropping queued frames would make the error unreadable.
#[tokio::test]
async fn an_error_is_sent_after_the_frames_already_queued() {
    let (mut guest, host, control) = secure_pair(Tamper::None, timings(), false).await;
    // The guest stops reading: the host's frames pile up in the pipe and
    // in its ready queue.
    control.pause_to_guest();
    let total = 200u64;
    for n in 0..total {
        host.channel
            .send_control(json!({"type": "note", "n": n}))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // An RPC frame before hello: the host ends with `protocol_error`.
    guest.channel.send_json(&json!({"id": 1})).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    control.resume_to_guest();
    let mut notes = 0u64;
    let error = loop {
        match guest.next().await {
            crate::relay::session::Inbound::Control(c) if c["type"] == "note" => {
                assert_eq!(c["n"], notes, "in order");
                notes += 1;
            }
            crate::relay::session::Inbound::Control(c) if c["type"] == "error" => break c,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(error["code"], "protocol_error");
    // More than the pipe alone holds: the ready queue was flushed too.
    assert!(
        notes > super::super::pipe::PIPE_BUFFER as u64 + 1,
        "{notes}"
    );
    assert!(matches!(host.ended().await, EndReason::Protocol(_)));
}

/// A consumer that stops taking inbound messages pauses reading from the
/// pipe, but never stalls the session task: it can still be aborted.
#[tokio::test]
async fn a_session_whose_consumer_stopped_reading_can_still_be_aborted() {
    let (guest, host, _c) = secure_pair(Tamper::None, timings(), true).await;
    // The host never reads `host.inbound`; the guest floods it.
    let flood = tokio::spawn({
        let channel = guest.channel.clone();
        async move {
            for n in 0..2000u32 {
                if channel.send_json(&json!({"n": n})).await.is_err() {
                    break;
                }
            }
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(host.channel.is_open());
    host.channel.abort();
    let mut ended = host.channel.ended();
    tokio::time::timeout(Duration::from_secs(3), ended.wait_for(|e| e.is_some()))
        .await
        .expect("aborted at once")
        .unwrap();
    flood.abort();
}

/// `close()` never waits on a peer that stopped reading: with the
/// outbound queue full it returns at once and the session ends.
#[tokio::test]
async fn close_never_waits_on_a_peer_that_stopped_reading() {
    let (_guest, host, control) = secure_pair(Tamper::None, timings(), true).await;
    control.pause_to_guest();
    let mut queued = 0;
    while queued < 10_000 {
        match host
            .channel
            .try_send_json(&json!({"event": "e", "payload": queued}))
        {
            Ok(()) => queued += 1,
            Err(crate::relay::session::TrySendError::Full) => break,
            Err(e) => panic!("{e:?}"),
        }
        if queued % 50 == 0 {
            tokio::task::yield_now().await;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Refill whatever the session took meanwhile, so the queue is full.
    while host
        .channel
        .try_send_json(&json!({"event": "e", "payload": 0}))
        .is_ok()
    {}
    tokio::time::timeout(Duration::from_millis(500), host.channel.close())
        .await
        .expect("close returned at once");
    let mut ended = host.channel.ended();
    tokio::time::timeout(Duration::from_secs(3), ended.wait_for(|e| e.is_some()))
        .await
        .expect("ended")
        .unwrap();
}
