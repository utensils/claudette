//! The relay client's error type. Every variant is typed so callers (the
//! session layer, the UI) can react to the protocol's error codes
//! (`relay/PROTOCOL.md` §16) without parsing strings.

use std::fmt;

use super::device_log::{LogError, TrustError};
use super::encoding::{EncodingError, OriginError};
use super::layouts::SignatureError;
use super::pins::FirstContact;
use crate::device_identity::IdentityError;

/// An error code the relay returned (HTTP body or Channels reply). Codes
/// this version does not know are kept as [`ErrorCode::Other`] and treated
/// as a generic failure (§3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErrorCode {
    UnsupportedVersion,
    InvalidRequest,
    InvalidInvite,
    InviteExpired,
    LoginExpired,
    SlowDown,
    TokenInvalid,
    TokenExpired,
    TokenRevoked,
    RefreshReused,
    PreEnrolmentOnly,
    LogNotEmpty,
    InvalidTicket,
    TicketExpired,
    DeviceKnown,
    EnrolmentMismatch,
    EnrolmentExpired,
    EnrolmentClosed,
    SeqConflict,
    DeviceLogInvalid,
    DeviceRevoked,
    NonceInvalid,
    SignatureInvalid,
    ClockSkew,
    UnauthorizedTopic,
    DeviceOffline,
    NotReachable,
    TooManyPending,
    TooManyPipes,
    QuotaExceeded,
    RateLimited,
    /// The relay has this feature switched off (HTTP 404).
    FeatureDisabled,
    /// The account already has the maximum of open enrolment tickets.
    TooManyTickets,
    /// The device may not do this (for example read another account's
    /// log).
    Unauthorized,
    /// Teams (§12, #1166): the account is already in the team.
    AlreadyMember,
    /// The account is in the maximum number of teams.
    TooManyTeams,
    /// The team has the maximum number of members.
    TeamFull,
    /// Too many open invites for the team or for the target account, or
    /// one is already open for this target in this team.
    TooManyInvites,
    Other(String),
}

impl ErrorCode {
    pub fn parse(code: &str) -> Self {
        match code {
            "unsupported_version" => Self::UnsupportedVersion,
            "invalid_request" => Self::InvalidRequest,
            "invalid_invite" => Self::InvalidInvite,
            "invite_expired" => Self::InviteExpired,
            "login_expired" => Self::LoginExpired,
            "slow_down" => Self::SlowDown,
            "token_invalid" => Self::TokenInvalid,
            "token_expired" => Self::TokenExpired,
            "token_revoked" => Self::TokenRevoked,
            "refresh_reused" => Self::RefreshReused,
            "pre_enrolment_only" => Self::PreEnrolmentOnly,
            "log_not_empty" => Self::LogNotEmpty,
            "invalid_ticket" => Self::InvalidTicket,
            "ticket_expired" => Self::TicketExpired,
            "device_known" => Self::DeviceKnown,
            "enrolment_mismatch" => Self::EnrolmentMismatch,
            "enrolment_expired" => Self::EnrolmentExpired,
            "enrolment_closed" => Self::EnrolmentClosed,
            "seq_conflict" => Self::SeqConflict,
            "device_log_invalid" => Self::DeviceLogInvalid,
            "device_revoked" => Self::DeviceRevoked,
            "nonce_invalid" => Self::NonceInvalid,
            "signature_invalid" => Self::SignatureInvalid,
            "clock_skew" => Self::ClockSkew,
            "unauthorized_topic" => Self::UnauthorizedTopic,
            "device_offline" => Self::DeviceOffline,
            "not_reachable" => Self::NotReachable,
            "too_many_pending" => Self::TooManyPending,
            "too_many_pipes" => Self::TooManyPipes,
            "quota_exceeded" => Self::QuotaExceeded,
            "rate_limited" => Self::RateLimited,
            "feature_disabled" => Self::FeatureDisabled,
            "too_many_tickets" => Self::TooManyTickets,
            "unauthorized" => Self::Unauthorized,
            "already_member" => Self::AlreadyMember,
            "too_many_teams" => Self::TooManyTeams,
            "team_full" => Self::TeamFull,
            "too_many_invites" => Self::TooManyInvites,
            other => Self::Other(other.to_string()),
        }
    }

