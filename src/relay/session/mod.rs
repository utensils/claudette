//! Relayed sessions (`relay/PROTOCOL.md` §9 to §11; issue #1119).
//!
//! Layers, bottom up:
//! - [`pipe`]: the blind pipe as a pair of frame channels (`/pipe/v1`, or
//!   in process).
//! - [`noise`]: the `Noise_KK_25519_ChaChaPoly_BLAKE2s` handshake bound to
//!   the connect request by the prologue.
//! - [`frame`], [`engine`]: typed, chunked frames inside Noise, rekeying,
//!   keepalive and end-to-end liveness ([`SecureChannel`]).
//! - [`transport`]: [`RelayTransport`], the guest's
//!   [`crate::transport::Transport`] over a session.
//! - `own_access`: what the relay says about this device's own access, and
//!   the one place that turns it into a session's end reason (#1148).
//! - [`registry`]: the host's logical sessions: caller identity and a role
//!   and scope that can change while the session is live, terminals that
//!   outlive a transport for the grace period, revocation.
//! - [`access`]: person grants for other accounts' devices (#1126), the
//!   host user's per-connect approval, and applying grant changes to live
//!   sessions.
//! - [`direct`]: the direct upgrade (§11.1 to §11.3): candidates and
//!   single-use tokens sent inside Noise, the signed upgrade proof, and the
//!   guest's probe of the host's WSS listener with the certificate pinned.
//! - [`acceptor`], [`guest`]: the connect flows on each side, over the
//!   [`Signaling`] seam that [`crate::relay::RelayClient`] implements.
//! - `loopback`: an in-process relay implementing [`Signaling`], for
//!   tests here and in `claudette-server` (feature `relay-test-support`).
//!
//! What serves a relayed session's requests is not here: the
//! `claudette-server` crate drives a session through its `RpcHost` with
//! the same role checks as a paired WSS connection.

pub mod acceptor;
pub mod access;
pub mod direct;
pub mod engine;
pub mod frame;
pub mod guest;
#[cfg(any(test, feature = "relay-test-support"))]
pub mod loopback;
pub mod noise;
mod own_access;
pub mod pipe;
pub mod registry;
pub mod signaling;
pub mod transport;

#[cfg(test)]
mod tests;

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

pub use acceptor::{AcceptorConfig, AcceptorHandle, SessionServer, run_acceptor};
pub use access::{GuestAccess, JoinApprovals, JoinRequest, apply_to_sessions};
pub use direct::{
    Candidate, DirectEndpoint, DirectOffer, TransportPath, UpgradeRefusal, UpgradeRequest,
    UpgradeTokens,
};
pub use engine::{Inbound, SecureChannel, TrySendError};
pub use guest::{ConnectOptions, connect, connect_to_contact, connect_with};
pub use noise::{SessionBinding, Side};
pub use pipe::{PipeEnd, memory_pipe};
pub use registry::{
    AttachSignal, Attachment, Cleanup, EventHandoff, GuestIdentity, LogicalSession, ResumeRefusal,
    SessionRegistry, SessionSummary,
};
pub use signaling::{GuestStatus, PeerHead, Signaling};
pub use transport::RelayTransport;

