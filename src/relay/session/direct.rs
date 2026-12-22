//! The direct upgrade (`relay/PROTOCOL.md` §11.1 to §11.3; issue #1120).
//!
//! A relayed session can move from the relay pipe to the host's own WSS
//! listener when the guest can reach it. Everything the guest needs for
//! that travels inside the established Noise session (D7), never through
//! the relay:
//!
//! - the host sends `direct_candidates`: listener addresses, the SHA-256
//!   fingerprint of the listener's TLS certificate, and a one-time upgrade
//!   token bound to (`session_id`, guest device) that lives 120 s;
//! - the guest connects to the candidates with that fingerprint pinned
//!   (the existing TOFU-capturing verifier, which also checks the
//!   handshake signature against the certificate's key), and sends
//!   `authenticate` with a `relay_upgrade` proof: the token, signed by its
//!   device key over the session, both device ids and the fingerprint of
//!   the certificate it actually saw ([`crate::relay::layouts::direct_upgrade`]);
//! - the host consumes the token on first presentation, checks its
//!   binding, that the session is live and the device still active, and
//!   verifies the signature with its **own** certificate's fingerprint. A
//!   guest sent to another listener (a leaked token, a substituted
//!   address) fails there.
//!
//! The direct socket is then bound to the same logical session, with the
//! same caller identity and role as the relayed one. Any failure leaves
//! the session on the pipe (D8: `direct_wss` is advisory).
//!
//! Nothing here listens or probes on its own: the host offers candidates
//! only once a guest has a session, and the guest probes only the
//! candidates its host sent.

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::registry::{LogicalSession, SessionRegistry};
use super::signaling::Signaling;
use super::{SessionError, SessionTimings};
use crate::device_identity::DeviceIdentity;
use crate::relay::encoding::{b64, b64_decode_fixed, parse_uuid};
use crate::relay::layouts::{direct_upgrade, verify_device_signature};
use crate::transport::Transport;
use crate::transport::ws::{ConnectionResult, Timeouts, WebSocketTransport};

/// The in-session feature both hellos list to allow an upgrade (§10.5).
pub const DIRECT_WSS: &str = "direct_wss";
/// Control type of the candidate list (§11.1).
pub const DIRECT_CANDIDATES: &str = "direct_candidates";
/// Control type of the cutover notice on the pipe (§11.3).
pub const TRANSPORT_MOVED: &str = "transport_moved";
/// Most candidates in one `direct_candidates` (§11.1).
pub const MAX_CANDIDATES: usize = 8;
/// Direct events a guest buffers while it waits for `transport_moved`
/// (§11.3 step 3), as many as the host's event channel holds.
pub const GUEST_EVENT_BUFFER: usize = 4096;
/// Longest host name accepted in a candidate.
const MAX_HOST_LEN: usize = 253;

/// Which transport a logical session's traffic is on (§11.3). Phase 4
/// counters read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportPath {
    /// The relay's blind pipe, inside Noise.
    #[default]
    Pipe,
    /// The host's WSS listener, after a direct upgrade.
    Direct,
}

impl TransportPath {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pipe => "pipe",
            Self::Direct => "direct",
        }
    }
}

/// One address of the host's WSS listener.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// An IP literal or a DNS name.
    pub host: String,
    pub port: u16,
}

impl Candidate {
    /// The host as it goes in a URL (IPv6 literals in brackets).
    fn url_host(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }

    fn valid(&self) -> bool {
        !self.host.is_empty()
            && self.host.len() <= MAX_HOST_LEN
            && self.port != 0
            && self
                .host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '_'))
    }
}

/// Where the host's direct listener can be reached, and the fingerprint
/// of its certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectEndpoint {
    pub candidates: Vec<Candidate>,
    /// Raw SHA-256 of the listener's DER certificate.
    pub cert_fingerprint: [u8; 32],
}

/// What the acceptor needs to offer and verify direct upgrades.
#[derive(Clone)]
pub struct DirectContext {
    pub registry: Arc<SessionRegistry>,
    pub signaling: Arc<dyn Signaling>,
}

