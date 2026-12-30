//! Leaving one relay never touches another (#1176, D91): the user may save a
//! different relay URL while a Sign out or a removal is under way. And the
//! removal is offered only for the relay and the state it is about (#1426).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use super::control::{device_bytes, wait_for};
use super::fake::{FakePhoenix, SelfRevoke};
use super::fake_pages::ListGate;
use super::per_origin::{Install, enrol, join, started};
use crate::device_identity::SecretStore;
use crate::relay::RelayClient;
use crate::relay::control::{
    RelayControl, RelayControlHooks, RelayPhase, RelayStatus, RemovalOffer, code, revoked_in_pin,
};
use crate::relay::identities::origin_account;
use crate::relay::tokens::token_account;

/// Holds the next stop of the host, as sessions that take time to end do.
/// A relay change is then under way: it has the lifecycle, and the URL is
/// still the old one.
#[derive(Default)]
struct SlowStop {
    armed: AtomicBool,
    arrived: Notify,
    release: Notify,
    /// Every status shown, in order.
    shown: Mutex<Vec<RelayStatus>>,
}

#[async_trait::async_trait]
impl RelayControlHooks for SlowStop {
    async fn start_host(&self, _client: Arc<RelayClient>) -> Result<(), String> {
        Ok(())
    }
    async fn stop_host(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.arrived.notify_one();
            self.release.notified().await;
        }
    }
    fn status_changed(&self, status: &RelayStatus) {
        self.shown.lock().unwrap().push(status.clone());
    }
}

/// This device, in an account with a second device on relay `a` (the
/// configured one) and alone in an account on relay `b`.
struct Two {
    a: FakePhoenix,
    b: FakePhoenix,
    install: Install,
    hooks: Arc<SlowStop>,
    control: Arc<RelayControl>,
    /// The other device of the account on `a`.
    peer: Arc<RelayControl>,
    _peer: Install,
    on_a: RelayStatus,
    on_b: RelayStatus,
}

async fn two() -> Two {
    let a = FakePhoenix::start().await;
    let b = FakePhoenix::start().await;
    let peer_install = Install::new(&[&a], a.relay.origin.as_str());
    let peer = peer_install.control_with(Arc::new(SlowStop::default()));
    enrol(&peer, &a, "AAAA2345").await;
    let install = Install::new(&[&a, &b], b.relay.origin.as_str());
    let hooks = Arc::new(SlowStop::default());
    let control = install.control_with(Arc::clone(&hooks) as _);
    let on_b = enrol(&control, &b, "BBBB2345").await;
    control.set_url(a.relay.origin.as_str()).await.unwrap();
    started(&control).await;
    let on_a = join(&peer, &control).await;
    Two {
        a,
        b,
        install,
        hooks,
        control,
        peer,
        _peer: peer_install,
        on_a,
        on_b,
    }
}

impl Two {
    /// Start changing the relay to `b`, up to stopping the host.
    async fn switching(&self) -> tokio::task::JoinHandle<()> {
        self.hooks.armed.store(true, Ordering::SeqCst);
        let control = Arc::clone(&self.control);
        let url = self.b.relay.origin.as_str().to_string();
        let task = tokio::spawn(async move { control.set_url(&url).await.unwrap() });
        self.hooks.arrived.notified().await;
        task
    }

    /// Whether the key, the tokens and an own pin for `phoenix` are here.
    fn kept(&self, phoenix: &FakePhoenix) -> [bool; 3] {
        let origin = &phoenix.relay.origin;
        let has = |item: String| self.install.store.get(&item).unwrap().is_some();
        let pins = self.install.db().relay_own_pins().unwrap();
        [
            has(origin_account(&self.install.base, origin)),
            has(token_account(&self.install.base, origin)),
            pins.iter().any(|(o, _)| o == origin.as_str()),
        ]
    }

    /// `b` is as it was: the same device, enrolled and connected.
    async fn assert_b_untouched(&self) {
        assert_eq!(self.kept(&self.b), [true; 3], "B's key, tokens and pin");
        let s = wait_for(&self.control, "B ready", |s| s.ready).await;
        assert_eq!(s.url, self.b.relay.origin.as_str());
        assert!(s.enabled);
        assert_eq!(s.phase, RelayPhase::Enrolled);
        assert_eq!(s.device_id, self.on_b.device_id);
        assert_eq!(s.removal_offer, None);
    }

    async fn end(self) {
        self.control.shutdown().await;
        self.peer.shutdown().await;
    }
}

