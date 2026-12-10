//! Signed binary layouts of protocol v1 other than device-log records
//! (those live in [`super::device_log`]): socket auth (§7.2), token
//! operations (§5.4), enrolment requests (§6.4), connect request and
//! response (§8.2, §8.3), the Noise prologue (§10.2), the direct
//! upgrade proof (§11.2) and the team invite record (§12.3).
//!
//! Every layout is built with [`LayoutWriter`] and parsed with
//! [`LayoutReader`]; the section 19 test vectors pin each one byte for
//! byte.

use std::fmt;

use ed25519_dalek::VerifyingKey;
use uuid::Uuid;

use super::encoding::{EncodingError, LayoutReader, LayoutWriter, MAX_ORIGIN_LEN, RelayOrigin};

pub const SOCKET_AUTH_LABEL: &str = "socket-auth";
pub const TOKEN_OP_LABEL: &str = "token-op";
pub const ENROL_REQUEST_LABEL: &str = "enrol-request";
pub const CONNECT_REQUEST_LABEL: &str = "connect-request";
pub const CONNECT_RESPONSE_LABEL: &str = "connect-response";
pub const NOISE_PROLOGUE_LABEL: &str = "noise-prologue";
pub const DIRECT_UPGRADE_LABEL: &str = "direct-upgrade";
pub const TEAM_INVITE_LABEL: &str = "team-invite";

/// Why a device signature was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureError {
    /// The public key is not a valid Ed25519 point, or is small-order.
    WeakKey,
    /// `verify_strict` rejected the signature.
    Invalid,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WeakKey => f.write_str("invalid or weak Ed25519 public key"),
            Self::Invalid => f.write_str("signature does not verify"),
        }
    }
}

impl std::error::Error for SignatureError {}

/// Verify `signature` over `message` under the Ed25519 key `device_id`
/// with `verify_strict`, rejecting weak keys first (§2.3, §4.1).
pub fn verify_device_signature(
    device_id: &[u8; 32],
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), SignatureError> {
    let key = VerifyingKey::from_bytes(device_id).map_err(|_| SignatureError::WeakKey)?;
    if key.is_weak() {
        return Err(SignatureError::WeakKey);
    }
    let sig = ed25519_dalek::Signature::from_bytes(signature);
    key.verify_strict(message, &sig)
        .map_err(|_| SignatureError::Invalid)
}

/// `socket_auth` (§7.2).
pub fn socket_auth(
    origin: &RelayOrigin,
    nonce: &[u8; 32],
    account_id: &Uuid,
    device_id: &[u8; 32],
) -> Vec<u8> {
    LayoutWriter::new(SOCKET_AUTH_LABEL)
        .str16(origin.as_str())
        .bytes(nonce)
        .uuid(account_id)
        .bytes(device_id)
        .finish()
}

/// `op` of a `token_op` (§5.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenOpKind {
    IssueTokens = 1,
    RevokeAllDevices = 2,
}

/// `token_op` (§5.4).
pub fn token_op(
    op: TokenOpKind,
    origin: &RelayOrigin,
    nonce: &[u8; 32],
    account_id: &Uuid,
    device_id: &[u8; 32],
) -> Vec<u8> {
    LayoutWriter::new(TOKEN_OP_LABEL)
        .u8(op as u8)
        .str16(origin.as_str())
        .bytes(nonce)
        .uuid(account_id)
        .bytes(device_id)
        .finish()
}

/// `enrol_request` (§6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolRequest {
    pub relay_origin: String,
    pub issued_at: u64,
    /// The account for sign-in enrolment; nil when redeeming a ticket.
    pub account_id: Uuid,
    /// SHA-256 of the ticket code or secret; zero for sign-in enrolment.
    pub ticket_hash: [u8; 32],
    pub device_id: [u8; 32],
    pub x25519_pub: [u8; 32],
}

impl EnrolRequest {
    pub fn to_bytes(&self) -> Vec<u8> {
        LayoutWriter::new(ENROL_REQUEST_LABEL)
            .str16(&self.relay_origin)
            .u64(self.issued_at)
            .uuid(&self.account_id)
            .bytes(&self.ticket_hash)
            .bytes(&self.device_id)
            .bytes(&self.x25519_pub)
            .finish()
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, ENROL_REQUEST_LABEL)?;
        let out = Self {
            relay_origin: r.str16("relay_origin", 1, MAX_ORIGIN_LEN)?,
            issued_at: r.u64("issued_at")?,
            account_id: r.uuid("account_id")?,
            ticket_hash: r.array("ticket_hash")?,
            device_id: r.array("device_id")?,
            x25519_pub: r.array("x25519_pub")?,
        };
        r.finish()?;
        Ok(out)
    }
}

