//! Team invites (`relay/PROTOCOL.md` §12.3): the signed `team-invite`
//! record this device makes, the link that carries a link invite's secret
//! and the inviter's account fingerprint, and the checks a redeemed invite
//! must pass before anything about the inviter is trusted.
//!
//! The link secret is 32 bytes from the OS CSPRNG. It lives only in the
//! link returned to the user once ([`CreatedInvite::url`], a redacted
//! [`Secret`]) and in the [`InviteLink`] parsed from it (zeroized on drop,
//! redacted in `Debug`). It is never logged or stored; the relay keeps
//! only its SHA-256.

use std::fmt;

use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::device_identity::DeviceIdentity;
use crate::relay::device_log::{VerifiedLog, check_fingerprint, fingerprint_digits};
use crate::relay::encoding::{
    CLOCK_SKEW_MS, RelayOrigin, b64, b64_decode, b64_decode_fixed, parse_uuid,
};
use crate::relay::error::RelayError;
use crate::relay::http::Secret;
use crate::relay::layouts::{InviteAudience, TeamInviteRecord, verify_device_signature};

use super::wire::Inviter;

/// How long a new invite lasts. §12.3 caps a link at 7 days and #1166
/// applies the same cap to targeted invites; the relay allows the 120 s
/// clock skew on top, so this is accepted from any clock it would accept.
pub const INVITE_TTL_MS: u64 = 7 * 24 * 3600 * 1000;

/// A link invite as the recipient pastes it (§12.3). Version 2:
/// `https://<relay>/i/<invite_id>#v=2&k=<secret>&fp=<30 digits>&a=<inviter
/// account id>&t=<team id>`. A version 1 link (no `v`) has only `k` and
/// `fp`; it still parses, and is redeemed on the stricter path (D71).
pub struct InviteLink {
    pub origin: RelayOrigin,
    pub invite_id: Uuid,
    secret: Zeroizing<[u8; 32]>,
    /// The inviter's account fingerprint, 30 digits without spaces.
    pub inviter_fingerprint: String,
    /// The account `fp` belongs to (version 2). Bound before redeeming, so
    /// the relay cannot point the fingerprint at another account.
    pub inviter_account_id: Option<Uuid>,
    /// The team the invite is for (version 2).
    pub team_id: Option<Uuid>,
}

/// The link format this client writes.
pub const INVITE_LINK_VERSION: u32 = 2;

impl fmt::Debug for InviteLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteLink")
            .field("origin", &self.origin)
            .field("invite_id", &self.invite_id)
            .field("secret", &"<redacted>")
            .field("inviter_fingerprint", &self.inviter_fingerprint)
            .field("inviter_account_id", &self.inviter_account_id)
            .field("team_id", &self.team_id)
            .finish()
    }
}

fn not_a_link(why: &str) -> RelayError {
    // Never echo the input: it may hold the secret.
    RelayError::Protocol(format!("not a team invite link: {why}"))
}

impl InviteLink {
    /// Parse a pasted link. A link without the `fp` fingerprint is
    /// refused: it is what authenticates the inviter (§12.3), so there is
    /// no fallback to an unverified first contact.
    pub fn parse(text: &str) -> Result<Self, RelayError> {
        let url = url::Url::parse(text.trim()).map_err(|_| not_a_link("not a URL"))?;
        let origin = RelayOrigin::parse(&url.origin().ascii_serialization())
            .map_err(|_| not_a_link("not a relay origin"))?;
        let id = url
            .path()
            .strip_prefix("/i/")
            .ok_or_else(|| not_a_link("path"))?;
        let invite_id = parse_uuid("invite_id", id).map_err(|_| not_a_link("invite id"))?;
        if url.query().is_some() {
            return Err(not_a_link("unexpected query"));
        }
        let fragment = url.fragment().ok_or_else(|| not_a_link("no fragment"))?;
        let (mut v, mut k, mut fp, mut a, mut t) = (None, None, None, None, None);
        for (key, val) in url::form_urlencoded::parse(fragment.as_bytes()) {
            let slot = match key.as_ref() {
                "v" => &mut v,
                "k" => &mut k,
                "fp" => &mut fp,
                "a" => &mut a,
                "t" => &mut t,
                _ => continue,
            };
            if slot.is_some() {
                return Err(not_a_link("repeated field"));
            }
            *slot = Some(Zeroizing::new(val.into_owned()));
        }
        let k = k.ok_or_else(|| not_a_link("no secret"))?;
        let secret =
            Zeroizing::new(b64_decode_fixed::<32>("k", &k).map_err(|_| not_a_link("secret"))?);
        let fp = fp.ok_or_else(|| not_a_link("no inviter fingerprint"))?;
        if fp.len() != 30 || !fp.bytes().all(|b| b.is_ascii_digit()) {
            return Err(not_a_link("inviter fingerprint"));
        }
        let uuid = |field: &'static str, val: Option<Zeroizing<String>>| {
            let val = val.ok_or_else(|| not_a_link(field))?;
            parse_uuid(field, &val).map_err(|_| not_a_link(field))
        };
        let (inviter_account_id, team_id) = match v.as_deref().map(String::as_str) {
            // Version 1: `a` and `t` are not part of it, so they are not read.
            None => (None, None),
            Some("2") => (Some(uuid("inviter account", a)?), Some(uuid("team", t)?)),
            Some(_) => return Err(not_a_link("unsupported version")),
        };
        Ok(Self {
            origin,
            invite_id,
            secret,
            inviter_fingerprint: fp.to_string(),
            inviter_account_id,
            team_id,
        })
    }

    pub(crate) fn secret(&self) -> &[u8; 32] {
        &self.secret
    }

    /// The link text. It holds the secret: show it to the user once.
    pub fn url(&self) -> Secret {
        let k = Zeroizing::new(b64(&self.secret[..]));
        let base = format!("{}/i/{}", self.origin.as_str(), self.invite_id);
        Secret::new(match (self.inviter_account_id, self.team_id) {
            (Some(a), Some(t)) => format!(
                "{base}#v={INVITE_LINK_VERSION}&k={}&fp={}&a={a}&t={t}",
                k.as_str(),
                self.inviter_fingerprint
            ),
            _ => format!("{base}#k={}&fp={}", k.as_str(), self.inviter_fingerprint),
        })
    }
}

