//! Receiving shared documents (§21.7, §21.9): the mailbox worker of one
//! started [`RelayClient`](crate::relay::RelayClient).
//!
//! It runs only inside a started, connected client on a desktop that can
//! show received documents (documents switched on and available, D94), and
//! only while the relay offers the mailbox: never at launch with the relay
//! off (#1282). Otherwise it leaves items alone for the account's other
//! desktops. It lists this device's pending items after every join of
//! `device:<self>` and on each `mailbox_item` push, then for each item:
//!
//! 1. acknowledges and skips one it has a replay record for;
//! 2. checks the sender the listing names, before spending one of the
//!    item's three fetches (§21.6): an account whose log cannot be read or
//!    checked now is skipped without a fetch;
//! 3. fetches it, parses it and checks it is for this relay, item and
//!    device;
//! 4. checks the sender the header names (step 2 of §21.9): this account,
//!    or a pinned account that is not refused and not known only through a
//!    quarantined team, whose log the relay serves now and which extends
//!    the pin, with the sender device active in it. An unpinned or refused
//!    sender's item is dropped unopened and acknowledged (D82), as is one
//!    whose device is not active in the checked log;
//! 5. opens it ([`ItemDelivery::open`]) and stores it in
//!    [`ReceivedStore`], which applies this device's own document rules;
//! 6. acknowledges it, and tells the app a document arrived.
//!
//! When the sender's log shows an identity change (§6.7), the contact is
//! shown as `identity_changed` and its items are left on the relay,
//! unopened and unacknowledged, until the user re-verifies: they open then
//! if the old identity stands, or are dropped if the new one is accepted
//! and their device is not in it (D93). A log the relay refuses to serve,
//! or one that fails validation or rolls the pin back, also leaves the
//! item for a later listing: the stored pin never stands in for it (D93),
//! so items wait until the log checks out or they expire.
//!
//! Every accepted or dropped item leaves a replay record kept until
//! `retain_until` (§21.9). Nothing here logs an item id, a share id, a
//! title or any HTML.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

use super::api::Fetched;
use super::records;
use crate::db::Database;
use crate::documents::error::DocumentError;
use crate::documents::received::{IncomingVersion, Inserted, ReceivedStore, SeenItem, root_beside};
use crate::relay::channels::{ChannelEvent, ChannelsClient};
use crate::relay::client::{Inner, fetch_log_with};
use crate::relay::device_log::{DeviceKind, Pin, TrustError};
use crate::relay::encoding::b64;
use crate::relay::error::RelayError;
use crate::relay::mailbox::{ItemDelivery, MAX_EXPIRY_MS, SenderDevice};
use crate::relay::pins::PinCheck;
use crate::relay::teams::{TeamList, Withheld, teams_of};

/// The `document-received` notice: a local id only (no item, share or
/// sender id), so it can go to the webview as is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentReceived {
    /// The received document's local id.
    pub id: String,
    pub version: u32,
    /// The first version of this document on this device.
    pub new: bool,
    /// The version arrived again with other content: nothing was stored,
    /// and the document is now marked as having conflicting versions
    /// (§21.9). `version` is the conflicting one.
    pub conflicting: bool,
}

/// Items fetched whose sender could not be checked yet, kept in memory so
/// the next listing need not fetch them again: fetches are capped at three
/// per item (§21.6). Senders are checked before fetching, so an item is
/// held only when the relay's listing named another sender than the
/// item's header, or the check changed in between. While the hold is
/// full, items the listing names no sender for are not fetched.
const MAX_HELD: usize = 16;

/// How many senders are remembered as undecided. More are held too, but judged
/// by the team list alone each time.
const MAX_UNDECIDED: usize = 256;

/// The relay answers the item's fetch cap with `429 fetch_limit` (§21.6).
/// A relay from before that answers it with `rate_limited`, like the
/// device's fetch rate: then it is the cap when its `retry_after` (the time
/// until the item expires) is longer than any rate window, which is a
/// minute, or when this client fetched the item three times itself.
const CAP_RETRY_AFTER_SECONDS: u64 = 300;

/// When to list again after the fetch rate or a failure stopped a listing, or
/// the team list could not be read, if the relay gave no `retry_after`: the rate's
/// window.
const RATE_RETRY_SECONDS: u64 = 60;