    /// The wire spelling (§16), the inverse of [`ErrorCode::parse`].
    pub fn as_str(&self) -> &str {
        match self {
            Self::UnsupportedVersion => "unsupported_version",
            Self::InvalidRequest => "invalid_request",
            Self::InvalidInvite => "invalid_invite",
            Self::InviteExpired => "invite_expired",
            Self::LoginExpired => "login_expired",
            Self::SlowDown => "slow_down",
            Self::TokenInvalid => "token_invalid",
            Self::TokenExpired => "token_expired",
            Self::TokenRevoked => "token_revoked",
            Self::RefreshReused => "refresh_reused",
            Self::PreEnrolmentOnly => "pre_enrolment_only",
            Self::LogNotEmpty => "log_not_empty",
            Self::InvalidTicket => "invalid_ticket",
            Self::TicketExpired => "ticket_expired",
            Self::DeviceKnown => "device_known",
            Self::EnrolmentMismatch => "enrolment_mismatch",
            Self::EnrolmentExpired => "enrolment_expired",
            Self::EnrolmentClosed => "enrolment_closed",
            Self::SeqConflict => "seq_conflict",
            Self::DeviceLogInvalid => "device_log_invalid",
            Self::DeviceRevoked => "device_revoked",
            Self::NonceInvalid => "nonce_invalid",
            Self::SignatureInvalid => "signature_invalid",
            Self::ClockSkew => "clock_skew",
            Self::UnauthorizedTopic => "unauthorized_topic",
            Self::DeviceOffline => "device_offline",
            Self::NotReachable => "not_reachable",
            Self::TooManyPending => "too_many_pending",
            Self::TooManyPipes => "too_many_pipes",
            Self::QuotaExceeded => "quota_exceeded",
            Self::RateLimited => "rate_limited",
            Self::FeatureDisabled => "feature_disabled",
            Self::TooManyTickets => "too_many_tickets",
            Self::Unauthorized => "unauthorized",
            Self::AlreadyMember => "already_member",
            Self::TooManyTeams => "too_many_teams",
            Self::TeamFull => "team_full",
            Self::TooManyInvites => "too_many_invites",
            Self::Other(code) => code,
        }
    }

    /// True for the codes that mean "this access token cannot be used".
    pub fn is_token_failure(&self) -> bool {
        matches!(
            self,
            Self::TokenInvalid | Self::TokenExpired | Self::TokenRevoked
        )
    }
}

/// An error answer from the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    /// HTTP status, or `None` for a Channels reply.
    pub status: Option<u16>,
    pub code: ErrorCode,
    pub message: String,
    /// Seconds, with `429` / `rate_limited`.
    pub retry_after: Option<u64>,
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status {
            Some(s) => write!(f, "relay answered {s} {:?}: {}", self.code, self.message),
            None => write!(f, "relay refused ({:?}): {}", self.code, self.message),
        }
    }
}