/// `connect_request` (§8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectRequest {
    pub relay_origin: String,
    pub request_id: Uuid,
    pub issued_at: u64,
    pub guest_account_id: Uuid,
    pub guest_device_id: [u8; 32],
    pub host_device_id: [u8; 32],
    /// `None` is encoded as 16 zero bytes (a new session).
    pub resume_session_id: Option<Uuid>,
}

impl ConnectRequest {
    pub fn to_bytes(&self) -> Vec<u8> {
        LayoutWriter::new(CONNECT_REQUEST_LABEL)
            .str16(&self.relay_origin)
            .uuid(&self.request_id)
            .u64(self.issued_at)
            .uuid(&self.guest_account_id)
            .bytes(&self.guest_device_id)
            .bytes(&self.host_device_id)
            .uuid(&self.resume_session_id.unwrap_or(Uuid::nil()))
            .finish()
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, CONNECT_REQUEST_LABEL)?;
        let relay_origin = r.str16("relay_origin", 1, MAX_ORIGIN_LEN)?;
        let request_id = r.uuid("request_id")?;
        let issued_at = r.u64("issued_at")?;
        let guest_account_id = r.uuid("guest_account_id")?;
        let guest_device_id = r.array("guest_device_id")?;
        let host_device_id = r.array("host_device_id")?;
        let resume = r.uuid("resume_session_id")?;
        r.finish()?;
        Ok(Self {
            relay_origin,
            request_id,
            issued_at,
            guest_account_id,
            guest_device_id,
            host_device_id,
            resume_session_id: (!resume.is_nil()).then_some(resume),
        })
    }
}

/// Why a host denied a connect request (§8.3 `deny_reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    NoAccess,
    Busy,
    UserDeclined,
    ResumeUnknown,
    /// A reason a newer host defines. Shown as a generic denial.
    Other(u8),
}

impl DenyReason {
    fn to_u8(self) -> u8 {
        match self {
            Self::NoAccess => 1,
            Self::Busy => 2,
            Self::UserDeclined => 3,
            Self::ResumeUnknown => 4,
            Self::Other(n) => n,
        }
    }

    fn from_u8(n: u8) -> Self {
        match n {
            1 => Self::NoAccess,
            2 => Self::Busy,
            3 => Self::UserDeclined,
            4 => Self::ResumeUnknown,
            n => Self::Other(n),
        }
    }
}

/// The host's decision in a connect response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectDecision {
    Accept { session_id: Uuid },
    Deny(DenyReason),
}

/// `connect_response` (§8.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectResponse {
    pub relay_origin: String,
    pub request_id: Uuid,
    pub issued_at: u64,
    pub host_device_id: [u8; 32],
    pub guest_device_id: [u8; 32],
    pub decision: ConnectDecision,
}

impl ConnectResponse {
    pub fn to_bytes(&self) -> Vec<u8> {
        let (decision, reason, session) = match self.decision {
            ConnectDecision::Accept { session_id } => (1u8, 0u8, session_id),
            ConnectDecision::Deny(r) => (2u8, r.to_u8(), Uuid::nil()),
        };
        LayoutWriter::new(CONNECT_RESPONSE_LABEL)
            .str16(&self.relay_origin)
            .uuid(&self.request_id)
            .u64(self.issued_at)
            .bytes(&self.host_device_id)
            .bytes(&self.guest_device_id)
            .u8(decision)
            .u8(reason)
            .uuid(&session)
            .finish()
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, CONNECT_RESPONSE_LABEL)?;
        let relay_origin = r.str16("relay_origin", 1, MAX_ORIGIN_LEN)?;
        let request_id = r.uuid("request_id")?;
        let issued_at = r.u64("issued_at")?;
        let host_device_id = r.array("host_device_id")?;
        let guest_device_id = r.array("guest_device_id")?;
        let decision = r.u8("decision")?;
        let reason = r.u8("deny_reason")?;
        let session_id = r.uuid("session_id")?;
        r.finish()?;
        let decision = match (decision, reason) {
            (1, 0) if !session_id.is_nil() => ConnectDecision::Accept { session_id },
            (1, _) => {
                return Err(EncodingError::UnknownValue {
                    field: "deny_reason",
                    value: u64::from(reason),
                });
            }
            (2, r) if r != 0 && session_id.is_nil() => {
                ConnectDecision::Deny(DenyReason::from_u8(r))
            }
            (2, _) => {
                return Err(EncodingError::UnknownValue {
                    field: "session_id",
                    value: 0,
                });
            }
            (d, _) => {
                return Err(EncodingError::UnknownValue {
                    field: "decision",
                    value: u64::from(d),
                });
            }
        };
        Ok(Self {
            relay_origin,
            request_id,
            issued_at,
            host_device_id,
            guest_device_id,
            decision,
        })
    }
}

