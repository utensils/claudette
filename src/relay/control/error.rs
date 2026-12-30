//! Errors the relay UI shows: a stable `code` the frontend localizes,
//! and the English `message` it falls back to.

use serde::Serialize;

use crate::relay::RelayError;
use crate::relay::device_log::TrustError;
use crate::relay::layouts::DenyReason;
use crate::relay::session::SessionError;

/// An error for the UI. `code` is a §16 code where one applies
/// (`invalid_invite`, `device_log_rollback`, ...), a session end reason
/// (`access_revoked`, `device_log_unavailable`, ...), or one of the
/// client-side codes below. Unknown codes show `message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RelayUiError {
    pub code: String,
    pub message: String,
    /// For a log whose fingerprint contradicts the one a link bound (or
    /// named): both, for the user to compare and, if the person really
    /// changed identity, forget the binding (#1268). Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fingerprints: Option<Box<ErrorFingerprints>>,
    /// For an account the relay serves under another root than the pinned
    /// one (§6.7): both account fingerprints, for the user to read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity: Option<Box<IdentityFingerprints>>,
    /// For `share_unconfirmed`: the send that may be live, for the UI to
    /// offer withdrawing it. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_id: Option<String>,
}

/// The two fingerprints a refused link binding is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ErrorFingerprints {
    /// The fingerprint a link bound or named.
    pub bound: String,
    /// The fingerprint of the log the relay served.
    pub served: String,
}

/// The two identities of an account whose root changed (§6.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IdentityFingerprints {
    /// The identity this device verified before.
    pub pinned: String,
    /// The identity the relay presents now.
    pub presented: String,
}

impl RelayUiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            fingerprints: None,
            identity: None,
            send_id: None,
        }
    }
}

impl std::fmt::Display for RelayUiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RelayUiError {}

/// Client-side codes (not sent by a relay).
pub mod code {
    pub const RELAY_DISABLED: &str = "relay_disabled";
    pub const INVALID_URL: &str = "invalid_url";
    pub const NOT_A_RELAY: &str = "not_a_relay";
    pub const UNREACHABLE: &str = "unreachable";
    pub const FEATURE_DISABLED: &str = "feature_disabled";
    pub const PROTOCOL: &str = "protocol_error";
    pub const MISMATCH: &str = "mismatch";
    pub const SIGN_IN_REQUIRED: &str = "sign_in_required";
    pub const NOT_ENROLLED: &str = "not_enrolled";
    pub const FIRST_CONTACT: &str = "first_contact";
    pub const KEYCHAIN: &str = "keychain";
    /// The relay was removed from this device, but the keychain refused to
    /// delete its key or tokens there (#1417). A notice: the removal is done.
    pub const KEYCHAIN_ITEM_LEFT: &str = "keychain_item_left";
    pub const DATABASE: &str = "database";
    pub const NOT_CONNECTED: &str = "not_connected";
    pub const TIMEOUT: &str = "timeout";
    pub const CLOSED: &str = "closed";
    pub const LOGIN_DENIED: &str = "login_denied";
    pub const ENROLMENT_DENIED: &str = "enrolment_denied";
    pub const NO_PENDING_FLOW: &str = "no_pending_flow";
    pub const UNKNOWN_REQUEST: &str = "unknown_request";
    pub const UNKNOWN_DEVICE: &str = "unknown_device";
    pub const HANDSHAKE_FAILED: &str = "handshake_failed";
    pub const CONNECT_DENIED: &str = "connect_denied";
    pub const HOST_BUSY: &str = "host_busy";
    pub const CANCELLED: &str = "connect_cancelled";
    /// A command argument the UI should never send (an unknown revoke
    /// reason).
    pub const INVALID_REQUEST: &str = "invalid_request";
    /// An enrolment request no longer matches the one the user compared.
    pub const REQUEST_CHANGED: &str = "request_changed";
    /// A role above Viewer for chosen workspaces or repositories (D67).
    pub const SCOPED_ROLE_TOO_HIGH: &str = "scoped_role_too_high";
    /// Person grants (#1126, #1268): see [`crate::relay::grants::GrantError`].
    pub const NOT_PINNED: &str = "not_pinned";
    pub const OWN_ACCOUNT: &str = "own_account";
    pub const GRANT_FINGERPRINT_MISMATCH: &str = "grant_fingerprint_mismatch";
    pub const NO_GRANT: &str = "no_grant";
    pub const NO_PROPOSAL: &str = "no_proposal";
    pub const PROPOSAL_EXPIRED: &str = "proposal_expired";
    pub const PROPOSAL_WRONG_PERSON: &str = "proposal_wrong_person";
    pub const PROPOSAL_NOT_IN_TEAM: &str = "proposal_not_in_team";
    pub const PROPOSAL_EXISTING_MEMBER: &str = "proposal_existing_member";
    /// "Forget this binding" (D74): the typed fingerprint is the link's,
    /// and the relay serves another key.
    pub const SERVED_KEY_DIFFERS: &str = "served_key_differs";
    /// "Forget this binding" (D74): the typed fingerprint is not the one
    /// the relay serves.
    pub const FINGERPRINT_NOT_SERVED: &str = "fingerprint_not_served";
}

