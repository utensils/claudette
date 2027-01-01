//! The relay answers a guest's newer `hello` head with a log under
//! another root (§6.6, §6.7, §11.5): every live session of the account
//! ends, and the head it withheld is remembered as after a rollback, so
//! serving a made-up root is no way around D53.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use uuid::Uuid;

use super::{account_log, timings};
use crate::relay::device_log::{DeviceKind, LogEntry, RevokeReason, VerifiedLog};
use crate::relay::enrol::{revoke_entry, root_entry};
use crate::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use crate::relay::session::{
    AcceptorConfig, AcceptorHandle, Attachment, IDENTITY_CHANGED, Inbound, LogicalSession,
    RelayTransport, SecureChannel, SessionError, SessionServer, connect, end_reason, run_acceptor,
};
use crate::relay::signaling::RelayEvent;
use crate::relay::tests::{device_a, device_b, device_c, device_mallory, origin};

/// Serves a session by holding it open until it ends.
struct Holds;

#[async_trait::async_trait]
impl SessionServer for Holds {
    async fn serve(
        &self,
        session: Arc<LogicalSession>,
        _attachment: Attachment,
        channel: SecureChannel,
        _inbound: mpsc::Receiver<Inbound>,
    ) {
        while !session.is_ended() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let reason = end_reason::wire(session.end_reason().unwrap());
        channel.end_with_control(serde_json::json!({"type": "session_ended", "reason": reason}));
    }
    async fn close_ptys(&self, _session: Arc<LogicalSession>, _ptys: Vec<u64>) {}
}

async fn wait_for<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(v) = f() {
                return v;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"))
}

async fn join(guest: Arc<LoopbackDevice>, host: [u8; 32]) -> Result<RelayTransport, SessionError> {
    connect(&*guest, host, None, "Guest", "test", timings()).await
}

fn config() -> AcceptorConfig {
    AcceptorConfig {
        server_name: "Host".into(),
        app_version: "test".into(),
        timings: timings(),
        direct: None,
        access: None,
    }
}

/// A valid one-entry log of `account` under a key the relay made up.
fn made_up_root(account: Uuid) -> LogEntry {
    root_entry(&device_mallory(), account, DeviceKind::Desktop, "Host", 1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_root_at_hello_ends_every_session_and_sets_the_floor() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    let genuine = account_log(account, &device_a(), &[&device_b(), &device_c()]);
    relay.set_log(account, genuine.clone());
    let host = relay.device(device_a(), account).unwrap();
    let phone = relay.device(device_b(), account).unwrap();
    let tablet = relay.device(device_c(), account).unwrap();
    let acceptor = run_acceptor(host.clone(), Arc::new(Holds), config());
    let live = join(tablet.clone(), host.device_id()).await.unwrap();

    // The tablet is revoked. The phone knows; the relay hides it from the
    // host while the host verifies the phone's offer.
    relay.withhold_log(host.device_id(), account, genuine.len(), None);
    let state = VerifiedLog::verify(account, &genuine).unwrap();
    let revoke = revoke_entry(
        &device_a(),
        state.state(),
        device_c().public_identity().ed25519_public,
        RevokeReason::Lost,
        10,
    )
    .unwrap();
    relay.append_log(account, revoke);
    relay.hold_pipes();
    let connecting = tokio::spawn(join(phone, host.device_id()));
    wait_for("the phone's session", || {
        (acceptor.registry().list().len() == 2).then_some(())
    })
    .await;

    // By the time the phone reports its newer head, the relay serves a
    // log under a root of its own making.
    relay.set_log(account, vec![made_up_root(account)]);
    relay.withhold_log(host.device_id(), account, usize::MAX, Some(0));
    relay.release_pipes();
    let phone = connecting.await.unwrap().unwrap();
    for t in [&phone, &live] {
        assert_eq!(
            wait_for("the session's end", || t.ended_reason()).await,
            end_reason::DEVICE_LOG_ROLLBACK
        );
    }
    assert!(acceptor.registry().list().is_empty());

    // Back to the stale genuine log, for host and tablet alike: the
    // revoked tablet's head matches the host's pin, and it still gets no
    // answer.
    relay.set_log(account, genuine);
    let again = join(tablet, host.device_id()).await;
    assert!(
        matches!(again, Err(SessionError::Timeout(_))),
        "{:?}",
        again.err()
    );
    acceptor.stop().await;
}

/// The guest's side: the host's newer head is answered with another root,
/// so the connect fails as an identity change, not as revoked access.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_reports_another_root_as_an_identity_change() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    let full = account_log(account, &device_a(), &[&device_b(), &device_c()]);
    // The phone pinned the log before the tablet joined; the host after.
    relay.set_log(account, full[..2].to_vec());
    let phone = relay.device(device_b(), account).unwrap();
    relay.set_log(account, full);
    let host = relay.device(device_a(), account).unwrap();
    relay.withhold_log(phone.device_id(), account, 2, None);
    let acceptor = run_acceptor(host.clone(), Arc::new(Holds), config());
    relay.hold_pipes();
    let connecting = tokio::spawn(join(phone.clone(), host.device_id()));
    wait_for("the phone's session", || {
        (acceptor.registry().list().len() == 1).then_some(())
    })
    .await;
    relay.set_log(account, vec![made_up_root(account)]);
    relay.withhold_log(phone.device_id(), account, usize::MAX, Some(0));
    relay.release_pipes();
    let err = connecting.await.unwrap().expect_err("refused");
    assert!(
        matches!(&err, SessionError::PeerLog { reason, .. } if *reason == IDENTITY_CHANGED),
        "{err:?}"
    );
    assert_eq!(
        crate::relay::control::RelayUiError::from(err).code,
        "identity_changed"
    );
    acceptor.stop().await;
}