impl DirectContext {
    /// This host's device id (Ed25519 public key).
    pub fn host_device_id(&self) -> [u8; 32] {
        self.signaling.identity().public_identity().ed25519_public
    }
}

/// The host's direct listener, started on first use. `claudette-server`
/// implements it; a host without one never offers an upgrade.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait DirectOffer: Send + Sync + 'static {
    /// The listener's endpoint, starting it if it is not running. `None`
    /// when it cannot run (bind failed, no usable address): the session
    /// stays on the pipe.
    async fn endpoint(&self, ctx: &DirectContext) -> Option<DirectEndpoint>;
}

/// A one-time upgrade token. Its `Debug` never shows the bytes.
#[derive(Clone, PartialEq, Eq)]
pub struct UpgradeToken(pub [u8; 32]);

impl fmt::Debug for UpgradeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UpgradeToken(<redacted>)")
    }
}

/// Why a host refused a `relay_upgrade`. Logged only; the guest gets the
/// same `Authentication failed` as for any other credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeRefusal {
    /// Never minted, already used, or replaced by a newer one.
    UnknownToken,
    Expired,
    /// The token was minted for another session or device.
    WrongBinding,
    /// The session ended (or never existed).
    SessionGone,
    /// The guest device is no longer active in its account's pinned log.
    DeviceInactive,
    /// The proof does not verify under the guest's key with this host's
    /// certificate fingerprint.
    BadSignature,
    /// The `relay_upgrade` parameter is malformed.
    Malformed,
}

impl fmt::Display for UpgradeRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnknownToken => "unknown, used or replaced upgrade token",
            Self::Expired => "expired upgrade token",
            Self::WrongBinding => "upgrade token bound to another session or device",
            Self::SessionGone => "the session is no longer live",
            Self::DeviceInactive => "the guest device is not active",
            Self::BadSignature => "upgrade proof does not verify",
            Self::Malformed => "malformed relay_upgrade",
        })
    }
}

#[derive(Debug)]
struct Binding {
    session_id: Uuid,
    guest_device_id: [u8; 32],
    expires: Instant,
}

#[derive(Debug, Default)]
struct TokenState {
    /// Keyed by SHA-256 of the token, so the table holds no usable token.
    by_hash: HashMap<[u8; 32], Binding>,
    by_session: HashMap<Uuid, [u8; 32]>,
    /// Every token minted, raw, so tests can look for it on the wire.
    /// Test builds only.
    #[cfg(any(test, feature = "relay-test-support"))]
    minted: Vec<[u8; 32]>,
}

/// The host's live upgrade tokens: single use, short-lived, one per
/// session (a new one replaces the old, §11.1).
#[derive(Debug, Default)]
pub struct UpgradeTokens(Mutex<TokenState>);

fn token_hash(token: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(token).into()
}

impl UpgradeTokens {
    fn state(&self) -> std::sync::MutexGuard<'_, TokenState> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A fresh token for `session_id` and its guest device, valid for
    /// `ttl`. Any earlier token of the session stops working.
    pub fn mint(&self, session_id: Uuid, guest_device_id: [u8; 32], ttl: Duration) -> UpgradeToken {
        let token: [u8; 32] = rand::random();
        let hash = token_hash(&token);
        let now = Instant::now();
        let mut s = self.state();
        s.by_hash.retain(|_, b| b.expires > now);
        if let Some(old) = s.by_session.insert(session_id, hash) {
            s.by_hash.remove(&old);
        }
        s.by_hash.insert(
            hash,
            Binding {
                session_id,
                guest_device_id,
                expires: now + ttl,
            },
        );
        #[cfg(any(test, feature = "relay-test-support"))]
        s.minted.push(token);
        UpgradeToken(token)
    }

    /// Every token minted so far, raw (tests look for them on the wire).
    #[cfg(any(test, feature = "relay-test-support"))]
    pub fn minted(&self) -> Vec<[u8; 32]> {
        self.state().minted.clone()
    }

