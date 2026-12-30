//! What the relay UI shows: one serializable snapshot, rebuilt after
//! every change. It carries no secret: poll secrets, tokens, ticket
//! secrets and approved enrolments stay in [`super::RelayControl`].

use serde::Serialize;

use super::error::RelayUiError;
use crate::relay::channels::StopReason;
use crate::relay::discovery::Discovery;
use crate::relay::enrol::PendingEnrolment;
use crate::relay::{CreatedTicket, OwnDevice};

/// Where this device is in the relay lifecycle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayPhase {
    /// `relay_enabled` is off: nothing runs.
    #[default]
    Off,
    /// Enabled, but the client has not been started in this run (no
    /// keychain or network touched yet).
    NotStarted,
    /// The client is starting (discovery, device identity).
    Starting,
    /// Started, not signed in and not enrolled.
    SignedOut,
    /// An OIDC sign-in is waiting for the browser.
    SigningIn,
    /// Waiting for another device to approve this one.
    AwaitingApproval,
    /// Approved: the user must compare the account fingerprint.
    ConfirmAccount,
    /// Enrolled: connectable, own devices listed.
    Enrolled,
}

/// The control socket, as the UI shows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionView {
    #[default]
    Offline,
    Connecting,
    Connected,
    Reconnecting,
    /// The relay keeps refusing the socket for the same reason (#1169).
    /// The client retries slowly; turning the relay off and on tries again
    /// at once.
    Refused,
}

/// Why the control socket stopped for good, when the relay refused this
/// device rather than the app shutting it down. The UI shows it in
/// place of a bare "Offline".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StopView {
    DeviceRevoked,
    NotEnrolled,
    SignInRequired,
    Incompatible,
    /// Any other fatal socket-auth failure (logged in full).
    Other,
}

impl StopView {
    /// The view of a stop reason; `None` for the app's own shutdown.
    pub fn from_reason(reason: &StopReason) -> Option<Self> {
        match reason {
            StopReason::ShutDown => None,
            StopReason::DeviceRevoked => Some(Self::DeviceRevoked),
            StopReason::NotEnrolled => Some(Self::NotEnrolled),
            StopReason::SignInRequired => Some(Self::SignInRequired),
            StopReason::Incompatible => Some(Self::Incompatible),
            StopReason::Other { .. } => Some(Self::Other),
        }
    }
}

/// Why the UI should offer "Remove relay from this device" outright,
/// rather than only list it (#1426). It is an offer: the user confirms, and
/// nothing is deleted before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RemovalOffer {
    /// This device is out of its account (its verified log or this run's
    /// sign-out shows it), but its key or account data is still here.
    SignOutUnfinished,
    /// The relay says this device was removed, and the verified log here
    /// does not show it: a sign-out whose reply was lost, a removal by
    /// another device, or a relay that lies.
    Refused,
}

/// An enrolment ticket with the moment it expires, stamped when the
/// relay issued it, so every view counts down to the same instant.
#[derive(Debug, Clone, Serialize)]
pub struct TicketView {
    #[serde(flatten)]
    pub ticket: CreatedTicket,
    /// Unix time in milliseconds.
    pub expires_at_ms: u64,
}

/// The account this device is enrolled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AccountView {
    pub account_id: String,
    pub display_name: Option<String>,
    /// Six groups of five digits (§4.3).
    pub fingerprint: String,
}

/// A running OIDC sign-in. The poll secret stays in Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignInView {
    pub browser_url: String,
    pub user_code: String,
    pub expires_in: u64,
}

/// A running enrolment of this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EnrolmentView {
    pub enrolment_id: String,
    /// Set once approved, when the user must compare it with the
    /// approving device's screen.
    pub account_fingerprint: Option<String>,
    pub expires_in: u64,
}

/// The relay UI's snapshot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RelayStatus {
    pub enabled: bool,
    /// The saved relay URL (canonical origin), empty when unset.
    pub url: String,
    pub direct_connections: bool,
    /// This device holds own-account data (an own pin on any relay), so
    /// "Remove relay from this device" applies, even with the relay off
    /// or its client not running. Also true once the configured relay
    /// refused this device's key as `device_known`: only the removal, which
    /// replaces the key, gets such a device enrolled (#1160).
    pub local_account: bool,
    /// Set when the removal is the way out of the current state.
    pub removal_offer: Option<RemovalOffer>,
    pub phase: RelayPhase,
    /// The relay's capability document; `None` before the client started
    /// or while the relay is unreachable.
    pub relay: Option<Discovery>,
    pub device_id: Option<String>,
    pub device_fingerprint: Option<String>,
    pub account: Option<AccountView>,
    pub connection: ConnectionView,
    /// Why the socket stopped, if the relay refused this device.
    pub stop_reason: Option<StopView>,
    /// True while the socket is joined and the own device log checks out.
    pub ready: bool,
    /// Own devices (this one included) with presence.
    pub devices: Vec<OwnDevice>,
    /// Teams, team presence, pending invites and teammates (#1125). Holds
    /// no invite secret.
    pub teams: crate::relay::teams::TeamsSnapshot,
    pub sign_in: Option<SignInView>,
    pub enrolment: Option<EnrolmentView>,
    /// Devices asking to join, each to compare by fingerprint.
    pub requests: Vec<PendingEnrolment>,
    /// The enrolment ticket this device is showing, until it expires or
    /// a request made with it is answered.
    pub ticket: Option<TicketView>,
    /// The last failed operation or background flow.
    pub error: Option<RelayUiError>,
    /// Why the own device log is not trusted right now
    /// (`device_log_rollback`, `identity_changed`, ...).
    pub log_problem: Option<RelayUiError>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_view_hides_shutdown_and_keeps_refusals() {
        assert_eq!(StopView::from_reason(&StopReason::ShutDown), None);
        assert_eq!(
            StopView::from_reason(&StopReason::DeviceRevoked),
            Some(StopView::DeviceRevoked)
        );
        assert_eq!(
            StopView::from_reason(&StopReason::SignInRequired),
            Some(StopView::SignInRequired)
        );
        assert_eq!(
            StopView::from_reason(&StopReason::Incompatible),
            Some(StopView::Incompatible)
        );
        assert_eq!(
            StopView::from_reason(&StopReason::Other {
                message: "x".into()
            }),
            Some(StopView::Other)
        );
        assert_eq!(
            serde_json::to_value(StopView::SignInRequired).unwrap(),
            serde_json::json!("sign_in_required")
        );
        assert_eq!(
            serde_json::to_value(ConnectionView::Refused).unwrap(),
            serde_json::json!("refused")
        );
    }
}
