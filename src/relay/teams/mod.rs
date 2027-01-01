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
//! and lists it again, the relay says this account left or was removed, or
//! the socket reconnects (the push that said so may have been lost with it).

mod invite;
mod known;
mod leaves;
mod ops;
mod unconfirmed;
mod wire;
mod withheld;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, watch};
use uuid::Uuid;

pub use invite::{CreatedInvite, INVITE_TTL_MS, InviteLink};
pub use ops::JoinedTeam;
pub use unconfirmed::UnconfirmedTeam;
pub use wire::{
    Inviter, LeaveReason, PendingInvite, SharedDevice, Team, TeamEvent, TeamList, TeamMember,
    team_of_topic, team_topic,
};

pub(in crate::relay) use self::withheld::{Withheld, WithheldTeams, teams_of};

use self::known::KnownTeams;
use self::leaves::Leaves;
use super::channels::{ChannelEvent, ChannelsClient};
use super::client::{Inner, fetch_log_with};
use super::device_log::VerifiedLog;
use super::device_log::{
    DeviceKind, Pin, TrustError, WireHead, check_fingerprint, format_fingerprint,
};
use super::encoding::{b64, b64_decode_fixed, now_ms, serialize_uuid};
use super::error::{ErrorCode, RelayError};
use super::pins::{PinCheck, VerifiedBy};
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
    /// key, a rollback or a fork (`code` is the §16 code). Or never pinned
    /// because a link binding contradicts the log: then the bound and the
    /// served fingerprints are both here, for the user to compare. Only
    /// typing the served fingerprint lifts it (D74, #1268).
    Refused {
        code: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        bound_fingerprint: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        served_fingerprint: Option<String>,
    },
    /// The log could not be read or is empty on the relay. Nothing is
    /// concluded and the pin is kept.
    Unavailable { message: String },
}

/// What the user's typed "forget this binding" did (D74).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgetBinding {
    /// The typed fingerprint is the served log's: any refusal is lifted,
    /// it is bound as confirmed, and the account is recorded as compared.
    Trusted,
    /// The typed fingerprint is the link's, not the served log's: the relay
    /// serves another key than the link named. Nothing changed.
    ServedDiffers,
    /// The typed fingerprint is neither. Nothing changed.
    NoMatch,
    /// Nothing was bound or refused for this account.
    NothingBound,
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
    /// For a pinned contact, how its pin was confirmed: an invite link's
    /// fingerprint, an out-of-band comparison, or trust on first use.
    pub verified_by: Option<VerifiedBy>,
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
    /// Teams the relay lists that this device does not recognise (D105).
    /// Nothing else here mentions them.
    pub unconfirmed: Vec<UnconfirmedTeam>,
    /// This device knows no team yet, as after it was added to the account:
    /// they may be confirmed together.
    pub first_teams: bool,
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
    /// Only teams this device knows ([`unconfirmed`]).
    list: TeamList,
    unconfirmed: Vec<UnconfirmedTeam>,
    /// Unknown teams that syncs saw while an invite was being checked or a
    /// team created, so shown nowhere yet.
    unsettled: HashSet<Uuid>,
    /// Teams being created ([`TeamsState::begin_create`]).
    creating: usize,
    lost_creates: Vec<unconfirmed::LostCreate>,
    contacts: HashMap<Uuid, Contact>,
    presence: HashMap<Uuid, PresenceTracker>,
    /// Team topics registered with the Channels client.
    joined: HashSet<Uuid>,
    /// Team topics whose join reply is in.
    live: HashSet<Uuid>,
    /// Closed by the relay (`phx_close`): not rejoined while still listed.
    closed: HashSet<Uuid>,
    /// Leaves the user asked for that are not settled yet.
    leaves: Leaves,
    /// The Channels client of the running worker, to leave team topics.
    channels: Weak<ChannelsClient>,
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
    /// Bumped by every redeem that begins. A sync pins on first use only if
    /// no redeem ran at any point since it started: one that ended
    /// meanwhile may have quarantined a team this sync already read.
    redeems_begun: u64,
    /// How each pinned teammate was confirmed, from `relay_contact_trust`.
    /// The link fingerprints and refusals that bind first-use pins are
    /// persisted there too (D71), not kept here.
    verified_by: HashMap<Uuid, VerifiedBy>,
    /// Bumped each time a sync is asked for; `covered` is the highest
    /// request a finished sync started after (tests wait on it).
    requested: u64,
    /// The teams listed before a link redeem whose outcome could not be
    /// read. The next sync quarantines every team not in it (D71).
    quarantine_baseline: Option<HashSet<Uuid>>,
    /// A copy of the known teams, which decides what a sync shows.
    known: KnownTeams,
    /// Set by a sync that could not check a teammate because the relay
    /// limits the rate of log reads: when to sync again.
    retry_in: Option<Duration>,
    /// When the mailbox last asked for a sync over a changed identity.
    identity_sync_at: Option<Instant>,
}

