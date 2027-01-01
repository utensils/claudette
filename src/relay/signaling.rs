//! Presence and connect signalling (`relay/PROTOCOL.md` §7.4, §7.5, §8):
//! typed relay events, the own-device presence set, building and verifying
//! connect requests and responses, and the host's replay cache.
//!
//! What a host does with a verified offer (roles, per-guest budget, the
//! user prompt) and what both sides do with a pipe ticket belong to the
//! session layer (#1119). This module only guarantees that anything it
//! hands over was signed by the device it claims to come from.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use super::device_log::{ActiveDevice, Pin, WireHead};
use super::encoding::{
    RelayOrigin, b64, b64_decode, b64_decode_fixed, now_ms, parse_uuid, within_skew,
};
use super::error::RelayError;
use super::http::Secret;
use super::layouts::{
    ConnectDecision, ConnectRequest, ConnectResponse, DenyReason, verify_device_signature,
};
use crate::device_identity::DeviceIdentity;

/// How long a host remembers connect request ids (§8.2 step 2).
pub const REPLAY_WINDOW: Duration = Duration::from_secs(600);

/// One device's presence meta (§7.5).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PresenceMeta {
    #[serde(default)]
    pub phx_ref: Option<String>,
    pub device_id: String,
    #[serde(default)]
    pub online_at: u64,
    #[serde(default)]
    pub connectable: bool,
    #[serde(default)]
    pub app_version: Option<String>,
}

/// An own device that is online, merged over its metas.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct OnlineDevice {
    pub device_id: String,
    pub connectable: bool,
    pub app_version: Option<String>,
    pub online_at: u64,
}

/// `Phoenix.Presence` state for one topic: `presence_state` replaces it,
/// `presence_diff` adds and removes metas by `phx_ref`. Diffs that arrive
/// before the first state are buffered and applied after it.
/// Most diffs buffered before the first `presence_state`; older ones are
/// dropped (the state that follows supersedes them anyway).
pub const MAX_BUFFERED_DIFFS: usize = 64;
/// Most devices tracked; joins for further device ids are ignored.
pub const MAX_PRESENCE_DEVICES: usize = 256;
/// Most metas (connections) kept per device.
pub const MAX_METAS_PER_DEVICE: usize = 16;

#[derive(Debug, Default, Clone)]
pub struct PresenceTracker {
    state: BTreeMap<String, Vec<PresenceMeta>>,
    synced: bool,
    buffered: Vec<Value>,
}

#[derive(Deserialize)]
struct Metas {
    metas: Vec<PresenceMeta>,
}

#[derive(Deserialize, Default)]
struct Diff {
    #[serde(default)]
    joins: HashMap<String, Metas>,
    #[serde(default)]
    leaves: HashMap<String, Metas>,
}

impl PresenceTracker {
    /// The socket dropped: forget everything until the next state.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn apply_state(&mut self, state: &Value) {
        let parsed: HashMap<String, Metas> =
            serde_json::from_value(state.clone()).unwrap_or_default();
        self.state = parsed
            .into_iter()
            .map(|(k, m)| (k, valid_metas(m.metas)))
            .filter(|(_, m)| !m.is_empty())
            .take(MAX_PRESENCE_DEVICES)
            .collect();
        self.synced = true;
        for diff in std::mem::take(&mut self.buffered) {
            self.apply_diff(&diff);
        }
    }

    pub fn apply_diff(&mut self, diff: &Value) {
        if !self.synced {
            if self.buffered.len() == MAX_BUFFERED_DIFFS {
                self.buffered.remove(0);
            }
            self.buffered.push(diff.clone());
            return;
        }
        let d: Diff = serde_json::from_value(diff.clone()).unwrap_or_default();
        for (key, m) in d.leaves {
            if let Some(cur) = self.state.get_mut(&key) {
                let gone: Vec<Option<String>> = m.metas.into_iter().map(|m| m.phx_ref).collect();
                cur.retain(|x| !gone.contains(&x.phx_ref));
                if cur.is_empty() {
                    self.state.remove(&key);
                }
            }
        }
        for (key, m) in d.joins {
            let joins = valid_metas(m.metas);
            if joins.is_empty() {
                continue;
            }
            if !self.state.contains_key(&key) && self.state.len() >= MAX_PRESENCE_DEVICES {
                continue;
            }
            let cur = self.state.entry(key).or_default();
            for j in joins {
                cur.retain(|x| x.phx_ref != j.phx_ref);
                cur.push(j);
            }
            if cur.len() > MAX_METAS_PER_DEVICE {
                let excess = cur.len() - MAX_METAS_PER_DEVICE;
                cur.drain(..excess);
            }
        }
    }

    /// Online devices, one per device id.
    #[cfg(test)]
    pub(crate) fn metas_for_test(&self, device_id: &str) -> usize {
        self.state.get(device_id).map_or(0, Vec::len)
    }

    pub fn buffered_diffs(&self) -> usize {
        self.buffered.len()
    }

    pub fn online(&self) -> Vec<OnlineDevice> {
        self.state
            .iter()
            .map(|(id, metas)| OnlineDevice {
                device_id: id.clone(),
                connectable: metas.iter().any(|m| m.connectable),
                app_version: metas.iter().rev().find_map(|m| m.app_version.clone()),
                online_at: metas.iter().map(|m| m.online_at).min().unwrap_or(0),
            })
            .collect()
    }
}

