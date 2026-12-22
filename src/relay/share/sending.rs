//! Sending a document version through the mailbox (§21.3, §21.6, §21.8),
//! withdrawing it, and listing what was sent.
//!
//! Recipients (D78, D85):
//! - this account's other desktops, never this device;
//! - desktops of another account whose pin was confirmed by a link or a
//!   comparison (`relay_contact_trust.verified_by`), never a `first_use`
//!   one, a refused one, or one known only through a quarantined team;
//! - never phones or servers.
//!
//! Every recipient key comes from that account's log fetched and checked
//! against its pin while sending, never from the stored pin alone. An
//! account whose log cannot be fetched or does not check out is left out
//! and named in the reply; nothing here pins an account.

use std::collections::HashSet;
use std::path::Path;

use uuid::Uuid;

use super::api::{PostOutcome, Unaddressable};
use super::records::{self, NewItem, SendRow, ShareTarget};
use super::{MailboxConfig, ShareError};
use crate::db::Database;
use crate::documents::store::DocumentStore;
use crate::relay::RelayClient;
use crate::relay::channels::ChannelsClient;
use crate::relay::client::fetch_log_with;
use crate::relay::device_log::DeviceKind;
use crate::relay::encoding::b64;
use crate::relay::error::RelayError;
use crate::relay::mailbox::{DocumentBody, Recipient, SealRequest, SealedItem, seal_item};
use crate::relay::pins::{PinCheck, VerifiedBy};
use crate::relay::teams::TeamList;

/// The client's default expiry: 7 days (D81).
pub const DEFAULT_EXPIRY_SECONDS: u64 = 7 * 24 * 60 * 60;

/// A device a share was sent to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RecipientView {
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub account_id: Uuid,
    pub device_id: String,
    /// The name in the device's add record.
    pub device_name: String,
    pub own_account: bool,
}

/// Someone a share did not reach, and why. `device_id` is set when one
/// device was left out, unset when the whole account was.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MissedRecipient {
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub account_id: Uuid,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    /// `not_pinned`, `not_verified` (pinned on first use: compare the
    /// fingerprint first), `refused`, `quarantined`, `log_unavailable`,
    /// `log_refused`, `no_desktops`, `not_reachable`, `mailbox_full`,
    /// `not_sent`, or `unconfirmed`: the relay gave no clear answer, so
    /// the item may have been sent; withdraw the send to be sure.
    pub reason: String,
}

/// What a share did. `send_id` and `share` are set whenever an item may be
/// stored on the relay (sent, or `unconfirmed`), so the send can be
/// withdrawn; when nothing can be, they are unset and `missed` says why
/// for each account or device.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Shared {
    /// The local handle `relay_doc_withdraw` takes.
    pub send_id: Option<String>,
    /// The local handle of the share thread.
    pub share: Option<String>,
    pub version: u32,
    pub sent_to: Vec<RecipientView>,
    pub missed: Vec<MissedRecipient>,
    /// The document had more than 32 tags and only the first 32 went.
    pub tags_truncated: bool,
    /// When the items expire on the relay (milliseconds since the epoch).
    pub expires_at: u64,
}

/// What a withdraw did. A copy a recipient already fetched cannot be
/// recalled: `pending_deliveries` counts only deliveries the relay still
/// held unacknowledged, some of which may have been fetched already.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Withdrawn {
    pub items_withdrawn: u64,
    pub pending_deliveries: u64,
}

/// One send in the list, with what the relay still holds.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SendView {
    #[serde(flatten)]
    pub row: SendRow,
    /// Recipient devices that have not acknowledged yet, from the relay's
    /// sent list; `None` when it could not be read.
    pub pending_devices: Option<u64>,
}

/// The sends of this device's account from this device.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SharesList {
    /// The relay offers the mailbox and the client runs.
    pub available: bool,
    /// The relay's sent list was read: `pending_devices` is set.
    pub synced: bool,
    pub sends: Vec<SendView>,
}

/// A recipient device with its keys from a freshly checked log.
#[derive(Debug, Clone)]
struct Resolved {
    account_id: Uuid,
    own: bool,
    device_id: [u8; 32],
    x25519_pub: [u8; 32],
    name: String,
}

impl Resolved {
    fn view(&self) -> RecipientView {
        RecipientView {
            account_id: self.account_id,
            device_id: b64(&self.device_id),
            device_name: self.name.clone(),
            own_account: self.own,
        }
    }