/// The relay withholds the log head a phone reports, which puts its account
/// into rollback on the host. Returns the host's acceptor.
async fn in_rollback(
    relay: &Arc<LoopbackRelay>,
    account: Uuid,
    host: &Arc<LoopbackDevice>,
    phone: &Arc<LoopbackDevice>,
) -> AcceptorHandle {
    let acceptor = run_acceptor(host.clone(), Arc::new(Holds), config());
    relay.hold_pipes();
    let connecting = tokio::spawn(join(phone.clone(), host.device_id()));
    wait_for("the phone's session", || {
        (acceptor.registry().list().len() == 1).then_some(())
    })
    .await;
    relay.set_log(account, vec![made_up_root(account)]);
    relay.release_pipes();
    let phone = connecting.await.unwrap().unwrap();
    assert_eq!(
        wait_for("the session's end", || phone.ended_reason()).await,
        end_reason::DEVICE_LOG_ROLLBACK
    );
    acceptor
}

/// The user compared the account's new fingerprint and replaced the pin:
/// what a device reported about the old log no longer keeps it out (#1465).
/// Until then, serving the new root changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replaced_pin_ends_the_rollback() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    let full = account_log(account, &device_a(), &[&device_b(), &device_c()]);
    relay.set_log(account, full[..2].to_vec());
    let host = relay.device(device_a(), account).unwrap();
    // The phone has seen an entry that the host has not.
    relay.set_log(account, full);
    let phone = relay.device(device_b(), account).unwrap();
    relay.withhold_log(host.device_id(), account, 2, Some(1));
    let acceptor = in_rollback(&relay, account, &host, &phone).await;

    let new = account_log(account, &device_mallory(), &[&device_a(), &device_b()]);
    relay.set_log(account, new);
    phone.pin_account(account).unwrap();
    let refused = join(phone.clone(), host.device_id()).await;
    assert!(matches!(refused, Err(SessionError::Timeout(_))));

    host.pin_account(account).unwrap();
    join(phone, host.device_id()).await.expect("let in again");
    acceptor.stop().await;
}

/// The user verifies the new root while the host still checks a head of the
/// old log. That head is not held against the new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pin_replaced_during_the_check_is_not_in_rollback() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    let full = account_log(account, &device_a(), &[&device_b(), &device_c()]);
    relay.set_log(account, full[..2].to_vec());
    let host = relay.device(device_a(), account).unwrap();
    // The phone has seen an entry that the host has not.
    relay.set_log(account, full);
    let phone = relay.device(device_b(), account).unwrap();
    relay.withhold_log(host.device_id(), account, 2, Some(1));
    let acceptor = run_acceptor(host.clone(), Arc::new(Holds), config());

    let new = account_log(account, &device_mallory(), &[&device_a(), &device_b()]);
    let (r, h) = (relay.clone(), host.clone());
    host.during_head_check(move || {
        r.set_log(account, new);
        h.pin_account(account).unwrap();
    });
    let refused = join(phone.clone(), host.device_id()).await.unwrap();
    assert_eq!(
        wait_for("the session's end", || refused.ended_reason()).await,
        end_reason::DEVICE_LOG_ROLLBACK
    );
    phone.pin_account(account).unwrap();
    join(phone, host.device_id()).await.expect("let in");
    acceptor.stop().await;
}

/// A revocation the host's socket missed ends the session once the socket is
/// back, not only at the next interval (§11.5).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_revocation_counts_when_the_socket_is_back() {
    a_missed_revocation_ends_the_session_at(RelayEvent::Joined).await;
}

/// The same when the client fell behind and dropped events.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_revocation_counts_when_events_were_dropped() {
    a_missed_revocation_ends_the_session_at(RelayEvent::Lagged { missed: 1 }).await;
}

async fn a_missed_revocation_ends_the_session_at(event: RelayEvent) {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    let log = account_log(account, &device_a(), &[&device_b()]);
    relay.set_log(account, log.clone());
    let host = relay.device(device_a(), account).unwrap();
    let phone = relay.device(device_b(), account).unwrap();
    let acceptor = run_acceptor(host.clone(), Arc::new(Holds), config());
    let live = join(phone, host.device_id()).await.unwrap();
    let state = VerifiedLog::verify(account, &log).unwrap();
    let revoke = revoke_entry(
        &device_a(),
        state.state(),
        device_b().public_identity().ed25519_public,
        RevokeReason::Lost,
        10,
    )
    .unwrap();
    relay.append_log(account, revoke);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(live.ended_reason(), None, "nobody told the host");
    relay.inject_event(&host.device_id(), event);
    assert_eq!(
        wait_for("the session's end", || live.ended_reason()).await,
        end_reason::DEVICE_REVOKED
    );
    acceptor.stop().await;
}