impl St {
    /// Whether no redeem has run since `token` was taken
    /// ([`TeamsState::first_use_token`]).
    fn no_redeem_since(&self, token: Option<u64>) -> bool {
        token.is_some_and(|t| self.redeeming == 0 && self.redeems_begun == t)
    }

    /// Whether a redeem that failed without reading the list left `team`
    /// to be quarantined by the next sync: hidden until then (#1374).
    fn awaits_quarantine(&self, team: &Uuid) -> bool {
        self.quarantine_baseline
            .as_ref()
            .is_some_and(|b| !b.contains(team))
    }

    /// Stop showing `team` and leave its topic now, which ends this
    /// device's presence there without waiting for the relay's close.
    fn hide_team(&mut self, team: Uuid) {
        self.list.teams.retain(|t| t.team_id != team);
        self.drop_unconfirmed(team);
        self.joined.remove(&team);
        self.live.remove(&team);
        self.presence.remove(&team);
        if let Some(ch) = self.channels.upgrade() {
            let _ = ch.leave(&team_topic(team));
        }
    }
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
    /// The highest sync request a finished sync covers ([`St::requested`]).
    covered: watch::Sender<u64>,
    wake: Notify,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Held while a team is created and while a redeem runs, from before it
    /// notes the teams this account is in: a redeem that fails quarantines
    /// the teams that appeared since, so nothing else may join this account
    /// to one meanwhile, another redeem included (#1473).
    joining: tokio::sync::Mutex<()>,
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
            covered: watch::channel(0).0,
            wake: Notify::new(),
            worker: Mutex::new(None),
            joining: tokio::sync::Mutex::new(()),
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
        self.lock().requested += 1;
        self.wake.notify_one();
    }

    /// Wait until a sync that started after every request made so far has
    /// finished (or given up). Used by tests instead of sleeping.
    #[cfg(test)]
    pub(crate) async fn synced(&self) {
        let want = self.lock().requested;
        let mut rx = self.covered.subscribe();
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            rx.wait_for(|c| *c >= want),
        )
        .await
        .expect("timed out waiting for a teams sync")
        .expect("teams state dropped");
    }

    /// Publish only when the snapshot changed, so a sync that found
    /// nothing new wakes no subscriber.
    fn publish(&self, st: &St) {
        let next = build_snapshot(st);
        self.snapshot.send_if_modified(|cur| {
            if *cur == next {
                return false;
            }
            *cur = next;
            true
        });
    }

    pub(super) fn start_worker(&self, inner: Arc<Inner>, channels: &Arc<ChannelsClient>) {
        self.restore_leaves(&inner.pins);
        self.lock().channels = Arc::downgrade(channels);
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
        // The device may be leaving the relay, which empties the table.
        st.known.invalidate();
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
                // A `team_member_left` lost with the connection is not sent
                // again, so a close must not outlive the socket it came on:
                // the relay refuses the join if the account is still out.
                st.closed.clear();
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
                    // Refused because the account is out of the team, which
                    // a sync saw first: kept, it would outlive an invite
                    // back (#1374).
                    if st.list.teams.iter().any(|t| t.team_id == team) {
                        st.join_refused
                            .insert(team, error.code.as_str().to_string());
                    }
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
                    // A close of a team no longer listed (the user just
                    // left it) is expected: were it kept, a rejoin before
                    // the next committed sync would never join the topic.
                    if st.list.teams.iter().any(|t| t.team_id == team) {
                        st.closed.insert(team);
                    }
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
                    st.drop_unconfirmed(*team_id);
                    st.presence.remove(team_id);
                    st.live.remove(team_id);
                    // The close of its topic, if it came first, belongs to
                    // the membership that ended: were it kept, an invite
                    // back before the next committed sync would never join
                    // the topic (#1374).
                    st.closed.remove(team_id);
                    // So does a refused join.
                    st.join_refused.remove(team_id);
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
        let mut st = self.lock();
        st.redeeming += 1;
        st.redeems_begun += 1;
        // What appeared while the one before this ran is not this one's.
        st.unsettled.clear();
        drop(st);
        RedeemGuard(Arc::clone(self))
    }

    /// Show `account_id` as refused at once (the refusal itself is
    /// persisted by the caller, through the pin store).
    fn show_refused(&self, account_id: Uuid, error: RelayError) {
        let mut st = self.lock();
        st.contacts.insert(account_id, Contact::Refused(error));
        st.epoch += 1;
        self.publish(&st);
    }

    /// Quarantine, at the next sync, every team not in `before`. Two
    /// pending baselines keep their intersection (the stricter).
    pub(super) fn quarantine_new_since(&self, before: HashSet<Uuid>) {
        let mut st = self.lock();
        st.quarantine_baseline = Some(match st.quarantine_baseline.take() {
            Some(b) => b.intersection(&before).copied().collect(),
            None => before,
        });
        // Hidden from now on, not from that sync: the relay chooses when
        // one succeeds.
        let hidden: Vec<Uuid> = st
            .list
            .teams
            .iter()
            .map(|t| t.team_id)
            .chain(st.unconfirmed.iter().map(|t| t.team_id))
            .filter(|t| st.awaits_quarantine(t))
            .collect();
        for t in hidden {
            st.hide_team(t);
        }
        self.publish(&st);
        drop(st);
        self.request_sync();
    }

    /// The teams of the cached list (the last `team_list` this client
    /// read, with pushes applied; quarantined teams are not in it), the
    /// unconfirmed ones included.
    fn cached_team_ids(&self) -> HashSet<Uuid> {
        let st = self.lock();
        let unconfirmed = st.unconfirmed.iter().map(|t| t.team_id);
        let known = st.list.teams.iter().map(|t| t.team_id);
        known.chain(unconfirmed).collect()
    }

    /// [`Self::cached_team_ids`], and those that appeared since the redeem
    /// under way began.
    fn seen_team_ids(&self) -> HashSet<Uuid> {
        let mut seen = self.cached_team_ids();
        seen.extend(&self.lock().unsettled);
        seen
    }

    /// The sync quarantined `team_id`, which removed it from the known
    /// teams. Not shown any more, even if this sync commits nothing.
    fn quarantined(&self, team_id: Uuid) {
        let mut st = self.lock();
        st.hide_team(team_id);
        st.known.forget(team_id);
        self.publish(&st);
    }

    /// A failed redeem quarantined `team_id`: it is known and shown no
    /// longer. The epoch is bumped, so a sync that read the quarantine
    /// table before commits nothing (#1374).
    pub(super) fn quarantined_by_redeem(&self, team_id: Uuid) {
        let mut st = self.lock();
        st.epoch += 1;
        st.hide_team(team_id);
        st.known.forget(team_id);
        self.publish(&st);
    }

    /// A redeem joined `team_id`: a pending baseline must not quarantine
    /// it, and what belongs to an earlier membership is over: a leave of
    /// it, and a refused join of its topic, which would keep this device
    /// out of the topic until the next reconnect (#1473).
    pub(super) fn joined_by_redeem(&self, pins: &super::pins::PinStore, team_id: Uuid) {
        self.void_leaves(pins, team_id);
        let mut st = self.lock();
        if let Some(b) = st.quarantine_baseline.as_mut() {
            b.insert(team_id);
        }
        st.join_refused.remove(&team_id);
        self.publish(&st);
    }

    pub(super) fn is_redeeming(&self) -> bool {
        self.lock().redeeming > 0
    }

    /// Whether a failed redeem still waits for a sync to quarantine what it
    /// joined.
    pub(super) fn is_quarantine_pending(&self) -> bool {
        self.lock().quarantine_baseline.is_some()
    }

    /// The team the pending targeted invite `invite_id` was shown for.
    pub(super) fn invited_to(&self, invite_id: Uuid) -> Option<Uuid> {
        let st = self.lock();
        let invite = st.list.invites.iter().find(|i| i.invite_id == invite_id)?;
        Some(invite.team_id)
    }

    /// A token for [`Self::may_pin_since`], taken before a sync reads
    /// anything: `None` while a redeem runs.
    fn first_use_token(&self) -> Option<u64> {
        let st = self.lock();
        (st.redeeming == 0).then_some(st.redeems_begun)
    }

    /// Whether no redeem has run since `token` was taken.
    fn may_pin_since(&self, token: Option<u64>) -> bool {
        self.lock().no_redeem_since(token)
    }

    /// A sync could not read what it needs, so it committed nothing: say why,
    /// and try again by itself. What asked for it (a confirmation, say) asks
    /// only once.
    fn sync_failed(&self, e: &RelayError) {
        let mut st = self.lock();
        st.error = Some(e.to_string());
        let after = match e {
            RelayError::Remote(r) => r.retry_after,
            _ => None,
        };
        st.retry_in = Some(retry_after(after));
        self.publish(&st);
    }

    fn set_contact(&self, account_id: Uuid, contact: Contact) {
        let mut st = self.lock();
        st.epoch += 1;
        st.contacts.insert(account_id, contact);
        self.publish(&st);
        drop(st);
        self.request_sync();
    }

    /// Show `account_id` as having changed identity (§6.7), as a sync
    /// would: the mailbox found it while checking a sender's log (D93).
    /// Nothing is persisted; the next sync concludes the same from the
    /// log the relay serves then. It is asked for only if this is news about
    /// someone in a listed team: a sync may ask for the listing that calls
    /// this, so asking each time would never end, and a sync does not look at
    /// anyone else. And at most once a minute: a relay can tell the two
    /// different things each time.
    pub(in crate::relay) fn show_identity_changed(
        &self,
        account_id: Uuid,
        pinned_fingerprint: String,
        new_fingerprint: String,
    ) {
        let mut st = self.lock();
        if let Some(Contact::IdentityChanged {
            pinned_fingerprint: pinned,
            new_fingerprint: new,
        }) = st.contacts.get(&account_id)
            && *pinned == pinned_fingerprint
            && *new == new_fingerprint
        {
            return;
        }
        let change = Contact::IdentityChanged {
            pinned_fingerprint,
            new_fingerprint,
        };
        let recent = |at: Instant| at.elapsed() < IDENTITY_SYNC_INTERVAL;
        if withheld::teams_of(&st.list, account_id).is_empty()
            || st.identity_sync_at.is_some_and(recent)
        {
            st.contacts.insert(account_id, change);
            self.publish(&st);
            return;
        }
        st.identity_sync_at = Some(Instant::now());
        drop(st);
        self.set_contact(account_id, change);
    }

    fn set_verified_by(&self, account_id: Uuid, how: VerifiedBy) {
        let mut st = self.lock();
        st.verified_by.insert(account_id, how);
        self.publish(&st);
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

fn contact_view(
    account_id: Uuid,
    name: &str,
    c: &Contact,
    proposed: Option<Role>,
    verified_by: Option<VerifiedBy>,
) -> ContactView {
    let verified_by =
        matches!(c, Contact::Pinned(_)).then(|| verified_by.unwrap_or(VerifiedBy::FirstUse));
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
        Contact::Refused(e) => {
            let (bound_fingerprint, served_fingerprint) = match e {
                RelayError::Trust(TrustError::FingerprintMismatch { expected, actual }) => (
                    Some(format_fingerprint(expected)),
                    Some(format_fingerprint(actual)),
                ),
                _ => (None, None),
            };
            (
                None,
                ContactStatus::Refused {
                    code: refusal_code(e).to_string(),
                    message: e.to_string(),
                    bound_fingerprint,
                    served_fingerprint,
                },
            )
        }
        Contact::Unavailable(m) => (None, ContactStatus::Unavailable { message: m.clone() }),
    };
    ContactView {
        account_id,
        display_name: name.to_string(),
        fingerprint,
        status,
        proposed_role: proposed,
        verified_by,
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
            Some(contact_view(
                *a,
                name,
                c,
                st.proposed.get(a).copied(),
                st.verified_by.get(a).copied(),
            ))
        })
        .collect();
    TeamsSnapshot {
        available: st.available,
        teams,
        unconfirmed: st.unconfirmed.clone(),
        first_teams: st.known.is_empty(),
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
    let mut retry_at: Option<tokio::time::Instant> = None;
    loop {
        // Only polled while `retry_at` is set.
        let retry = tokio::time::sleep_until(retry_at.unwrap_or_else(tokio::time::Instant::now));
        tokio::select! {
            changed = ready.changed() => {
                if changed.is_err() { return; }
                if !*ready.borrow_and_update() { continue; }
            }
            () = inner.teams.wake.notified() => {}
            () = retry, if retry_at.is_some() => {}
            ev = socket.recv() => {
                if matches!(ev, Err(broadcast::error::RecvError::Closed)) { return; }
                continue;
            }
        }
        if !*inner.ready.borrow() {
            // Being ready again asks for a sync.
            retry_at = None;
            continue;
        }
        let Some(ch) = channels.upgrade() else { return };
        // A sync overtaken by a push is redone at once, a few times at
        // most; after that the next wake-up does it.
        let started = inner.teams.lock().requested;
        for _ in 0..MAX_STALE_SYNCS {
            if sync(&inner, &ch).await != Synced::Stale {
                break;
            }
        }
        let retry_in = inner.teams.lock().retry_in.take();
        retry_at = retry_in.map(|d| tokio::time::Instant::now() + d);
        inner.teams.covered.send_if_modified(|c| {
            let moved = started > *c;
            *c = (*c).max(started);
            moved
        });
    }
}