    fn missed(&self, reason: &str) -> MissedRecipient {
        MissedRecipient {
            account_id: self.account_id,
            device_id: Some(b64(&self.device_id)),
            device_name: Some(self.name.clone()),
            reason: reason.to_string(),
        }
    }
}

fn missed_account(account_id: Uuid, reason: &str) -> MissedRecipient {
    MissedRecipient {
        account_id,
        device_id: None,
        device_name: None,
        reason: reason.to_string(),
    }
}

/// Whether another account may receive a share, from what is stored about
/// it (D78): pinned, confirmed by a link or a comparison, not refused.
/// `Err` is the reason it may not.
fn trust_gate(client: &RelayClient, account: Uuid) -> Result<(), &'static str> {
    let inner = &client.inner;
    let trust = inner.pins.trust(account).map_err(|_| "log_unavailable")?;
    if trust.refused_reason.is_some() {
        return Err("refused");
    }
    if inner.pins.load(account).ok().flatten().is_none() {
        return Err("not_pinned");
    }
    match trust.verified_by.as_deref().and_then(VerifiedBy::parse) {
        Some(VerifiedBy::Link | VerifiedBy::Compared) => Ok(()),
        _ => Err("not_verified"),
    }
}

/// The relay's current team list, when it offers teams.
async fn team_list(client: &RelayClient) -> Result<Option<TeamList>, RelayError> {
    let teams_on = client
        .inner
        .ensure_discovery()
        .await
        .is_ok_and(|d| d.features.teams);
    if !teams_on {
        return Ok(None);
    }
    let r = client.push("team_list", serde_json::json!({})).await?;
    TeamList::parse(&r).map(Some)
}

/// Whether `account` is known only through quarantined teams: every team
/// the relay lists it in is quarantined (D71, D78).
fn only_in_quarantined(list: &TeamList, quarantined: &HashSet<Uuid>, account: Uuid) -> bool {
    let mut teams = list
        .teams
        .iter()
        .filter(|t| t.members.iter().any(|m| m.account_id == account))
        .peekable();
    teams.peek().is_some() && teams.all(|t| quarantined.contains(&t.team_id))
}

/// The accounts a target names, other than through trust: the own account
/// for own devices, the person, or the team's other members now.
fn candidates(
    own: Uuid,
    target: &ShareTarget,
    list: Option<&TeamList>,
    quarantined: &HashSet<Uuid>,
) -> Result<Vec<Uuid>, ShareError> {
    match target {
        ShareTarget::OwnDevices => Ok(vec![own]),
        ShareTarget::Person { account_id } if *account_id == own => Err(ShareError::InvalidTarget(
            "share with your own devices instead",
        )),
        ShareTarget::Person { account_id } => Ok(vec![*account_id]),
        ShareTarget::Team { team_id } => {
            let Some(list) = list else {
                return Err(ShareError::Relay(RelayError::FeatureDisabled("teams")));
            };
            if quarantined.contains(team_id) {
                return Err(ShareError::InvalidTarget(
                    "this team is quarantined after a failed invite",
                ));
            }
            let team = list.teams.iter().find(|t| t.team_id == *team_id).ok_or(
                ShareError::InvalidTarget("the relay does not list this team"),
            )?;
            Ok(team
                .members
                .iter()
                .map(|m| m.account_id)
                .filter(|a| *a != own)
                .collect())
        }
    }
}