impl From<crate::relay::grants::GrantError> for RelayUiError {
    fn from(e: crate::relay::grants::GrantError) -> Self {
        use crate::relay::grants::GrantError as G;
        let c = match &e {
            G::NotPinned => code::NOT_PINNED,
            G::OwnAccount => code::OWN_ACCOUNT,
            G::EmptyScope | G::UnknownTarget(_) => code::INVALID_REQUEST,
            G::FingerprintMismatch => code::GRANT_FINGERPRINT_MISMATCH,
            G::NoGrant => code::NO_GRANT,
            G::NoProposal(_) => code::NO_PROPOSAL,
            G::ProposalExpired => code::PROPOSAL_EXPIRED,
            G::ScopedRoleTooHigh(_) => code::SCOPED_ROLE_TOO_HIGH,
            G::WrongPerson => code::PROPOSAL_WRONG_PERSON,
            G::NotInTeam => code::PROPOSAL_NOT_IN_TEAM,
            G::ExistingMember => code::PROPOSAL_EXISTING_MEMBER,
            G::Db(_) => code::DATABASE,
        };
        Self::new(c, e.to_string())
    }
}

impl From<RelayError> for RelayUiError {
    fn from(e: RelayError) -> Self {
        let message = e.to_string();
        let c: String = match &e {
            RelayError::InvalidUrl(_) => code::INVALID_URL.into(),
            RelayError::Discovery(_) => code::NOT_A_RELAY.into(),
            RelayError::FeatureDisabled(_) | RelayError::Unsupported(_) => {
                code::FEATURE_DISABLED.into()
            }
            RelayError::Network(_) => code::UNREACHABLE.into(),
            RelayError::Remote(r) => r.code.as_str().to_string(),
            RelayError::Protocol(_) | RelayError::Encoding(_) | RelayError::Replay => {
                code::PROTOCOL.into()
            }
            RelayError::Mismatch(_) => code::MISMATCH.into(),
            RelayError::SignInRequired => code::SIGN_IN_REQUIRED.into(),
            RelayError::NotEnrolled => code::NOT_ENROLLED.into(),
            RelayError::FirstContact(_) => code::FIRST_CONTACT.into(),
            RelayError::Identity(_) | RelayError::Keychain(_) => code::KEYCHAIN.into(),
            RelayError::Db(_) => code::DATABASE.into(),
            RelayError::NotConnected => code::NOT_CONNECTED.into(),
            RelayError::Timeout => code::TIMEOUT.into(),
            RelayError::Closed => code::CLOSED.into(),
            // Trust, clock skew, revoked, incompatible, signature, not
            // confirmed: the §16 code.
            other => other.code().unwrap_or(code::PROTOCOL).to_string(),
        };
        let fingerprints = match &e {
            RelayError::Trust(TrustError::FingerprintMismatch { expected, actual }) => {
                Some(Box::new(ErrorFingerprints {
                    bound: crate::relay::device_log::format_fingerprint(expected),
                    served: crate::relay::device_log::format_fingerprint(actual),
                }))
            }
            _ => None,
        };
        let identity = match &e {
            RelayError::Trust(TrustError::IdentityChanged {
                pinned_fingerprint,
                served_fingerprint,
                ..
            }) => Some(Box::new(IdentityFingerprints {
                pinned: pinned_fingerprint.clone(),
                presented: served_fingerprint.clone(),
            })),
            _ => None,
        };
        Self {
            code: c,
            message,
            fingerprints,
            identity,
            send_id: None,
        }
    }
}

impl From<SessionError> for RelayUiError {
    fn from(e: SessionError) -> Self {
        let message = e.to_string();
        let c: String = match e {
            SessionError::Relay(inner) => return inner.into(),
            SessionError::Handshake(_) | SessionError::HandshakeTimeout => {
                code::HANDSHAKE_FAILED.into()
            }
            SessionError::PipeClosed | SessionError::Closed => code::CLOSED.into(),
            SessionError::Timeout(_) => code::TIMEOUT.into(),
            SessionError::Denied(DenyReason::Busy) => code::HOST_BUSY.into(),
            SessionError::Denied(_) => code::CONNECT_DENIED.into(),
            SessionError::Cancelled(_) => code::CANCELLED.into(),
            // `device_log_rollback`, `device_log_unavailable`,
            // `access_revoked`: the reason is the code.
            SessionError::PeerLog { reason, .. } => reason.to_string(),
            // A host's `session_ended` reason before its hello.
            SessionError::Ended(reason) => reason,
            SessionError::MessageTooLarge
            | SessionError::UnknownFrame(_)
            | SessionError::Protocol(_) => code::PROTOCOL.into(),
        };
        Self {
            code: c,
            message,
            fingerprints: None,
            identity: None,
            send_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::device_log::TrustError;
    use crate::relay::error::{ErrorCode, RemoteError};

    #[test]
    fn relay_codes_pass_through() {
        let e = RelayError::Remote(RemoteError {
            status: Some(400),
            code: ErrorCode::InvalidInvite,
            message: "bad".into(),
            retry_after: None,
        });
        assert_eq!(RelayUiError::from(e).code, "invalid_invite");
    }

    #[test]
    fn rollbacks_and_unavailable_logs_keep_their_codes() {
        let e = RelayError::Trust(TrustError::Rollback {
            pinned_seq: 3,
            served_seq: Some(1),
        });
        assert_eq!(RelayUiError::from(e).code, "device_log_rollback");
        let e = SessionError::PeerLog {
            reason: "device_log_unavailable",
            detail: "offline".into(),
        };
        assert_eq!(RelayUiError::from(e).code, "device_log_unavailable");
        let e = SessionError::Ended("device_log_rollback".into());
        assert_eq!(RelayUiError::from(e).code, "device_log_rollback");
    }

    #[test]
    fn session_errors_unwrap_relay_errors() {
        let e = SessionError::Relay(RelayError::Network("down".into()));
        assert_eq!(RelayUiError::from(e).code, code::UNREACHABLE);
        assert_eq!(
            RelayUiError::from(SessionError::Denied(DenyReason::Busy)).code,
            code::HOST_BUSY
        );
    }
}