/// Re-read `team_list`, re-check every teammate against its pin, and
/// reconcile the team topics.
/// How often the worker redoes a sync a push overtook.
const MAX_STALE_SYNCS: usize = 5;

/// When to sync again after the relay limited the rate of log reads, or a
/// sync failed, if there is no `retry_after`: the rate's window (§15). A longer `retry_after`
/// is cut to [`MAX_RATE_RETRY`], a zero raised to a second.
const RATE_RETRY: Duration = Duration::from_secs(60);
const MAX_RATE_RETRY: Duration = Duration::from_secs(600);

fn retry_after(seconds: Option<u64>) -> Duration {
    let wait = seconds.map_or(RATE_RETRY, Duration::from_secs);
    wait.clamp(Duration::from_secs(1), MAX_RATE_RETRY)
}

/// How often what the mailbox finds about identities may ask for a sync.
const IDENTITY_SYNC_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
enum Synced {
    Done,
    /// A push or a contact change landed meanwhile: nothing committed.
    Stale,
}

/// Read the known teams, outside the lock, for [`KnownTeams`]. Read anew
/// by every sync: another process on the same database (a second instance
/// of the app) may have removed one since (#1374).
fn load_known(inner: &Inner) -> Result<(), RelayError> {
    let ticket = {
        let mut st = inner.teams.lock();
        st.known.invalidate();
        st.known.wants_load()
    };
    if let Some(ticket) = ticket {
        let known = inner.pins.known_teams()?;
        inner.teams.lock().known.loaded(ticket, known);
    }
    Ok(())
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
    let epoch = {
        let mut st = teams.lock();
        st.retry_in = None;
        st.epoch
    };
    // Without them no listed team can be told from one the user never saw.
    if let Err(e) = load_known(inner) {
        tracing::warn!(target: "claudette::relay", error = %e, "could not read the account's known teams");
        teams.sync_failed(&e);
        return Synced::Done;
    }
    let reply = ch
        .push(&inner.device_topic(), "team_list", json!({}))
        .await
        .and_then(|r| TeamList::parse(&r));
    let mut list = match reply {
        Ok(l) => l,
        Err(e) => {
            if e.remote_code() == Some(&ErrorCode::FeatureDisabled) {
                let mut st = teams.lock();
                st.available = false;
                st.error = None;
                teams.publish(&st);
            } else {
                tracing::warn!(target: "claudette::relay", error = %e, "team_list failed");
                teams.sync_failed(&e);
            }
            return Synced::Done;
        }
    };
    let own_pin = inner.pins.load(own).ok().flatten();
    let first_use = teams.first_use_token();
    // Teams a failed link redeem may have joined (§12.3, D71): never
    // shown, never a source of first-use pins, and left again.
    // Nothing is quarantined or left while a redeem runs or after one ran
    // during this sync: it may be joining one of these teams right now
    // (the guard's drop asks for the next sync).
    let settled = teams.may_pin_since(first_use);
    let baseline = teams.lock().quarantine_baseline.clone().filter(|_| settled);
    if let Some(before) = &baseline {
        for t in list.teams.iter().filter(|t| !before.contains(&t.team_id)) {
            if let Err(e) = inner.pins.quarantine(t.team_id) {
                teams.sync_failed(&e);
                return Synced::Done;
            }
            teams.quarantined(t.team_id);
        }
        let mut st = teams.lock();
        if st.quarantine_baseline.as_ref() == Some(before) {
            st.quarantine_baseline = None;
        }
    }
    let quarantined = match inner.pins.quarantined() {
        Ok(q) => q,
        Err(e) => {
            teams.sync_failed(&e);
            return Synced::Done;
        }
    };
    let mut to_quit = Vec::new();
    list.teams.retain(|t| {
        let keep = !quarantined.contains(&t.team_id);
        if !keep && settled {
            to_quit.push(t.team_id);
        }
        keep
    });
    for t in to_quit {
        // A redeem that began since may be joining it properly.
        if !teams.may_pin_since(first_use) {
            break;
        }
        if let Err(e) = ch
            .push(
                &inner.device_topic(),
                "team_leave",
                json!({"team_id": t.to_string()}),
            )
            .await
        {
            tracing::warn!(target: "claudette::relay", team = %t, error = %e, "could not leave a quarantined team");
        }
    }

    // Teams this device does not know are shown apart, and their members are
    // neither looked up nor pinned (D105).
    let Some(known) = teams.lock().known.all().cloned() else {
        return Synced::Stale;
    };
    let mut unknown = unconfirmed::take_unknown(&mut list, &known);
    if settled {
        let created = teams.lock().take_created(&unknown, own);
        if !created.is_empty() {
            match inner.pins.remember_teams(&created) {
                // The next one reads them as known.
                Ok(()) => return Synced::Stale,
                Err(e) => {
                    tracing::warn!(target: "claudette::relay", error = %e, "could not remember a created team");
                }
            }
        }
    }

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
    let mut verified_by = HashMap::new();
    for (account, name, head) in accounts {
        let c = check_contact(
            inner,
            ch,
            account,
            name,
            head,
            previous.get(&account),
            first_use,
        )
        .await;
        if matches!(c, Contact::Pinned(_))
            && let Ok(row) = inner.pins.trust(account)
            && let Some(how) = row.verified_by.as_deref().and_then(VerifiedBy::parse)
        {
            verified_by.insert(account, how);
        }
        contacts.insert(account, c);
    }

    let (to_join, to_leave, left, stayed) = {
        let mut st = teams.lock();
        if st.epoch != epoch {
            return Synced::Stale;
        }
        // A redeem began after this sync read the quarantine table: it
        // may have quarantined a team listed here, which must be neither
        // shown nor remembered. Its guard asks for the next sync.
        if settled && !st.no_redeem_since(first_use) {
            return Synced::Stale;
        }
        // The redeem this sync ran into has ended: it may have quarantined
        // a team listed here, or left that to a sync that can (#1374).
        if first_use.is_none() && st.redeeming == 0 {
            return Synced::Stale;
        }
        // A redeem that failed without reading the list left this to a
        // settled sync; until one comes, what it may have joined is hidden.
        list.teams.retain(|t| !st.awaits_quarantine(&t.team_id));
        unknown.retain(|t| !st.awaits_quarantine(&t.team_id));
        // One was forgotten, or the client stopped, since this sync read them.
        let listed: HashSet<Uuid> = list.teams.iter().map(|t| t.team_id).collect();
        if !st.known.covers(&listed) {
            return Synced::Stale;
        }
        // Leaves the relay never confirmed: this list was read after them.
        // One that is still listed did not happen.
        let (left, stayed) = if settled {
            let unknown = unknown.iter().map(|t| t.team_id);
            st.leaves
                .settle(&listed.iter().copied().chain(unknown).collect())
        } else {
            Default::default()
        };
        for t in &left {
            st.known.forget(*t);
        }
        st.own = Some(own);
        st.own_device = Some(inner.identity.public_identity().ed25519_public);
        st.own_pin = own_pin;
        st.available = true;
        st.error = None;
        st.list = list;
        st.commit_unknown(&unknown, settled);
        st.contacts = contacts;
        st.verified_by = verified_by;
        // A team that dropped off the list may be rejoined if it returns.
        st.closed.retain(|t| listed.contains(t));
        st.join_refused.retain(|t, _| listed.contains(t));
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
        (to_join, to_leave, left, stayed)
    };
    // After the commit: by now this sync has pinned who it could, and a
    // listing it asks for sees what it settled.
    inner.mailbox.teams_synced();
    for t in stayed {
        leaves::clear_row(&inner.pins, t);
    }
    for t in left {
        if let Err(e) = teams.forget_known(&inner.pins, t) {
            tracing::warn!(target: "claudette::relay", team = %t, error = %e, "could not forget a team the user left");
        }
    }
    for t in to_leave {
        let _ = ch.leave(&team_topic(t));
    }
    for t in to_join {
        // A refusal comes back as `JoinFailed` through `observe`; a socket
        // that is down keeps the topic registered for the next connect.
        let _ = ch
            .join(&team_topic(t), json!({"app_version": inner.app_version}))
            .await;
        // Quarantined between the commit above and the join: its own leave
        // of the topic came too early.
        if !teams.lock().joined.contains(&t) {
            let _ = ch.leave(&team_topic(t));
        }
    }
    Synced::Done
}