/// Everything that can go wrong in the relay client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayError {
    /// `relay_url` is missing or not a valid relay origin.
    InvalidUrl(OriginError),
    /// The discovery document is missing, malformed or not a relay's.
    Discovery(String),
    /// The relay serves no protocol version this client supports (§3.3).
    Incompatible { relay_versions: Vec<u32> },
    /// The relay does not offer a feature this call needs (§3.2).
    FeatureDisabled(&'static str),
    /// Could not reach the relay, or the connection failed mid-request.
    Network(String),
    /// The relay answered with an error.
    Remote(RemoteError),
    /// The relay's answer did not match the protocol.
    Protocol(String),
    /// A value from the relay did not decode.
    Encoding(EncodingError),
    /// A signature from the relay or a peer did not verify.
    Signature(SignatureError),
    /// A device log was refused. See [`TrustError`].
    Trust(TrustError),
    /// A signed timestamp is outside ±120 s of this clock (`clock_skew`).
    ClockSkew { their_ms: u64, our_ms: u64 },
    /// A signed message does not match what it answers (wrong device,
    /// request, origin, enrolment or ticket).
    Mismatch(&'static str),
    /// An invite link names another fingerprint for its inviter than the
    /// one a redeem whose checks passed confirmed (#1256). Nothing was
    /// sent. Both are public account fingerprints; the user may forget
    /// the binding locally after comparing them out of band.
    FingerprintBound { bound: String, link: String },
    /// A team invite is being checked, or one failed and the team it may
    /// have joined is not quarantined yet: no team is created meanwhile
    /// (#1473). Nothing was sent.
    TeamCheckPending,
    /// The relay does not list the targeted invite being accepted, so the
    /// team it is for is not known (#1374). Nothing was sent.
    TeamInviteNotOpen,
    /// The user has not confirmed this team on this device (D105). Nothing
    /// was sent.
    TeamUnconfirmed,
    /// None of the teams to confirm waits for it any more (D105).
    TeamNotWaiting,
    /// This client does not do what was asked yet (not a relay's
    /// refusal, and not a failed check).
    Unsupported(&'static str),
    /// A connect request id was seen before (replay, §8.2).
    Replay,
    /// No usable tokens and the device is not enrolled: sign in again.
    SignInRequired,
    /// This call needs an enrolled device.
    NotEnrolled,
    /// This device was revoked from its account (`device_revoked`).
    DeviceRevoked,
    /// The user did not confirm a fingerprint comparison
    /// (`identity_changed`).
    NotConfirmed,
    /// A connect offer came from an account that is not pinned yet (§6.7
    /// first contact). Nothing was trusted. The contact carries the exact
    /// log the fingerprint was computed from; accepting it with
    /// [`super::RelayClient::trust_on_first_use`] pins that log and no
    /// other.
    FirstContact(Box<FirstContact>),
    /// The device identity could not be loaded or created.
    Identity(IdentityError),
    /// Token storage in the OS keychain failed.
    Keychain(String),
    /// The local database failed.
    Db(String),
    /// The control socket is not connected (or was shut down).
    NotConnected,
    /// A reply did not arrive in time.
    Timeout,
    /// The client was shut down.
    Closed,
}

impl RelayError {
    /// The §16 code to show for this error, where one applies.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Trust(t) => Some(t.code()),
            Self::ClockSkew { .. } => Some("clock_skew"),
            Self::DeviceRevoked => Some("device_revoked"),
            Self::Incompatible { .. } => Some("unsupported_version"),
            Self::Signature(_) => Some("signature_invalid"),
            Self::NotConfirmed => Some("identity_changed"),
            Self::FingerprintBound { .. } => Some("fingerprint_bound"),
            Self::TeamCheckPending => Some("team_check_pending"),
            Self::TeamInviteNotOpen => Some("team_invite_not_open"),
            Self::TeamUnconfirmed => Some("team_unconfirmed"),
            Self::TeamNotWaiting => Some("team_not_waiting"),
            _ => None,
        }
    }

    /// The relay could not be reached or did not answer: nothing about the
    /// request's outcome can be concluded.
    pub fn is_transport(&self) -> bool {
        matches!(
            self,
            Self::Network(_) | Self::Timeout | Self::NotConnected | Self::Closed
        )
    }

    pub(crate) fn remote_code(&self) -> Option<&ErrorCode> {
        match self {
            Self::Remote(r) => Some(&r.code),
            _ => None,
        }
    }
}