/// Every eligible recipient device of `target` (D78), with keys from
/// logs fetched and checked now, and who was left out.
async fn resolve(
    client: &RelayClient,
    ch: &ChannelsClient,
    own: Uuid,
    target: &ShareTarget,
) -> Result<(Vec<Resolved>, Vec<MissedRecipient>), ShareError> {
    let inner = &client.inner;
    let me = inner.identity.public_identity().ed25519_public;
    let list = team_list(client).await.map_err(ShareError::Relay)?;
    let quarantined = inner.pins.quarantined().map_err(ShareError::Relay)?;
    let accounts = candidates(own, target, list.as_ref(), &quarantined)?;
    let mut out = Vec::new();
    let mut missed = Vec::new();
    let mut seen_devices = HashSet::new();
    for account in accounts {
        let is_own = account == own;
        if !is_own {
            if let Err(reason) = trust_gate(client, account) {
                missed.push(missed_account(account, reason));
                continue;
            }
            if let Some(list) = &list
                && only_in_quarantined(list, &quarantined, account)
            {
                missed.push(missed_account(account, "quarantined"));
                continue;
            }
        }
        // A fresh log, checked against the pin (§21.8). Never the stored
        // pin alone, and never a first pin here.
        let since = match inner.pins.load(account) {
            Ok(Some(pin)) => pin.head().0,
            Ok(None) => {
                missed.push(missed_account(account, "not_pinned"));
                continue;
            }
            Err(_) => {
                missed.push(missed_account(account, "log_unavailable"));
                continue;
            }
        };
        let checked = match fetch_log_with(inner, ch, account, since).await {
            Ok(entries) => inner.pins.check(account, &entries),
            Err(e) => Err(e),
        };
        let pin = match checked {
            Ok(PinCheck::Pinned(pin)) => pin,
            Ok(PinCheck::Unpinned(_)) => {
                missed.push(missed_account(account, "not_pinned"));
                continue;
            }
            Err(e) if e.is_transport() => {
                missed.push(missed_account(account, "log_unavailable"));
                continue;
            }
            Err(RelayError::Remote(_)) => {
                missed.push(missed_account(account, "log_unavailable"));
                continue;
            }
            Err(_) => {
                missed.push(missed_account(account, "log_refused"));
                continue;
            }
        };
        let mut any = false;
        for d in pin.log().state().active() {
            // Desktops only (D85), never this device.
            if d.kind != DeviceKind::Desktop || d.device_id == me {
                continue;
            }
            if !seen_devices.insert(d.device_id) {
                continue;
            }
            any = true;
            out.push(Resolved {
                account_id: account,
                own: is_own,
                device_id: d.device_id,
                x25519_pub: d.x25519_pub,
                name: d.name.clone(),
            });
        }
        if !any {
            missed.push(missed_account(account, "no_desktops"));
        }
    }
    Ok((out, missed))
}

/// A document version as it travels (D81): title, description, tags,
/// version and HTML. Nothing else: no repository, workspace, chat or
/// harness name, no local id.
pub(crate) fn document_body(
    db: &Database,
    documents_root: &Path,
    document_id: &str,
    version: Option<u32>,
    share_id: Uuid,
) -> Result<DocumentBody, ShareError> {
    let store = DocumentStore::new(db, documents_root.to_path_buf());
    let doc = store.get(document_id).map_err(ShareError::Document)?;
    let content = store
        .get_version(document_id, version)
        .map_err(ShareError::Document)?;
    Ok(DocumentBody {
        share_id,
        doc_version: content.version.number,
        title: doc.title,
        description: doc.description,
        tags: doc.tags,
        html: content.html,
    })
}

/// Everything one send needs.
pub(crate) struct SendSpec<'a> {
    pub db_path: &'a Path,
    pub documents_root: &'a Path,
    pub document_id: &'a str,
    pub version: Option<u32>,
    pub target: ShareTarget,
    pub expires_in_seconds: Option<u64>,
}

/// What one chunk did.
#[derive(Default)]
struct ChunkOutcome {
    sent: Vec<Resolved>,
    missed: Vec<MissedRecipient>,
    /// An item of this chunk may be stored without a confirmation: its row
    /// stays `posting`, so a withdraw still deletes it.
    unconfirmed: bool,
}