/// Whether `log` may be pinned on first use for `account_id`, from what
/// is persisted about it (§12.3, D71): not an account whose invite was
/// refused, and the fingerprint an invite link bound to it, if any.
/// Returns how the pin would be confirmed.
///
/// A binding is kept whatever the relay answered to the link's redeem
/// (D74), so a made-up link blocks its account here until the user types
/// the fingerprint the account's owner reads out. When a refusal stands
/// and a different fingerprint is bound, both are reported, for that
/// comparison (`RelayClient::forget_link_binding`).
pub(in crate::relay) fn may_pin_first(
    inner: &Inner,
    account_id: Uuid,
    log: &VerifiedLog,
) -> Result<VerifiedBy, RelayError> {
    let trust = inner.pins.trust(account_id)?;
    let served = log.account_fingerprint();
    if trust.refused_reason.is_some() {
        return Err(match trust.expected_fingerprint {
            Some(bound) if check_fingerprint(&bound, &served).is_err() => {
                RelayError::Trust(TrustError::FingerprintMismatch {
                    expected: format_fingerprint(&bound),
                    actual: served,
                })
            }
            _ => RelayError::Mismatch("a team invite from this account was refused"),
        });
    }
    match trust.expected_fingerprint {
        Some(bound) => {
            check_fingerprint(&bound, &served)?;
            Ok(VerifiedBy::Link)
        }
        None => Ok(VerifiedBy::FirstUse),
    }
}

