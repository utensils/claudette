//! What the relay sends about teams (`relay/PROTOCOL.md` §12.2, plus the
//! additive fields of #1166): the `team_list` reply and the `team_*`
//! pushes on `device:<id>`.
//!
//! Every field here is the relay's word. Names, members, heads and shared
//! devices are hints: the client trusts a teammate's device only once it
//! is active in that account's verified, pinned log (see
//! [`super::TeamsState`]). Parsing is tolerant where #1166 added fields
//! (`owner_account_id`, `invites`, `reason`, a `null` head) so an older
//! relay still parses, and strict on ids, which are never guessed.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::relay::device_log::WireHead;
use crate::relay::encoding::{b64_decode_fixed, parse_uuid, serialize_uuid};
use crate::relay::error::RelayError;

/// Most teams, members per team, shared devices per team and pending
/// invites kept from one reply. The relay's own caps are lower (50 teams,
/// 100 members); these only bound what a misbehaving relay can make the
/// client hold.
pub const MAX_TEAMS: usize = 256;
pub const MAX_MEMBERS: usize = 1024;
pub const MAX_SHARED_DEVICES: usize = 4096;
pub const MAX_PENDING_INVITES: usize = 256;

/// A member as `team_list` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TeamMember {
    #[serde(serialize_with = "serialize_uuid")]
    pub account_id: Uuid,
    /// The relay's (unauthenticated) display name.
    pub display_name: String,
    /// The head of the member's log, a hint that the pin moved. `None` when
    /// the relay has no log for the account (#1166: right after a
    /// recovery, before the new root is posted).
    pub head: Option<WireHead>,
}

/// A device its owner shows to the team, as the relay claims it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedDevice {
    pub account_id: Uuid,
    pub device_id: [u8; 32],
}

/// One team of `team_list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    pub team_id: Uuid,
    pub name: String,
    /// #1166 (D50): the only account that may rename the team or remove
    /// members. `None` from a relay that predates owners.
    pub owner_account_id: Option<Uuid>,
    pub members: Vec<TeamMember>,
    pub shared_devices: Vec<SharedDevice>,
}

/// Who sent a targeted invite, as the relay names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Inviter {
    #[serde(serialize_with = "serialize_uuid")]
    pub account_id: Uuid,
    pub display_name: String,
}

/// A targeted invite waiting for this account (`team_invited`, or
/// `team_list`'s `invites` for one missed while offline).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingInvite {
    #[serde(serialize_with = "serialize_uuid")]
    pub invite_id: Uuid,
    #[serde(serialize_with = "serialize_uuid")]
    pub team_id: Uuid,
    /// The team's name (relay hint).
    pub name: String,
    pub inviter: Inviter,
}

/// The `team_list` reply.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamList {
    pub teams: Vec<Team>,
    pub invites: Vec<PendingInvite>,
}

/// Why a member left (`team_member_left`'s `reason`, #1166).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaveReason {
    Left,
    Removed,
    /// Absent (an older relay) or a reason this version does not know.
    Other,
}

/// A `team_*` push on `device:<id>` (§12.2 and #1166).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamEvent {
    Invited(PendingInvite),
    MemberJoined {
        team_id: Uuid,
        account_id: Uuid,
        display_name: String,
        head: Option<WireHead>,
    },
    MemberLeft {
        team_id: Uuid,
        account_id: Uuid,
        reason: LeaveReason,
        /// The owner after the change; `None` once the team is gone, or
        /// from a relay that predates owners.
        owner_account_id: Option<Uuid>,
    },
    Renamed {
        team_id: Uuid,
        name: String,
    },
}

#[derive(Deserialize)]
struct WireList {
    #[serde(default)]
    teams: Vec<WireTeam>,
    #[serde(default)]
    invites: Vec<WirePending>,
}

#[derive(Deserialize)]
struct WireTeam {
    team_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    owner_account_id: Option<String>,
    #[serde(default)]
    members: Vec<WireMember>,
    #[serde(default)]
    shared_devices: Vec<WireShared>,
}

#[derive(Deserialize)]
struct WireMember {
    account_id: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    head: Option<WireHead>,
}

#[derive(Deserialize)]
struct WireShared {
    account_id: String,
    device_id: String,
}

#[derive(Deserialize)]
struct WirePending {
    invite_id: String,
    team_id: String,
    #[serde(default)]
    name: Option<String>,
    inviter: WireInviter,
}

#[derive(Deserialize)]
struct WireInviter {
    account_id: String,
    #[serde(default)]
    display_name: Option<String>,
}

fn protocol(what: &str, e: impl std::fmt::Display) -> RelayError {
    RelayError::Protocol(format!("{what}: {e}"))
}

