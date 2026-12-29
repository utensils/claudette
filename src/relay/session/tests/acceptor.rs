//! The acceptor's own limits: how many connect offers it verifies at
//! once. Also either side without its own pin (§10.5).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::{Semaphore, broadcast, mpsc};
use uuid::Uuid;

use super::{account_log, timings};
use crate::device_identity::DeviceIdentity;
use crate::relay::RelayError;
use crate::relay::device_log::{ActiveDevice, Pin};
use crate::relay::layouts::ConnectDecision;
use crate::relay::session::acceptor::MAX_VERIFYING_OFFERS;
use crate::relay::session::loopback::{LoopbackDevice, LoopbackRelay};
use crate::relay::session::{
    AcceptorConfig, Attachment, GuestStatus, Inbound, LogicalSession, PeerHead, PipeEnd,
    SecureChannel, SessionError, SessionServer, Signaling, connect, run_acceptor,
};
use crate::relay::signaling::{
    ConnectAnswer, ConnectOffer, ConnectOutcome, PendingConnect, PipeReady, RelayEvent,
    VerifiedOffer,
};
use crate::relay::tests::{device_a, device_b, origin};

/// A host whose offer verification waits on a gate, counting how many
/// run at once. With `pinless`, a device that has lost its own pin.
struct SlowVerify {
    pinless: bool,
    inner: Arc<LoopbackDevice>,
    gate: Semaphore,
    running: AtomicUsize,
    most: AtomicUsize,
}

#[async_trait::async_trait]
impl Signaling for SlowVerify {
    fn events(&self) -> broadcast::Receiver<RelayEvent> {
        self.inner.events()
    }
    fn identity(&self) -> Arc<DeviceIdentity> {
        self.inner.identity()
    }
    fn own_pin(&self) -> Result<Option<Pin>, RelayError> {
        if self.pinless {
            return Ok(None);
        }
        self.inner.own_pin()
    }
    async fn verify_offer(&self, offer: &ConnectOffer) -> Result<VerifiedOffer, RelayError> {
        let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        let _ = self.gate.acquire().await.map(|p| p.forget());
        self.running.fetch_sub(1, Ordering::SeqCst);
        self.inner.verify_offer(offer).await
    }
    async fn respond_to_offer(
        &self,
        offer: &VerifiedOffer,
        decision: ConnectDecision,
    ) -> Result<(), RelayError> {
        self.inner.respond_to_offer(offer, decision).await
    }
    async fn send_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        self.inner
            .send_connect_request(host_device_id, resume_session_id)
            .await
    }
    async fn cancel_connect(&self, pending: &PendingConnect) -> Result<(), RelayError> {
        self.inner.cancel_connect(pending).await
    }
    fn verify_connect_answer(
        &self,
        answer: &ConnectAnswer,
        pending: &PendingConnect,
    ) -> Result<ConnectOutcome, RelayError> {
        self.inner.verify_connect_answer(answer, pending)
    }
    fn host_device(&self, host_device_id: &[u8; 32]) -> Result<ActiveDevice, RelayError> {
        self.inner.host_device(host_device_id)
    }
    async fn guest_status(&self, account_id: Uuid, device_id: [u8; 32]) -> GuestStatus {
        self.inner.guest_status(account_id, device_id).await
    }
    async fn check_peer_head(&self, account_id: Uuid, seq: u64, hash: [u8; 32]) -> PeerHead {
        self.inner.check_peer_head(account_id, seq, hash).await
    }
    fn pinned(&self, account_id: Uuid) -> Option<Pin> {
        self.inner.pinned(account_id)
    }
    async fn open_pipe(&self, ready: &PipeReady) -> Result<PipeEnd, RelayError> {
        self.inner.open_pipe(ready).await
    }
}

struct NoServer;

#[async_trait::async_trait]
impl SessionServer for NoServer {
    async fn serve(
        &self,
        _session: Arc<LogicalSession>,
        _attachment: Attachment,
        _channel: SecureChannel,
        _inbound: mpsc::Receiver<Inbound>,
    ) {
    }
    async fn close_ptys(&self, _session: Arc<LogicalSession>, _ptys: Vec<u64>) {}
}