/// Pin an account met through a team for the first time, from its verified
/// log (§6.7, D66), unless [`may_pin_first`] objects. `pin_first` keeps a
/// pin stored meanwhile and checks this log against it, so a pin for
/// another root is never replaced (`identity_changed`).
pub(super) fn pin_teammate(
    inner: &Inner,
    account_id: Uuid,
    log: &VerifiedLog,
    display_name: Option<&str>,
) -> Result<(Pin, VerifiedBy), RelayError> {
    let how = may_pin_first(inner, account_id, log)?;
    let pin = inner.pins.pin_first(log, false, display_name)?;
    // A stored confirmation (a comparison, say) is not downgraded.
    let how = match inner
        .pins
        .trust(account_id)?
        .verified_by
        .as_deref()
        .and_then(VerifiedBy::parse)
    {
        // A comparison the user made outranks how this pin came about.
        Some(stored) if how == VerifiedBy::FirstUse || stored == VerifiedBy::Compared => stored,
        _ => {
            inner.pins.set_verified_by(account_id, how)?;
            how
        }
    };
    inner.teams.set_verified_by(account_id, how);
    Ok((pin, how))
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
    first_use: Option<u64>,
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
        // A redeem that ran during this sync decides about its inviter
        // (and may quarantine the team) first; the next sync pins.
        Ok(PinCheck::Unpinned(_)) if !inner.teams.may_pin_since(first_use) => {
            Contact::Unavailable("waiting for a team invite to be checked".into())
        }
        Ok(PinCheck::Unpinned(log)) => match pin_teammate(inner, account, &log, Some(&name)) {
            Ok((pin, _)) => Contact::Pinned(pin),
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
        // The relay did not serve the log this time, which says nothing
        // about the account: not a refusal, and read again later (#1374).
        Err(RelayError::Remote(r)) if r.code == ErrorCode::RateLimited => {
            inner.teams.lock().retry_in = Some(retry_after(r.retry_after));
            Contact::Unavailable(r.to_string())
        }
        Err(e) if e.is_transport() || matches!(e, RelayError::Db(_)) => {
            Contact::Unavailable(e.to_string())
        }
        Err(e) => {
            tracing::warn!(target: "claudette::relay", %account, error = %e, "refused a teammate's device log");
            Contact::Refused(e)
        }
    }
}