/// Keep only metas whose `device_id` is a well-formed key.
fn valid_metas(metas: Vec<PresenceMeta>) -> Vec<PresenceMeta> {
    metas
        .into_iter()
        .filter(|m| b64_decode_fixed::<32>("device_id", &m.device_id).is_ok())
        .take(MAX_METAS_PER_DEVICE)
        .collect()
}

/// `connect_offer` as delivered to the host (§8.2).
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectOffer {
    pub request: String,
    pub signature: String,
    pub guest: OfferGuest,
}

/// The relay's (unauthenticated) description of the guest.
#[derive(Debug, Clone, Deserialize)]
pub struct OfferGuest {
    pub account_id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub head: Option<WireHead>,
}

/// `connect_answer` as delivered to the guest (§8.3).
#[derive(Debug, Clone, Deserialize)]
pub struct ConnectAnswer {
    pub request_id: String,
    pub response: String,
    pub signature: String,
}

/// `pipe_ready` (§8.5). The ticket is a secret.
#[derive(Debug, Clone, Deserialize)]
pub struct PipeReady {
    pub request_id: String,
    pub pipe_id: String,
    pub url: String,
    pub ticket: Secret,
    pub role: String,
    #[serde(default)]
    pub expires_in: u64,
}

impl PipeReady {
    /// Check the pipe URL is this relay's `/pipe/v1` (so a ticket is never
    /// sent elsewhere) and decode the ids.
    pub fn validate(&self, origin: &RelayOrigin, version: u32) -> Result<(Uuid, Uuid), RelayError> {
        let expected = format!("{}/pipe/v{version}", origin.ws_origin());
        if self.url != expected {
            return Err(RelayError::Mismatch("pipe URL is not on this relay"));
        }
        if !matches!(self.role.as_str(), "initiator" | "responder") {
            return Err(RelayError::Protocol("unknown pipe role".into()));
        }
        Ok((
            parse_uuid("request_id", &self.request_id)?,
            parse_uuid("pipe_id", &self.pipe_id)?,
        ))
    }
}

/// A typed relay event (§7.4). Unknown events are [`RelayEvent::Other`]
/// and ignored by callers (§3.3).
#[derive(Debug, Clone)]
pub enum RelayEvent {
    ConnectOffer(ConnectOffer),
    ConnectAnswer(ConnectAnswer),
    ConnectCancelled {
        request_id: String,
        reason: String,
    },
    PipeReady(PipeReady),
    EnrolRequest(super::enrol::EnrolRequestPush),
    EnrolClosed {
        enrolment_id: String,
        reason: String,
    },
    DeviceRevoked {
        device_id: String,
    },
    DeviceLogUpdated {
        account_id: String,
        head: WireHead,
    },
    /// A `team_*` push (§12.2). The client has already applied it to its
    /// teams state ([`super::RelayClient::teams`]); this is for callers
    /// that react to the event itself (a new invite, someone joining).
    Team(super::teams::TeamEvent),
    Other {
        topic: String,
        event: String,
    },
    /// The client's own report, never the relay's: the control socket is up
    /// and both topics are joined, for the first time or again. Pushes sent
    /// while it was down were missed.
    Joined,
    /// The client's own event task fell behind and `missed` socket events
    /// were dropped. The own log and presence were resynced; anything
    /// transient (offers, answers, pipe tickets, enrolment requests) in
    /// the gap is lost, so pending requests should be retried or
    /// re-listed.
    Lagged {
        missed: u64,
    },
}