/// Session timings and thresholds (§10, §11, §15). Tests shorten them.
#[derive(Debug, Clone, Copy)]
pub struct SessionTimings {
    /// The Noise handshake, from `paired` (§10.3).
    pub handshake: Duration,
    /// Waiting for the peer's `hello` after the handshake.
    pub hello: Duration,
    /// Send `keepalive` after this long without sending (§9.1).
    pub keepalive_after: Duration,
    /// End the session after this long without decrypting a frame.
    pub liveness: Duration,
    /// Rekey the sending direction after this many messages (§10.6).
    pub rekey_messages: u64,
    /// ... or after this long.
    pub rekey_interval: Duration,
    /// Host: keep a session whose transports are all gone (§11.4).
    pub grace: Duration,
    /// Guest: wait for the host's answer and the pipe ticket (§8.4).
    pub connect: Duration,
    /// Guest: backstop on one request (as `transport::ws::Timeouts`).
    pub request: Duration,
    /// Host: re-validate guest logs while their sessions are live (§11.5).
    pub recheck: Duration,
    /// Host: how long a direct-upgrade token is valid (§11.1).
    pub upgrade_token: Duration,
    /// Guest: connect timeout of one direct probe (§11.2).
    pub probe_connect: Duration,
    /// Guest: cap on a whole direct attempt, probes and `authenticate`.
    pub probe_total: Duration,
    /// Guest: at most one direct attempt per this interval (§11.4).
    pub probe_interval: Duration,
    /// Both: how long the pipe stays open after `transport_moved` for
    /// responses to requests it carried (§11.3 step 4).
    pub cutover_drain: Duration,
    /// Guest: after the relay closed the pipe as revoked (`4010`), how long
    /// to wait for this device's own control socket to say whether it was
    /// this device (§11.5). The two closes arrive on separate connections.
    pub revoked_settle: Duration,
}

impl Default for SessionTimings {
    fn default() -> Self {
        Self {
            handshake: Duration::from_secs(15),
            hello: Duration::from_secs(15),
            keepalive_after: Duration::from_secs(30),
            liveness: Duration::from_secs(45),
            rekey_messages: 65_536,
            rekey_interval: Duration::from_secs(30 * 60),
            grace: Duration::from_secs(60),
            connect: Duration::from_secs(40),
            request: Duration::from_secs(10 * 60),
            recheck: Duration::from_secs(10 * 60),
            upgrade_token: Duration::from_secs(120),
            probe_connect: Duration::from_secs(5),
            probe_total: Duration::from_secs(10),
            probe_interval: Duration::from_secs(60),
            cutover_drain: Duration::from_secs(30),
            revoked_settle: Duration::from_secs(2),
        }
    }
}

/// Most concurrent logical sessions per guest account other than the
/// host's own (§8.2 step 5).
pub const MAX_SESSIONS_PER_OTHER_ACCOUNT: usize = 4;

/// Why a relayed session could not be set up or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// The Noise handshake failed (wrong static key, prologue mismatch,
    /// tampered message).
    Handshake(String),
    /// The handshake did not finish within the deadline
    /// (`handshake_timeout`).
    HandshakeTimeout,
    /// The pipe closed.
    PipeClosed,
    /// The session ended.
    Closed,
    /// A reassembled message would exceed 16 MiB (`message_too_large`).
    MessageTooLarge,
    /// A frame type this version does not know (`unknown_frame`).
    UnknownFrame(Option<u8>),
    /// The peer broke the session protocol.
    Protocol(String),
    /// The host denied the connect request.
    Denied(crate::relay::layouts::DenyReason),
    /// The relay cancelled the connect request.
    Cancelled(String),
    /// A step of the connect flow did not complete in time.
    Timeout(&'static str),
    /// The relay or its client failed.
    Relay(crate::relay::RelayError),
    /// The host ended the session before its `hello` (`session_ended`
    /// with this reason).
    Ended(String),
    /// The peer's `hello` reported a log head this device could not
    /// verify: `reason` is `device_log_rollback`, `device_log_unavailable`,
    /// `access_revoked` or [`IDENTITY_CHANGED`] (§6.6, §10.5).
    PeerLog {
        reason: &'static str,
        detail: String,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Handshake(e) => write!(f, "secure session handshake failed: {e}"),
            Self::HandshakeTimeout => f.write_str("secure session handshake timed out"),
            Self::PipeClosed => f.write_str("the relay pipe closed"),
            Self::Closed => f.write_str("the relayed session ended"),
            Self::MessageTooLarge => f.write_str("message larger than 16 MiB"),
            Self::UnknownFrame(t) => write!(f, "unknown frame type {t:?}"),
            Self::Protocol(e) => write!(f, "relayed session protocol error: {e}"),
            Self::Denied(r) => write!(f, "the host refused the connection ({r:?})"),
            Self::Cancelled(r) => write!(f, "the relay cancelled the connection ({r})"),
            Self::Timeout(what) => write!(f, "timed out waiting for {what}"),
            Self::Relay(e) => e.fmt(f),
            Self::Ended(r) => write!(f, "the host ended the session ({r})"),
            Self::PeerLog { reason, detail } => {
                write!(
                    f,
                    "the peer's device log did not check out ({reason}): {detail}"
                )
            }
        }
    }
}

