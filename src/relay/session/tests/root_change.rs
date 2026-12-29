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
    AcceptorConfig, Attachment, IDENTITY_CHANGED, Inbound, LogicalSession, RelayTransport,
    SecureChannel, SessionError, SessionServer, connect, end_reason, run_acceptor,
};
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
