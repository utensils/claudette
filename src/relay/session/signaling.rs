//! The seam between the session layer and the relay's control plane.
//!
//! [`crate::relay::RelayClient`] implements [`Signaling`]; tests implement
//! it in process (signed requests and verified logs, but no relay), so
//! the connect flows and the session rules are tested without a server.

use std::sync::Arc;

use tokio::sync::broadcast;
use uuid::Uuid;

use super::pipe::{PipeEnd, PipeTimings, open_ws_pipe};
use crate::device_identity::DeviceIdentity;
use crate::relay::channels::ControlLink;
use crate::relay::client::AccountStatus;
use crate::relay::device_log::{ActiveDevice, Pin, TrustError};
use crate::relay::layouts::ConnectDecision;
use crate::relay::signaling::{
    ConnectAnswer, ConnectOffer, ConnectOutcome, PendingConnect, PipeReady, RelayEvent,
    VerifiedOffer,
};
use crate::relay::{RelayClient, RelayError};

/// A guest device's standing after re-validating its account's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestStatus {
    /// Active in a log that checks out against the pin.
    Active,
    /// Revoked (or never added) in a log that checks out.
    Revoked,
    /// The relay serves the account under another root (§6.7). Its
    /// sessions end, but the relay alone said so: work they started is
    /// left running, as after a rollback.
    IdentityChanged,
    /// This device no longer pins the account: no grant holds.
    NotPinned,
    /// The log could not be fetched or did not check out this time. Live
    /// sessions continue and the check is retried; missing data never
    /// grants anything new (§11.5).
    Unknown(String),
}

/// The outcome of checking the log head a peer reported in its `hello`
/// (§6.6, §10.5) against this device's pin for the peer's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerHead {
    /// At or behind the pin, and the same entry there.
    Current,
    /// Newer than the pin; the log was fetched and the pin advanced to
    /// (at least) that head. Live sessions of the account must be
    /// re-checked.
    Advanced,
    /// The relay will not serve a log that reaches the peer's head, or
    /// serves another entry at that seq, or serves a log that does not
    /// verify (`device_log_rollback`).
    Rollback(String),
    /// The account is not pinned here. Only the connecting session is
    /// refused.
    IdentityChanged(String),
    /// The relay serves the account's log under another root than the
    /// pinned one (§6.7): no session of the account is covered by a
    /// verified identity any more, and the relay withholds the head the
    /// peer reported. Refused as a rollback (`device_log_rollback`): the
    /// untrusted relay decides what it serves, so this must not count as
    /// access taken away, which stops the agents a guest started.
    RootChanged(String),
    /// The log could not be fetched (network or transport failure). The
    /// session is refused with `device_log_unavailable` (missing log data
    /// never grants anything), but nothing else is concluded.
    Unavailable(String),
}

impl PeerHead {
    /// Whether the session that reported the head may go on.
    pub fn allows_session(&self) -> bool {
        matches!(self, Self::Current | Self::Advanced)
    }

    /// The reason a refused session ends with (`session_ended`, and the
    /// guest's [`super::SessionError::PeerLog`]).
    pub fn refusal_reason(&self) -> Option<&'static str> {
        match self {
            Self::Current | Self::Advanced => None,
            Self::Rollback(_) | Self::RootChanged(_) => {
                Some(super::end_reason::DEVICE_LOG_ROLLBACK)
            }
            Self::Unavailable(_) => Some(super::end_reason::DEVICE_LOG_UNAVAILABLE),
            Self::IdentityChanged(_) => Some(super::end_reason::ACCESS_REVOKED),
        }
    }
}