    /// Consume `token` and check it was minted for `session_id` and
    /// `device_id` and has not expired. A known token is used up by this
    /// call whatever the outcome.
    pub fn redeem(
        &self,
        token: &[u8; 32],
        session_id: &Uuid,
        device_id: &[u8; 32],
    ) -> Result<(), UpgradeRefusal> {
        let hash = token_hash(token);
        let mut s = self.state();
        let binding = s
            .by_hash
            .remove(&hash)
            .ok_or(UpgradeRefusal::UnknownToken)?;
        if s.by_session.get(&binding.session_id) == Some(&hash) {
            s.by_session.remove(&binding.session_id);
        }
        drop(s);
        if binding.expires <= Instant::now() {
            return Err(UpgradeRefusal::Expired);
        }
        if binding.session_id != *session_id || binding.guest_device_id != *device_id {
            return Err(UpgradeRefusal::WrongBinding);
        }
        Ok(())
    }

    /// Forget the token of a session that ended.
    pub fn revoke_session(&self, session_id: &Uuid) {
        let mut s = self.state();
        if let Some(hash) = s.by_session.remove(session_id) {
            s.by_hash.remove(&hash);
        }
    }

    /// Whether any token can still be redeemed. Expired ones are dropped.
    pub fn any_live(&self) -> bool {
        let now = Instant::now();
        let mut guard = self.state();
        let s = &mut *guard;
        s.by_hash.retain(|_, b| b.expires > now);
        let by_hash = &s.by_hash;
        s.by_session.retain(|_, h| by_hash.contains_key(h));
        !s.by_hash.is_empty()
    }

    /// Live tokens (tests).
    pub fn len(&self) -> usize {
        self.state().by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A `direct_candidates` control (§11.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectCandidates {
    pub candidates: Vec<Candidate>,
    pub cert_fingerprint: [u8; 32],
    pub token: UpgradeToken,
    pub expires_in: u64,
}

impl DirectCandidates {
    pub fn to_control(&self) -> Value {
        json!({
            "type": DIRECT_CANDIDATES,
            "candidates": self
                .candidates
                .iter()
                .map(|c| json!({"host": c.host, "port": c.port}))
                .collect::<Vec<_>>(),
            "cert_fingerprint": hex::encode(self.cert_fingerprint),
            "upgrade_token": b64(&self.token.0),
            "expires_in": self.expires_in,
        })
    }

    /// Parse and check a control from the host. Candidates past
    /// [`MAX_CANDIDATES`], or malformed ones, are refused.
    pub fn parse(v: &Value) -> Result<Self, SessionError> {
        let bad = |what: &str| SessionError::Protocol(format!("direct_candidates: {what}"));
        let list = v
            .get("candidates")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("no candidates"))?;
        if list.is_empty() || list.len() > MAX_CANDIDATES {
            return Err(bad("candidate count"));
        }
        let mut candidates = Vec::with_capacity(list.len());
        for c in list {
            let candidate = Candidate {
                host: c
                    .get("host")
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad("candidate host"))?
                    .to_string(),
                port: c
                    .get("port")
                    .and_then(Value::as_u64)
                    .and_then(|p| u16::try_from(p).ok())
                    .ok_or_else(|| bad("candidate port"))?,
            };
            if !candidate.valid() {
                return Err(bad("candidate"));
            }
            candidates.push(candidate);
        }
        let fp = v
            .get("cert_fingerprint")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("cert_fingerprint"))?;
        let cert_fingerprint = parse_fingerprint(fp).ok_or_else(|| bad("cert_fingerprint"))?;
        let token = v
            .get("upgrade_token")
            .and_then(Value::as_str)
            .and_then(|t| b64_decode_fixed::<32>("upgrade_token", t).ok())
            .ok_or_else(|| bad("upgrade_token"))?;
        let expires_in = v
            .get("expires_in")
            .and_then(Value::as_u64)
            .ok_or_else(|| bad("expires_in"))?;
        Ok(Self {
            candidates,
            cert_fingerprint,
            token: UpgradeToken(token),
            expires_in,
        })
    }
}