/// An invite this device created and the relay stored.
#[derive(Debug, Clone, serde::Serialize)]
pub struct CreatedInvite {
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub invite_id: Uuid,
    #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
    pub team_id: Uuid,
    /// The link to send, for a link invite (it holds the secret; never
    /// log it). `None` for a targeted invite, which reaches its account
    /// through the relay.
    pub url: Option<Secret>,
    /// Unix time in milliseconds.
    pub expires_at: u64,
}

/// A signed invite, ready for `team_invite_create`.
pub(crate) struct NewInvite {
    pub record: TeamInviteRecord,
    pub payload: Value,
    pub link: Option<InviteLink>,
}

/// Make and sign an invite. `target` is `None` for a link invite, whose
/// secret is drawn here; `account_fingerprint` is the inviter's account
/// fingerprint (its root, not this device) for the link.
pub(crate) fn new_invite(
    identity: &DeviceIdentity,
    origin: &RelayOrigin,
    team_id: Uuid,
    inviter_account_id: Uuid,
    account_fingerprint: &str,
    target: Option<Uuid>,
    now_ms: u64,
) -> NewInvite {
    let invite_id = Uuid::new_v4();
    let (audience, link) = match target {
        Some(account) => (InviteAudience::Account(account), None),
        None => {
            let mut secret = Zeroizing::new([0u8; 32]);
            rand::rngs::OsRng.fill_bytes(&mut secret[..]);
            let secret_hash: [u8; 32] = Sha256::digest(&secret[..]).into();
            (
                InviteAudience::Link { secret_hash },
                Some(InviteLink {
                    origin: origin.clone(),
                    invite_id,
                    secret,
                    inviter_fingerprint: fingerprint_digits(account_fingerprint),
                    inviter_account_id: Some(inviter_account_id),
                    team_id: Some(team_id),
                }),
            )
        }
    };
    let record = TeamInviteRecord {
        relay_origin: origin.as_str().to_string(),
        invite_id,
        team_id,
        inviter_account_id,
        inviter_device_id: identity.public_identity().ed25519_public,
        audience,
        expires_at: now_ms.saturating_add(INVITE_TTL_MS),
    };
    let bytes = record.to_bytes();
    let signature = identity.sign(&bytes);
    let payload = json!({
        "team_id": team_id.to_string(),
        "target_account_id": target.map(|t| t.to_string()),
        "invite": b64(&bytes),
        "signature": b64(&signature),
    });
    NewInvite {
        record,
        payload,
        link,
    }
}

/// The `team_invite_redeem` reply.
#[derive(Debug, Clone)]
pub(crate) struct RedeemReply {
    pub team_id: Uuid,
    pub name: String,
    pub record: Vec<u8>,
    pub signature: [u8; 64],
    pub inviter: Inviter,
}