/// Check a reported head against `pin`, re-fetching the log through
/// `refetch` when the head is newer or differs (§6.6: "a peer that learns
/// a head the relay will not serve treats it as a rollback").
pub(crate) async fn check_head_with<F, Fut>(
    pin: Option<Pin>,
    seq: u64,
    hash: [u8; 32],
    refetch: F,
) -> PeerHead
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<Pin, RelayError>>,
{
    let Some(pin) = pin else {
        return PeerHead::IdentityChanged("the peer's account is not pinned".into());
    };
    if pin.check_reported_head(seq, &hash) == Ok(false) {
        return PeerHead::Current;
    }
    // Newer than the pin, or another entry at a pinned seq: fetch again.
    // A pin never rewrites an entry it holds, so the second case can only
    // end as a rollback or an identity change, which the fetch tells
    // apart.
    match refetch().await {
        Ok(next) => match next.check_reported_head(seq, &hash) {
            Ok(false) if next.head() != pin.head() => PeerHead::Advanced,
            Ok(false) => PeerHead::Current,
            Ok(true) => PeerHead::Rollback(format!(
                "the peer reported entry {seq}; the relay serves up to {}",
                next.head().0
            )),
            Err(e) => PeerHead::Rollback(e.to_string()),
        },
        Err(RelayError::Trust(e @ (TrustError::Rollback { .. } | TrustError::Fork { .. }))) => {
            PeerHead::Rollback(e.to_string())
        }
        Err(RelayError::Trust(e @ TrustError::IdentityChanged { .. })) => {
            PeerHead::RootChanged(e.to_string())
        }
        Err(e @ RelayError::Mismatch(_)) => PeerHead::IdentityChanged(e.to_string()),
        // The relay answered with a log that breaks §6.3, does not reach
        // back to the pin or is another account's: fail closed as for a rollback (#1168). Only a
        // fetch that failed concludes nothing about the relay (D54).
        Err(RelayError::Trust(
            e @ (TrustError::Invalid(_) | TrustError::Gap { .. } | TrustError::WrongAccount),
        )) => PeerHead::Rollback(e.to_string()),
        Err(e) => PeerHead::Unavailable(e.to_string()),
    }
}

/// What the connect flows need from the relay client.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait Signaling: Send + Sync + 'static {
    /// Typed relay events. Subscribe before sending a request whose answer
    /// you wait for.
    fn events(&self) -> broadcast::Receiver<RelayEvent>;
    /// This device's own control socket, with the relay's close code once
    /// it is down. `None` when there is no socket to watch.
    async fn control_link(&self) -> Option<ControlLink> {
        None
    }
    /// This device's identity (its X25519 secret is the Noise static).
    fn identity(&self) -> Arc<DeviceIdentity>;
    /// The own account's pin, for the `head` in `hello`. `None` when this
    /// device is not enrolled; an error when the pin could not be read.
    fn own_pin(&self) -> Result<Option<Pin>, RelayError>;
    async fn verify_offer(&self, offer: &ConnectOffer) -> Result<VerifiedOffer, RelayError>;
    async fn respond_to_offer(
        &self,
        offer: &VerifiedOffer,
        decision: ConnectDecision,
    ) -> Result<(), RelayError>;
    async fn send_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError>;
    /// Ask a device of another account (phase 2: a person who shared a
    /// machine), as [`Self::send_connect_request`] does for an own device.
    ///
    /// Preconditions, which an implementation checks itself rather than
    /// trusting the caller: `host_account` is pinned on this device, its
    /// pin has been refreshed against the relay's current log (so a
    /// revoked or replaced device is not reached), and `host_device_id`
    /// is active in that refreshed log. Clients that cannot yet reach
    /// other accounts refuse with [`RelayError::Unsupported`]. The real
    /// relay client also requires the device to be shared with a team of
    /// this account (#1125).
    async fn send_contact_connect_request(
        &self,
        host_account: Uuid,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        let _ = (host_account, host_device_id, resume_session_id);
        Err(RelayError::Unsupported(
            "connect to another account's devices",
        ))
    }
    async fn cancel_connect(&self, pending: &PendingConnect) -> Result<(), RelayError>;
    fn verify_connect_answer(
        &self,
        answer: &ConnectAnswer,
        pending: &PendingConnect,
    ) -> Result<ConnectOutcome, RelayError>;
    /// The host device from the own verified log (its X25519 key).
    fn host_device(&self, host_device_id: &[u8; 32]) -> Result<ActiveDevice, RelayError>;
    /// Re-validate a guest device against its account's log.
    async fn guest_status(&self, account_id: Uuid, device_id: [u8; 32]) -> GuestStatus;
    /// Check the head a peer of `account_id` reported in `hello` against
    /// the pin, fetching the log when it is newer (§6.6, §10.5).
    async fn check_peer_head(&self, account_id: Uuid, seq: u64, hash: [u8; 32]) -> PeerHead;
    /// The stored pin of `account_id` (own or another account), without
    /// fetching.
    fn pinned(&self, account_id: Uuid) -> Option<Pin>;
    /// The pinned head of `account_id`, if pinned.
    fn pinned_head(&self, account_id: Uuid) -> Option<(u64, [u8; 32])> {
        self.pinned(account_id).map(|p| p.head())
    }
    /// Open the pipe a `pipe_ready` names.
    async fn open_pipe(&self, ready: &PipeReady) -> Result<PipeEnd, RelayError>;
    /// Whether the relay's discovery document advertises `direct_wss`
    /// (§3.2, §11.1). Advisory (D8): a relay that hides it only keeps
    /// sessions on the pipe.
    fn direct_wss_advertised(&self) -> bool {
        true
    }
}

