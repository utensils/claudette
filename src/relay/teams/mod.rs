//! Teams and teammates on the client (`relay/PROTOCOL.md` §6.6, §6.7, §12,
//! and the additions of #1166; issue #1125).
//!
//! What the relay says about a team is a hint: its name, members, owner,
//! heads and shared devices. What the client trusts comes from device
//! logs. Every teammate's log is fetched and checked against its pin, and
//! a teammate's device is shown only if it is active in that verified log.
//! So the relay cannot slip in a device, swap a key, or roll a log back
//! without the teammate turning into a refusal ([`ContactStatus`]):
//!
//! - unpinned account: pinned on first use from its verified log (§6.7,
//!   D66), with its fingerprint shown for optional comparison. A link
//!   inviter is pinned only if the link's fingerprint matches (§12.3).
//!   Pinning grants nothing; host grants do (#1126);
//! - pinned account whose served log fails the pin:
//!   [`ContactStatus::IdentityChanged`] (a new root) or
//!   [`ContactStatus::Refused`] (substituted key, rollback, fork). The pin
//!   is never changed by this; a pin also outlives the membership, so an
//!   account that leaves and comes back with another key is refused, not
//!   pinned again as if new.
//!
//! [`TeamsState`] holds the last `team_list`, per-team presence and the
//! teammates' standing, and publishes a [`TeamsSnapshot`]. A background
//! worker re-reads `team_list` and re-checks teammates whenever the
//! control socket becomes ready, a `team_*` push arrives, a team topic is
//! closed, or the client lags; requests are coalesced, so the event pump
//! never waits on it.
//!
//! Team topics: the worker joins `team:<id>` for every listed team and
//! leaves the ones no longer listed. A topic the relay closes (`phx_close`:
//! the membership ended) is not rejoined until `team_list` drops the team
//! and lists it again.

mod invite;
mod ops;
mod wire;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

pub use invite::{CreatedInvite, INVITE_TTL_MS, InviteLink};
pub use ops::JoinedTeam;
pub use wire::{
    Inviter, LeaveReason, PendingInvite, SharedDevice, Team, TeamEvent, TeamList, TeamMember,
    team_of_topic, team_topic,
};

use super::channels::{ChannelEvent, ChannelsClient};
use super::client::{Inner, fetch_log_with};
use super::device_log::VerifiedLog;
use super::device_log::{DeviceKind, Pin, TrustError, WireHead, check_fingerprint};
use super::encoding::{b64, b64_decode_fixed, now_ms, serialize_uuid};
use super::error::{ErrorCode, RelayError};
use super::pins::PinCheck;
use super::signaling::{OnlineDevice, PresenceTracker};
use crate::remote_access::Role;

/// A role this device proposed when it invited someone. The relay never
/// sees it (B12): the signed record has no role field. It stays in memory
/// on the inviting device until the invite expires, and is shown with the
/// member who joins so the host can confirm a grant (#1126).
#[derive(Debug, Clone)]
struct Proposal {
    team_id: Uuid,
    target: Option<Uuid>,
    role: Role,
    expires_at: u64,
}

/// What the client concluded about another account in a team.
#[derive(Debug, Clone)]
enum Contact {
    Pinned(Pin),
    IdentityChanged {
        pinned_fingerprint: String,
        new_fingerprint: String,
    },
    Refused(RelayError),
    Unavailable(String),
}

/// A teammate's standing, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ContactStatus {
    /// Pinned (on first use, or through a link's fingerprint), and the
    /// relay's log extends the pin. `fingerprint` is there to compare.
    Pinned,
    /// Pinned, but the relay now serves another root (§6.7). Refused
    /// until the user re-verifies out of band.
    IdentityChanged {
        pinned_fingerprint: String,
        new_fingerprint: String,
    },
    /// Pinned, and the relay served a log the pin refuses: a substituted
    /// key, a rollback or a fork (`code` is the §16 code).
    Refused { code: String, message: String },
    /// The log could not be read or is empty on the relay. Nothing is
    /// concluded and the pin is kept.
    Unavailable { message: String },
}

/// A teammate (another account in at least one of the teams).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactView {
    #[serde(serialize_with = "serialize_uuid")]
    pub account_id: Uuid,
    /// The relay's display name (unauthenticated).
    pub display_name: String,
    /// The pinned account fingerprint, for optional comparison. For an
    /// identity change, the pinned one (the new one is in the status).
    pub fingerprint: Option<String>,
    pub status: ContactStatus,
    /// A role this device proposed when it invited this account (#1126).
    pub proposed_role: Option<Role>,
}