/// Seal and post one item to `recipients`; on `not_reachable` or
/// `mailbox_full`, drop the devices the relay named and seal once more
/// (§21.6 retry rule). Returns who it reached and who it missed.
#[allow(clippy::too_many_arguments)]
async fn post_chunk(
    client: &RelayClient,
    db_path: &Path,
    thread: &str,
    send_id: &str,
    body: &DocumentBody,
    created_at: u64,
    expires_at: u64,
    chunk: Vec<Resolved>,
    config: &MailboxConfig,
    tags_truncated: &mut bool,
) -> Result<ChunkOutcome, ShareError> {
    let inner = &client.inner;
    let own = client
        .own_account()
        .ok_or(ShareError::Relay(RelayError::NotEnrolled))?;
    let origin = client.origin().as_str().to_string();
    let mut current = chunk;
    let mut out = ChunkOutcome::default();
    for attempt in 0..2 {
        let recipients: Vec<Recipient> = current
            .iter()
            .map(|r| Recipient {
                device_id: r.device_id,
                x25519_pub: r.x25519_pub,
            })
            .collect();
        let sealed: SealedItem = seal_item(
            &inner.identity,
            &SealRequest {
                relay_origin: client.origin(),
                sender_account_id: own,
                created_at,
                expires_at,
                recipients: &recipients,
                body,
            },
        )
        .map_err(ShareError::Seal)?;
        *tags_truncated |= sealed.tags_truncated();
        if sealed.ciphertext().len() as u64 > config.item_max_bytes {
            return Err(ShareError::TooLarge);
        }
        let item_id = sealed.item_id();
        with_db(db_path, |db| {
            records::insert_item(
                db,
                &NewItem {
                    origin: &origin,
                    item_id,
                    thread,
                    send_id,
                    doc_version: body.doc_version,
                    recipients: recipients.len(),
                    created_at,
                    expires_at,
                },
            )
        })?;
        let set_state = |state: &str| {
            with_db(db_path, |db| {
                records::set_item_state(db, &origin, &item_id, state)
            })
        };
        match post_once_or_twice(client, sealed.upload_bytes()).await {
            Posted::Answer(PostOutcome::Stored(answer)) => {
                // The relay echoes what it stored, which is what was signed.
                let matches = answer.item_id == item_id
                    && answer.expires_at == expires_at
                    && answer.recipients == recipients.len() as u64;
                set_state("posted")?;
                if !matches {
                    tracing::warn!(target: "claudette::relay", "the relay's answer to a mailbox post does not match the item");
                }
                out.sent = current;
                return Ok(out);
            }
            Posted::Answer(PostOutcome::Unaddressable(Unaddressable { code, device_ids })) => {
                set_state("failed")?;
                // Only devices this item was addressed to count.
                let named: HashSet<[u8; 32]> = device_ids.into_iter().collect();
                let (gone, kept): (Vec<_>, Vec<_>) = current
                    .into_iter()
                    .partition(|r| named.contains(&r.device_id));
                out.missed.extend(gone.iter().map(|r| r.missed(&code)));
                if gone.is_empty() || attempt == 1 {
                    // Nothing to drop, or the one reseal was refused too:
                    // stop. Devices the relay did not name were simply not
                    // sent to.
                    out.missed.extend(kept.iter().map(|r| r.missed("not_sent")));
                    return Ok(out);
                }
                if kept.is_empty() {
                    return Ok(out);
                }
                current = kept;
            }
            // Refused outright: nothing of this item is stored.
            Posted::Refused(e) => {
                set_state("failed")?;
                if attempt == 0 {
                    return Err(ShareError::Relay(e));
                }
                out.missed
                    .extend(current.iter().map(|r| r.missed("not_sent")));
                return Ok(out);
            }
            // No clear answer: the item may be stored. The row stays
            // `posting` for a withdraw.
            Posted::Unconfirmed(e) => {
                tracing::warn!(target: "claudette::relay", error = %e, "mailbox: a post got no clear answer; the item may be stored");
                out.unconfirmed = true;
                out.missed
                    .extend(current.iter().map(|r| r.missed("unconfirmed")));
                return Ok(out);
            }
        }
    }
    Ok(out)
}

/// No usable answer: the post may or may not have been stored (the rule
/// pages use).
fn inconclusive(e: &RelayError) -> bool {
    match e {
        RelayError::Network(_) | RelayError::Protocol(_) => true,
        RelayError::Remote(r) => r.status.is_some_and(|s| s >= 500),
        _ => false,
    }
}

/// How a post went: see [`post_once_or_twice`].
enum Posted {
    Answer(PostOutcome),
    /// The first attempt was refused outright: nothing was stored.
    Refused(RelayError),
    /// No confirmation either way: the item may be stored.
    Unconfirmed(RelayError),
}

/// Post `upload`; on no usable answer (a network error, a malformed
/// answer, a `5xx`), send the identical bytes once more, which the relay
/// answers with the same `201` if it stored the first (§21.6 step 6).
/// Once the first attempt was inconclusive, any failure of the resend is
/// too: a `429` or a `clock_skew` says nothing about the first attempt.
async fn post_once_or_twice(client: &RelayClient, upload: Vec<u8>) -> Posted {
    let inner = &client.inner;
    let post = || {
        inner.with_token(|token| {
            let api = inner.api.clone();
            let upload = upload.clone();
            async move { api.mailbox_post(&token, upload).await }
        })
    };
    match post().await {
        Ok(answer) => Posted::Answer(answer),
        Err(e) if !inconclusive(&e) => Posted::Refused(e),
        Err(_) => match post().await {
            Ok(answer) => Posted::Answer(answer),
            Err(e) => Posted::Unconfirmed(e),
        },
    }
}