fn retry_in(retry_after: Option<u64>) -> Duration {
    let secs = retry_after.unwrap_or(RATE_RETRY_SECONDS);
    Duration::from_secs(secs.clamp(1, CAP_RETRY_AFTER_SECONDS))
}

fn retry_after(e: &RelayError) -> Duration {
    retry_in(match e {
        RelayError::Remote(r) => r.retry_after,
        _ => None,
    })
}

/// Fetches per item and device (§21.6).
const FETCHES_PER_ITEM: u32 = 3;

/// Items that wait for the teams to change. A held item is announced only
/// once, so whatever may settle it has to ask for the next listing.
#[derive(Default)]
struct Waiting {
    /// Teams syncs that committed since the client started.
    syncs: u64,
    /// The last listing left such an item on the relay.
    items: bool,
}

/// The mailbox side of one client.
pub struct MailboxState {
    wake: Notify,
    requested: Mutex<u64>,
    covered: watch::Sender<u64>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    received: broadcast::Sender<DocumentReceived>,
    held: Mutex<HashMap<Uuid, Vec<u8>>>,
    /// Senders whose items are held because a team they are known through is
    /// pending quarantine or not confirmed, with every team they were in
    /// (#1473, #1542). Those of them that are pending quarantine or
    /// quarantined by now still count when the list no longer has the sender
    /// in them: this device leaves a team it quarantines, and a relay may
    /// hide one. In memory only: after a restart the list alone counts. Kept
    /// while the relay lists an item from them, [`MAX_UNDECIDED`] at most.
    undecided: Mutex<HashMap<Uuid, HashSet<Uuid>>>,
    waiting: Mutex<Waiting>,
    /// Fetches this client made of each item, since it started.
    fetches: Mutex<HashMap<Uuid, u32>>,
    swept: Mutex<bool>,
    /// One share, withdraw, sent listing or sweep at a time (#1304), so a
    /// withdraw never runs between a post and the row it updates. A sent
    /// listing can wait behind an upload (see the control's `doc_shares`).
    pub(in crate::relay) share_lock: tokio::sync::Mutex<()>,
}

impl Default for MailboxState {
    fn default() -> Self {
        Self::new()
    }
}

impl MailboxState {
    pub fn new() -> Self {
        Self {
            wake: Notify::new(),
            requested: Mutex::new(0),
            covered: watch::channel(0).0,
            worker: Mutex::new(None),
            received: broadcast::channel(64).0,
            held: Mutex::new(HashMap::new()),
            undecided: Mutex::new(HashMap::new()),
            waiting: Mutex::new(Waiting::default()),
            fetches: Mutex::new(HashMap::new()),
            swept: Mutex::new(false),
            share_lock: tokio::sync::Mutex::new(()),
        }
    }

    fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Documents stored by the worker, as they arrive.
    pub fn subscribe(&self) -> broadcast::Receiver<DocumentReceived> {
        self.received.subscribe()
    }

    /// Ask the worker to list pending items again.
    pub fn request_fetch(&self) {
        *Self::lock(&self.requested) += 1;
        self.wake.notify_one();
    }

