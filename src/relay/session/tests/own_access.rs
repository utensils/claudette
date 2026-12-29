//! Why a session ended when the relay cut its pipe (#1148): the guest puts
//! the pipe's close and its own control socket's close together, in
//! whichever order they arrive, and takes nothing else for a revocation.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use uuid::Uuid;

use super::{account_log, timings};
use crate::relay::RelayError;
use crate::relay::channels::SocketLink;
use crate::relay::encoding::b64;
use crate::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use crate::relay::session::own_access::{CLOSE_REVOKED, OwnAccess, relay_end_reason};
use crate::relay::session::{
    AcceptorConfig, AcceptorHandle, Attachment, EndReason, Inbound, LogicalSession, RelayTransport,
    SESSION_ENDED_EVENT, SecureChannel, SessionServer, SessionTimings, Signaling, connect,
    end_reason, run_acceptor,
};
use crate::relay::signaling::RelayEvent;
use crate::relay::tests::{device_a, device_b, origin};
use crate::transport::{ServerEvent, Transport};

/// Generous: a wait this long is a failure, not a slow machine.
const WAIT: Duration = Duration::from_secs(20);
/// A settle time no test may sit out: a result within [`WAIT`] did not
/// come from this timer.
const NEVER: Duration = Duration::from_secs(600);

/// Holds a session open and answers nothing; ends it with the reason.
struct Holds;

#[async_trait::async_trait]
impl SessionServer for Holds {
    async fn serve(
        &self,
        session: Arc<LogicalSession>,
        _attachment: Attachment,
        channel: SecureChannel,
        mut inbound: mpsc::Receiver<Inbound>,
    ) {
        while !session.is_ended() {
            let tick = tokio::time::sleep(Duration::from_millis(10));
            tokio::select! {
                got = inbound.recv() => if got.is_none() { return },
                () = tick => {}
            }
        }
        let reason = end_reason::wire(session.end_reason().unwrap());
        channel.end_with_control(serde_json::json!({"type": "session_ended", "reason": reason}));
    }
    async fn close_ptys(&self, _session: Arc<LogicalSession>, _ptys: Vec<u64>) {}
}

struct Rig {
    relay: Arc<LoopbackRelay>,
    account: Uuid,
    host: Arc<LoopbackDevice>,
    guest: Arc<LoopbackDevice>,
    acceptor: AcceptorHandle,
    session: RelayTransport,
    events: tokio::sync::broadcast::Receiver<ServerEvent>,
}

async fn rig(revoked_settle: Duration) -> Rig {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(account, account_log(account, &device_a(), &[&device_b()]));
    let host = relay.device(device_a(), account).unwrap();
    let guest = relay.device(device_b(), account).unwrap();
    let timings = SessionTimings {
        revoked_settle,
        ..timings()
    };
    let acceptor = run_acceptor(
        host.clone(),
        Arc::new(Holds),
        AcceptorConfig {
            server_name: "Host".into(),
            app_version: "test".into(),
            timings,
            direct: None,
            access: None,
        },
    );
    let session = connect(&*guest, host.device_id(), None, "Guest", "test", timings)
        .await
        .unwrap();
    let events = session.event_stream();
    Rig {
        relay,
        account,
        host,
        guest,
        acceptor,
        session,
        events,
    }
}

impl Rig {
    async fn closed(&self) {
        let mut closed = self.session.closed();
        tokio::time::timeout(WAIT, closed.wait_for(|c| *c))
            .await
            .expect("the session closed in time")
            .unwrap();
    }

    /// Wait for the session to close; its reason, checked against the
    /// `relay-session-ended` events already delivered by then (a client may
    /// stop reading events once the session is closed).
    async fn end(&mut self) -> Option<String> {
        self.closed().await;
        let mut told = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            if e.event == SESSION_ENDED_EVENT {
                told.push(e.payload["reason"].as_str().unwrap().to_string());
            }
        }
        let reason = self.session.ended_reason();
        assert_eq!(told, reason.iter().cloned().collect::<Vec<_>>());
        reason
    }

    /// Wait until the guest has seen its pipe close: requests then fail.
    async fn pipe_gone(&self) {
        let r = tokio::time::timeout(
            WAIT,
            self.session
                .send(serde_json::json!({"method": "x", "params": {}})),
        )
        .await
        .expect("a request on a closed pipe fails");
        // Failed while it was pending, or refused.
        assert!(r.map_or(true, |v| v["error"]["code"] == -3));
    }
}

#[test]
fn only_both_closes_or_the_notice_mean_this_device() {
    use EndReason::*;
    use OwnAccess::*;
    let revoked = Some(end_reason::DEVICE_REVOKED);
    for (pipe, own, expected) in [
        (PipeRevoked, SocketRevoked, revoked),
        (PipeRevoked, DeviceRevoked, revoked),
        (PeerClosed, DeviceRevoked, revoked),
        // The other end was revoked.
        (PipeRevoked, Unquestioned, None),
        // Only this device's tokens were revoked.
        (PeerClosed, SocketRevoked, None),
        (PeerClosed, Unquestioned, None),
        // The relay did not end these.
        (Closed, DeviceRevoked, None),
        (Dead, DeviceRevoked, None),
        (Decrypt, DeviceRevoked, None),
    ] {
        assert_eq!(relay_end_reason(&pipe, own), expected, "{pipe:?} {own:?}");
    }
}

