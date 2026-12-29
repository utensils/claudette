//! The guest side of a relayed session (`relay/PROTOCOL.md` §8, §10,
//! §11.4): ask an own device for a session (or to resume one), open the
//! pipe, run the Noise initiator against the host's key from the verified
//! own log, exchange hellos, check the host's log head, and return a
//! [`RelayTransport`].
//!
//! The host's `hello` carries the own account's log head as the host has
//! it (§10.5). A newer head than this device's pin makes it fetch the own
//! log; a head the relay will not serve fails the connect with
//! `device_log_rollback` (§6.6), and a host the newer log no longer lists
//! is refused.

use serde_json::{Value, json};
use uuid::Uuid;

use super::direct::{DIRECT_WSS, hello_has};
use super::engine::SecureChannel;
use super::noise::{SessionBinding, Side, handshake};
use super::own_access::OwnAccessWatch;
use super::signaling::PeerHead;
use super::signaling::Signaling;
use super::transport::{GuestDirect, RelayTransport};
use super::{SessionError, SessionTimings, exchange_hello, hello_head, verify_peer_head};
use crate::relay::device_log::ActiveDevice;
use crate::relay::encoding::{RelayOrigin, now_ms, parse_uuid};
use crate::relay::path_stats::{PathMeter, RelayPathKind, RelaySessionSide};
use crate::relay::signaling::{
    ConnectAnswer, ConnectOutcome, PendingConnect, PipeReady, RelayEvent, verify_connect_answer,
};

/// How a guest connects.
#[derive(Debug, Clone, Copy)]
pub struct ConnectOptions {
    /// Offer `direct_wss` and move to the host's WSS listener when it
    /// answers (§11; the `relay_direct_connections` setting, on by
    /// default).
    pub direct_wss: bool,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self { direct_wss: true }
    }
}

/// [`connect_with`] with the default options (direct upgrades allowed).
pub async fn connect(
    signaling: &dyn Signaling,
    host_device_id: [u8; 32],
    resume_session_id: Option<Uuid>,
    client_name: &str,
    app_version: &str,
    timings: SessionTimings,
) -> Result<RelayTransport, SessionError> {
    connect_with(
        signaling,
        host_device_id,
        resume_session_id,
        client_name,
        app_version,
        timings,
        ConnectOptions::default(),
    )
    .await
}

/// Connect to `host_device_id`, an active device of the own account.
/// `resume_session_id` resumes a session the host still holds (§11.4);
/// a host that no longer holds it denies with `resume_unknown`, and the
/// caller starts a new one.
pub async fn connect_with(
    signaling: &dyn Signaling,
    host_device_id: [u8; 32],
    resume_session_id: Option<Uuid>,
    client_name: &str,
    app_version: &str,
    timings: SessionTimings,
    options: ConnectOptions,
) -> Result<RelayTransport, SessionError> {
    connect_impl(
        signaling,
        None,
        host_device_id,
        resume_session_id,
        client_name,
        app_version,
        timings,
        options,
    )
    .await
}

/// Connect to `host_device_id`, a device of another account,
/// `host_account`, that this device has pinned (a person who shared a
/// machine, phase 2). The host decides what this device may do from its
/// grants (#1126). Needs a [`Signaling`] that can ask another account's
/// device ([`Signaling::send_contact_connect_request`]).
#[allow(clippy::too_many_arguments)]
pub async fn connect_to_contact(
    signaling: &dyn Signaling,
    host_account: Uuid,
    host_device_id: [u8; 32],
    resume_session_id: Option<Uuid>,
    client_name: &str,
    app_version: &str,
    timings: SessionTimings,
    options: ConnectOptions,
) -> Result<RelayTransport, SessionError> {
    connect_impl(
        signaling,
        Some(host_account),
        host_device_id,
        resume_session_id,
        client_name,
        app_version,
        timings,
        options,
    )
    .await
}