/// A lowercase or uppercase 64-digit hex SHA-256.
pub fn parse_fingerprint(hex_text: &str) -> Option<[u8; 32]> {
    if hex_text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    hex::decode_to_slice(hex_text, &mut out).ok()?;
    Some(out)
}

/// The `relay_upgrade` parameter of `authenticate` (§11.2).
#[derive(Clone, PartialEq, Eq)]
pub struct UpgradeRequest {
    pub token: [u8; 32],
    pub session_id: Uuid,
    pub device_id: [u8; 32],
    pub signature: [u8; 64],
}

impl fmt::Debug for UpgradeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpgradeRequest")
            .field("session_id", &self.session_id)
            .field("device_id", &b64(&self.device_id))
            .finish_non_exhaustive()
    }
}

impl UpgradeRequest {
    /// Sign an upgrade as `identity` (the guest) over the certificate
    /// fingerprint the guest's TLS handshake actually presented.
    pub fn sign(
        identity: &DeviceIdentity,
        token: &UpgradeToken,
        session_id: Uuid,
        host_device_id: &[u8; 32],
        seen_fingerprint: &[u8; 32],
    ) -> Self {
        let device_id = identity.public_identity().ed25519_public;
        let message = direct_upgrade(
            &token.0,
            &session_id,
            &device_id,
            host_device_id,
            seen_fingerprint,
        );
        Self {
            token: token.0,
            session_id,
            device_id,
            signature: identity.sign(&message),
        }
    }

    pub fn to_params(&self) -> Value {
        json!({
            "v": 1,
            "token": b64(&self.token),
            "session_id": self.session_id.to_string(),
            "device_id": b64(&self.device_id),
            "signature": b64(&self.signature),
        })
    }

    pub fn parse(v: &Value) -> Result<Self, UpgradeRefusal> {
        let field = |k: &str| v.get(k).and_then(Value::as_str);
        if v.get("v").and_then(Value::as_u64) != Some(1) {
            return Err(UpgradeRefusal::Malformed);
        }
        Ok(Self {
            token: field("token")
                .and_then(|t| b64_decode_fixed::<32>("token", t).ok())
                .ok_or(UpgradeRefusal::Malformed)?,
            session_id: field("session_id")
                .and_then(|s| parse_uuid("session_id", s).ok())
                .ok_or(UpgradeRefusal::Malformed)?,
            device_id: field("device_id")
                .and_then(|d| b64_decode_fixed::<32>("device_id", d).ok())
                .ok_or(UpgradeRefusal::Malformed)?,
            signature: field("signature")
                .and_then(|s| b64_decode_fixed::<64>("signature", s).ok())
                .ok_or(UpgradeRefusal::Malformed)?,
        })
    }
}

/// Host: check a `relay_upgrade` (§11.2) against this host's own
/// certificate fingerprint. The token is consumed first, whatever comes
/// after, so it is single use even when the proof fails.
pub fn verify_upgrade(
    ctx: &DirectContext,
    own_fingerprint: &[u8; 32],
    req: &UpgradeRequest,
) -> Result<Arc<LogicalSession>, UpgradeRefusal> {
    ctx.registry
        .upgrade_tokens()
        .redeem(&req.token, &req.session_id, &req.device_id)?;
    let session = ctx
        .registry
        .get(&req.session_id)
        .filter(|s| !s.is_ended())
        .ok_or(UpgradeRefusal::SessionGone)?;
    // An upgrade with a live token for a live session counts as an
    // attempt (#1130); the attach that follows counts its success.
    session.path_meter().upgrade_attempted();
    let checked = check_upgrade(ctx, own_fingerprint, req, &session);
    if checked.is_err() {
        session.path_meter().upgrade_failed();
    }
    checked.map(|()| session)
}