fn de<T: serde::de::DeserializeOwned>(what: &str, v: &Value) -> Result<T, RelayError> {
    serde_json::from_value(v.clone()).map_err(|e| protocol(what, e))
}

fn opt_uuid(field: &'static str, v: Option<&str>) -> Result<Option<Uuid>, RelayError> {
    v.map(|s| parse_uuid(field, s))
        .transpose()
        .map_err(Into::into)
}

impl PendingInvite {
    fn from_wire(w: WirePending) -> Result<Self, RelayError> {
        Ok(Self {
            invite_id: parse_uuid("invite_id", &w.invite_id)?,
            team_id: parse_uuid("team_id", &w.team_id)?,
            name: w.name.unwrap_or_default(),
            inviter: Inviter {
                account_id: parse_uuid("account_id", &w.inviter.account_id)?,
                display_name: w.inviter.display_name.unwrap_or_default(),
            },
        })
    }
}

impl TeamList {
    /// Parse a `team_list` reply.
    pub fn parse(reply: &Value) -> Result<Self, RelayError> {
        let w: WireList = de("team_list", reply)?;
        let mut teams = Vec::new();
        for t in w.teams.into_iter().take(MAX_TEAMS) {
            let team_id = parse_uuid("team_id", &t.team_id)?;
            let mut members = Vec::new();
            for m in t.members.into_iter().take(MAX_MEMBERS) {
                let account_id = parse_uuid("account_id", &m.account_id)?;
                if members
                    .iter()
                    .any(|x: &TeamMember| x.account_id == account_id)
                {
                    continue;
                }
                members.push(TeamMember {
                    account_id,
                    display_name: m.display_name.unwrap_or_default(),
                    head: m.head,
                });
            }
            let mut shared_devices = Vec::new();
            for s in t.shared_devices.into_iter().take(MAX_SHARED_DEVICES) {
                shared_devices.push(SharedDevice {
                    account_id: parse_uuid("account_id", &s.account_id)?,
                    device_id: b64_decode_fixed("device_id", &s.device_id)?,
                });
            }
            teams.push(Team {
                team_id,
                name: t.name.unwrap_or_default(),
                owner_account_id: opt_uuid("owner_account_id", t.owner_account_id.as_deref())?,
                members,
                shared_devices,
            });
        }
        let invites = w
            .invites
            .into_iter()
            .take(MAX_PENDING_INVITES)
            .map(PendingInvite::from_wire)
            .collect::<Result<_, _>>()?;
        Ok(Self { teams, invites })
    }
}

impl TeamEvent {
    /// Parse a `team_*` push. `None` for a `team_*` event this version
    /// does not know (§3.3: ignored).
    pub fn parse(event: &str, payload: &Value) -> Result<Option<Self>, RelayError> {
        let s = |k: &str| payload.get(k).and_then(Value::as_str);
        let uuid = |field: &'static str| -> Result<Uuid, RelayError> {
            Ok(parse_uuid(field, s(field).unwrap_or_default())?)
        };
        Ok(Some(match event {
            "team_invited" => Self::Invited(PendingInvite::from_wire(de(event, payload)?)?),
            "team_member_joined" => Self::MemberJoined {
                team_id: uuid("team_id")?,
                account_id: uuid("account_id")?,
                display_name: s("display_name").unwrap_or_default().to_string(),
                head: match payload.get("head") {
                    None | Some(Value::Null) => None,
                    Some(h) => Some(de("team_member_joined head", h)?),
                },
            },
            "team_member_left" => Self::MemberLeft {
                team_id: uuid("team_id")?,
                account_id: uuid("account_id")?,
                reason: match s("reason") {
                    Some("left") => LeaveReason::Left,
                    Some("removed") => LeaveReason::Removed,
                    _ => LeaveReason::Other,
                },
                owner_account_id: opt_uuid("owner_account_id", s("owner_account_id"))?,
            },
            "team_renamed" => Self::Renamed {
                team_id: uuid("team_id")?,
                name: s("name").unwrap_or_default().to_string(),
            },
            _ => return Ok(None),
        }))
    }

    /// The team the event is about.
    pub fn team_id(&self) -> Uuid {
        match self {
            Self::Invited(i) => i.team_id,
            Self::MemberJoined { team_id, .. }
            | Self::MemberLeft { team_id, .. }
            | Self::Renamed { team_id, .. } => *team_id,
        }
    }
}

/// `team:<team_id>` for a team id; the inverse of [`team_of_topic`].
pub fn team_topic(team_id: Uuid) -> String {
    format!("team:{team_id}")
}

/// The team id of a `team:<team_id>` topic.
pub fn team_of_topic(topic: &str) -> Option<Uuid> {
    parse_uuid("team_id", topic.strip_prefix("team:")?).ok()
}
