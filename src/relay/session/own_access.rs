//! What the relay says about this device's own access, and the one place
//! that turns it into the reason a session ended (`relay/PROTOCOL.md`
//! §11.5, D58, #1148).
//!
//! When a device is revoked, the relay tells it so (`device_revoked`),
//! closes its control socket with `4010` and then its pipes with `4010`.
//! The host's encrypted `session_ended` comes after that and finds no pipe.
//! So the guest puts the two closes together itself. Neither is enough
//! alone:
//! - both ends of a pipe get `4010`, so it may be the host that was revoked;
//! - a control socket also gets `4010` when only the device's tokens were
//!   revoked (§5.1); the device then reconnects.
//!
//! A socket that was already down when the device was revoked gets no close.
//! The relay's refusal to open the next one counts in its place. A device
//! that its own user signs out here gets no reason: the user knows.
//!
//! All of this is the relay's word, which is not trusted (§6.5). It only
//! names a reason for the user: this module sees no pin, key or setting, so
//! it cannot forget an account. That still takes the verified device log,
//! in the relay control module.

use std::time::Duration;

use tokio::sync::{broadcast, watch};

use super::{EndReason, Signaling, end_reason};
use crate::relay::channels::{ControlLink, SocketLink};
use crate::relay::encoding::b64;
use crate::relay::signaling::RelayEvent;

/// The close code for a revocation, on the control socket (`token_revoked`,
/// §5.1) and on a pipe (`revoked`, §9.3).
pub(super) const CLOSE_REVOKED: u16 = 4010;

/// What the relay last said about this device's own access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OwnAccess {
    /// Nothing against it.
    Unquestioned,
    /// It closed this device's control socket with `4010`, or refused to
    /// open one because the device is revoked, and none has opened since.
    SocketRevoked,
    /// It sent this device `device_revoked`, and no socket has opened since.
    DeviceRevoked,
}

/// The reason for a session whose pipe ended as `pipe` with no word from
/// the host. `None`: nothing says this device was revoked.
pub(super) fn relay_end_reason(pipe: &EndReason, own: OwnAccess) -> Option<&'static str> {
    match (pipe, own) {
        (EndReason::PipeRevoked, OwnAccess::SocketRevoked | OwnAccess::DeviceRevoked)
        // The pipe's code can be lost on the way; the notice names this
        // device by itself.
        | (EndReason::PeerClosed, OwnAccess::DeviceRevoked) => Some(end_reason::DEVICE_REVOKED),
        _ => None,
    }
}

/// Follows [`OwnAccess`] for the life of one session.
#[derive(Debug)]
pub(crate) struct OwnAccessWatch {
    access: watch::Receiver<OwnAccess>,
    link: Option<ControlLink>,
    task: tokio::task::AbortHandle,
}

impl Drop for OwnAccessWatch {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl OwnAccessWatch {
    /// Follows the control socket of the client `signaling` runs now. A
    /// client started later (the relay turned off and on) is not followed,
    /// so what this one said last then stands until the session ends.
    pub(crate) async fn start(signaling: &dyn Signaling) -> Self {
        let events = signaling.events();
        let link = signaling.control_link().await;
        let me = b64(&signaling.identity().public_identity().ed25519_public);
        let (tx, access) = watch::channel(OwnAccess::Unquestioned);
        let socket = link.as_ref().map(|l| l.socket.clone());
        let task = tokio::spawn(follow(me, events, socket, tx)).abort_handle();
        Self { access, link, task }
    }

    /// Whether this device's user is taking it off the relay here.
    fn leaving(&self) -> bool {
        self.link.as_ref().is_some_and(ControlLink::is_leaving)
    }

    /// [`relay_end_reason`] for a pipe that just ended. The closes of the
    /// pipe and of the control socket arrive on separate connections in
    /// either order, so after a revoked pipe this waits up to `settle` for
    /// the control socket. Any other end is answered at once.
    pub(super) async fn end_reason(
        &mut self,
        pipe: &EndReason,
        settle: Duration,
    ) -> Option<&'static str> {
        if *pipe == EndReason::PipeRevoked && !self.leaving() {
            let told = self.access.wait_for(|a| *a != OwnAccess::Unquestioned);
            let _ = tokio::time::timeout(settle, told).await;
        }
        if self.leaving() {
            return None;
        }
        let own = *self.access.borrow();
        relay_end_reason(pipe, own)
    }
}

/// Keep `access` current until neither source can say more. The client may
/// close its socket on the notice, before it reads the close code, so both
/// are followed.
async fn follow(
    me: String,
    events: broadcast::Receiver<RelayEvent>,
    link: Option<watch::Receiver<SocketLink>>,
    access: watch::Sender<OwnAccess>,
) {
    let mut events = Some(events);
    let mut link = link;
    if let Some(l) = &mut link {
        // Look at the current state too, not only at changes.
        l.mark_changed();
    }
    while events.is_some() || link.is_some() {
        tokio::select! {
            // The link first: a reopened socket answers what came before it.
            biased;
            changed = async { link.as_mut().expect("guarded").changed().await }, if link.is_some() => {
                let now = match (changed, &mut link) {
                    (Ok(()), Some(l)) => *l.borrow_and_update(),
                    _ => {
                        link = None;
                        continue;
                    }
                };
                match now {
                    SocketLink::Open => {
                        access.send_replace(OwnAccess::Unquestioned);
                    }
                    SocketLink::Down(Some(CLOSE_REVOKED)) | SocketLink::Refused => {
                        access.send_if_modified(|a| {
                            let news = *a == OwnAccess::Unquestioned;
                            if news {
                                *a = OwnAccess::SocketRevoked;
                            }
                            news
                        });
                    }
                    SocketLink::Down(_) => {}
                }
            }
            event = async { events.as_mut().expect("guarded").recv().await }, if events.is_some() => {
                match event {
                    Ok(RelayEvent::DeviceRevoked { device_id }) if device_id == me => {
                        access.send_replace(OwnAccess::DeviceRevoked);
                    }
                    Err(broadcast::error::RecvError::Closed) => events = None,
                    // Lagged: a missed notice still leaves the close code.
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A socket that opened again settles what was said before: the relay
    /// accepts this device.
    #[tokio::test]
    async fn an_open_socket_clears_what_the_relay_said_before() {
        let wait = Duration::from_secs(20);
        let (events, rx) = broadcast::channel(8);
        let (link, link_rx) = watch::channel(SocketLink::Open);
        let (tx, mut access) = watch::channel(OwnAccess::Unquestioned);
        tokio::spawn(follow("me".into(), rx, Some(link_rx), tx));
        for said in [OwnAccess::SocketRevoked, OwnAccess::DeviceRevoked] {
            if said == OwnAccess::DeviceRevoked {
                let device_id = "me".into();
                events
                    .send(RelayEvent::DeviceRevoked { device_id })
                    .unwrap();
                // The notice outranks the close that follows it.
                tokio::time::timeout(wait, access.wait_for(|a| *a == said))
                    .await
                    .unwrap()
                    .unwrap();
            }
            link.send_replace(SocketLink::Down(Some(CLOSE_REVOKED)));
            tokio::time::timeout(wait, access.wait_for(|a| *a == said))
                .await
                .unwrap()
                .unwrap();
            link.send_replace(SocketLink::Open);
            tokio::time::timeout(wait, access.wait_for(|a| *a == OwnAccess::Unquestioned))
                .await
                .unwrap()
                .unwrap();
        }
    }
}