/// The Noise prologue (§10.2), 146 bytes. Consumed by the session layer
/// (#1119); built here so the layout and its vector live with the others.
pub fn noise_prologue(
    pipe_id: &Uuid,
    request_id: &Uuid,
    session_id: &Uuid,
    guest_device_id: &[u8; 32],
    host_device_id: &[u8; 32],
) -> Vec<u8> {
    LayoutWriter::new(NOISE_PROLOGUE_LABEL)
        .uuid(pipe_id)
        .uuid(request_id)
        .uuid(session_id)
        .bytes(guest_device_id)
        .bytes(host_device_id)
        .finish()
}

/// The direct upgrade proof (§11.2), 178 bytes. Consumed by the direct
/// upgrade issue (#1120).
pub fn direct_upgrade(
    upgrade_token: &[u8; 32],
    session_id: &Uuid,
    guest_device_id: &[u8; 32],
    host_device_id: &[u8; 32],
    cert_fingerprint: &[u8; 32],
) -> Vec<u8> {
    LayoutWriter::new(DIRECT_UPGRADE_LABEL)
        .bytes(upgrade_token)
        .uuid(session_id)
        .bytes(guest_device_id)
        .bytes(host_device_id)
        .bytes(cert_fingerprint)
        .finish()
}

/// Who may redeem a team invite (§12.3). On the wire, exactly one of
/// `target_account_id` (16 zero bytes for a link) and `secret_hash` (32
/// zero bytes for a targeted invite) is set; a record with neither or both
/// does not parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteAudience {
    /// A link invite: whoever holds the secret whose SHA-256 this is.
    Link { secret_hash: [u8; 32] },
    /// A targeted invite: this account only, redeemed without a secret.
    Account(Uuid),
}

/// `team_invite` (§12.3), signed by the inviter's device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamInviteRecord {
    pub relay_origin: String,
    pub invite_id: Uuid,
    pub team_id: Uuid,
    pub inviter_account_id: Uuid,
    pub inviter_device_id: [u8; 32],
    pub audience: InviteAudience,
    pub expires_at: u64,
}

impl TeamInviteRecord {
    pub fn to_bytes(&self) -> Vec<u8> {
        let (target, secret_hash) = match self.audience {
            InviteAudience::Link { secret_hash } => (Uuid::nil(), secret_hash),
            InviteAudience::Account(a) => (a, [0; 32]),
        };
        LayoutWriter::new(TEAM_INVITE_LABEL)
            .str16(&self.relay_origin)
            .uuid(&self.invite_id)
            .uuid(&self.team_id)
            .uuid(&self.inviter_account_id)
            .bytes(&self.inviter_device_id)
            .uuid(&target)
            .bytes(&secret_hash)
            .u64(self.expires_at)
            .finish()
    }

    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, TEAM_INVITE_LABEL)?;
        let relay_origin = r.str16("relay_origin", 1, MAX_ORIGIN_LEN)?;
        let invite_id = r.uuid("invite_id")?;
        let team_id = r.uuid("team_id")?;
        let inviter_account_id = r.uuid("inviter_account_id")?;
        let inviter_device_id = r.array("inviter_device_id")?;
        let target = r.uuid("target_account_id")?;
        let secret_hash: [u8; 32] = r.array("secret_hash")?;
        let expires_at = r.u64("expires_at")?;
        r.finish()?;
        let audience = match (target.is_nil(), secret_hash == [0; 32]) {
            (true, false) => InviteAudience::Link { secret_hash },
            (false, true) => InviteAudience::Account(target),
            // Neither or both: the relay refuses these too.
            _ => {
                return Err(EncodingError::UnknownValue {
                    field: "target_account_id",
                    value: 0,
                });
            }
        };
        Ok(Self {
            relay_origin,
            invite_id,
            team_id,
            inviter_account_id,
            inviter_device_id,
            audience,
            expires_at,
        })
    }
}
