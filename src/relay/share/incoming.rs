//! Receiving shared documents (§21.7, §21.9): the mailbox worker of one
//! started [`RelayClient`](crate::relay::RelayClient).
//!
//! It runs only inside a started, connected client on a desktop, and only
//! while the relay offers the mailbox: never at launch with the relay off
//! (#1282). It lists this device's pending items after every join of
//! `device:<self>` and on each `mailbox_item` push, then for each item:
//!
//! 1. acknowledges and skips one it has a replay record for;
//! 2. fetches it (each item at most three times, ever, §21.6);
//! 3. parses it and checks it is for this relay, item and device;
//! 4. checks the sender (step 2 of §21.9): this account, or a pinned
//!    account that is not refused and not known only through a quarantined
//!    team. An unpinned or refused sender's item is dropped unopened and
//!    acknowledged (D82). The sender's log is fetched and checked against
//!    its pin; when the relay refuses it, or serves one that does not check
//!    out, the stored pin stands in. Only a transport failure leaves the
//!    item for a later listing;
//! 5. opens it ([`ItemDelivery::open`]) and stores it in
//!    [`ReceivedStore`], which applies this device's own document rules;
//! 6. acknowledges it, and tells the app a document arrived.
//!
//! Every accepted or dropped item leaves a replay record kept until
//! `retain_until` (§21.9). Nothing here logs an item id, a share id, a
//! title or any HTML.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

use super::api::Fetched;
use super::records;
use crate::db::Database;
use crate::documents::error::DocumentError;
use crate::documents::received::{IncomingVersion, Inserted, ReceivedStore, SeenItem, root_beside};
use crate::relay::channels::{ChannelEvent, ChannelsClient};
use crate::relay::client::{Inner, fetch_log_with};
use crate::relay::device_log::DeviceKind;
use crate::relay::encoding::b64;
use crate::relay::error::RelayError;
use crate::relay::mailbox::{ItemDelivery, MAX_EXPIRY_MS, SenderDevice};
use crate::relay::pins::PinCheck;
use crate::relay::teams::TeamList;

/// The `document-received` notice: a local id only (no item, share or
/// sender id), so it can go to the webview as is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentReceived {
    /// The received document's local id.
    pub id: String,
    pub version: u32,
    /// The first version of this document on this device.
    pub new: bool,
}

/// Items fetched whose sender could not be checked yet (no answer from the
/// relay), kept in memory so the next listing need not fetch them again:
/// fetches are capped at three per item (§21.6).
const MAX_HELD: usize = 16;

/// The mailbox side of one client.
pub struct MailboxState {
    wake: Notify,
    requested: Mutex<u64>,
    covered: watch::Sender<u64>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    received: broadcast::Sender<DocumentReceived>,
    held: Mutex<HashMap<Uuid, Vec<u8>>>,
    swept: Mutex<bool>,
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
            swept: Mutex::new(false),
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
}

async fn run_worker(inner: Arc<Inner>, channels: std::sync::Weak<ChannelsClient>) {
    loop {
        inner.mailbox.wake.notified().await;
        let want = *MailboxState::lock(&inner.mailbox.requested);
        let Some(ch) = channels.upgrade() else { return };
        drain(&inner, &ch).await;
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
    desktop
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

/// List pending items and handle each, oldest first.
async fn drain(inner: &Inner, ch: &ChannelsClient) {
    if !receives(inner).await {
        return;
    }
    {
        let Some(db) = open_db(inner) else { return };
        sweep_once(inner, &db);
    }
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
            return;
        }
    };
    let mut ctx = Drain {
        inner,
        ch,
        teams: None,
        stopped: HashSet::new(),
    };
    for p in pending {
        if !ctx.handle(p.item_id).await {
            break;
        }
    }
}

/// One listing's state.
struct Drain<'a> {
    inner: &'a Inner,
    ch: &'a ChannelsClient,
    /// `team_list`, read at most once per listing, when needed.
    teams: Option<Option<TeamList>>,
    /// Sender accounts whose log could not be fetched in this listing.
    stopped: HashSet<Uuid>,
}

/// Why the sender check did not produce a sender device.
enum SenderCheck {
    Found(SenderDevice, Option<String>),
    /// Drop the item unopened (D82, §21.9 step 2).
    Drop,
    /// No answer from the relay: try again at a later listing.
    Later,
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