/// A member of a team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MemberView {
    #[serde(serialize_with = "serialize_uuid")]
    pub account_id: Uuid,
    pub display_name: String,
    pub is_self: bool,
    pub is_owner: bool,
}

/// A device shown to a team, verified against its account's pinned log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TeamDevice {
    #[serde(serialize_with = "serialize_uuid")]
    pub account_id: Uuid,
    pub device_id: String,
    /// From the verified log, never from the relay.
    pub name: String,
    pub kind: DeviceKind,
    pub fingerprint: String,
    pub own_account: bool,
    pub is_self: bool,
    /// Team presence (§12.2); `None` while offline or not joined.
    pub online: Option<OnlineDevice>,
}

/// Whether this device receives a team's presence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TeamPresence {
    Joining,
    Joined,
    /// The relay refused the join (`unauthorized_topic`,
    /// `feature_disabled`, ...). Retried after a reconnect.
    Refused {
        code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TeamView {
    #[serde(serialize_with = "serialize_uuid")]
    pub team_id: Uuid,
    pub name: String,
    pub owner_account_id: Option<String>,
    /// This account owns the team: it may rename it and remove members.
    pub is_owner: bool,
    pub members: Vec<MemberView>,
    /// Shared devices of verified members (and of the own account).
    pub devices: Vec<TeamDevice>,
    pub presence: TeamPresence,
}

/// Everything about teams the UI shows. Holds no secret.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TeamsSnapshot {
    /// The relay offers teams and `team_list` was read.
    pub available: bool,
    pub teams: Vec<TeamView>,
    /// Targeted invites waiting for this account.
    pub invites: Vec<PendingInvite>,
    /// Every other account in the teams, with its standing.
    pub contacts: Vec<ContactView>,
    /// Why the last `team_list` failed, if it did.
    pub error: Option<String>,
}

#[derive(Default)]
struct St {
    own: Option<Uuid>,
    own_device: Option<[u8; 32]>,
    own_pin: Option<Pin>,
    available: bool,
    error: Option<String>,
    list: TeamList,
    contacts: HashMap<Uuid, Contact>,
    presence: HashMap<Uuid, PresenceTracker>,
    /// Team topics registered with the Channels client.
    joined: HashSet<Uuid>,
    /// Team topics whose join reply is in.
    live: HashSet<Uuid>,
    /// Closed by the relay (`phx_close`): not rejoined while still listed.
    closed: HashSet<Uuid>,
    join_refused: HashMap<Uuid, String>,
    proposals: HashMap<Uuid, Proposal>,
    proposed: HashMap<Uuid, Role>,
    /// Bumped by every push or topic close applied to the cached list. A
    /// sync that started before one is stale and is not committed (the
    /// push already asked for another sync).
    epoch: u64,
    /// Redeems in flight. While one runs, no teammate is pinned on first
    /// use: the team it joins lists the inviter before the invite's checks
    /// (the link fingerprint above all) have run.
    redeeming: usize,
    /// Account fingerprints that links named for their inviters. An
    /// unpinned account listed here is pinned only if its log matches,
    /// even when it is met through a team rather than the redeem.
    link_fingerprints: HashMap<Uuid, String>,
    /// Inviters whose invite failed its checks. Never pinned on first use
    /// in this process, even if leaving the team failed.
    refused_inviters: HashMap<Uuid, RelayError>,
}

/// Holds off first-use pinning while a redeem runs ([`St::redeeming`]).
pub(super) struct RedeemGuard(Arc<TeamsState>);

impl Drop for RedeemGuard {
    fn drop(&mut self) {
        let mut st = self.0.lock();
        st.redeeming = st.redeeming.saturating_sub(1);
        drop(st);
        self.0.request_sync();
    }
}