impl RedeemReply {
    pub fn parse(v: &Value) -> Result<Self, RelayError> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
        let invite = v.get("invite").cloned().unwrap_or_default();
        let inv = |k: &str| invite.get(k).and_then(Value::as_str).unwrap_or_default();
        let inviter = v.get("inviter").cloned().unwrap_or_default();
        let who = |k: &str| inviter.get(k).and_then(Value::as_str).unwrap_or_default();
        Ok(Self {
            team_id: parse_uuid("team_id", s("team_id"))?,
            name: s("name").to_string(),
            record: b64_decode("invite.record", inv("record"))?,
            signature: b64_decode_fixed("invite.signature", inv("signature"))?,
            inviter: Inviter {
                account_id: parse_uuid("inviter.account_id", who("account_id"))?,
                display_name: who("display_name").to_string(),
            },
        })
    }
}

/// How this device redeemed an invite.
pub(crate) enum Redeemed<'a> {
    Link(&'a InviteLink),
    Targeted(Uuid),
}

impl Redeemed<'_> {
    fn invite_id(&self) -> Uuid {
        match self {
            Self::Link(l) => l.invite_id,
            Self::Targeted(id) => *id,
        }
    }
}

/// The checks on a redeemed invite that need no inviter log: the record
/// parses exactly, is for this relay, this invite, the team the relay
/// named and the inviter it named; and either its secret hash is the
/// SHA-256 of the link's secret, or it targets this account. A version 2
/// link also names the inviter account and the team, which both the record
/// and the reply must match. The record must not have expired (`now`, with
/// the clock skew allowance of §2.5).
pub(crate) fn check_redeemed_record(
    reply: &RedeemReply,
    how: &Redeemed<'_>,
    origin: &RelayOrigin,
    own_account: Uuid,
    now: u64,
) -> Result<TeamInviteRecord, RelayError> {
    let rec = TeamInviteRecord::parse(&reply.record)?;
    check_not_expired(&rec, now)?;
    if let Redeemed::Link(link) = how {
        if link
            .inviter_account_id
            .is_some_and(|a| a != rec.inviter_account_id || a != reply.inviter.account_id)
        {
            return Err(RelayError::Mismatch(
                "team invite inviter is not the link's",
            ));
        }
        if link
            .team_id
            .is_some_and(|t| t != rec.team_id || t != reply.team_id)
        {
            return Err(RelayError::Mismatch("team invite team is not the link's"));
        }
    }
    if rec.relay_origin != origin.as_str() {
        return Err(RelayError::Mismatch("team invite is for another relay"));
    }
    if rec.invite_id != how.invite_id() {
        return Err(RelayError::Mismatch("team invite id"));
    }
    if rec.team_id != reply.team_id {
        return Err(RelayError::Mismatch("team invite team"));
    }
    if rec.inviter_account_id != reply.inviter.account_id {
        return Err(RelayError::Mismatch("team invite inviter"));
    }
    match (&rec.audience, how) {
        (InviteAudience::Link { secret_hash }, Redeemed::Link(link)) => {
            let hash: [u8; 32] = Sha256::digest(link.secret()).into();
            if hash != *secret_hash {
                return Err(RelayError::Mismatch("team invite secret"));
            }
        }
        (InviteAudience::Account(target), Redeemed::Targeted(_)) if *target == own_account => {}
        _ => return Err(RelayError::Mismatch("team invite audience")),
    }
    Ok(rec)
}

/// An invite is refused once `expires_at` plus the clock skew allowance
/// (§2.5, as the relay allows it) has passed. The relay enforces this too;
/// the client does not rely on it.
fn check_not_expired(rec: &TeamInviteRecord, now: u64) -> Result<(), RelayError> {
    if rec.expires_at.saturating_add(CLOCK_SKEW_MS) < now {
        return Err(RelayError::Mismatch("team invite expired"));
    }
    Ok(())
}

/// The checks against the inviter's verified log, in §12.3's order: the
/// account fingerprint the link carries (a hard failure), then the
/// record's signature under `inviter_device_id`, which must be active in
/// that log. `expected_fingerprint` is `None` for a targeted invite, whose
/// inviter is then a first contact or already pinned.
pub(crate) fn check_inviter(
    rec: &TeamInviteRecord,
    record: &[u8],
    signature: &[u8; 64],
    inviter_log: &VerifiedLog,
    expected_fingerprint: Option<&str>,
    now: u64,
) -> Result<(), RelayError> {
    check_not_expired(rec, now)?;
    if inviter_log.account_id() != rec.inviter_account_id {
        return Err(RelayError::Mismatch("team invite inviter log"));
    }
    if let Some(fp) = expected_fingerprint {
        check_fingerprint(fp, &inviter_log.account_fingerprint())?;
    }
    if inviter_log
        .state()
        .active_device(&rec.inviter_device_id)
        .is_none()
    {
        return Err(crate::relay::device_log::TrustError::DeviceNotActive {
            device_id: rec.inviter_device_id,
        }
        .into());
    }
    verify_device_signature(&rec.inviter_device_id, record, signature)?;
    Ok(())
}