/// The real order (§6.5): notice, control socket, pipe, and only then the
/// host's news. `end` checks the event came before the close.
#[tokio::test]
async fn a_revoked_guest_names_the_reason_itself() {
    let mut r = rig(NEVER).await;
    let log = r.relay.log(r.account);
    let state = crate::relay::device_log::VerifiedLog::verify(r.account, &log).unwrap();
    let entry = crate::relay::enrol::revoke_entry(
        &device_a(),
        state.state(),
        r.guest.device_id(),
        crate::relay::device_log::RevokeReason::Lost,
        10,
    )
    .unwrap();
    r.relay.revoke(r.account, r.guest.device_id(), entry);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::DEVICE_REVOKED));
    // Cut off: it cannot ask for the log or a session any more.
    let again = connect(&*r.guest, r.host.device_id(), None, "G", "t", timings()).await;
    assert!(
        matches!(
            again,
            Err(crate::relay::session::SessionError::Relay(
                RelayError::NotConnected
            ))
        ),
        "{:?}",
        again.err()
    );
    r.acceptor.stop().await;
}

#[tokio::test]
async fn the_two_closes_count_with_the_pipe_first() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    r.pipe_gone().await;
    assert!(r.session.is_connected(), "waiting for the control socket");
    r.relay.close_socket(&me, CLOSE_REVOKED);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::DEVICE_REVOKED));
}

#[tokio::test]
async fn the_two_closes_count_with_the_socket_first() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.close_socket(&me, CLOSE_REVOKED);
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::DEVICE_REVOKED));
}

/// The control socket was down when the device was revoked, so it got
/// neither the notice nor a close. The relay refusing the next one counts,
/// with the pipe's `4010` as before.
#[tokio::test]
async fn a_refused_socket_counts_like_a_closed_one() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.set_socket(&me, SocketLink::Down(None));
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    r.pipe_gone().await;
    assert!(r.session.is_connected(), "waiting for the control socket");
    r.relay.set_socket(&me, SocketLink::Refused);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::DEVICE_REVOKED));

    let mut r = rig(NEVER).await;
    r.relay
        .set_socket(&r.guest.device_id(), SocketLink::Refused);
    r.relay.pipes()[0].cut();
    assert_eq!(r.end().await, None, "a refusal alone is not enough");
}

/// This device's user signs it out here. The relay treats that like any
/// revocation, and it is no news to the user.
#[tokio::test]
async fn an_own_sign_out_gives_no_reason() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.set_leaving(&me);
    r.relay.cut_off(&me);
    assert_eq!(r.end().await, None);
}

/// §5.1: revoking a device's tokens closes its control socket with `4010`
/// too, and leaves its pipes. A pipe that ends for another reason meanwhile
/// is not a revocation, and nothing waits.
#[tokio::test]
async fn revoked_tokens_are_not_a_revoked_device() {
    let mut r = rig(NEVER).await;
    r.relay.close_socket(&r.guest.device_id(), CLOSE_REVOKED);
    r.relay.pipes()[0].cut();
    assert_eq!(r.end().await, None);
}

/// The host is the revoked end. Both ends of the pipe get `4010`; this
/// device's socket stays open, so after the settle time no reason is given.
#[tokio::test]
async fn a_revoked_host_does_not_make_the_guest_revoked() {
    let mut r = rig(Duration::from_millis(200)).await;
    r.relay.cut_off(&r.host.device_id());
    assert_eq!(r.end().await, None);
}

/// A notice that names another device says nothing about this one.
#[tokio::test]
async fn a_notice_for_another_device_is_ignored() {
    let mut r = rig(Duration::from_millis(200)).await;
    let me = r.guest.device_id();
    let other = RelayEvent::DeviceRevoked {
        device_id: b64(&r.host.device_id()),
    };
    assert!(r.relay.inject_event(&me, other));
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    assert_eq!(r.end().await, None);
}

/// The host's own reason arrived: the relay's closes do not replace it.
#[tokio::test]
async fn the_hosts_reason_wins() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.close_socket(&me, CLOSE_REVOKED);
    let registry = r.acceptor.registry();
    let session = registry.get(&r.session.session_id()).unwrap();
    assert!(registry.end(&session, end_reason::ACCESS_REVOKED));
    assert_eq!(r.end().await.as_deref(), Some(end_reason::ACCESS_REVOKED));
}

/// The same when the relay's closes come right behind the host's reason,
/// before the guest has closed its own end.
#[tokio::test]
async fn a_host_reason_read_just_before_the_closes_stays() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.session.host_ended_for_test(end_reason::ACCESS_REVOKED);
    r.relay.close_socket(&me, CLOSE_REVOKED);
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::ACCESS_REVOKED));
}

/// Closing the session here while the guest waits for its control socket
/// ends it at once, with no reason and no event.
#[tokio::test]
async fn closing_here_during_the_wait_gives_no_reason() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    r.relay.close_pipes(&me, CLOSE_REVOKED);
    r.pipe_gone().await;
    r.session.close().await.unwrap();
    r.relay.close_socket(&me, CLOSE_REVOKED);
    // The guest has made up its mind once it stops watching the socket.
    tokio::time::timeout(WAIT, r.relay.socket_unwatched(&me))
        .await
        .expect("the wait is over");
    assert_eq!(r.end().await, None);
}

/// The relay's word reaches the reason and nothing else: the guest's pin
/// still lists it as active after a cut-off nobody signed.
#[tokio::test]
async fn a_lie_names_a_reason_and_leaves_the_pin() {
    let mut r = rig(NEVER).await;
    let me = r.guest.device_id();
    let pin = r.guest.own_pin().unwrap().unwrap().head();
    r.relay.cut_off(&me);
    assert_eq!(r.end().await.as_deref(), Some(end_reason::DEVICE_REVOKED));
    let after = r.guest.own_pin().unwrap().unwrap();
    assert_eq!(after.head(), pin);
    assert!(after.log().state().active_device(&me).is_some());
}
