//! The running Noise session (`relay/PROTOCOL.md` §9.1, §10.4 to §10.6).
//!
//! One task owns the [`TransportState`] and both halves of the pipe, so
//! the order frames are encrypted in is the order they go on the wire, and
//! a JSON message's chunks are never interleaved with another message's.
//! Callers queue whole JSON messages and control objects through a
//! [`SecureChannel`]; inbound messages come out of the receiver
//! [`SecureChannel::start`] returns.
//!
//! The task also does the session's housekeeping:
//! - rekeys its sending direction every `rekey_messages` messages or
//!   `rekey_interval`, whichever comes first (§10.6);
//! - sends `keepalive` after `keepalive_after` without sending (§9.1);
//! - ends the session after `liveness` without decrypting anything from
//!   the peer: a relay that answers pings proves nothing about the peer;
//! - ends it at the first decryption failure, unknown frame type,
//!   oversized message or RPC frame before the peer's `hello` (§10.4,
//!   §10.5).
//!
//! The task never waits on one thing alone: a consumer that stops taking
//! inbound messages pauses reading from the pipe (backpressure reaches
//! the peer), but outbound traffic, closing and [`SecureChannel::abort`]
//! still go through, so a session can always be torn down.

use std::collections::VecDeque;

use serde_json::{Value, json};
use snow::TransportState;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::frame::{self, CONTROL, Frame, MAX_MESSAGE, REKEY, Reassembler};
use super::pipe::PipeEnd;
use super::{EndReason, SessionError, SessionTimings};
use crate::relay::path_stats::PathBytes;

/// Inbound messages buffered for the consumer.
const INBOUND_BUFFER: usize = 256;
/// Outbound messages queued before the session.
pub const OUTBOUND_BUFFER: usize = 256;
/// Encrypted frames held while the pipe is slow, before the task stops
/// taking new outbound messages.
const READY_HIGH_WATER: usize = 64;
/// After [`SecureChannel::close`], how long the task keeps flushing queued
/// frames into a pipe the peer is not reading before it gives up.
pub const CLOSE_DRAIN: std::time::Duration = std::time::Duration::from_secs(2);

/// An abort request, with the control object to send as the last frame.
#[derive(Debug, Clone, Default)]
enum Abort {
    #[default]
    No,
    Now,
    WithFinal(Value),
}

/// What the peer sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    /// One reassembled JSON message (request, response or event).
    Message(Value),
    /// One control object other than `keepalive` (which the session
    /// consumes).
    Control(Value),
}

enum Outbound {
    Json(Vec<u8>),
    Control(Value),
    Close,
}

/// A handle to a running session. Cheap to clone; the session closes once
/// every handle is dropped or [`SecureChannel::close`] is called.
#[derive(Clone)]
pub struct SecureChannel {
    out: mpsc::Sender<Outbound>,
    ended: watch::Receiver<Option<EndReason>>,
    abort: std::sync::Arc<watch::Sender<Abort>>,
}

impl std::fmt::Debug for SecureChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecureChannel")
            .field("ended", &*self.ended.borrow())
            .finish_non_exhaustive()
    }
}

impl SecureChannel {
    /// Start the session task on a pipe whose handshake completed.
    pub fn start(
        pipe: PipeEnd,
        transport: TransportState,
        timings: SessionTimings,
    ) -> (Self, mpsc::Receiver<Inbound>) {
        Self::start_counted(pipe, transport, timings, PathBytes::detached())
    }

    /// [`Self::start`], counting the ciphertext bytes that cross the pipe
    /// into `bytes` (#1130).
    pub fn start_counted(
        pipe: PipeEnd,
        transport: TransportState,
        timings: SessionTimings,
        bytes: PathBytes,
    ) -> (Self, mpsc::Receiver<Inbound>) {
        let (out_tx, out_rx) = mpsc::channel(OUTBOUND_BUFFER);
        let (in_tx, in_rx) = mpsc::channel(INBOUND_BUFFER);
        let (ended_tx, ended_rx) = watch::channel(None);
        let (abort_tx, abort_rx) = watch::channel(Abort::No);
        let now = Instant::now();
        let engine = Engine {
            ts: transport,
            timings,
            ready: VecDeque::new(),
            reassembler: Reassembler::default(),
            sent_since_rekey: 0,
            last_rekey: now,
            last_sent: now,
            last_heard: now,
            hello_seen: false,
            pending_in: None,
            bytes,
        };
        tokio::spawn(engine.run(pipe, out_rx, in_tx, ended_tx, abort_rx));
        (
            Self {
                out: out_tx,
                ended: ended_rx,
                abort: std::sync::Arc::new(abort_tx),
            },
            in_rx,
        )
    }