    /// Wait until a listing that started after every request made so far
    /// has finished. Tests use it instead of sleeping.
    #[cfg(test)]
    pub(crate) async fn fetched(&self) {
        let want = *Self::lock(&self.requested);
        let mut rx = self.covered.subscribe();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            rx.wait_for(|c| *c >= want),
        )
        .await
        .expect("timed out waiting for a mailbox listing")
        .expect("mailbox state dropped");
    }

    /// Whether the worker task is running (tests).
    #[cfg(test)]
    pub(crate) fn worker_running(&self) -> bool {
        Self::lock(&self.worker).is_some()
    }

    pub(in crate::relay) fn start_worker(&self, inner: Arc<Inner>, channels: &Arc<ChannelsClient>) {
        let task = tokio::spawn(run_worker(inner, Arc::downgrade(channels)));
        if let Some(old) = Self::lock(&self.worker).replace(task) {
            old.abort();
        }
    }

    pub(in crate::relay) fn stop_worker(&self) {
        if let Some(t) = Self::lock(&self.worker).take() {
            t.abort();
        }
    }

    /// Feed one Channels event. A join of `device:<self>` asks for a
    /// listing (pushes are not re-delivered, §21.7) and is still handled
    /// by the caller; a `mailbox_item` push is consumed here.
    pub(in crate::relay) fn observe(&self, ev: &ChannelEvent, device_topic: &str) -> bool {
        match ev {
            ChannelEvent::Joined { topic, .. } if topic == device_topic => {
                self.request_fetch();
                false
            }
            ChannelEvent::Message { topic, event, .. }
                if topic == device_topic && event == "mailbox_item" =>
            {
                self.request_fetch();
                true
            }
            _ => false,
        }
    }

    fn hold(&self, item_id: Uuid, bytes: Vec<u8>) {
        let mut held = Self::lock(&self.held);
        if held.len() < MAX_HELD || held.contains_key(&item_id) {
            held.insert(item_id, bytes);
        }
    }

    fn take_held(&self, item_id: &Uuid) -> Option<Vec<u8>> {
        Self::lock(&self.held).remove(item_id)
    }

    fn is_held(&self, item_id: &Uuid) -> bool {
        Self::lock(&self.held).contains_key(item_id)
    }

    fn hold_full(&self) -> bool {
        Self::lock(&self.held).len() >= MAX_HELD
    }

    /// A teams sync committed: what it pinned, or what changed about the
    /// teams, may settle the items that wait.
    pub(in crate::relay) fn teams_synced(&self) {
        let mut w = Self::lock(&self.waiting);
        w.syncs += 1;
        if w.items {
            self.request_fetch();
        }
    }

    fn syncs(&self) -> u64 {
        Self::lock(&self.waiting).syncs
    }

    /// A listing that began after `syncs` syncs ended; `items`: it left some
    /// waiting. A sync that committed meanwhile found nothing waiting, and
    /// the listing may have judged them by the teams from before it.
    fn listed(&self, items: bool, syncs: u64) {
        let mut w = Self::lock(&self.waiting);
        w.items = items;
        if items && w.syncs != syncs {
            self.request_fetch();
        }
    }

    fn remember_undecided(&self, account: Uuid, teams: HashSet<Uuid>) {
        let mut undecided = Self::lock(&self.undecided);
        if undecided.len() < MAX_UNDECIDED || undecided.contains_key(&account) {
            undecided.insert(account, teams);
        }
    }

    /// Forget the undecided senders that have nothing pending any more,
    /// unless an item doesn't say who sent it.
    fn prune_undecided(&self, senders: &[Option<Uuid>]) {
        if !senders.contains(&None) {
            Self::lock(&self.undecided).retain(|a, _| senders.contains(&Some(*a)));
        }
    }

    /// Count a fetch of `item_id`; returns the count so far.
    fn count_fetch(&self, item_id: Uuid) -> u32 {
        let mut f = Self::lock(&self.fetches);
        let n = f.entry(item_id).or_default();
        *n += 1;
        *n
    }

    fn fetch_count(&self, item_id: &Uuid) -> u32 {
        Self::lock(&self.fetches).get(item_id).copied().unwrap_or(0)
    }
}

async fn run_worker(inner: Arc<Inner>, channels: std::sync::Weak<ChannelsClient>) {
    let mut retry: Option<Duration> = None;
    loop {
        match retry.take() {
            // The fetch rate stopped the last listing: list again once its
            // `retry_after` has passed, or sooner when woken.
            Some(after) => tokio::select! {
                () = inner.mailbox.wake.notified() => {}
                () = tokio::time::sleep(after) => {}
            },
            None => inner.mailbox.wake.notified().await,
        }
        let want = *MailboxState::lock(&inner.mailbox.requested);
        let Some(ch) = channels.upgrade() else { return };
        retry = drain(&inner, &ch).await;
        drop(ch);
        inner.mailbox.covered.send_if_modified(|c| {
            let next = (*c).max(want);
            std::mem::replace(c, next) != next
        });
    }
}