#[async_trait::async_trait]
impl Signaling for RelayClient {
    fn events(&self) -> broadcast::Receiver<RelayEvent> {
        RelayClient::events(self)
    }

    async fn control_link(&self) -> Option<ControlLink> {
        self.channels().await.ok().map(|c| c.link())
    }

    fn identity(&self) -> Arc<DeviceIdentity> {
        RelayClient::identity(self)
    }

    fn own_pin(&self) -> Result<Option<Pin>, RelayError> {
        RelayClient::own_pin(self)
    }

    async fn verify_offer(&self, offer: &ConnectOffer) -> Result<VerifiedOffer, RelayError> {
        RelayClient::verify_offer(self, offer).await
    }

    async fn respond_to_offer(
        &self,
        offer: &VerifiedOffer,
        decision: ConnectDecision,
    ) -> Result<(), RelayError> {
        RelayClient::respond_to_offer(self, offer, decision).await
    }

    async fn send_connect_request(
        &self,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        RelayClient::send_connect_request(self, host_device_id, resume_session_id).await
    }

    async fn send_contact_connect_request(
        &self,
        host_account: Uuid,
        host_device_id: [u8; 32],
        resume_session_id: Option<Uuid>,
    ) -> Result<PendingConnect, RelayError> {
        RelayClient::send_contact_connect_request(
            self,
            host_account,
            host_device_id,
            resume_session_id,
        )
        .await
    }

    async fn cancel_connect(&self, pending: &PendingConnect) -> Result<(), RelayError> {
        RelayClient::cancel_connect(self, pending).await
    }

    fn verify_connect_answer(
        &self,
        answer: &ConnectAnswer,
        pending: &PendingConnect,
    ) -> Result<ConnectOutcome, RelayError> {
        RelayClient::verify_connect_answer(self, answer, pending)
    }

    fn host_device(&self, host_device_id: &[u8; 32]) -> Result<ActiveDevice, RelayError> {
        let pin = RelayClient::own_pin(self)?.ok_or(RelayError::NotEnrolled)?;
        Ok(pin.require_active(host_device_id)?.clone())
    }

    async fn guest_status(&self, account_id: Uuid, device_id: [u8; 32]) -> GuestStatus {
        match self.check_account(account_id).await {
            Ok(AccountStatus::Pinned(pin)) => {
                if pin.log().state().active_device(&device_id).is_some() {
                    GuestStatus::Active
                } else {
                    GuestStatus::Revoked
                }
            }
            Ok(AccountStatus::FirstContact(_)) => GuestStatus::NotPinned,
            Err(RelayError::Trust(TrustError::IdentityChanged { .. })) => {
                GuestStatus::IdentityChanged
            }
            Err(e) => GuestStatus::Unknown(e.to_string()),
        }
    }

    async fn check_peer_head(&self, account_id: Uuid, seq: u64, hash: [u8; 32]) -> PeerHead {
        let pin = RelayClient::pin(self, account_id).ok().flatten();
        let own = self.own_account() == Some(account_id);
        check_head_with(pin, seq, hash, || async move {
            if own {
                self.refresh_own_log().await
            } else {
                match self.check_account(account_id).await? {
                    AccountStatus::Pinned(pin) => Ok(pin),
                    AccountStatus::FirstContact(_) => {
                        Err(RelayError::Mismatch("account not pinned"))
                    }
                }
            }
        })
        .await
    }

    fn pinned(&self, account_id: Uuid) -> Option<Pin> {
        RelayClient::pin(self, account_id).ok().flatten()
    }

    fn direct_wss_advertised(&self) -> bool {
        self.discovery().is_some_and(|d| d.features.direct_wss)
    }

    async fn open_pipe(&self, ready: &PipeReady) -> Result<PipeEnd, RelayError> {
        let version = self.discovery().map_or(1, |d| d.version);
        ready.validate(self.origin(), version)?;
        open_ws_pipe(&ready.url, &ready.ticket, PipeTimings::default()).await
    }
}