impl std::error::Error for SessionError {}

impl From<crate::relay::RelayError> for SessionError {
    fn from(e: crate::relay::RelayError) -> Self {
        Self::Relay(e)
    }
}

/// Why a running session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EndReason {
    /// Closed on this side.
    Closed,
    /// The pipe closed (peer or relay).
    PeerClosed,
    /// The relay closed the pipe with `4010`: it says a device in it was
    /// revoked (§9.3). Both ends get the code, so it does not say which.
    PipeRevoked,
    /// Nothing decrypted from the peer within the liveness timeout.
    Dead,
    /// A frame failed to decrypt (tampered, replayed or reordered).
    Decrypt,
    /// A frame type this version does not know.
    UnknownFrame,
    /// A reassembled message over 16 MiB.
    MessageTooLarge,
    /// Any other protocol violation.
    Protocol(String),
}

impl EndReason {
    /// The reason for a pipe that closed with `code`.
    fn of_closed_pipe(code: Option<u16>) -> Self {
        match code {
            Some(own_access::CLOSE_REVOKED) => Self::PipeRevoked,
            _ => Self::PeerClosed,
        }
    }

    /// The `CONTROL error` code sent to a peer that broke a rule.
    fn error_code(&self) -> Option<&'static str> {
        match self {
            Self::UnknownFrame => Some("unknown_frame"),
            Self::MessageTooLarge => Some("message_too_large"),
            Self::Protocol(_) => Some("protocol_error"),
            _ => None,
        }
    }
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("closed"),
            Self::PeerClosed => f.write_str("the peer or the relay closed the pipe"),
            Self::PipeRevoked => {
                f.write_str("the relay closed the pipe because a device in it was revoked")
            }
            Self::Dead => f.write_str("no traffic from the peer within the liveness timeout"),
            Self::Decrypt => f.write_str("a frame failed to decrypt"),
            Self::UnknownFrame => f.write_str("unknown frame type"),
            Self::MessageTooLarge => f.write_str("message larger than 16 MiB"),
            Self::Protocol(e) => write!(f, "protocol error: {e}"),
        }
    }
}

/// [`SessionError::PeerLog`]'s reason when the relay serves the peer's
/// account under another root (§6.7). The guest's own finding, never sent.
pub const IDENTITY_CHANGED: &str = "identity_changed";

/// Session end reasons a host sends in `session_ended` (§10.5, §11.5).
pub mod end_reason {
    pub const ACCESS_REVOKED: &str = "access_revoked";
    pub const DEVICE_REVOKED: &str = "device_revoked";
    pub const ENDED_BY_HOST: &str = "ended_by_host";
    /// The guest's `hello` reported a log head the relay will not serve
    /// (§6.6). An amendment to the §10.5 list.
    pub const DEVICE_LOG_ROLLBACK: &str = "device_log_rollback";
    /// The guest's `hello` reported a newer log head, and the log could not
    /// be fetched to check it (network or transport failure). Only the
    /// connecting session is refused. An amendment to the §10.5 list.
    pub const DEVICE_LOG_UNAVAILABLE: &str = "device_log_unavailable";