    /// Queue one JSON message (request, response or event).
    pub async fn send_json(&self, value: &Value) -> Result<(), SessionError> {
        let bytes = encode(value)?;
        self.out
            .send(Outbound::Json(bytes))
            .await
            .map_err(|_| SessionError::Closed)
    }

    /// Queue one JSON message without waiting. `Err(Full)` when the
    /// session is backed up; events use this, and a full queue is treated
    /// like a lagging subscriber (`server-events-dropped`).
    pub fn try_send_json(&self, value: &Value) -> Result<(), TrySendError> {
        let bytes = encode(value).map_err(TrySendError::Session)?;
        self.out
            .try_send(Outbound::Json(bytes))
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TrySendError::Full,
                mpsc::error::TrySendError::Closed(_) => TrySendError::Session(SessionError::Closed),
            })
    }

    /// Queue one control object (`{"type": ...}`, §10.5).
    pub async fn send_control(&self, value: Value) -> Result<(), SessionError> {
        self.out
            .send(Outbound::Control(value))
            .await
            .map_err(|_| SessionError::Closed)
    }

    /// Queue one control object without waiting. `false` when the
    /// session is backed up or ended: the caller does not wait on a peer
    /// that stopped reading (`session_ended`, `role_changed`).
    pub fn try_send_control(&self, value: Value) -> bool {
        self.out.try_send(Outbound::Control(value)).is_ok()
    }

    /// Send what is queued, then close the pipe. Never waits on the peer:
    /// with the outbound queue full it aborts at once, and the session
    /// task gives up flushing after [`CLOSE_DRAIN`].
    pub async fn close(&self) {
        if self.out.try_send(Outbound::Close).is_err() {
            self.abort();
        }
    }

    /// End the session now, dropping whatever is queued, and close the
    /// pipe.
    pub fn abort(&self) {
        self.abort.send_if_modified(|a| {
            let first = matches!(a, Abort::No);
            if first {
                *a = Abort::Now;
            }
            first
        });
    }

    /// End the session with `control` (`session_ended`) as its last
    /// frame. It does not wait for room in the outbound queue: it is
    /// encrypted after the frames already encrypted and flushed for at
    /// most [`CLOSE_DRAIN`], so a peer that is merely slow still learns
    /// why, and one that stopped reading cannot hold the session.
    pub fn end_with_control(&self, control: Value) {
        self.abort.send_if_modified(|a| {
            let first = matches!(a, Abort::No | Abort::Now);
            if first {
                *a = Abort::WithFinal(control);
            }
            first
        });
    }

    /// `Some(reason)` once the session ended.
    pub fn ended(&self) -> watch::Receiver<Option<EndReason>> {
        self.ended.clone()
    }

    pub fn is_open(&self) -> bool {
        self.ended.borrow().is_none()
    }
}

/// Why [`SecureChannel::try_send_json`] did not queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrySendError {
    Full,
    Session(SessionError),
}

fn encode(value: &Value) -> Result<Vec<u8>, SessionError> {
    let bytes = serde_json::to_vec(value).map_err(|e| SessionError::Protocol(e.to_string()))?;
    if bytes.len() > MAX_MESSAGE {
        return Err(SessionError::MessageTooLarge);
    }
    Ok(bytes)
}

struct Engine {
    ts: TransportState,
    timings: SessionTimings,
    /// Encrypted frames in wire order, waiting for room in the pipe.
    ready: VecDeque<Vec<u8>>,
    reassembler: Reassembler,
    sent_since_rekey: u64,
    last_rekey: Instant,
    last_sent: Instant,
    last_heard: Instant,
    hello_seen: bool,
    /// A decrypted message the consumer has not taken yet. While it is
    /// held, nothing more is read from the pipe.
    pending_in: Option<Inbound>,
    /// Ciphertext bytes in and out of the pipe (#1130).
    bytes: PathBytes,
}