/// The checks of [`verify_upgrade`] after the token was redeemed.
fn check_upgrade(
    ctx: &DirectContext,
    own_fingerprint: &[u8; 32],
    req: &UpgradeRequest,
    session: &LogicalSession,
) -> Result<(), UpgradeRefusal> {
    // The device the session was created for, not the one the request
    // names (the token binding already matched them).
    let guest = session.guest.device_id;
    if guest != req.device_id {
        return Err(UpgradeRefusal::WrongBinding);
    }
    let active = ctx
        .signaling
        .pinned(session.guest.account_id)
        .is_some_and(|p| p.log().state().active_device(&guest).is_some());
    if !active {
        return Err(UpgradeRefusal::DeviceInactive);
    }
    let message = direct_upgrade(
        &req.token,
        &session.id,
        &guest,
        &ctx.host_device_id(),
        own_fingerprint,
    );
    verify_device_signature(&guest, &message, &req.signature)
        .map_err(|_| UpgradeRefusal::BadSignature)
}

/// Host: mint a token for `session` and build its `direct_candidates`.
pub fn offer_for(
    registry: &SessionRegistry,
    session: &LogicalSession,
    endpoint: &DirectEndpoint,
    ttl: Duration,
) -> DirectCandidates {
    let token = registry
        .upgrade_tokens()
        .mint(session.id, session.guest.device_id, ttl);
    DirectCandidates {
        candidates: endpoint
            .candidates
            .iter()
            .take(MAX_CANDIDATES)
            .cloned()
            .collect(),
        cert_fingerprint: endpoint.cert_fingerprint,
        token,
        expires_in: ttl.as_secs(),
    }
}

/// Whether a hello lists `feature`.
pub(crate) fn hello_has(hello: &Value, feature: &str) -> bool {
    hello
        .get("features")
        .and_then(Value::as_array)
        .is_some_and(|f| f.iter().any(|x| x.as_str() == Some(feature)))
}

#[cfg(any(test, feature = "relay-test-support"))]
static ALLOW_LOOPBACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Let guests probe a `127.0.0.1` candidate, for in-process tests whose
/// listener is on loopback. Test builds only: a shipped guest never
/// probes loopback.
#[cfg(any(test, feature = "relay-test-support"))]
pub fn allow_loopback_candidates(allow: bool) {
    ALLOW_LOOPBACK.store(allow, std::sync::atomic::Ordering::SeqCst);
}

fn loopback_allowed() -> bool {
    #[cfg(any(test, feature = "relay-test-support"))]
    {
        ALLOW_LOOPBACK.load(std::sync::atomic::Ordering::SeqCst)
    }
    #[cfg(not(any(test, feature = "relay-test-support")))]
    {
        false
    }
}

/// The candidates a guest probes. An address that cannot be another
/// machine on the network (loopback, link-local, unspecified, multicast
/// IP literals, IPv4-mapped forms included, and `localhost` names) is
/// dropped, so a host cannot point its guest at the guest's own services.
/// `allow_loopback` admits `127.0.0.1` only (tests).
pub fn probe_targets(candidates: &[Candidate], allow_loopback: bool) -> Vec<Candidate> {
    candidates
        .iter()
        .filter(
            |c| match c.host.parse::<IpAddr>().map(|ip| ip.to_canonical()) {
                Ok(_) if allow_loopback && c.host == "127.0.0.1" => true,
                Ok(ip) => {
                    let link_local = match ip {
                        IpAddr::V4(v4) => v4.is_link_local(),
                        IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
                    };
                    !(ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() || link_local)
                }
                Err(_) => {
                    let name = c.host.trim_end_matches('.').to_ascii_lowercase();
                    name != "localhost" && !name.ends_with(".localhost")
                }
            },
        )
        .cloned()
        .collect()
}