fn db_error(e: rusqlite::Error) -> ShareError {
    ShareError::Relay(RelayError::Db(e.to_string()))
}

/// Run `f` on a connection opened for it. `Database` is not `Sync`, so no
/// connection may live across an await: the command's future must be
/// `Send`.
fn with_db<T>(
    db_path: &Path,
    f: impl FnOnce(&Database) -> rusqlite::Result<T>,
) -> Result<T, ShareError> {
    let db = Database::open(db_path).map_err(db_error)?;
    f(&db).map_err(db_error)
}

/// Share one version of a local document with `spec.target` (§21.3).
pub(crate) async fn share(client: &RelayClient, spec: SendSpec<'_>) -> Result<Shared, ShareError> {
    // One share, withdraw or sweep at a time: a withdraw must not run
    // between a post and the row it updates (#1304).
    let _shares = client.inner.mailbox.share_lock.lock().await;
    let config = client.require_mailbox().await.map_err(ShareError::Relay)?;
    let own = client
        .own_account()
        .ok_or(ShareError::Relay(RelayError::NotEnrolled))?;
    let expires_in = spec.expires_in_seconds.unwrap_or(DEFAULT_EXPIRY_SECONDS);
    if expires_in == 0 || expires_in > config.max_expiry_seconds {
        return Err(ShareError::Expiry {
            max_seconds: config.max_expiry_seconds,
        });
    }
    let ch = client.channels().await.map_err(ShareError::Relay)?;
    let origin = client.origin().as_str().to_string();
    // The document first: a missing one fails before anything is fetched.
    let probe = {
        let db = Database::open(spec.db_path).map_err(db_error)?;
        document_body(
            &db,
            spec.documents_root,
            spec.document_id,
            spec.version,
            Uuid::nil(),
        )?
    };
    let created_at = (client.inner.clock)();
    let expires_at = created_at + expires_in * 1000;

    let (recipients, mut missed) = resolve(client, &ch, own, &spec.target).await?;
    if recipients.is_empty() {
        return Ok(Shared {
            send_id: None,
            share: None,
            version: probe.doc_version,
            sent_to: Vec::new(),
            missed,
            tags_truncated: false,
            expires_at,
        });
    }
    let (thread, body) = {
        let db = Database::open(spec.db_path).map_err(db_error)?;
        let thread = records::thread_for(&db, &origin, own, spec.document_id, &spec.target)
            .map_err(db_error)?;
        let body = document_body(
            &db,
            spec.documents_root,
            spec.document_id,
            spec.version,
            thread.share_id,
        )?;
        (thread, body)
    };
    let send_id = Uuid::new_v4().to_string();
    let mut sent = Vec::new();
    let mut unconfirmed = false;
    let mut tags_truncated = false;
    let per_item = config.max_recipients.max(1);
    let chunks: Vec<Vec<Resolved>> = recipients.chunks(per_item).map(<[_]>::to_vec).collect();
    for chunk in chunks {
        let ids = chunk.clone();
        let posted = post_chunk(
            client,
            spec.db_path,
            &thread.id,
            &send_id,
            &body,
            created_at,
            expires_at,
            chunk,
            &config,
            &mut tags_truncated,
        )
        .await;
        match posted {
            Ok(chunk) => {
                sent.extend(chunk.sent.iter().map(Resolved::view));
                missed.extend(chunk.missed);
                unconfirmed |= chunk.unconfirmed;
            }
            Err(e @ (ShareError::TooLarge | ShareError::Seal(_))) if !unconfirmed => {
                return Err(e);
            }
            Err(e) if sent.is_empty() && !unconfirmed => return Err(e),
            // Earlier items went, or may have: report this one's devices
            // as missed.
            Err(_) => missed.extend(ids.iter().map(|r| r.missed("not_sent"))),
        }
    }
    if sent.is_empty() && unconfirmed {
        // Nothing confirmed, but an item may be live: the send is listed
        // as `unconfirmed` for the user to withdraw.
        return Err(ShareError::Unconfirmed { send_id });
    }
    let reached = !sent.is_empty() || unconfirmed;
    Ok(Shared {
        send_id: reached.then_some(send_id),
        share: reached.then_some(thread.id),
        version: body.doc_version,
        sent_to: sent,
        missed,
        tags_truncated,
        expires_at,
    })
}