/// A burst of offers is verified at most `MAX_VERIFYING_OFFERS` at a
/// time; the rest are dropped unanswered instead of queued.
#[tokio::test]
async fn offer_verification_is_capped() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(account, account_log(account, &device_a(), &[&device_b()]));
    let host = relay.device(device_a(), account).unwrap();
    let guest = relay.device(device_b(), account).unwrap();
    let slow = Arc::new(SlowVerify {
        pinless: false,
        inner: host.clone(),
        gate: Semaphore::new(0),
        running: AtomicUsize::new(0),
        most: AtomicUsize::new(0),
    });
    let acceptor = run_acceptor(
        slow.clone(),
        Arc::new(NoServer),
        AcceptorConfig {
            server_name: "Host".into(),
            app_version: "test".into(),
            timings: timings(),
            direct: None,
            access: None,
        },
    );
    let burst = MAX_VERIFYING_OFFERS + 10;
    let mut answers = Signaling::events(&*guest);
    for _ in 0..burst {
        guest
            .send_unchecked_connect_request(host.device_id(), None)
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while slow.running.load(Ordering::SeqCst) < MAX_VERIFYING_OFFERS {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("verifications started");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(slow.most.load(Ordering::SeqCst), MAX_VERIFYING_OFFERS);
    slow.gate.add_permits(burst);
    let mut answered = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while answered < MAX_VERIFYING_OFFERS {
        match tokio::time::timeout_at(deadline, answers.recv()).await {
            Ok(Ok(RelayEvent::ConnectAnswer(_))) => answered += 1,
            Ok(Ok(_)) => {}
            other => panic!("only {answered} answers: {other:?}"),
        }
    }
    // And no more: the rest were dropped, not queued.
    let more = tokio::time::timeout(Duration::from_millis(500), async {
        loop {
            if let Ok(RelayEvent::ConnectAnswer(_)) = answers.recv().await {
                return;
            }
        }
    })
    .await;
    assert!(more.is_err(), "an offer past the cap was answered");
    // Stopping works on a shared handle, and twice.
    let acceptor = Arc::new(acceptor);
    acceptor.stop().await;
    acceptor.stop().await;
}

/// A client that cannot reach another account's devices says so as an
/// unsupported operation, not as a failed signature check.
#[tokio::test]
async fn contact_connect_is_unsupported_by_default() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(account, account_log(account, &device_a(), &[&device_b()]));
    let host = relay.device(device_a(), account).unwrap();
    let plain = SlowVerify {
        pinless: false,
        inner: host,
        gate: Semaphore::new(0),
        running: AtomicUsize::new(0),
        most: AtomicUsize::new(0),
    };
    let err = plain
        .send_contact_connect_request(Uuid::new_v4(), [9; 32], None)
        .await
        .unwrap_err();
    assert!(matches!(err, RelayError::Unsupported(_)), "{err:?}");
    assert_eq!(
        crate::relay::control::RelayUiError::from(err).code,
        "feature_disabled"
    );
}

/// `device` with no own pin, and no gate on verification.
fn pinless(device: &Arc<LoopbackDevice>) -> Arc<SlowVerify> {
    Arc::new(SlowVerify {
        pinless: true,
        inner: Arc::clone(device),
        gate: Semaphore::new(16),
        running: AtomicUsize::new(0),
        most: AtomicUsize::new(0),
    })
}

/// §10.5: a device with no own pin has no head to report, so as a guest it
/// refuses before it asks the host for anything.
#[tokio::test]
async fn a_guest_without_its_own_pin_does_not_ask_to_connect() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(account, account_log(account, &device_a(), &[&device_b()]));
    let host = relay.device(device_a(), account).unwrap();
    let guest = pinless(&relay.device(device_b(), account).unwrap());
    let mut offers = Signaling::events(&*host);
    let r = connect(&*guest, host.device_id(), None, "Guest", "test", timings()).await;
    assert!(
        matches!(r, Err(SessionError::Relay(RelayError::NotEnrolled))),
        "{:?}",
        r.err()
    );
    assert!(offers.try_recv().is_err(), "a connect request went out");
}

/// §10.5: a host with no own pin closes the pipe instead of sending a
/// `hello` with a null head.
#[tokio::test]
async fn a_host_without_its_own_pin_sends_no_hello() {
    let relay = LoopbackRelay::new(origin());
    let account = Uuid::new_v4();
    relay.set_log(account, account_log(account, &device_a(), &[&device_b()]));
    let host = relay.device(device_a(), account).unwrap();
    let guest = relay.device(device_b(), account).unwrap();
    let acceptor = run_acceptor(
        pinless(&host),
        Arc::new(NoServer),
        AcceptorConfig {
            server_name: "Host".into(),
            app_version: "test".into(),
            timings: timings(),
            direct: None,
            access: None,
        },
    );
    let r = connect(&*guest, host.device_id(), None, "Guest", "test", timings()).await;
    // Before the refusal this was `Protocol("hello without a log head")`.
    assert!(
        matches!(r, Err(SessionError::Closed | SessionError::PipeClosed)),
        "{:?}",
        r.err()
    );
    acceptor.stop().await;
}