/// The host's device from the pinned log of `host_account` (`None`: the
/// own account).
fn host_device_in(
    signaling: &dyn Signaling,
    host_account: Option<Uuid>,
    host_device_id: &[u8; 32],
) -> Result<ActiveDevice, SessionError> {
    match host_account {
        None => Ok(signaling.host_device(host_device_id)?),
        Some(account) => {
            let pin = signaling
                .pinned(account)
                .ok_or(crate::relay::RelayError::Mismatch(
                    "host account not pinned",
                ))?;
            Ok(pin
                .require_active(host_device_id)
                .map_err(crate::relay::RelayError::from)?
                .clone())
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn connect_impl(
    signaling: &dyn Signaling,
    host_account: Option<Uuid>,
    host_device_id: [u8; 32],
    resume_session_id: Option<Uuid>,
    client_name: &str,
    app_version: &str,
    timings: SessionTimings,
    options: ConnectOptions,
) -> Result<RelayTransport, SessionError> {
    // Without an own pin there is no `hello` to send later (§10.5): refuse
    // before asking the host for anything.
    hello_head(signaling)?;
    // Subscribe before asking, or the answer can slip past.
    let mut events = signaling.events();
    let access = OwnAccessWatch::start(signaling).await;
    let pending = match host_account {
        None => {
            signaling
                .send_connect_request(host_device_id, resume_session_id)
                .await?
        }
        Some(account) => {
            signaling
                .send_contact_connect_request(account, host_device_id, resume_session_id)
                .await?
        }
    };
    // The host's X25519 key comes from the verified log (just refreshed
    // by the request), never from the relay's messages.
    let host = host_device_in(signaling, host_account, &host_device_id)?;
    let verify = |answer: &ConnectAnswer| -> Result<ConnectOutcome, crate::relay::RelayError> {
        match host_account {
            None => signaling.verify_connect_answer(answer, &pending),
            Some(_) => {
                let origin = RelayOrigin::parse(&pending.request.relay_origin)?;
                verify_connect_answer(answer, &pending, &host, &origin, now_ms())
            }
        }
    };
    let waited = tokio::time::timeout(
        timings.connect,
        wait_for_session(&mut events, &pending, &verify),
    )
    .await;
    let (session_id, ready) = match waited {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            let _ = signaling.cancel_connect(&pending).await;
            return Err(SessionError::Timeout("the host's answer"));
        }
    };
    let pipe_id = parse_uuid("pipe_id", &ready.pipe_id).map_err(crate::relay::RelayError::from)?;
    let mut pipe = signaling.open_pipe(&ready).await?;
    let identity = signaling.identity();
    let binding = SessionBinding {
        pipe_id,
        request_id: pending.request.request_id,
        session_id,
        guest_device_id: identity.public_identity().ed25519_public,
        host_device_id,
    };
    let transport = handshake(
        &mut pipe,
        &identity,
        &host.x25519_pub,
        &binding,
        Side::Initiator,
        timings.handshake,
    )
    .await?;
    // Read again: the request may have advanced the pin.
    let head = hello_head(signaling)?;
    // Counted from the first frame; recorded once the caller asks
    // (`RelayTransport::record_paths`, #1130).
    let meter = PathMeter::new(RelaySessionSide::Guest);
    let (channel, mut inbound) =
        SecureChannel::start_counted(pipe, transport, timings, meter.bytes(RelayPathKind::Pipe));
    let hello = json!({
        "type": "hello",
        "v": 1,
        "app_version": app_version,
        "client_name": client_name,
        "head": head,
        "features": if options.direct_wss { vec![DIRECT_WSS] } else { vec![] },
    });
    let host_hello = match exchange_hello(&channel, &mut inbound, hello, timings.hello).await {
        Ok(h) => h,
        Err(e) => {
            channel.close().await;
            return Err(e);
        }
    };
    // The hello must name the session the signed answer accepted.
    if host_hello.get("session_id").and_then(Value::as_str) != Some(session_id.to_string().as_str())
    {
        channel.close().await;
        return Err(SessionError::Protocol("hello names another session".into()));
    }
    // The host's head is its account's log head: the own log's, or the
    // pinned contact's.
    let checked = match (host_account, signaling.own_pin()) {
        (Some(account), _) => verify_peer_head(signaling, account, &host_hello).await,
        (None, Ok(Some(pin))) => verify_peer_head(signaling, pin.account_id(), &host_hello).await,
        (None, Ok(None)) => Err(SessionError::Relay(crate::relay::RelayError::NotEnrolled)),
        (None, Err(e)) => Err(SessionError::Relay(e)),
    };
    let refused = match checked {
        Ok(PeerHead::Current) => None,
        // The newer log must still list the host.
        Ok(PeerHead::Advanced) => host_device_in(signaling, host_account, &host_device_id).err(),
        Ok(other) => Some(SessionError::PeerLog {
            reason: match &other {
                // Nobody revoked this guest: the relay serves the host's
                // account under another root (§6.7).
                PeerHead::RootChanged(_) => super::IDENTITY_CHANGED,
                _ => other
                    .refusal_reason()
                    .unwrap_or(super::end_reason::DEVICE_LOG_ROLLBACK),
            },
            detail: format!("{other:?}"),
        }),
        Err(e) => Some(e),
    };
    if let Some(e) = refused {
        channel.close().await;
        return Err(e);
    }
    // Upgrades only with a host that offers them, through a relay that
    // allows them (D8: advisory).
    let direct = (options.direct_wss
        && hello_has(&host_hello, DIRECT_WSS)
        && signaling.direct_wss_advertised())
    .then(|| GuestDirect {
        identity: signaling.identity(),
        host_device_id,
    });
    Ok(RelayTransport::new(
        channel,
        inbound,
        &host_hello,
        session_id,
        timings,
        direct,
        meter,
        access,
    ))
}

/// Wait for the verified answer and this side's pipe ticket, in whichever
/// order the relay delivers them.
async fn wait_for_session(
    events: &mut tokio::sync::broadcast::Receiver<RelayEvent>,
    pending: &PendingConnect,
    verify: &(dyn Fn(&ConnectAnswer) -> Result<ConnectOutcome, crate::relay::RelayError> + Sync),
) -> Result<(Uuid, PipeReady), SessionError> {
    let request_id = pending.request.request_id;
    let mut accepted: Option<Uuid> = None;
    let mut ticket: Option<PipeReady> = None;
    loop {
        if let (Some(s), Some(_)) = (accepted, ticket.as_ref()) {
            return Ok((s, ticket.take().expect("checked")));
        }
        let event = match events.recv().await {
            Ok(e) => e,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                return Err(SessionError::Closed);
            }
        };
        let ours = |id: &str| parse_uuid("request_id", id).ok() == Some(request_id);
        match event {
            RelayEvent::ConnectAnswer(answer) if ours(&answer.request_id) => {
                match verify(&answer)? {
                    ConnectOutcome::Accepted { session_id } => accepted = Some(session_id),
                    ConnectOutcome::Denied(reason) => return Err(SessionError::Denied(reason)),
                }
            }
            RelayEvent::PipeReady(ready) if ours(&ready.request_id) => {
                if ready.role != "initiator" {
                    return Err(SessionError::Protocol(
                        "pipe ticket for the wrong role".into(),
                    ));
                }
                ticket = Some(ready);
            }
            RelayEvent::ConnectCancelled {
                request_id: id,
                reason,
            } if ours(&id) => {
                return Err(SessionError::Cancelled(reason));
            }
            _ => {}
        }
    }
}