/// A Sign out of `a` whose reply arrives while the user is switching to `b`.
/// Returns its result, once both are through.
async fn sign_out_while_switching(t: &Two) -> Result<(), crate::relay::control::RelayUiError> {
    let gate = Arc::new(ListGate::default());
    t.a.relay.lock().reply_gate = Some(("device_log_append", Arc::clone(&gate)));
    let client = t.control.client_for_test().unwrap();
    let control = Arc::clone(&t.control);
    let leaving = tokio::spawn(async move { control.sign_out().await });
    gate.arrived.notified().await;
    let switched = t.switching().await;
    gate.release.notify_one();
    // The reply is in, so the wipe waits behind the switch.
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !revoked_in_pin(&client) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the reply extends the pin");
    t.hooks.release.notify_one();
    switched.await.unwrap();
    leaving.await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_wipes_the_relay_it_left_not_the_one_saved_since() {
    let t = two().await;
    sign_out_while_switching(&t).await.unwrap();

    t.assert_b_untouched().await;
    assert_eq!(t.kept(&t.a), [false; 3], "A is left");
    let id = device_bytes(&t.on_a);
    assert!(t.a.relay.lock().revoked_devices.contains(&id));
    assert!(t.b.relay.lock().revoked_devices.is_empty());
    t.end().await;
}

/// The keychain refuses that wipe. The error goes to whoever signed out; the
/// state is about `b` by now and offers nothing. Back on `a`, the removal is
/// offered, from the pin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_sign_out_is_no_news_of_the_relay_saved_since() {
    let t = two().await;
    t.install.store.keep_items(true);
    let err = sign_out_while_switching(&t).await.unwrap_err();
    assert_eq!(err.code, code::KEYCHAIN, "{err:?}");

    t.assert_b_untouched().await;
    let about_b = |s: &&RelayStatus| s.url == t.b.relay.origin.as_str();
    for s in t.hooks.shown.lock().unwrap().iter().filter(about_b) {
        assert!(s.error.is_none(), "{:?}", s.error);
        assert_eq!(s.removal_offer, None);
    }
    assert_eq!(t.kept(&t.a), [true; 3]);

    let url = t.a.relay.origin.as_str();
    t.control.set_url(url).await.unwrap();
    let s = t.control.status();
    assert_eq!(s.removal_offer, Some(RemovalOffer::SignOutUnfinished));
    t.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_leaves_the_relay_it_was_asked_for_not_the_one_saved_since() {
    let t = two().await;
    let switched = t.switching().await;
    let mut removing = Box::pin(t.control.remove_here());
    // Up to the lifecycle, which the switch holds.
    assert!(futures_util::poll!(removing.as_mut()).is_pending());
    t.hooks.release.notify_one();
    // Together: the removal is next in line, before the switch starts B.
    let (switched, removed) = tokio::join!(switched, removing);
    switched.unwrap();
    removed.unwrap();

    t.assert_b_untouched().await;
    assert_eq!(t.kept(&t.a), [false; 3], "A is left");
    t.end().await;
}

/// With no relay URL saved, the removal is about every relay. One set up
/// while it waited was not meant.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_of_every_relay_stops_if_one_was_set_up_since() {
    let t = two().await;
    t.control.set_url("").await.unwrap();
    let switched = t.switching().await;
    let mut removing = Box::pin(t.control.remove_here());
    assert!(futures_util::poll!(removing.as_mut()).is_pending());
    t.hooks.release.notify_one();
    let (switched, removed) = tokio::join!(switched, removing);
    switched.unwrap();
    assert_eq!(removed.unwrap_err().code, code::NOT_CONNECTED);

    t.assert_b_untouched().await;
    assert_eq!(t.kept(&t.a), [true; 3]);
    t.end().await;
}

/// The offer is about one relay: it goes when another is saved, whichever
/// way it came about, and is found again on the way back.
async fn the_offer_goes_and_comes_back(offer: RemovalOffer, mode: SelfRevoke) {
    let t = two().await;
    t.install.store.keep_items(true);
    t.a.relay.lock().self_revoke = mode;
    t.control.sign_out().await.unwrap_err();
    wait_for(&t.control, "the offer", |s| s.removal_offer == Some(offer)).await;

    // To none, then to one this device is enrolled on.
    t.control.set_url("").await.unwrap();
    assert_eq!(t.control.status().removal_offer, None);
    t.control.set_url(t.b.relay.origin.as_str()).await.unwrap();
    t.assert_b_untouched().await;

    t.control.set_url(t.a.relay.origin.as_str()).await.unwrap();
    wait_for(&t.control, "the offer again", |s| {
        s.removal_offer == Some(offer)
    })
    .await;
    t.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_offer_to_finish_a_sign_out_goes_with_a_relay_change() {
    the_offer_goes_and_comes_back(RemovalOffer::SignOutUnfinished, SelfRevoke::default()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_offer_after_a_refusal_goes_with_a_relay_change() {
    the_offer_goes_and_comes_back(RemovalOffer::Refused, SelfRevoke::Unacked).await;
}

/// Turning the relay off ends the client the relay refused, and the offer
/// with it. Turned on again, the relay takes the device: nothing is offered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_offer_goes_when_the_relay_is_turned_off_and_on() {
    let t = two().await;
    // The relay appended nothing, so the log still lists this device.
    t.a.relay.lock().self_revoke = SelfRevoke::Pretended;
    t.control.sign_out().await.unwrap_err();
    wait_for(&t.control, "the offer", |s| {
        s.removal_offer == Some(RemovalOffer::Refused)
    })
    .await;

    t.control.set_enabled(false).await.unwrap();
    assert_eq!(t.control.status().removal_offer, None);

    t.a.relay.lock().revoked_devices.clear();
    t.control.set_enabled(true).await.unwrap();
    let s = wait_for(&t.control, "ready again", |s| s.ready).await;
    assert_eq!(s.removal_offer, None);
    assert_eq!(s.device_id, t.on_a.device_id);
    t.end().await;
}