/// Whether this device takes mailbox items now: a desktop in its own
/// verified log, on a relay that offers the mailbox (§21.8: phones and
/// servers never have a delivery).
async fn receives(inner: &Inner) -> bool {
    let Some(own) = *inner.own_account.read().expect("own account lock") else {
        return false;
    };
    let me = inner.identity.public_identity().ed25519_public;
    let desktop = matches!(
        inner.pins.load(own),
        Ok(Some(pin)) if pin.log().state().active_device(&me).is_some_and(|d| d.kind == DeviceKind::Desktop)
    );
    // D94: only a desktop that can show received documents takes them;
    // another leaves them for the account's other desktops.
    let documents =
        open_db(inner).is_some_and(|db| crate::documents::settings::documents_enabled(&db));
    desktop
        && documents
        && inner
            .ensure_discovery()
            .await
            .is_ok_and(|d| d.mailbox_usable(&inner.origin))
}

fn open_db(inner: &Inner) -> Option<Database> {
    match Database::open(inner.pins.db_path()) {
        Ok(db) => Some(db),
        Err(e) => {
            tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not open the database");
            None
        }
    }
}

/// The orphan and expiry sweeps, once per client.
fn sweep_once(inner: &Inner, db: &Database) {
    {
        let mut swept = MailboxState::lock(&inner.mailbox.swept);
        if *swept {
            return;
        }
        *swept = true;
    }
    let now = (inner.clock)();
    if let Err(e) = records::sweep_expired(db, now) {
        tracing::warn!(target: "claudette::relay", error = %e, "mailbox: expiry sweep failed");
    }
    if let Err(e) = ReceivedStore::new(db, root_beside(inner.pins.db_path())).sweep_orphans() {
        tracing::warn!(target: "claudette::relay", error = %e, "mailbox: orphan sweep failed");
    }
}

/// List pending items and handle each, oldest first. Returns when to list
/// again if the device's fetch rate stopped the listing, or it failed.
async fn drain(inner: &Inner, ch: &ChannelsClient) -> Option<Duration> {
    if !receives(inner).await {
        return None;
    }
    {
        let _shares = inner.mailbox.share_lock.lock().await;
        let Some(db) = open_db(inner) else {
            return Some(retry_in(None));
        };
        sweep_once(inner, &db);
    }
    let syncs = inner.mailbox.syncs();
    let pending = inner
        .with_token(|token| {
            let api = inner.api.clone();
            async move { api.mailbox_pending(&token).await }
        })
        .await;
    let pending = match pending {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not list pending items");
            return Some(retry_after(&e));
        }
    };
    let senders: Vec<_> = pending.iter().map(|p| p.sender_account_id).collect();
    inner.mailbox.prune_undecided(&senders);
    let mut ctx = Drain {
        inner,
        ch,
        teams: None,
        accounts: HashMap::new(),
        rate_limited: None,
        again: None,
        waiting: false,
    };
    for p in pending {
        if !ctx.handle(p.item_id, p.sender_account_id).await {
            // The rest was not looked at, so it may wait too.
            ctx.waiting = true;
            if ctx.rate_limited.is_none() {
                ctx.again = Some(retry_in(None));
            }
            break;
        }
    }
    inner.mailbox.listed(ctx.waiting, syncs);
    // The listing ended on, or was stopped by, the fetch rate or a failure,
    // or could not read the teams: list again after the `retry_after`, not only on the
    // next push or reconnect.
    ctx.rate_limited.max(ctx.again)
}

/// One listing's state.
struct Drain<'a> {
    inner: &'a Inner,
    ch: &'a ChannelsClient,
    /// `team_list`, asked for at most once per listing, when needed.
    teams: Option<Result<Option<TeamList>, RelayError>>,
    /// Each sender account checked in this listing, checked once.
    accounts: HashMap<Uuid, AccountCheck>,
    /// The last fetch was answered `rate_limited` and taken as the rate:
    /// when to list again.
    rate_limited: Option<Duration>,
    /// `team_list` could not be read or the listing broke off, so items were
    /// left: when to list again.
    again: Option<Duration>,
    /// An item was left that a teams sync may settle.
    waiting: bool,
}