/// Withdraw every item of a send that the relay still holds (§21.6). A
/// copy already fetched is not recalled.
pub(crate) async fn withdraw(
    client: &RelayClient,
    db_path: &Path,
    send_id: &str,
) -> Result<Withdrawn, ShareError> {
    let _shares = client.inner.mailbox.share_lock.lock().await;
    client.require_mailbox().await.map_err(ShareError::Relay)?;
    let own = client
        .own_account()
        .ok_or(ShareError::Relay(RelayError::NotEnrolled))?;
    let origin = client.origin().as_str().to_string();
    if !with_db(db_path, |db| {
        records::send_exists(db, &origin, own, send_id)
    })? {
        return Err(ShareError::NotFound);
    }
    let mut out = Withdrawn {
        items_withdrawn: 0,
        pending_deliveries: 0,
    };
    let items = with_db(db_path, |db| {
        records::live_items_of_send(db, &origin, own, send_id)
    })?;
    for item in items {
        let inner = &client.inner;
        let answer = inner
            .with_token(|token| {
                let api = inner.api.clone();
                async move { api.mailbox_withdraw(&token, &item).await }
            })
            .await
            .map_err(ShareError::Relay)?;
        if let Some(pending) = answer {
            out.items_withdrawn += 1;
            out.pending_deliveries += pending;
        }
        with_db(db_path, |db| {
            records::set_item_state(db, &origin, &item, "withdrawn")
        })?;
    }
    Ok(out)
}

/// Most sent-list pages read for one listing (1000 items each).
const MAX_SENT_PAGES: usize = 20;

/// This device's sends with what the relay still holds of each. Sends
/// from the account's other devices are not listed (as for pages, D92).
pub(crate) async fn list(client: &RelayClient, db_path: &Path) -> Result<SharesList, ShareError> {
    let _shares = client.inner.mailbox.share_lock.lock().await;
    let Some(own) = client.own_account() else {
        return Ok(SharesList {
            available: false,
            synced: false,
            sends: Vec::new(),
        });
    };
    let available = client.require_mailbox().await.is_ok();
    let origin = client.origin().as_str().to_string();
    let rows = {
        let db = Database::open(db_path).map_err(db_error)?;
        records::list_sends(&db, &origin, own).map_err(db_error)?
    };
    let mut pending: Option<std::collections::HashMap<Uuid, usize>> = None;
    if available {
        let inner = &client.inner;
        let mut map = std::collections::HashMap::new();
        let mut cursor: Option<String> = None;
        let mut complete = false;
        for _ in 0..MAX_SENT_PAGES {
            let before = cursor.clone();
            let page = inner
                .with_token(|token| {
                    let api = inner.api.clone();
                    let before = before.clone();
                    async move { api.mailbox_sent(&token, before.as_deref()).await }
                })
                .await;
            let Ok(page) = page else { break };
            map.extend(page.items.iter().map(|i| (i.item_id, i.pending_devices)));
            match page.next {
                Some(n) => cursor = Some(n),
                None => {
                    complete = true;
                    break;
                }
            }
        }
        if complete {
            pending = Some(map);
        }
    }
    let synced = pending.is_some();
    // An unconfirmed item the relay lists was stored after all.
    let mut rows = rows;
    if let Some(map) = &pending {
        let mut promoted = false;
        for row in rows.iter().filter(|r| r.state == "unconfirmed") {
            for item in row.item_ids.iter().filter(|i| map.contains_key(*i)) {
                promoted |= with_db(db_path, |db| {
                    records::set_item_state(db, &origin, item, "posted")
                })?;
            }
        }
        if promoted {
            let db = Database::open(db_path).map_err(db_error)?;
            rows = records::list_sends(&db, &origin, own).map_err(db_error)?;
        }
    }
    let sends = rows
        .into_iter()
        .map(|row| {
            let pending_devices = pending.as_ref().map(|m| {
                row.item_ids
                    .iter()
                    .map(|i| m.get(i).copied().unwrap_or(0) as u64)
                    .sum()
            });
            SendView {
                row,
                pending_devices,
            }
        })
        .collect();
    Ok(SharesList {
        available,
        synced,
        sends,
    })
}