impl fmt::Display for RelayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(e) => write!(f, "relay URL: {e}"),
            Self::Discovery(m) => write!(f, "relay discovery: {m}"),
            Self::Incompatible { relay_versions } => write!(
                f,
                "This relay is not compatible with this version of Claudette \
                 (relay speaks protocol {relay_versions:?})"
            ),
            Self::FeatureDisabled(feat) => write!(f, "this relay does not offer {feat}"),
            Self::Network(m) => write!(f, "could not reach the relay: {m}"),
            Self::Remote(e) => e.fmt(f),
            Self::Protocol(m) => write!(f, "relay protocol error: {m}"),
            Self::Encoding(e) => write!(f, "relay sent an undecodable value: {e}"),
            Self::Signature(e) => write!(f, "signature check failed: {e}"),
            Self::Trust(e) => e.fmt(f),
            Self::ClockSkew { their_ms, our_ms } => write!(
                f,
                "clock skew: signed time {their_ms} differs from this clock ({our_ms}) by \
                 more than 120 s; check this computer's clock"
            ),
            Self::Mismatch(what) => write!(f, "signed message does not match: {what}"),
            Self::FingerprintBound { bound, link } => write!(
                f,
                "another fingerprint ({bound}) is already bound to this inviter; the link \
                 names {link}"
            ),
            Self::TeamCheckPending => f.write_str(
                "a team invite is still being checked with the relay; try again in a moment",
            ),
            Self::TeamInviteNotOpen => f.write_str("this team invite is no longer open"),
            Self::TeamUnconfirmed => f.write_str("confirm this team on this device first"),
            Self::TeamNotWaiting => f.write_str("this team is no longer waiting to be confirmed"),
            Self::Unsupported(what) => write!(f, "this client cannot {what} yet"),
            Self::Replay => f.write_str("connect request was replayed"),
            Self::SignInRequired => f.write_str("sign in to the relay again"),
            Self::NotEnrolled => f.write_str("this device is not enrolled with the relay"),
            Self::DeviceRevoked => f.write_str("this device was removed from its account"),
            Self::NotConfirmed => f.write_str("the fingerprint comparison was not confirmed"),
            Self::FirstContact(c) => write!(
                f,
                "{} ({}) has not been verified on this device",
                c.display_name.as_deref().unwrap_or("an account"),
                c.account_fingerprint
            ),
            Self::Identity(e) => write!(f, "device identity: {e}"),
            Self::Keychain(m) => write!(f, "relay tokens in the OS keychain: {m}"),
            Self::Db(m) => write!(f, "relay database: {m}"),
            Self::NotConnected => f.write_str("not connected to the relay"),
            Self::Timeout => f.write_str("the relay did not answer in time"),
            Self::Closed => f.write_str("the relay client was shut down"),
        }
    }
}

impl std::error::Error for RelayError {}

impl From<TrustError> for RelayError {
    fn from(e: TrustError) -> Self {
        Self::Trust(e)
    }
}

impl From<LogError> for RelayError {
    fn from(e: LogError) -> Self {
        Self::Trust(TrustError::Invalid(e))
    }
}

impl From<EncodingError> for RelayError {
    fn from(e: EncodingError) -> Self {
        Self::Encoding(e)
    }
}

impl From<SignatureError> for RelayError {
    fn from(e: SignatureError) -> Self {
        Self::Signature(e)
    }
}

impl From<IdentityError> for RelayError {
    fn from(e: IdentityError) -> Self {
        Self::Identity(e)
    }
}

impl From<OriginError> for RelayError {
    fn from(e: OriginError) -> Self {
        Self::InvalidUrl(e)
    }
}

#[cfg(test)]
mod tests {
    use super::ErrorCode;

    #[test]
    fn server_codes_parse_to_typed_variants() {
        assert_eq!(
            ErrorCode::parse("feature_disabled"),
            ErrorCode::FeatureDisabled
        );
        assert_eq!(
            ErrorCode::parse("too_many_tickets"),
            ErrorCode::TooManyTickets
        );
        assert_eq!(ErrorCode::parse("clock_skew"), ErrorCode::ClockSkew);
        assert_eq!(ErrorCode::parse("unauthorized"), ErrorCode::Unauthorized);
        assert_eq!(ErrorCode::parse("refresh_reused"), ErrorCode::RefreshReused);
        assert_eq!(ErrorCode::parse("already_member"), ErrorCode::AlreadyMember);
        assert_eq!(ErrorCode::parse("too_many_teams"), ErrorCode::TooManyTeams);
        assert_eq!(ErrorCode::parse("team_full"), ErrorCode::TeamFull);
        assert_eq!(
            ErrorCode::parse("too_many_invites"),
            ErrorCode::TooManyInvites
        );
        assert_eq!(
            ErrorCode::parse("brand_new_code"),
            ErrorCode::Other("brand_new_code".into())
        );
    }

    #[test]
    fn codes_round_trip_through_their_wire_spelling() {
        for code in [
            "invalid_invite",
            "login_expired",
            "ticket_expired",
            "device_known",
            "enrolment_expired",
            "device_revoked",
            "too_many_tickets",
            "rate_limited",
            "already_member",
            "too_many_teams",
            "team_full",
            "too_many_invites",
            "invite_expired",
            "brand_new_code",
        ] {
            assert_eq!(ErrorCode::parse(code).as_str(), code);
        }
    }
}