/// What this listing concluded about a sender account (§21.9 step 2).
#[derive(Clone)]
enum AccountCheck {
    /// Its log, fetched now, extends the pin.
    Checked(Pin),
    /// Drop its items unopened and acknowledge them (D82): not pinned and in
    /// no team, or refused, or known only through quarantined teams.
    Drop,
    /// Leave its items on the relay, unacknowledged, for a later listing:
    /// no answer, an identity change, a log that does not check out (D93),
    /// known only through a team that is not settled (#1473) or confirmed
    /// (#1542), or not pinned yet though its team is fine.
    Leave,
}

/// What the teams another account is in say about its items (§12.3).
enum Standing {
    /// All of them are withheld.
    Withheld(Withheld),
    InFineTeam,
    /// In none, or the relay has no teams: its pin decides.
    InNone,
    /// They could not be read: closed, as when sending.
    Unknown,
}

/// Why the sender check did not produce a sender device.
enum SenderCheck {
    /// The sender device, its account's display name, and the root of the
    /// checked log (base64url).
    Found(SenderDevice, Option<String>, String),
    /// Drop the item unopened (D82, §21.9 step 2).
    Drop,
    /// Leave it for a later listing.
    Leave,
}

impl Drain<'_> {
    fn origin(&self) -> &str {
        self.inner.origin.as_str()
    }

    fn now(&self) -> u64 {
        (self.inner.clock)()
    }

    async fn ack(&self, item_id: &Uuid) {
        let r = self
            .inner
            .with_token(|token| {
                let api = self.inner.api.clone();
                let id = *item_id;
                async move { api.mailbox_ack(&token, &id).await }
            })
            .await;
        if let Err(e) = r {
            tracing::warn!(target: "claudette::relay", error = %e, "mailbox: acknowledgement failed; retried at the next listing");
        }
    }

    /// Drop an item: replay record until `retain_until`, then acknowledge.
    async fn drop_item(&self, item_id: &Uuid, retain_until: u64, step: u8) {
        tracing::info!(target: "claudette::relay", step, "mailbox: dropped an item");
        let recorded = open_db(self.inner)
            .map(|db| records::record_seen(&db, self.origin(), item_id, retain_until));
        match recorded {
            Some(Ok(())) => self.ack(item_id).await,
            // Without its replay record the item is not acknowledged: the
            // next listing drops it again.
            Some(Err(e)) => {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not record a dropped item");
            }
            None => {}
        }
    }

    /// Handle one pending item. `claimed` is the sender account the
    /// relay's listing names (unverified). `false` stops this listing (the
    /// relay or the database stopped answering).
    async fn handle(&mut self, item_id: Uuid, claimed: Option<Uuid>) -> bool {
        let now = self.now();
        let seen = match open_db(self.inner) {
            Some(db) => records::seen(&db, self.origin(), &item_id, now),
            None => return false,
        };
        match seen {
            Ok(true) => {
                self.ack(&item_id).await;
                return true;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not read replay records");
                return false;
            }
        }
        let mailbox = &self.inner.mailbox;
        if !mailbox.is_held(&item_id) {
            // Spend none of the item's fetches on a sender whose log
            // cannot be checked now.
            match claimed {
                Some(account) => {
                    if matches!(self.account(account).await, AccountCheck::Leave) {
                        return true;
                    }
                }
                None if mailbox.hold_full() => return true,
                None => {}
            }
        }
        let bytes = match mailbox.take_held(&item_id) {
            Some(b) => b,
            None => {
                let fetched = self
                    .inner
                    .with_token(|token| {
                        let api = self.inner.api.clone();
                        async move { api.mailbox_fetch(&token, &item_id).await }
                    })
                    .await;
                match fetched {
                    Ok(Fetched::Item(b)) => {
                        mailbox.count_fetch(item_id);
                        self.rate_limited = None;
                        b
                    }
                    Ok(Fetched::NotFound) => return true,
                    // The item's fetch cap is spent: it can never be read.
                    // A relay from before `fetch_limit` answers the cap with
                    // `rate_limited`: told apart by this device's count or a
                    // `retry_after` (the time to expiry) longer than the
                    // rate's window.
                    Ok(Fetched::Exhausted) => {
                        self.drop_item(&item_id, now.saturating_add(MAX_EXPIRY_MS), 1)
                            .await;
                        return true;
                    }
                    Ok(Fetched::TooMany { retry_after })
                        if mailbox.fetch_count(&item_id) >= FETCHES_PER_ITEM
                            || retry_after.is_some_and(|s| s > CAP_RETRY_AFTER_SECONDS) =>
                    {
                        self.drop_item(&item_id, now.saturating_add(MAX_EXPIRY_MS), 1)
                            .await;
                        return true;
                    }
                    // The device's fetch rate, or (from an older relay) the
                    // cap of an item that expires within the rate's window.
                    // The first is skipped, so such an item cannot stall the
                    // listing; a second in a row is the rate: stop, and list
                    // again after its `retry_after`.
                    Ok(Fetched::TooMany { retry_after }) => {
                        let again = self.rate_limited.is_none();
                        self.rate_limited = Some(retry_in(retry_after));
                        return again;
                    }
                    Err(e) if e.is_transport() => return false,
                    Err(e) => {
                        tracing::warn!(target: "claudette::relay", error = %e, "mailbox: fetch refused");
                        return true;
                    }
                }
            }
        };
        let first_seen = now;
        let delivery = match ItemDelivery::parse(&bytes) {
            Ok(d) => d,
            Err(e) => {
                let until = e.retain_until(None, first_seen);
                self.drop_item(&item_id, until, e.step()).await;
                return true;
            }
        };
        let me = self.inner.identity.public_identity().ed25519_public;
        if let Err(e) = delivery.check_addressed(&self.inner.origin, &item_id, &me) {
            let until = e.retain_until(Some(delivery.header()), first_seen);
            self.drop_item(&item_id, until, e.step()).await;
            return true;
        }
        let sender_account = delivery.header().sender_account_id;
        let sender_device = delivery.header().sender_device_id;
        let (sender, sender_name, sender_root) =
            match self.sender(sender_account, &sender_device).await {
                SenderCheck::Found(s, name, root) => (s, name, root),
                SenderCheck::Drop => {
                    self.drop_item(&item_id, first_seen.saturating_add(MAX_EXPIRY_MS), 2)
                        .await;
                    return true;
                }
                SenderCheck::Leave => {
                    mailbox.hold(item_id, bytes);
                    return true;
                }
            };
        let opened = match delivery.open(
            &self.inner.identity,
            &self.inner.origin,
            &item_id,
            &sender,
            self.now(),
        ) {
            Ok(o) => o,
            Err(e) => {
                let until = e.retain_until(Some(delivery.header()), first_seen);
                self.drop_item(&item_id, until, e.step()).await;
                return true;
            }
        };
        let own = *self.inner.own_account.read().expect("own account lock");
        let h = &opened.header;
        let incoming = IncomingVersion {
            relay_origin: self.origin().to_string(),
            sender_account_id: h.sender_account_id,
            sender_name,
            from_own_account: own == Some(h.sender_account_id),
            sender_device_id: b64(&h.sender_device_id),
            sender_root,
            share_id: opened.body.share_id,
            doc_version: opened.body.doc_version,
            title: opened.body.title.clone(),
            description: opened.body.description.clone(),
            tags: opened.body.tags.clone(),
            html: opened.body.html.clone(),
            sent_at: h.created_at,
            expires_at: h.expires_at,
        };
        let seen = SeenItem {
            relay_origin: self.origin(),
            item_id: &item_id,
            retain_until: opened.retain_until(),
        };
        let inserted = match open_db(self.inner) {
            Some(db) => ReceivedStore::new(&db, root_beside(self.inner.pins.db_path()))
                .insert(&incoming, Some(seen)),
            None => {
                mailbox.hold(item_id, bytes);
                return false;
            }
        };
        match inserted {
            Ok(Inserted::Stored { id, version, new }) => {
                self.ack(&item_id).await;
                let _ = mailbox.received.send(DocumentReceived {
                    id,
                    version,
                    new,
                    conflicting: false,
                });
            }
            Ok(Inserted::Duplicate { .. }) => self.ack(&item_id).await,
            // Told to the app too: the document now shows its conflict.
            Ok(Inserted::Conflict { id }) => {
                tracing::info!(target: "claudette::relay", "mailbox: a version arrived again with other content; marked as conflicting");
                self.ack(&item_id).await;
                let _ = mailbox.received.send(DocumentReceived {
                    id,
                    version: opened.body.doc_version,
                    new: false,
                    conflicting: true,
                });
            }
            // This device's document rules refused it (§21.9 step 8, D82).
            Err(DocumentError::Invalid { field, .. }) => {
                tracing::info!(target: "claudette::relay", field, "mailbox: a received document breaks this device's document rules");
                self.drop_item(&item_id, opened.retain_until(), 8).await;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not store a received document");
                mailbox.hold(item_id, bytes);
                return false;
            }
        }
        true
    }

    /// `team_list`, once per listing, when the relay offers teams.
    async fn teams(&mut self) -> &Result<Option<TeamList>, RelayError> {
        if self.teams.is_none() {
            let read = self.read_teams().await;
            if let Err(e) = &read {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not read the teams; items from other accounts wait");
                self.again = Some(retry_after(e));
            }
            self.teams = Some(read);
        }
        self.teams.as_ref().expect("just read")
    }

    async fn read_teams(&self) -> Result<Option<TeamList>, RelayError> {
        if !self.inner.ensure_discovery().await?.features.teams {
            return Ok(None);
        }
        let topic = self.inner.device_topic();
        let list = self.ch.push(&topic, "team_list", serde_json::json!({}));
        TeamList::parse(&list.await?).map(Some)
    }

    /// §21.9 step 2, for the account and device an item's header names.
    async fn sender(&mut self, account: Uuid, device: &[u8; 32]) -> SenderCheck {
        let pin = match self.account(account).await {
            AccountCheck::Checked(pin) => pin,
            AccountCheck::Drop => return SenderCheck::Drop,
            AccountCheck::Leave => return SenderCheck::Leave,
        };
        match SenderDevice::from_log(pin.log(), device) {
            Some(s) => SenderCheck::Found(
                s,
                self.inner.db_display_name(account),
                b64(&pin.log().root()),
            ),
            // Not active in the checked log (revoked, never added, or not
            // in an identity the user accepted): dropped unopened.
            None => SenderCheck::Drop,
        }
    }

    /// [`Self::check_account`], once per account per listing.
    async fn account(&mut self, account: Uuid) -> AccountCheck {
        if let Some(c) = self.accounts.get(&account) {
            return c.clone();
        }
        let c = self.check_account(account).await;
        self.accounts.insert(account, c.clone());
        c
    }

    /// Whether `account` may send to this device now, from its pin, its
    /// trust and its log fetched now (§21.9 step 2, D82, D93).
    async fn check_account(&mut self, account: Uuid) -> AccountCheck {
        let inner = self.inner;
        let own = *inner.own_account.read().expect("own account lock");
        let mut in_fine_team = false;
        if own != Some(account) {
            match inner.pins.trust(account) {
                Ok(t) if t.refused_reason.is_some() => return AccountCheck::Drop,
                Ok(_) => {}
                Err(_) => return AccountCheck::Leave,
            }
            match self.standing(account).await {
                Standing::Withheld(Withheld::Quarantined) => return AccountCheck::Drop,
                // Not known yet whether the team is one of this account's,
                // or which teams the sender is in, and a drop could not be
                // undone. The sync that settles it, or the one after the
                // user confirmed the team, asks for another listing (#1473,
                // #1542).
                Standing::Withheld(Withheld::Pending) | Standing::Unknown => {
                    self.waiting = true;
                    return AccountCheck::Leave;
                }
                Standing::InFineTeam => in_fine_team = true,
                Standing::InNone => {}
            }
        }
        // Read after the teams: a sync may have pinned the sender meanwhile.
        let pin = match inner.pins.load(account) {
            Ok(Some(pin)) => pin,
            // A sync pins the members of a team that is fine, unless it can't
            // read or accept their log yet.
            Ok(None) if in_fine_team => {
                self.waiting = true;
                return AccountCheck::Leave;
            }
            // Not pinned: never opened (D82).
            Ok(None) => return AccountCheck::Drop,
            Err(_) => return AccountCheck::Leave,
        };
        let checked = match fetch_log_with(inner, self.ch, account, pin.head().0).await {
            Ok(entries) => inner.pins.check(account, &entries),
            Err(e) => Err(e),
        };
        match checked {
            Ok(PinCheck::Pinned(p)) => AccountCheck::Checked(p),
            Ok(PinCheck::Unpinned(_)) => AccountCheck::Drop,
            Err(RelayError::Trust(TrustError::IdentityChanged {
                pinned_fingerprint,
                served_fingerprint,
                ..
            })) => {
                self.identity_changed(account, own, pinned_fingerprint, served_fingerprint);
                AccountCheck::Leave
            }
            // A rewritten root fetched from the pinned head shows as a
            // fork or rollback: read the whole log to tell (#1149).
            Err(RelayError::Trust(TrustError::Fork { .. } | TrustError::Rollback { .. })) => {
                let change = fetch_log_with(inner, self.ch, account, 0)
                    .await
                    .and_then(|all| inner.pins.identity_change(account, &all));
                if let Ok(Some(change)) = change {
                    self.identity_changed(
                        account,
                        own,
                        change.pinned_fingerprint,
                        change.new_fingerprint,
                    );
                }
                AccountCheck::Leave
            }
            // No answer, a log the relay refuses to serve, or one that
            // fails validation: left for a later listing (D93).
            Err(_) => AccountCheck::Leave,
        }
    }

    async fn standing(&mut self, account: Uuid) -> Standing {
        let inner = self.inner;
        let mut teams = match self.teams().await {
            Ok(Some(list)) => teams_of(list, account),
            // Teams off: nothing is withheld through them.
            Ok(None) => return Standing::InNone,
            Err(_) => return Standing::Unknown,
        };
        let Ok(withheld) = inner.withheld_teams() else {
            return Standing::Unknown;
        };
        let mailbox = &inner.mailbox;
        if teams.is_empty()
            && let Some(before) = MailboxState::lock(&mailbox.undecided).get(&account)
        {
            teams.extend(before.iter().filter(|t| withheld.outlasts_the_list(t)));
        }
        let standing = match withheld.all_of(&teams) {
            Some(w) => Standing::Withheld(w),
            None if teams.is_empty() => Standing::InNone,
            None => Standing::InFineTeam,
        };
        if matches!(standing, Standing::Withheld(Withheld::Pending)) {
            mailbox.remember_undecided(account, teams);
        }
        standing
    }

    /// Show another account's identity change as a teams sync would.
    fn identity_changed(&self, account: Uuid, own: Option<Uuid>, pinned: String, new: String) {
        tracing::info!(target: "claudette::relay", "mailbox: a sender's identity changed; its items wait for re-verification");
        if own != Some(account) {
            self.inner.teams.show_identity_changed(account, pinned, new);
        }
    }
}