impl RelayEvent {
    /// Parse a message from a `device:` or `user:` topic. Presence frames
    /// are handled by [`PresenceTracker`], not here.
    pub fn parse(topic: &str, event: &str, payload: &Value) -> Result<Self, RelayError> {
        fn de<T: serde::de::DeserializeOwned>(event: &str, v: &Value) -> Result<T, RelayError> {
            serde_json::from_value(v.clone())
                .map_err(|e| RelayError::Protocol(format!("{event}: {e}")))
        }
        let s = |k: &str| {
            payload
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Ok(match event {
            "connect_offer" => Self::ConnectOffer(de(event, payload)?),
            "connect_answer" => Self::ConnectAnswer(de(event, payload)?),
            "connect_cancelled" => Self::ConnectCancelled {
                request_id: s("request_id"),
                reason: s("reason"),
            },
            "pipe_ready" => Self::PipeReady(de(event, payload)?),
            "enrol_request" => Self::EnrolRequest(de(event, payload)?),
            "enrol_closed" => Self::EnrolClosed {
                enrolment_id: s("enrolment_id"),
                reason: s("reason"),
            },
            "device_revoked" => Self::DeviceRevoked {
                device_id: s("device_id"),
            },
            "device_log_updated" => Self::DeviceLogUpdated {
                account_id: s("account_id"),
                head: de(event, payload.get("head").unwrap_or(&Value::Null))?,
            },
            ev if ev.starts_with("team_") => match super::teams::TeamEvent::parse(ev, payload)? {
                Some(t) => Self::Team(t),
                None => Self::Other {
                    topic: topic.to_string(),
                    event: event.to_string(),
                },
            },
            _ => Self::Other {
                topic: topic.to_string(),
                event: event.to_string(),
            },
        })
    }
}

/// A connect request this guest sent and is waiting on.
#[derive(Debug, Clone)]
pub struct PendingConnect {
    pub request: ConnectRequest,
}

/// The signed `connect_request` payload for `device:<self>` (§8.2), and
/// what to check the answer against.
pub fn build_connect_request(
    identity: &DeviceIdentity,
    origin: &RelayOrigin,
    guest_account_id: Uuid,
    host_device_id: [u8; 32],
    resume_session_id: Option<Uuid>,
    issued_at: u64,
) -> (Value, PendingConnect) {
    let request = ConnectRequest {
        relay_origin: origin.as_str().to_string(),
        request_id: Uuid::new_v4(),
        issued_at,
        guest_account_id,
        guest_device_id: identity.public_identity().ed25519_public,
        host_device_id,
        resume_session_id,
    };
    let bytes = request.to_bytes();
    let signature = identity.sign(&bytes);
    let payload = serde_json::json!({
        "to_device_id": b64(&host_device_id),
        "request": b64(&bytes),
        "signature": b64(&signature),
    });
    (payload, PendingConnect { request })
}

/// The host's answer, verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ConnectOutcome {
    Accepted {
        #[serde(serialize_with = "super::encoding::serialize_uuid")]
        session_id: Uuid,
    },
    Denied(DenyReason),
}

/// Verify a `connect_answer` on the guest (§8.3): the signature under the
/// host's key from its verified log, and every field against the request.
pub fn verify_connect_answer(
    answer: &ConnectAnswer,
    pending: &PendingConnect,
    host: &ActiveDevice,
    origin: &RelayOrigin,
    now: u64,
) -> Result<ConnectOutcome, RelayError> {
    let bytes = b64_decode("response", &answer.response)?;
    let signature = b64_decode_fixed::<64>("signature", &answer.signature)?;
    verify_device_signature(&host.device_id, &bytes, &signature)?;
    let resp = ConnectResponse::parse(&bytes)?;
    let req = &pending.request;
    if resp.request_id != req.request_id
        || parse_uuid("request_id", &answer.request_id)? != req.request_id
    {
        return Err(RelayError::Mismatch("connect response request id"));
    }
    if resp.host_device_id != req.host_device_id || resp.host_device_id != host.device_id {
        return Err(RelayError::Mismatch("connect response host device"));
    }
    if resp.guest_device_id != req.guest_device_id {
        return Err(RelayError::Mismatch("connect response guest device"));
    }
    if resp.relay_origin != origin.as_str() {
        return Err(RelayError::Mismatch("connect response relay origin"));
    }
    if !within_skew(resp.issued_at, now) {
        return Err(RelayError::ClockSkew {
            their_ms: resp.issued_at,
            our_ms: now,
        });
    }
    Ok(match resp.decision {
        ConnectDecision::Accept { session_id } => {
            // A resume must come back with the same session id (§11.4).
            if req.resume_session_id.is_some_and(|s| s != session_id) {
                return Err(RelayError::Mismatch("resumed session id"));
            }
            ConnectOutcome::Accepted { session_id }
        }
        ConnectDecision::Deny(r) => ConnectOutcome::Denied(r),
    })
}

/// Remembers connect request ids for [`REPLAY_WINDOW`] (§8.2 step 2).
#[derive(Debug, Default)]
pub struct ReplayCache {
    inner: Mutex<ReplayInner>,
}

#[derive(Debug, Default)]
struct ReplayInner {
    seen: HashMap<Uuid, u64>,
    order: VecDeque<(u64, Uuid)>,
}