    /// The reason to send in `session_ended` for `reason`: internal reasons
    /// (a grace period that ran out, a protocol error) go out as
    /// `ended_by_host`.
    pub fn wire(reason: &'static str) -> &'static str {
        match reason {
            ACCESS_REVOKED
            | DEVICE_REVOKED
            | ENDED_BY_HOST
            | DEVICE_LOG_ROLLBACK
            | DEVICE_LOG_UNAVAILABLE => reason,
            _ => ENDED_BY_HOST,
        }
    }
}

/// Event a direct (non-Noise) transport carries in place of the
/// `session_ended` control (§11.5), also raised by [`RelayTransport`] so a
/// client handles both alike.
pub const SESSION_ENDED_EVENT: &str = "relay-session-ended";
/// Event in place of the `role_changed` control (§11.5).
pub const ROLE_CHANGED_EVENT: &str = "relay-role-changed";

/// Send `hello` and wait for the peer's, which must be the first control
/// message (the engine refuses RPC frames before it).
pub(crate) async fn exchange_hello(
    channel: &SecureChannel,
    inbound: &mut mpsc::Receiver<Inbound>,
    hello: Value,
    timeout: Duration,
) -> Result<Value, SessionError> {
    channel.send_control(hello).await?;
    tokio::time::timeout(timeout, async {
        loop {
            match inbound.recv().await {
                Some(Inbound::Control(v))
                    if v.get("type").and_then(Value::as_str) == Some("hello") =>
                {
                    if v.get("v").and_then(Value::as_u64) != Some(1) {
                        return Err(SessionError::Protocol("unsupported hello version".into()));
                    }
                    return Ok(v);
                }
                Some(Inbound::Control(v))
                    if v.get("type").and_then(Value::as_str) == Some("session_ended") =>
                {
                    let reason = v
                        .get("reason")
                        .and_then(Value::as_str)
                        .unwrap_or("ended_by_host");
                    return Err(SessionError::Ended(reason.to_string()));
                }
                Some(Inbound::Control(_)) => continue,
                Some(Inbound::Message(_)) => {
                    return Err(SessionError::Protocol("message before hello".into()));
                }
                None => return Err(SessionError::Closed),
            }
        }
    })
    .await
    .map_err(|_| SessionError::Timeout("the peer's hello"))?
}

/// Check the `head` in a peer's `hello` (§10.5): it must be present and
/// name `expected_account` (the account the peer's device is verified
/// in), and its seq and hash must check out against this device's pin
/// for that account, fetching the log when the head is newer (§6.6).
pub(crate) async fn verify_peer_head(
    signaling: &dyn Signaling,
    expected_account: Uuid,
    hello: &Value,
) -> Result<PeerHead, SessionError> {
    let (account, seq, hash) = parse_head(hello)?;
    if account != expected_account {
        return Err(SessionError::Protocol(
            "hello head names another account than the peer's".into(),
        ));
    }
    Ok(signaling.check_peer_head(account, seq, hash).await)
}

/// The `(account, seq, hash)` of a hello's `head`.
pub(crate) fn parse_head(hello: &Value) -> Result<(Uuid, u64, [u8; 32]), SessionError> {
    let head = hello
        .get("head")
        .filter(|h| h.is_object())
        .ok_or_else(|| SessionError::Protocol("hello without a log head".into()))?;
    let account = head
        .get("account_id")
        .and_then(Value::as_str)
        .and_then(|a| Uuid::try_parse(a).ok())
        .ok_or_else(|| SessionError::Protocol("hello head without an account".into()))?;
    let seq = head
        .get("seq")
        .and_then(Value::as_u64)
        .ok_or_else(|| SessionError::Protocol("hello head without a seq".into()))?;
    let hash: [u8; 32] = head
        .get("hash")
        .and_then(Value::as_str)
        .and_then(|h| crate::relay::encoding::b64_decode_fixed::<32>("hash", h).ok())
        .ok_or_else(|| SessionError::Protocol("hello head without a valid hash".into()))?;
    Ok((account, seq, hash))
}

/// The `head` of this device's own hello (§10.5). A device with no own pin
/// has none to report and must not send a null one: it gets `NotEnrolled`
/// (or the error that kept the pin from being read) and starts no session.
pub(crate) fn hello_head(signaling: &dyn Signaling) -> Result<Value, SessionError> {
    let pin = signaling
        .own_pin()?
        .ok_or(SessionError::Relay(crate::relay::RelayError::NotEnrolled))?;
    let (seq, hash) = pin.head();
    Ok(json!({
        "account_id": pin.account_id().to_string(),
        "seq": seq,
        "hash": crate::relay::encoding::b64(&hash),
    }))
}
