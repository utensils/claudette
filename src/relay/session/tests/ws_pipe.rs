//! `/pipe/v1` over a real WebSocket (§9.1) against a minimal local pipe
//! endpoint: the ticket goes in the first text frame (never the URL),
//! `waiting` then `paired`, binary frames both ways, and a close on one
//! end reaches the other.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::{binding, message, timings};
use crate::relay::http::Secret;
use crate::relay::session::SecureChannel;
use crate::relay::session::exchange_hello;
use crate::relay::session::noise::{Side, handshake};
use crate::relay::session::pipe::{PipeTimings, open_ws_pipe};
use crate::relay::tests::{device_a, device_b};

/// Accepts exactly two pipe sockets presenting known tickets, pairs them
/// and forwards binary frames. Records the request paths it saw.
// tungstenite's header callback returns its large `ErrorResponse`.
#[allow(clippy::result_large_err)]
async fn pipe_endpoint(tickets: HashSet<String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/pipe/v1", listener.local_addr().unwrap());
    let paths = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&paths);
    tokio::spawn(async move {
        let mut ends = Vec::new();
        for _ in 0..2 {
            let (tcp, _) = listener.accept().await.unwrap();
            let seen = Arc::clone(&seen);
            let mut ws = tokio_tungstenite::accept_hdr_async(
                tcp,
                move |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    seen.lock().unwrap().push(req.uri().to_string());
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let Some(Ok(Message::Text(first))) = ws.next().await else {
                panic!("first frame must be the ticket text frame");
            };
            let v: Value = serde_json::from_str(&first).unwrap();
            assert_eq!(v["v"], 1);
            assert!(
                tickets.contains(v["ticket"].as_str().unwrap()),
                "known ticket"
            );
            if ends.is_empty() {
                ws.send(Message::Text(
                    json!({"status": "waiting"}).to_string().into(),
                ))
                .await
                .unwrap();
            }
            ends.push(ws);
        }
        for ws in ends.iter_mut() {
            ws.send(Message::Text(
                json!({"status": "paired", "pipe_id": Uuid::new_v4().to_string()})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        }
        let b = ends.pop().unwrap();
        let a = ends.pop().unwrap();
        let (mut a_tx, mut a_rx) = a.split();
        let (mut b_tx, mut b_rx) = b.split();
        let (done_tx, mut done_rx) = mpsc::channel::<()>(2);
        let d1 = done_tx.clone();
        tokio::spawn(async move {
            while let Some(Ok(m)) = a_rx.next().await {
                match m {
                    Message::Binary(_) => {
                        if b_tx.send(m).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            let _ = b_tx.send(Message::Close(None)).await;
            let _ = d1.send(()).await;
        });
        tokio::spawn(async move {
            while let Some(Ok(m)) = b_rx.next().await {
                match m {
                    Message::Binary(_) => {
                        if a_tx.send(m).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            let _ = a_tx.send(Message::Close(None)).await;
            let _ = done_tx.send(()).await;
        });
        let _ = done_rx.recv().await;
    });
    (url, paths)
}

#[tokio::test]
async fn a_websocket_pipe_carries_a_noise_session() {
    let (url, paths) =
        pipe_endpoint(["guest-ticket".to_string(), "host-ticket".to_string()].into()).await;
    let t = PipeTimings {
        connect: Duration::from_secs(5),
        pair: Duration::from_secs(5),
        ping: Duration::from_millis(200),
    };
    let (gt_secret, ht_secret) = (Secret::new("guest-ticket"), Secret::new("host-ticket"));
    let (g, h) = tokio::join!(
        open_ws_pipe(&url, &gt_secret, t),
        open_ws_pipe(&url, &ht_secret, t),
    );
    let (mut g, mut h) = (g.unwrap(), h.unwrap());
    for p in paths.lock().unwrap().iter() {
        assert_eq!(p, "/pipe/v1", "the ticket never appears in the URL");
    }

    let b = binding(Uuid::new_v4());
    let a_x = device_a().public_identity().x25519_public;
    let b_x = device_b().public_identity().x25519_public;
    let (guest_id, host_id) = (device_b(), device_a());
    let (gt, ht) = tokio::join!(
        handshake(
            &mut g,
            &guest_id,
            &a_x,
            &b,
            Side::Initiator,
            Duration::from_secs(5)
        ),
        handshake(
            &mut h,
            &host_id,
            &b_x,
            &b,
            Side::Responder,
            Duration::from_secs(5)
        ),
    );
    let (gc, mut gi) = SecureChannel::start(g, gt.unwrap(), timings());
    let (hc, mut hi) = SecureChannel::start(h, ht.unwrap(), timings());
    let hello = json!({"type": "hello", "v": 1});
    let (x, y) = tokio::join!(
        exchange_hello(&gc, &mut gi, hello.clone(), Duration::from_secs(5)),
        exchange_hello(&hc, &mut hi, hello, Duration::from_secs(5)),
    );
    x.unwrap();
    y.unwrap();
    let big = json!({"id": 1, "result": "q".repeat(200_000)});
    gc.send_json(&big).await.unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), hi.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(message(got), big);

    // Closing one end closes the other's.
    gc.close().await;
    let mut ended = hc.ended();
    tokio::time::timeout(Duration::from_secs(5), ended.wait_for(|e| e.is_some()))
        .await
        .expect("the host side ends when the guest closes")
        .unwrap();
}

#[tokio::test]
async fn an_unknown_pipe_endpoint_fails_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/pipe/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let _ = ws.next().await;
        let _ = ws
            .close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: 4001.into(),
                reason: "bad_ticket".into(),
            }))
            .await;
    });
    let err = open_ws_pipe(&url, &Secret::new("nope"), PipeTimings::default())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("4001"), "{err}");
}

/// The relay's close code on a paired pipe is there once the pipe ends.
#[tokio::test]
async fn a_paired_pipe_keeps_the_relays_close_code() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/pipe/v1", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let _ = ws.next().await;
        let paired = json!({"status": "paired", "pipe_id": Uuid::new_v4().to_string()});
        ws.send(Message::Text(paired.to_string().into()))
            .await
            .unwrap();
        let _ = ws
            .close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame {
                code: 4010.into(),
                reason: "revoked".into(),
            }))
            .await;
        // Keep the socket until the client answered the close.
        while let Some(Ok(_)) = ws.next().await {}
    });
    let mut pipe = open_ws_pipe(&url, &Secret::new("t"), PipeTimings::default())
        .await
        .unwrap();
    let end = tokio::time::timeout(Duration::from_secs(20), pipe.rx.recv())
        .await
        .expect("the pipe ends");
    assert_eq!(end, None);
    assert_eq!(pipe.close.code(), Some(4010));
}