impl ReplayCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `request_id` at `now`. Returns `false` if it was already seen
    /// within the window. Check and insert are one step under the lock, so
    /// of two concurrent callers with the same id exactly one gets `true`.
    pub fn first_sighting(&self, request_id: Uuid, now: u64) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let window = REPLAY_WINDOW.as_millis() as u64;
        while let Some((t, id)) = g.order.front().copied() {
            if now.saturating_sub(t) <= window {
                break;
            }
            g.order.pop_front();
            if g.seen.get(&id) == Some(&t) {
                g.seen.remove(&id);
            }
        }
        if g.seen.contains_key(&request_id) {
            return false;
        }
        g.seen.insert(request_id, now);
        g.order.push_back((now, request_id));
        true
    }
}

/// An offer whose request signature, fields, clock and request id passed
/// (§8.2 steps 1 and 2). The guest's log has not been checked yet: fetch
/// it and call [`PreverifiedOffer::with_guest_log`].
#[derive(Debug, Clone)]
pub struct PreverifiedOffer {
    pub request: ConnectRequest,
    /// Relay-supplied, unauthenticated: show only beside the verified
    /// fingerprint.
    pub display_name: String,
    /// Relay-supplied hint of the guest log head.
    pub head_hint: Option<WireHead>,
}

/// An offer from a device that is active in its account's pinned log
/// (§8.2 step 3). Role and budget (steps 4 and 5) are the caller's.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VerifiedOffer {
    #[serde(skip)]
    pub request: ConnectRequest,
    pub guest: ActiveDevice,
    pub guest_account_fingerprint: String,
    /// True when the guest is one of this host's own devices (Owner).
    pub own_account: bool,
    pub display_name: String,
}

/// §8.2 steps 1 and 2 on the host.
pub fn preverify_offer(
    offer: &ConnectOffer,
    own_device_id: &[u8; 32],
    origin: &RelayOrigin,
    replay: &ReplayCache,
    now: u64,
) -> Result<PreverifiedOffer, RelayError> {
    let bytes = b64_decode("request", &offer.request)?;
    let signature = b64_decode_fixed::<64>("signature", &offer.signature)?;
    let request = ConnectRequest::parse(&bytes)?;
    verify_device_signature(&request.guest_device_id, &bytes, &signature)?;
    if request.host_device_id != *own_device_id {
        return Err(RelayError::Mismatch("connect request host device"));
    }
    if request.relay_origin != origin.as_str() {
        return Err(RelayError::Mismatch("connect request relay origin"));
    }
    if parse_uuid("guest.account_id", &offer.guest.account_id)? != request.guest_account_id {
        return Err(RelayError::Mismatch("connect offer guest account"));
    }
    if !within_skew(request.issued_at, now) {
        return Err(RelayError::ClockSkew {
            their_ms: request.issued_at,
            our_ms: now,
        });
    }
    if !replay.first_sighting(request.request_id, now) {
        return Err(RelayError::Replay);
    }
    Ok(PreverifiedOffer {
        request,
        display_name: offer.guest.display_name.clone(),
        head_hint: offer.guest.head.clone(),
    })
}

impl PreverifiedOffer {
    /// §8.2 step 3: the guest device must be active in its account's
    /// pinned (and freshly advanced) log.
    pub fn with_guest_log(self, guest_pin: &Pin) -> Result<VerifiedOffer, RelayError> {
        if guest_pin.account_id() != self.request.guest_account_id {
            return Err(RelayError::Mismatch("guest log account"));
        }
        let guest = guest_pin
            .require_active(&self.request.guest_device_id)?
            .clone();
        Ok(VerifiedOffer {
            request: self.request,
            guest,
            guest_account_fingerprint: guest_pin.log().account_fingerprint(),
            own_account: guest_pin.is_own,
            display_name: self.display_name,
        })
    }
}

/// The signed `connect_response` payload for an offer (§8.3).
pub fn build_connect_response(
    identity: &DeviceIdentity,
    origin: &RelayOrigin,
    request: &ConnectRequest,
    decision: ConnectDecision,
    issued_at: u64,
) -> Value {
    let resp = ConnectResponse {
        relay_origin: origin.as_str().to_string(),
        request_id: request.request_id,
        issued_at,
        host_device_id: identity.public_identity().ed25519_public,
        guest_device_id: request.guest_device_id,
        decision,
    };
    let bytes = resp.to_bytes();
    let signature = identity.sign(&bytes);
    serde_json::json!({
        "request_id": request.request_id.to_string(),
        "response": b64(&bytes),
        "signature": b64(&signature),
    })
}

/// Convenience for callers without their own clock.
pub fn now() -> u64 {
    now_ms()
}
