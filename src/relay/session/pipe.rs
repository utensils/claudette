//! The blind pipe (`relay/PROTOCOL.md` §9) as a pair of frame channels.
//!
//! A [`PipeEnd`] carries opaque binary frames, one Noise message each.
//! Dropping its sender closes the pipe. [`open_ws_pipe`] runs the real
//! `/pipe/v1` WebSocket behind one; [`memory_pipe`] connects two ends in
//! process, for tests and for anything that wants the session layer
//! without a relay.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, Message, protocol::WebSocketConfig};

use super::frame::MAX_CIPHERTEXT;
use crate::relay::error::RelayError;
use crate::relay::http::Secret;

/// Frames buffered per direction between the session and the pipe task.
pub const PIPE_BUFFER: usize = 64;

/// The code of the relay's close frame on a pipe (§9.3), if it sent one.
/// Set before the pipe's channels close, so it is there to read once `rx`
/// returns `None`. Only the relay's word, like the close itself.
#[derive(Debug, Clone, Default)]
pub struct PipeClose(Arc<OnceLock<u16>>);

impl PipeClose {
    pub fn set(&self, code: u16) {
        let _ = self.0.set(code);
    }

    pub fn code(&self) -> Option<u16> {
        self.0.get().copied()
    }
}

/// One end of a pipe. `rx` returns `None` once the other end (or the relay)
/// closed it.
#[derive(Debug)]
pub struct PipeEnd {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
    pub close: PipeClose,
}

/// Two connected ends.
pub fn memory_pipe() -> (PipeEnd, PipeEnd) {
    let (a_tx, b_rx) = mpsc::channel(PIPE_BUFFER);
    let (b_tx, a_rx) = mpsc::channel(PIPE_BUFFER);
    (
        PipeEnd {
            tx: a_tx,
            rx: a_rx,
            close: PipeClose::default(),
        },
        PipeEnd {
            tx: b_tx,
            rx: b_rx,
            close: PipeClose::default(),
        },
    )
}

/// Pipe timings (§9.1, §15).
#[derive(Debug, Clone, Copy)]
pub struct PipeTimings {
    /// TCP + TLS + WebSocket handshake.
    pub connect: Duration,
    /// Waiting for the other end to arrive (the relay gives up at 30 s).
    pub pair: Duration,
    /// WebSocket ping to keep the hop to the relay open.
    pub ping: Duration,
}

impl Default for PipeTimings {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(15),
            pair: Duration::from_secs(35),
            ping: Duration::from_secs(15),
        }
    }
}

/// Open `/pipe/v1` (§9.1): connect, send the ticket as the first text
/// frame, wait for `paired`, then bridge binary frames to a [`PipeEnd`].
/// `url` must already be checked against the relay origin
/// ([`crate::relay::signaling::PipeReady::validate`]).
pub async fn open_ws_pipe(
    url: &str,
    ticket: &Secret,
    timings: PipeTimings,
) -> Result<PipeEnd, RelayError> {
    let ws_config = WebSocketConfig::default()
        .max_message_size(Some(MAX_CIPHERTEXT))
        .max_frame_size(Some(MAX_CIPHERTEXT));
    let connector = if url.starts_with("wss://") {
        tokio_tungstenite::Connector::Rustls(
            crate::relay::channels::tls_config().map_err(RelayError::Network)?,
        )
    } else {
        tokio_tungstenite::Connector::Plain
    };
    let attempt = tokio_tungstenite::connect_async_tls_with_config(
        url,
        Some(ws_config),
        true,
        Some(connector),
    );
    let (mut ws, _) = tokio::time::timeout(timings.connect, attempt)
        .await
        .map_err(|_| RelayError::Network("timed out opening the pipe".into()))?
        .map_err(|e| RelayError::Network(format!("pipe: {e}")))?;
    let first = json!({"v": 1, "ticket": ticket.expose()}).to_string();
    ws.send(Message::Text(first.into()))
        .await
        .map_err(|e| RelayError::Network(format!("pipe: {e}")))?;
    tokio::time::timeout(timings.pair, async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    let v: Value = serde_json::from_str(&text)
                        .map_err(|e| RelayError::Protocol(format!("pipe status: {e}")))?;
                    match v.get("status").and_then(Value::as_str) {
                        Some("waiting") => continue,
                        Some("paired") => return Ok(()),
                        _ => return Err(RelayError::Protocol("unexpected pipe status".into())),
                    }
                }
                Some(Ok(Message::Close(frame))) => {
                    return Err(RelayError::Network(format!(
                        "relay closed the pipe: {}",
                        frame.map_or_else(String::new, |f| format!("{} {}", f.code, f.reason))
                    )));
                }
                Some(Ok(Message::Binary(_))) => {
                    return Err(RelayError::Protocol("binary frame before paired".into()));
                }
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(RelayError::Network(format!("pipe: {e}"))),
                None => return Err(RelayError::Network("pipe closed before pairing".into())),
            }
        }
    })
    .await
    .map_err(|_| RelayError::Timeout)??;

    let (to_session, rx) = mpsc::channel(PIPE_BUFFER);
    let (tx, mut from_session) = mpsc::channel::<Vec<u8>>(PIPE_BUFFER);
    let close = PipeClose::default();
    let closed = close.clone();
    tokio::spawn(async move {
        let (mut sink, mut stream) = ws.split();
        let mut ping = tokio::time::interval(timings.ping);
        ping.tick().await;
        loop {
            tokio::select! {
                incoming = stream.next() => match incoming {
                    Some(Ok(Message::Binary(b))) => {
                        if to_session.send(b.to_vec()).await.is_err() {
                            break;
                        }
                    }
                    // Pings are answered by tungstenite; a text frame after
                    // `paired` is a protocol violation by the relay.
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        if let Some(f) = frame {
                            closed.set(f.code.into());
                        }
                        break;
                    }
                    Some(Ok(Message::Text(_))) | None => break,
                    Some(Ok(Message::Frame(_))) => {}
                    Some(Err(tungstenite::Error::ConnectionClosed)) | Some(Err(_)) => break,
                },
                outgoing = from_session.recv() => match outgoing {
                    Some(frame) => {
                        if sink.send(Message::Binary(frame.into())).await.is_err() {
                            break;
                        }
                    }
                    None => {
                        let _ = sink.send(Message::Close(None)).await;
                        break;
                    }
                },
                _ = ping.tick() => {
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.close().await;
    });
    Ok(PipeEnd { tx, rx, close })
}