impl Inner {
    /// The display name stored with an account's pin, if any.
    fn db_display_name(&self, account: Uuid) -> Option<String> {
        Database::open(self.pins.db_path())
            .ok()?
            .relay_pin_load(self.origin.as_str(), &account.to_string())
            .ok()
            .flatten()
            .and_then(|row| row.display_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The relay names the senders and fills the teams, so what is remembered
    /// of them is bounded, and goes once nothing from them is listed.
    #[test]
    fn undecided_senders_are_bounded_and_forgotten() {
        let mailbox = MailboxState::new();
        let count = || MailboxState::lock(&mailbox.undecided).len();
        let (team, other) = (Uuid::new_v4(), Uuid::new_v4());
        let first = Uuid::new_v4();
        mailbox.remember_undecided(first, HashSet::from([team]));
        for _ in 0..MAX_UNDECIDED + 10 {
            mailbox.remember_undecided(Uuid::new_v4(), HashSet::from([team]));
        }
        assert_eq!(count(), MAX_UNDECIDED);
        mailbox.remember_undecided(first, HashSet::from([team, other]));
        assert!(MailboxState::lock(&mailbox.undecided)[&first].contains(&other));

        // An item that names no sender may be from any of them.
        mailbox.prune_undecided(&[None]);
        assert_eq!(count(), MAX_UNDECIDED);
        mailbox.prune_undecided(&[Some(first), Some(Uuid::new_v4())]);
        assert_eq!(count(), 1);
        assert!(MailboxState::lock(&mailbox.undecided).contains_key(&first));
    }
}