    /// Handle one pending item. `false` stops this listing (the relay or
    /// the database stopped answering).
    async fn handle(&mut self, item_id: Uuid) -> bool {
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
        let bytes = match self.inner.mailbox.take_held(&item_id) {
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
                    Ok(Fetched::Item(b)) => b,
                    Ok(Fetched::NotFound) => return true,
                    // The fetch cap is spent: the item can never be read.
                    Ok(Fetched::Exhausted) => {
                        self.drop_item(&item_id, now.saturating_add(MAX_EXPIRY_MS), 1)
                            .await;
                        return true;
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
        let (sender, sender_name) = match self.sender(sender_account, &sender_device).await {
            SenderCheck::Found(s, name) => (s, name),
            SenderCheck::Drop => {
                self.drop_item(&item_id, first_seen.saturating_add(MAX_EXPIRY_MS), 2)
                    .await;
                return true;
            }
            SenderCheck::Later => {
                self.inner.mailbox.hold(item_id, bytes);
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
                self.inner.mailbox.hold(item_id, bytes);
                return false;
            }
        };
        match inserted {
            Ok(Inserted::Stored { id, version, new }) => {
                self.ack(&item_id).await;
                let _ = self
                    .inner
                    .mailbox
                    .received
                    .send(DocumentReceived { id, version, new });
            }
            Ok(Inserted::Duplicate { .. }) => self.ack(&item_id).await,
            Ok(Inserted::Conflict { .. }) => {
                tracing::info!(target: "claudette::relay", "mailbox: a version arrived again with other content; marked as conflicting");
                self.ack(&item_id).await;
            }
            // This device's document rules refused it (§21.9 step 8, D82).
            Err(DocumentError::Invalid { field, .. }) => {
                tracing::info!(target: "claudette::relay", field, "mailbox: a received document breaks this device's document rules");
                self.drop_item(&item_id, opened.retain_until(), 8).await;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: could not store a received document");
                self.inner.mailbox.hold(item_id, bytes);
                return false;
            }
        }
        true
    }

    /// `team_list`, once per listing, when the relay offers teams.
    async fn teams(&mut self) -> Result<Option<&TeamList>, RelayError> {
        if self.teams.is_none() {
            let on = self
                .inner
                .ensure_discovery()
                .await
                .is_ok_and(|d| d.features.teams);
            let list = if on {
                let r = self
                    .ch
                    .push(
                        &self.inner.device_topic(),
                        "team_list",
                        serde_json::json!({}),
                    )
                    .await?;
                Some(TeamList::parse(&r)?)
            } else {
                None
            };
            self.teams = Some(list);
        }
        Ok(self.teams.as_ref().and_then(Option::as_ref))
    }

    /// §21.9 step 2.
    async fn sender(&mut self, account: Uuid, device: &[u8; 32]) -> SenderCheck {
        if self.stopped.contains(&account) {
            return SenderCheck::Later;
        }
        let inner = self.inner;
        let own = *inner.own_account.read().expect("own account lock");
        let Ok(Some(pin)) = inner.pins.load(account) else {
            // Not pinned (or unreadable): never opened (D82).
            return SenderCheck::Drop;
        };
        let name = inner.db_display_name(account);
        if own != Some(account) {
            match inner.pins.trust(account) {
                Ok(t) if t.refused_reason.is_some() => return SenderCheck::Drop,
                Ok(_) => {}
                Err(_) => return SenderCheck::Later,
            }
            let quarantined = match inner.pins.quarantined() {
                Ok(q) => q,
                Err(_) => return SenderCheck::Later,
            };
            if !quarantined.is_empty() {
                match self.teams().await {
                    Ok(Some(list)) => {
                        let mut teams = list
                            .teams
                            .iter()
                            .filter(|t| t.members.iter().any(|m| m.account_id == account))
                            .peekable();
                        if teams.peek().is_some() && teams.all(|t| quarantined.contains(&t.team_id))
                        {
                            return SenderCheck::Drop;
                        }
                    }
                    Ok(None) => {}
                    Err(e) if e.is_transport() => {
                        self.stopped.insert(account);
                        return SenderCheck::Later;
                    }
                    Err(_) => {}
                }
            }
        }
        let fetched = fetch_log_with(inner, self.ch, account, pin.head().0).await;
        let log_pin = match fetched {
            Err(e) if e.is_transport() => {
                self.stopped.insert(account);
                return SenderCheck::Later;
            }
            // Refused (`unauthorized`, or any other answer that is not a
            // log): the stored pin stands in (§21.9 step 2).
            Err(_) => pin,
            Ok(entries) => match inner.pins.check(account, &entries) {
                Ok(PinCheck::Pinned(p)) => p,
                Ok(PinCheck::Unpinned(_)) => return SenderCheck::Drop,
                Err(RelayError::Db(_)) => return SenderCheck::Later,
                // A log that fails validation or rolls the pin back.
                Err(_) => pin,
            },
        };
        match SenderDevice::from_log(log_pin.log(), device) {
            Some(s) => SenderCheck::Found(s, name),
            // Not active (revoked, or never added): dropped unopened.
            None => SenderCheck::Drop,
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