impl Engine {
    async fn run(
        mut self,
        pipe: PipeEnd,
        mut out_rx: mpsc::Receiver<Outbound>,
        in_tx: mpsc::Sender<Inbound>,
        ended: watch::Sender<Option<EndReason>>,
        mut abort: watch::Receiver<Abort>,
    ) {
        let PipeEnd {
            tx: pipe_tx,
            rx: mut pipe_rx,
            close: pipe_close,
        } = pipe;
        let mut closing: Option<Instant> = None;
        let mut abort_live = true;
        let mut final_control: Option<Value> = None;
        let reason = loop {
            if closing.is_some() && self.ready.is_empty() {
                break EndReason::Closed;
            }
            let keepalive_at = self.last_sent + self.timings.keepalive_after;
            let dead_at = self.last_heard + self.timings.liveness;
            let drain_until = closing.unwrap_or_else(Instant::now);
            let step: Result<(), EndReason> = tokio::select! {
                biased;
                aborted = abort.wait_for(|a| !matches!(a, Abort::No)), if abort_live => match aborted {
                    Ok(a) => {
                        if let Abort::WithFinal(v) = &*a {
                            final_control = Some(v.clone());
                        }
                        Err(EndReason::Closed)
                    }
                    // Every handle is gone: not an abort. The outbound
                    // queue closing does the orderly close.
                    Err(_) => {
                        abort_live = false;
                        Ok(())
                    }
                },
                _ = tokio::time::sleep_until(drain_until), if closing.is_some() => {
                    Err(EndReason::Closed)
                }
                permit = in_tx.reserve(), if self.pending_in.is_some() => {
                    // The peer was alive when this arrived; the wait was
                    // the consumer's.
                    self.last_heard = Instant::now();
                    // With nobody reading inbound any more, it is dropped.
                    if let (Ok(permit), Some(m)) = (permit, self.pending_in.take()) {
                        permit.send(m);
                    }
                    Ok(())
                }
                permit = pipe_tx.reserve(), if !self.ready.is_empty() => match permit {
                    Ok(permit) => {
                        if let Some(f) = self.ready.pop_front() {
                            self.bytes.add_out(f.len());
                            permit.send(f);
                        }
                        Ok(())
                    }
                    Err(_) => Err(EndReason::of_closed_pipe(pipe_close.code())),
                },
                incoming = pipe_rx.recv(), if self.pending_in.is_none() => match incoming {
                    Some(ciphertext) => {
                        self.bytes.add_in(ciphertext.len());
                        self.receive(&ciphertext)
                    }
                    None => Err(EndReason::of_closed_pipe(pipe_close.code())),
                },
                msg = out_rx.recv(), if closing.is_none() && self.ready.len() < READY_HIGH_WATER => {
                    match msg {
                        Some(Outbound::Json(bytes)) => self.queue_json(&bytes),
                        Some(Outbound::Control(v)) => self.queue_control(&v),
                        Some(Outbound::Close) | None => {
                            closing = Some(Instant::now() + CLOSE_DRAIN);
                            Ok(())
                        }
                    }
                }
                _ = tokio::time::sleep_until(keepalive_at), if closing.is_none() && self.ready.is_empty() => {
                    self.queue_control(&json!({"type": "keepalive"}))
                }
                _ = tokio::time::sleep_until(dead_at), if self.pending_in.is_none() => {
                    Err(EndReason::Dead)
                }
            };
            if let Err(reason) = step {
                // Tell the peer why when it broke a rule, best effort.
                // Frames already encrypted go first: nonces are sequential,
                // so the error frame is only readable after them.
                let last = match reason.error_code() {
                    Some(code) => {
                        Some(json!({"type": "error", "code": code, "message": reason.to_string()}))
                    }
                    None => final_control.take(),
                };
                if let Some(last) = last {
                    let _ = self.queue_control(&last);
                    let deadline = Instant::now() + CLOSE_DRAIN;
                    while let Some(f) = self.ready.pop_front() {
                        self.bytes.add_out(f.len());
                        if !matches!(
                            tokio::time::timeout_at(deadline, pipe_tx.send(f)).await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                }
                break reason;
            }
        };
        tracing::debug!(target: "claudette::relay", reason = %reason, "relayed session ended");
        let _ = ended.send(Some(reason));
        // Dropping `pipe_tx` closes the pipe.
    }

    fn encrypt(&mut self, plaintext: &[u8]) -> Result<(), EndReason> {
        let mut buf = vec![0u8; plaintext.len() + frame::TAG_LEN];
        let n = self
            .ts
            .write_message(plaintext, &mut buf)
            .map_err(|e| EndReason::Protocol(format!("encrypt: {e:?}")))?;
        buf.truncate(n);
        self.ready.push_back(buf);
        self.sent_since_rekey += 1;
        self.last_sent = Instant::now();
        Ok(())
    }

    /// Encrypt one frame, rekeying the sending direction first when due.
    fn send_frame(&mut self, plaintext: &[u8]) -> Result<(), EndReason> {
        if self.sent_since_rekey >= self.timings.rekey_messages
            || self.last_rekey.elapsed() >= self.timings.rekey_interval
        {
            self.encrypt(&[REKEY])?;
            self.ts.rekey_outgoing();
            self.sent_since_rekey = 0;
            self.last_rekey = Instant::now();
        }
        self.encrypt(plaintext)
    }

    fn queue_json(&mut self, bytes: &[u8]) -> Result<(), EndReason> {
        let chunks = frame::chunk_message(bytes).map_err(|_| EndReason::MessageTooLarge)?;
        for c in chunks {
            self.send_frame(&c)?;
        }
        Ok(())
    }

    fn queue_control(&mut self, v: &Value) -> Result<(), EndReason> {
        let body = serde_json::to_vec(v).map_err(|e| EndReason::Protocol(e.to_string()))?;
        if body.len() > frame::MAX_BODY {
            return Err(EndReason::Protocol("control message too large".into()));
        }
        self.send_frame(&frame::plaintext(CONTROL, &body))
    }

    /// Decrypt and act on one frame; a complete message or control object
    /// is held in `pending_in` for the consumer.
    fn receive(&mut self, ciphertext: &[u8]) -> Result<(), EndReason> {
        if ciphertext.len() > frame::MAX_CIPHERTEXT {
            return Err(EndReason::Protocol("frame over 65535 bytes".into()));
        }
        let mut buf = vec![0u8; ciphertext.len()];
        let n = self
            .ts
            .read_message(ciphertext, &mut buf)
            .map_err(|_| EndReason::Decrypt)?;
        self.last_heard = Instant::now();
        let frame = Frame::parse(&buf[..n]).map_err(|_| EndReason::UnknownFrame)?;
        match frame {
            Frame::Rekey => {
                self.ts.rekey_incoming();
                Ok(())
            }
            Frame::RpcChunk { last, body } => {
                if !self.hello_seen {
                    return Err(EndReason::Protocol("RPC frame before hello".into()));
                }
                let message = self
                    .reassembler
                    .push(last, &body)
                    .map_err(|_| EndReason::MessageTooLarge)?;
                if let Some(bytes) = message {
                    let value: Value = serde_json::from_slice(&bytes)
                        .map_err(|e| EndReason::Protocol(format!("RPC message: {e}")))?;
                    self.pending_in = Some(Inbound::Message(value));
                }
                Ok(())
            }
            Frame::Control(body) => {
                let value: Value = serde_json::from_slice(&body)
                    .map_err(|e| EndReason::Protocol(format!("control message: {e}")))?;
                match value.get("type").and_then(Value::as_str) {
                    Some("keepalive") => Ok(()),
                    Some(t) => {
                        if t == "hello" {
                            self.hello_seen = true;
                        }
                        self.pending_in = Some(Inbound::Control(value));
                        Ok(())
                    }
                    None => Err(EndReason::Protocol("control message without a type".into())),
                }
            }
        }
    }
}