/// Guest: connect to every candidate at once with the fingerprint pinned;
/// the first that passes wins and the others are closed (§11.2).
async fn probe(offer: &DirectCandidates, timings: &SessionTimings) -> Option<ConnectionResult> {
    let targets = probe_targets(&offer.candidates, loopback_allowed());
    if targets.is_empty() {
        return None;
    }
    let expected = hex::encode(offer.cert_fingerprint);
    let mut set = tokio::task::JoinSet::new();
    for c in &targets {
        let host = c.url_host();
        let port = c.port;
        let expected = expected.clone();
        // The session's own request backstop and liveness, so a dead
        // direct socket is noticed as soon as a dead pipe would be.
        let timeouts = Timeouts {
            connect: timings.probe_connect,
            request: timings.request,
            liveness: timings.liveness,
            heartbeat: Timeouts::default().heartbeat.min(timings.liveness / 3),
        };
        set.spawn(async move {
            WebSocketTransport::connect_with(&host, port, Some(&expected), timeouts).await
        });
    }
    let mut winner = None;
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok(conn)) => {
                winner = Some(conn);
                break;
            }
            Ok(Err(e)) => {
                tracing::debug!(target: "claudette::relay", error = %e, "a direct candidate did not answer");
            }
            Err(_) => {}
        }
    }
    set.abort_all();
    while let Some(joined) = set.join_next().await {
        if let Ok(Ok(loser)) = joined {
            let _ = loser.transport.close().await;
        }
    }
    winner
}

/// A direct socket that authenticated as the guest's logical session,
/// with its event stream subscribed before `authenticate` was sent.
pub(crate) struct Upgraded {
    pub transport: WebSocketTransport,
    pub events: tokio::sync::broadcast::Receiver<crate::transport::ServerEvent>,
}

/// Guest: probe the candidates and authenticate the winner with a signed
/// upgrade proof, all within `probe_total`. Any failure is "no direct
/// path" and the session stays on the pipe.
pub(crate) async fn upgrade(
    identity: &DeviceIdentity,
    host_device_id: &[u8; 32],
    session_id: Uuid,
    offer: &DirectCandidates,
    timings: &SessionTimings,
) -> Result<Upgraded, String> {
    let deadline = tokio::time::Instant::now() + timings.probe_total;
    let conn = tokio::time::timeout_at(deadline, probe(offer, timings))
        .await
        .map_err(|_| "direct upgrade timed out".to_string())?
        .ok_or_else(|| "no direct candidate answered with the expected certificate".to_string())?;
    let result = tokio::time::timeout_at(
        deadline,
        authenticate(identity, host_device_id, session_id, offer, &conn),
    )
    .await
    .unwrap_or_else(|_| Err("direct upgrade timed out".to_string()));
    match result {
        Ok(events) => Ok(Upgraded {
            transport: conn.transport,
            events,
        }),
        Err(e) => {
            // Closed, not just dropped: the socket must not linger.
            let _ = conn.transport.close().await;
            Err(e)
        }
    }
}

async fn authenticate(
    identity: &DeviceIdentity,
    host_device_id: &[u8; 32],
    session_id: Uuid,
    offer: &DirectCandidates,
    conn: &ConnectionResult,
) -> Result<tokio::sync::broadcast::Receiver<crate::transport::ServerEvent>, String> {
    // What the handshake presented (already compared to the offer): the
    // proof binds the certificate actually seen.
    let seen = parse_fingerprint(&conn.cert_fingerprint)
        .ok_or_else(|| "unreadable certificate fingerprint".to_string())?;
    // Before `authenticate`, so no event sent right after the result is
    // missed.
    let events = conn.transport.event_stream();
    let proof = UpgradeRequest::sign(identity, &offer.token, session_id, host_device_id, &seen);
    let resp = conn
        .transport
        .send(json!({
            "method": "authenticate",
            "params": {"relay_upgrade": proof.to_params()},
        }))
        .await?;
    if resp.get("error").is_some() {
        return Err("the host refused the direct upgrade".into());
    }
    let named = resp
        .get("result")
        .and_then(|r| r.get("session_id"))
        .and_then(Value::as_str);
    if named != Some(session_id.to_string().as_str()) {
        return Err("the direct socket answered for another session".into());
    }
    Ok(events)
}
