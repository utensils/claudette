//! The Noise handshake over a pipe (`relay/PROTOCOL.md` §10.1 to §10.3):
//! `Noise_KK_25519_ChaChaPoly_BLAKE2s` through `snow`, both statics known
//! in advance from the verified device logs, empty handshake payloads.

use std::time::Duration;

use snow::{Builder, HandshakeState, TransportState};
use uuid::Uuid;

use super::SessionError;
use super::pipe::PipeEnd;
use crate::device_identity::DeviceIdentity;
use crate::relay::layouts::noise_prologue;

/// The one pattern relayed sessions use.
pub const NOISE_PARAMS: &str = "Noise_KK_25519_ChaChaPoly_BLAKE2s";

/// Each KK handshake message with an empty payload: `e` (32) + an
/// encrypted empty payload (16).
pub const HANDSHAKE_MESSAGE_LEN: usize = 48;

/// Which side of the handshake this is. The guest is always the initiator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Initiator,
    Responder,
}

/// Everything both ends bind into the handshake (§10.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionBinding {
    pub pipe_id: Uuid,
    pub request_id: Uuid,
    pub session_id: Uuid,
    pub guest_device_id: [u8; 32],
    pub host_device_id: [u8; 32],
}

impl SessionBinding {
    pub fn prologue(&self) -> Vec<u8> {
        noise_prologue(
            &self.pipe_id,
            &self.request_id,
            &self.session_id,
            &self.guest_device_id,
            &self.host_device_id,
        )
    }
}

fn build(
    identity: &DeviceIdentity,
    remote_static: &[u8; 32],
    prologue: &[u8],
    side: Side,
) -> Result<HandshakeState, SessionError> {
    let params = NOISE_PARAMS
        .parse()
        .map_err(|e| SessionError::Handshake(format!("{e:?}")))?;
    // snow copies the key into its own state; the borrow ends here.
    identity
        .with_x25519_secret(|secret| {
            let b = Builder::new(params)
                .local_private_key(secret)?
                .remote_public_key(remote_static)?
                .prologue(prologue)?;
            match side {
                Side::Initiator => b.build_initiator(),
                Side::Responder => b.build_responder(),
            }
        })
        .map_err(|e| SessionError::Handshake(format!("{e:?}")))
}

/// Run the handshake on `pipe` within `timeout`. Any failure (a wrong
/// static key, a different prologue, a tampered message) is terminal: the
/// caller drops the pipe.
pub async fn handshake(
    pipe: &mut PipeEnd,
    identity: &DeviceIdentity,
    remote_static: &[u8; 32],
    binding: &SessionBinding,
    side: Side,
    timeout: Duration,
) -> Result<TransportState, SessionError> {
    let mut hs = build(identity, remote_static, &binding.prologue(), side)?;
    tokio::time::timeout(timeout, async move {
        let mut buf = vec![0u8; 1024];
        let mut payload = vec![0u8; 1024];
        let send = |hs: &mut HandshakeState, buf: &mut [u8]| {
            hs.write_message(&[], buf)
                .map_err(|e| SessionError::Handshake(format!("{e:?}")))
        };
        let recv = |hs: &mut HandshakeState, msg: &[u8], payload: &mut [u8]| {
            if msg.len() != HANDSHAKE_MESSAGE_LEN {
                return Err(SessionError::Handshake(format!(
                    "handshake message of {} bytes",
                    msg.len()
                )));
            }
            match hs.read_message(msg, payload) {
                Ok(0) => Ok(()),
                Ok(_) => Err(SessionError::Handshake(
                    "non-empty handshake payload".into(),
                )),
                Err(e) => Err(SessionError::Handshake(format!("{e:?}"))),
            }
        };
        if side == Side::Initiator {
            let n = send(&mut hs, &mut buf)?;
            pipe.tx
                .send(buf[..n].to_vec())
                .await
                .map_err(|_| SessionError::PipeClosed)?;
            let msg = pipe.rx.recv().await.ok_or(SessionError::PipeClosed)?;
            recv(&mut hs, &msg, &mut payload)?;
        } else {
            let msg = pipe.rx.recv().await.ok_or(SessionError::PipeClosed)?;
            recv(&mut hs, &msg, &mut payload)?;
            let n = send(&mut hs, &mut buf)?;
            pipe.tx
                .send(buf[..n].to_vec())
                .await
                .map_err(|_| SessionError::PipeClosed)?;
        }
        if !hs.is_handshake_finished() {
            return Err(SessionError::Handshake("handshake not finished".into()));
        }
        hs.into_transport_mode()
            .map_err(|e| SessionError::Handshake(format!("{e:?}")))
    })
    .await
    .map_err(|_| SessionError::HandshakeTimeout)?
}