/// Teams state of one [`super::RelayClient`].
pub struct TeamsState {
    st: Mutex<St>,
    snapshot: watch::Sender<TeamsSnapshot>,
    wake: Notify,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Default for TeamsState {
    fn default() -> Self {
        Self::new()
    }
}

impl TeamsState {
    pub fn new() -> Self {
        Self {
            st: Mutex::new(St::default()),
            snapshot: watch::channel(TeamsSnapshot::default()).0,
            wake: Notify::new(),
            worker: Mutex::new(None),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn subscribe(&self) -> watch::Receiver<TeamsSnapshot> {
        self.snapshot.subscribe()
    }

    pub fn snapshot(&self) -> TeamsSnapshot {
        self.snapshot.borrow().clone()
    }

    /// Ask the worker to re-read `team_list` and re-check teammates.
    pub fn request_sync(&self) {
        self.wake.notify_one();
    }

    fn publish(&self, st: &St) {
        self.snapshot.send_replace(build_snapshot(st));
    }

    pub(super) fn start_worker(&self, inner: Arc<Inner>, channels: &Arc<ChannelsClient>) {
        let rx = channels.subscribe();
        let task = tokio::spawn(run_worker(inner, Arc::downgrade(channels), rx));
        if let Some(old) = self
            .worker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .replace(task)
        {
            old.abort();
        }
    }

    pub(super) fn stop_worker(&self) {
        if let Some(t) = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            t.abort();
        }
        let mut st = self.lock();
        st.joined.clear();
        st.live.clear();
        st.presence.clear();
        self.publish(&st);
    }

    /// Remember the role proposed with an invite this device created.
    fn propose(&self, invite_id: Uuid, p: Proposal) {
        self.lock().proposals.insert(invite_id, p);
    }

    /// Feed one Channels event. Returns true when it was a team topic's
    /// (consumed here); `team_*` pushes on the device topic are applied
    /// and still returned to the caller for broadcasting.
    pub(super) fn observe(&self, ev: &ChannelEvent, device_topic: &str, own: Uuid) -> bool {
        match ev {
            ChannelEvent::Connected | ChannelEvent::Disconnected => {
                let mut st = self.lock();
                st.presence.clear();
                st.live.clear();
                st.join_refused.clear();
                self.publish(&st);
                false
            }
            ChannelEvent::Joined { topic, .. } => match team_of_topic(topic) {
                Some(team) => {
                    let mut st = self.lock();
                    st.join_refused.remove(&team);
                    st.live.insert(team);
                    self.publish(&st);
                    true
                }
                None => false,
            },
            ChannelEvent::JoinFailed { topic, error } => match team_of_topic(topic) {
                Some(team) => {
                    let mut st = self.lock();
                    st.joined.remove(&team);
                    st.live.remove(&team);
                    st.presence.remove(&team);
                    st.join_refused
                        .insert(team, error.code.as_str().to_string());
                    self.publish(&st);
                    // No sync request: a refused join must not loop.
                    true
                }
                None => false,
            },
            ChannelEvent::TopicClosed { topic } => match team_of_topic(topic) {
                Some(team) => {
                    let mut st = self.lock();
                    st.joined.remove(&team);
                    st.live.remove(&team);
                    st.presence.remove(&team);
                    st.closed.insert(team);
                    st.epoch += 1;
                    self.publish(&st);
                    drop(st);
                    self.request_sync();
                    true
                }
                None => false,
            },
            ChannelEvent::Message {
                topic,
                event,
                payload,
            } => {
                if let Some(team) = team_of_topic(topic) {
                    self.on_presence(team, event, payload);
                    return true;
                }
                if topic == device_topic {
                    if event.starts_with("team_") {
                        match TeamEvent::parse(event, payload) {
                            Ok(Some(e)) => self.apply_event(&e, own),
                            Ok(None) => {}
                            Err(e) => {
                                tracing::warn!(target: "claudette::relay", %event, error = %e, "ignoring a malformed team push");
                            }
                        }
                        self.request_sync();
                    } else if event == "device_log_updated" {
                        let account = payload.get("account_id").and_then(Value::as_str);
                        let teammate = account
                            .and_then(|a| Uuid::try_parse(a).ok())
                            .is_some_and(|a| a != own && self.lock().contacts.contains_key(&a));
                        if teammate {
                            self.request_sync();
                        }
                    }
                }
                false
            }
        }
    }

    fn on_presence(&self, team: Uuid, event: &str, payload: &Value) {
        let mut st = self.lock();
        // A late frame for a team that is gone or closed is dropped.
        if !st.joined.contains(&team) || !st.list.teams.iter().any(|t| t.team_id == team) {
            return;
        }
        let tracker = st.presence.entry(team).or_default();
        match event {
            "presence_state" => tracker.apply_state(payload),
            "presence_diff" => tracker.apply_diff(payload),
            _ => return,
        }
        // A device online that the last list does not show: it was just
        // shared, so re-read the list.
        let known: HashSet<String> = st
            .list
            .teams
            .iter()
            .filter(|t| t.team_id == team)
            .flat_map(|t| t.shared_devices.iter().map(|d| b64(&d.device_id)))
            .collect();
        let unknown = st
            .presence
            .get(&team)
            .is_some_and(|t| t.online().iter().any(|o| !known.contains(&o.device_id)));
        self.publish(&st);
        drop(st);
        if unknown {
            self.request_sync();
        }
    }

    /// Apply a push to the cached list at once (the worker re-reads it).
    fn apply_event(&self, e: &TeamEvent, own: Uuid) {
        let mut st = self.lock();
        st.epoch += 1;
        match e {
            TeamEvent::Invited(inv) => {
                if !st.list.invites.iter().any(|i| i.invite_id == inv.invite_id) {
                    st.list.invites.push(inv.clone());
                }
            }
            TeamEvent::MemberJoined {
                team_id,
                account_id,
                display_name,
                head,
            } => {
                if *account_id != own {
                    let now = now_ms();
                    if let Some(role) = proposed_role(&mut st.proposals, *team_id, *account_id, now)
                    {
                        st.proposed.insert(*account_id, role);
                    }
                }
                if let Some(t) = st.list.teams.iter_mut().find(|t| t.team_id == *team_id)
                    && !t.members.iter().any(|m| m.account_id == *account_id)
                {
                    t.members.push(TeamMember {
                        account_id: *account_id,
                        display_name: display_name.clone(),
                        head: head.clone(),
                    });
                }
            }
            TeamEvent::MemberLeft {
                team_id,
                account_id,
                owner_account_id,
                ..
            } => {
                if *account_id == own {
                    // Removed or left: the team and its presence go now,
                    // not when the relay's `phx_close` arrives. The topic
                    // stays registered so the worker leaves it.
                    st.list.teams.retain(|t| t.team_id != *team_id);
                    st.presence.remove(team_id);
                    st.live.remove(team_id);
                } else if let Some(t) = st.list.teams.iter_mut().find(|t| t.team_id == *team_id) {
                    t.members.retain(|m| m.account_id != *account_id);
                    t.shared_devices.retain(|d| d.account_id != *account_id);
                    t.owner_account_id = *owner_account_id;
                }
            }
            TeamEvent::Renamed { team_id, name } => {
                if let Some(t) = st.list.teams.iter_mut().find(|t| t.team_id == *team_id) {
                    t.name = name.clone();
                }
            }
        }
        self.publish(&st);
    }

    pub(super) fn begin_redeem(self: &Arc<Self>) -> RedeemGuard {
        self.lock().redeeming += 1;
        RedeemGuard(Arc::clone(self))
    }

    pub(super) fn expect_fingerprint(&self, account_id: Uuid, fingerprint: &str) {
        self.lock()
            .link_fingerprints
            .insert(account_id, fingerprint.to_string());
    }

    fn refuse_inviter(&self, account_id: Uuid, error: RelayError) {
        let mut st = self.lock();
        st.refused_inviters.insert(account_id, error.clone());
        st.contacts.insert(account_id, Contact::Refused(error));
        st.epoch += 1;
        self.publish(&st);
    }

    fn redeeming(&self) -> bool {
        self.lock().redeeming > 0
    }

    /// Whether `log` may be pinned on first use for `account_id`: not a
    /// refused inviter, and the fingerprint a link named, if any.
    fn may_pin_first(&self, account_id: Uuid, log: &VerifiedLog) -> Result<(), RelayError> {
        let st = self.lock();
        if let Some(e) = st.refused_inviters.get(&account_id) {
            return Err(e.clone());
        }
        if let Some(fp) = st.link_fingerprints.get(&account_id) {
            check_fingerprint(fp, &log.account_fingerprint())?;
        }
        Ok(())
    }

    fn set_contact(&self, account_id: Uuid, contact: Contact) {
        let mut st = self.lock();
        st.epoch += 1;
        st.contacts.insert(account_id, contact);
        self.publish(&st);
        drop(st);
        self.request_sync();
    }
}

/// The role for a member who joined `team_id`: a targeted proposal for
/// them (used up), otherwise the lowest of this device's open link
/// proposals for the team, since the joiner's link cannot be told apart.
fn proposed_role(
    proposals: &mut HashMap<Uuid, Proposal>,
    team_id: Uuid,
    account_id: Uuid,
    now: u64,
) -> Option<Role> {
    proposals.retain(|_, p| p.expires_at > now);
    if let Some(id) = proposals
        .iter()
        .find(|(_, p)| p.team_id == team_id && p.target == Some(account_id))
        .map(|(id, _)| *id)
    {
        return proposals.remove(&id).map(|p| p.role);
    }
    proposals
        .values()
        .filter(|p| p.team_id == team_id && p.target.is_none())
        .map(|p| p.role)
        .min()
}

fn contact_view(account_id: Uuid, name: &str, c: &Contact, proposed: Option<Role>) -> ContactView {
    let (fingerprint, status) = match c {
        Contact::Pinned(pin) => (Some(pin.log().account_fingerprint()), ContactStatus::Pinned),
        Contact::IdentityChanged {
            pinned_fingerprint,
            new_fingerprint,
        } => (
            Some(pinned_fingerprint.clone()),
            ContactStatus::IdentityChanged {
                pinned_fingerprint: pinned_fingerprint.clone(),
                new_fingerprint: new_fingerprint.clone(),
            },
        ),
        Contact::Refused(e) => (
            None,
            ContactStatus::Refused {
                code: refusal_code(e).to_string(),
                message: e.to_string(),
            },
        ),
        Contact::Unavailable(m) => (None, ContactStatus::Unavailable { message: m.clone() }),
    };
    ContactView {
        account_id,
        display_name: name.to_string(),
        fingerprint,
        status,
        proposed_role: proposed,
    }
}

fn refusal_code(e: &RelayError) -> &str {
    match e {
        RelayError::Remote(r) => r.code.as_str(),
        e => e.code().unwrap_or("protocol_error"),
    }
}

fn build_snapshot(st: &St) -> TeamsSnapshot {
    let own = st.own;
    let mut names: BTreeMap<Uuid, String> = BTreeMap::new();
    for t in &st.list.teams {
        for m in &t.members {
            names
                .entry(m.account_id)
                .or_insert_with(|| m.display_name.clone());
        }
    }
    let pin_of = |account: Uuid| -> Option<&Pin> {
        if Some(account) == own {
            return st.own_pin.as_ref();
        }
        match st.contacts.get(&account) {
            Some(Contact::Pinned(p)) => Some(p),
            _ => None,
        }
    };
    let teams = st
        .list
        .teams
        .iter()
        .map(|t| {
            let online = st.presence.get(&t.team_id).map(|p| p.online());
            let devices = t
                .shared_devices
                .iter()
                .filter(|d| t.members.iter().any(|m| m.account_id == d.account_id))
                .filter_map(|d| {
                    let pin = pin_of(d.account_id)?;
                    let active = pin.log().state().active_device(&d.device_id)?;
                    let id = b64(&d.device_id);
                    Some(TeamDevice {
                        account_id: d.account_id,
                        online: online
                            .as_ref()
                            .and_then(|o| o.iter().find(|x| x.device_id == id).cloned()),
                        is_self: st.own_device == Some(d.device_id),
                        own_account: Some(d.account_id) == own,
                        name: active.name.clone(),
                        kind: active.kind,
                        fingerprint: active.fingerprint(),
                        device_id: id,
                    })
                })
                .collect();
            let presence = if let Some(code) = st.join_refused.get(&t.team_id) {
                TeamPresence::Refused { code: code.clone() }
            } else if st.live.contains(&t.team_id) {
                TeamPresence::Joined
            } else {
                TeamPresence::Joining
            };
            TeamView {
                team_id: t.team_id,
                name: t.name.clone(),
                owner_account_id: t.owner_account_id.map(|o| o.to_string()),
                is_owner: own.is_some() && t.owner_account_id == own,
                members: t
                    .members
                    .iter()
                    .map(|m| MemberView {
                        account_id: m.account_id,
                        display_name: m.display_name.clone(),
                        is_self: Some(m.account_id) == own,
                        is_owner: t.owner_account_id == Some(m.account_id),
                    })
                    .collect(),
                devices,
                presence,
            }
        })
        .collect();
    let contacts = names
        .iter()
        .filter(|(a, _)| Some(**a) != own)
        .filter_map(|(a, name)| {
            let c = st.contacts.get(a)?;
            Some(contact_view(*a, name, c, st.proposed.get(a).copied()))
        })
        .collect();
    TeamsSnapshot {
        available: st.available,
        teams,
        invites: st.list.invites.clone(),
        contacts,
        error: st.error.clone(),
    }
}

/// The worker: one sync per wake-up while the socket is ready. Ends when
/// the Channels client goes away or it is aborted.
async fn run_worker(
    inner: Arc<Inner>,
    channels: Weak<ChannelsClient>,
    mut socket: broadcast::Receiver<ChannelEvent>,
) {
    let mut ready = inner.ready.subscribe();
    loop {
        tokio::select! {
            changed = ready.changed() => {
                if changed.is_err() { return; }
                if !*ready.borrow_and_update() { continue; }
            }
            () = inner.teams.wake.notified() => {}
            ev = socket.recv() => {
                if matches!(ev, Err(broadcast::error::RecvError::Closed)) { return; }
                continue;
            }
        }
        if !*inner.ready.borrow() {
            continue;
        }
        let Some(ch) = channels.upgrade() else { return };
        // A sync overtaken by a push is redone at once, a few times at
        // most; after that the next wake-up does it.
        for _ in 0..MAX_STALE_SYNCS {
            if sync(&inner, &ch).await != Synced::Stale {
                break;
            }
        }
    }
}

/// Re-read `team_list`, re-check every teammate against its pin, and
/// reconcile the team topics.
/// How often the worker redoes a sync a push overtook.
const MAX_STALE_SYNCS: usize = 5;

#[derive(Debug, PartialEq, Eq)]
enum Synced {
    Done,
    /// A push or a contact change landed meanwhile: nothing committed.
    Stale,
}

async fn sync(inner: &Inner, ch: &ChannelsClient) -> Synced {
    let teams = &inner.teams;
    let Some(own) = *inner.own_account.read().expect("own account lock") else {
        return Synced::Done;
    };
    let offered = inner
        .discovery
        .read()
        .expect("discovery lock")
        .as_ref()
        .map(|d| d.features.teams);
    if offered == Some(false) {
        let mut st = teams.lock();
        st.available = false;
        st.error = None;
        teams.publish(&st);
        return Synced::Done;
    }
    let epoch = teams.lock().epoch;
    let reply = ch
        .push(&inner.device_topic(), "team_list", json!({}))
        .await
        .and_then(|r| TeamList::parse(&r));
    let list = match reply {
        Ok(l) => l,
        Err(e) => {
            let mut st = teams.lock();
            if e.remote_code() == Some(&ErrorCode::FeatureDisabled) {
                st.available = false;
                st.error = None;
            } else {
                tracing::warn!(target: "claudette::relay", error = %e, "team_list failed");
                st.error = Some(e.to_string());
            }
            teams.publish(&st);
            return Synced::Done;
        }
    };
    let own_pin = inner.pins.load(own).ok().flatten();

    // Every other account, once, with the relay's hints.
    let mut accounts: Vec<(Uuid, String, Option<WireHead>)> = Vec::new();
    for t in &list.teams {
        for m in &t.members {
            if m.account_id != own && !accounts.iter().any(|(a, ..)| *a == m.account_id) {
                accounts.push((m.account_id, m.display_name.clone(), m.head.clone()));
            }
        }
    }
    let previous = teams.lock().contacts.clone();
    let mut contacts = HashMap::new();
    for (account, name, head) in accounts {
        let c = check_contact(inner, ch, account, name, head, previous.get(&account)).await;
        contacts.insert(account, c);
    }

    let listed: HashSet<Uuid> = list.teams.iter().map(|t| t.team_id).collect();
    let (to_join, to_leave) = {
        let mut st = teams.lock();
        if st.epoch != epoch {
            return Synced::Stale;
        }
        st.own = Some(own);
        st.own_device = Some(inner.identity.public_identity().ed25519_public);
        st.own_pin = own_pin;
        st.available = true;
        st.error = None;
        st.list = list;
        st.contacts = contacts;
        // A team that dropped off the list may be rejoined if it returns.
        st.closed.retain(|t| listed.contains(t));
        let to_join: Vec<Uuid> = listed
            .iter()
            .filter(|t| {
                !st.joined.contains(t) && !st.closed.contains(t) && !st.join_refused.contains_key(t)
            })
            .copied()
            .collect();
        let to_leave: Vec<Uuid> = st
            .joined
            .iter()
            .filter(|t| !listed.contains(t))
            .copied()
            .collect();
        for t in &to_join {
            st.joined.insert(*t);
        }
        for t in &to_leave {
            st.joined.remove(t);
            st.live.remove(t);
            st.presence.remove(t);
        }
        st.presence.retain(|t, _| listed.contains(t));
        teams.publish(&st);
        (to_join, to_leave)
    };
    for t in to_leave {
        let _ = ch.leave(&team_topic(t));
    }
    for t in to_join {
        // A refusal comes back as `JoinFailed` through `observe`; a socket
        // that is down keeps the topic registered for the next connect.
        let _ = ch
            .join(&team_topic(t), json!({"app_version": inner.app_version}))
            .await;
    }
    Synced::Done
}

/// Pin an account met through a team for the first time, from its verified
/// log (§6.7, D66), unless [`TeamsState::may_pin_first`] objects.
/// `pin_first` keeps a pin stored meanwhile; one for another root is not
/// this log's, so it is refused here and the next check classifies it
/// against the pin.
pub(super) fn pin_teammate(
    inner: &Inner,
    account_id: Uuid,
    log: &VerifiedLog,
    display_name: Option<&str>,
) -> Result<Pin, RelayError> {
    inner.teams.may_pin_first(account_id, log)?;
    let pin = inner.pins.pin_first(log, false, display_name)?;
    if pin.root() != log.root() {
        return Err(RelayError::Mismatch(
            "another pin was stored for this account meanwhile",
        ));
    }
    Ok(pin)
}

/// Check one teammate's log against its pin. The relay's `head` only
/// decides whether a fetch is needed.
async fn check_contact(
    inner: &Inner,
    ch: &ChannelsClient,
    account: Uuid,
    name: String,
    head: Option<WireHead>,
    previous: Option<&Contact>,
) -> Contact {
    let pin = match inner.pins.load(account) {
        Ok(p) => p,
        Err(e) => return Contact::Unavailable(e.to_string()),
    };
    let Some(head) = head else {
        return Contact::Unavailable("the relay has no device log for this account".into());
    };
    if let (Some(pin), Some(Contact::Pinned(_))) = (&pin, previous)
        && let Ok(hash) = b64_decode_fixed::<32>("hash", &head.hash)
        && pin.check_reported_head(head.seq, &hash) == Ok(false)
    {
        return Contact::Pinned(pin.clone());
    }
    let since = pin.as_ref().map_or(0, |p| p.head().0);
    let checked = match fetch_log_with(inner, ch, account, since).await {
        Ok(entries) => inner.pins.check(account, &entries),
        Err(e) => Err(e),
    };
    match checked {
        Ok(PinCheck::Pinned(p)) => Contact::Pinned(p),
        // A redeem in flight decides about its inviter first.
        Ok(PinCheck::Unpinned(_)) if inner.teams.redeeming() => {
            Contact::Unavailable("waiting for a team invite to be checked".into())
        }
        Ok(PinCheck::Unpinned(log)) => match pin_teammate(inner, account, &log, Some(&name)) {
            Ok(pin) => Contact::Pinned(pin),
            Err(e @ RelayError::Db(_)) => Contact::Unavailable(e.to_string()),
            Err(e) => Contact::Refused(e),
        },
        Err(RelayError::Trust(TrustError::IdentityChanged {
            pinned_fingerprint,
            served_fingerprint,
            ..
        })) => Contact::IdentityChanged {
            pinned_fingerprint,
            new_fingerprint: served_fingerprint,
        },
        // A rewritten root fetched from the pinned head shows as a fork
        // or rollback (#1149): read the whole log to tell them apart.
        Err(e @ RelayError::Trust(TrustError::Fork { .. } | TrustError::Rollback { .. })) => {
            match fetch_log_with(inner, ch, account, 0)
                .await
                .and_then(|all| inner.pins.identity_change(account, &all))
            {
                Ok(Some(change)) => Contact::IdentityChanged {
                    pinned_fingerprint: change.pinned_fingerprint,
                    new_fingerprint: change.new_fingerprint,
                },
                _ => Contact::Refused(e),
            }
        }
        Err(
            e @ (RelayError::Network(_)
            | RelayError::Timeout
            | RelayError::NotConnected
            | RelayError::Closed
            | RelayError::Db(_)),
        ) => Contact::Unavailable(e.to_string()),
        Err(e) => {
            tracing::warn!(target: "claudette::relay", %account, error = %e, "refused a teammate's device log");
            Contact::Refused(e)
        }
    }
}
