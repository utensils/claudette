//! Sharing documents with people and with this account's other devices
//! through the relay mailbox (`relay/PROTOCOL.md` §21, issue #1282, D76 to
//! D82, D85, D86).
//!
//! - [`api`]: the mailbox endpoints.
//! - [`sending`]: recipients (D78), sealing, posting, splitting, the
//!   retry rule, withdraw and the sent list.
//! - [`incoming`]: the worker that fetches, checks, opens and stores
//!   received items.
//! - [`records`]: the local share threads, sent items and replay records.
//!
//! Received documents themselves live in
//! [`crate::documents::received`], which needs no relay client.
//!
//! Sharing is local-only (D79): the app's `relay_doc_*` commands are the
//! only callers, and they are never reachable remotely, over the CLI or by
//! an agent. Nothing here runs at launch: the worker starts with the
//! control socket of a started client ([`super::RelayClient::connect`]).
//!
//! Item ids, share ids, titles and HTML never appear in a log, an error or
//! an event.

pub mod api;
pub mod incoming;
pub mod records;
pub mod sending;

use std::fmt;
use std::path::Path;

pub use incoming::{DocumentReceived, MailboxState};
pub use records::{SendRow, ShareTarget};
pub use sending::{
    DEFAULT_EXPIRY_SECONDS, MissedRecipient, RecipientView, SendView, Shared, SharesList, Withdrawn,
};

use super::RelayClient;
use super::error::RelayError;
use crate::documents::error::DocumentError;
use crate::relay::mailbox::SealError;

/// The mailbox as this relay offers it (§3.2, §21.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailboxConfig {
    pub item_max_bytes: u64,
    /// Recipient devices per item.
    pub max_recipients: usize,
    pub max_expiry_seconds: u64,
}

/// Why a share, a withdraw or a listing failed. `Display` is fixed text:
/// no id, title or HTML.
#[derive(Debug)]
pub enum ShareError {
    Relay(RelayError),
    /// The local document or version could not be read.
    Document(DocumentError),
    /// The expiry is 0 or above what the relay accepts.
    Expiry {
        max_seconds: u64,
    },
    /// The sealed document is larger than the relay accepts.
    TooLarge,
    Seal(SealError),
    InvalidTarget(&'static str),
    /// No such send of this account on this relay.
    NotFound,
}

impl ShareError {
    /// A stable code for the UI.
    pub fn code(&self) -> String {
        match self {
            Self::Relay(RelayError::FeatureDisabled(_)) => "feature_disabled".into(),
            Self::Relay(RelayError::NotConnected) => "not_connected".into(),
            Self::Relay(RelayError::NotEnrolled) => "not_enrolled".into(),
            Self::Relay(RelayError::Remote(r)) => r.code.as_str().to_string(),
            Self::Relay(e) if e.is_transport() => "network".into(),
            Self::Relay(_) => "relay_error".into(),
            Self::Document(DocumentError::NotFound { .. }) => "document_not_found".into(),
            Self::Document(DocumentError::VersionNotFound { .. }) => "version_not_found".into(),
            Self::Document(_) => "document_error".into(),
            Self::Expiry { .. } => "invalid_expiry".into(),
            Self::TooLarge | Self::Seal(SealError::TooLarge) => "too_large".into(),
            Self::Seal(_) => "invalid_document".into(),
            Self::InvalidTarget(_) => "invalid_target".into(),
            Self::NotFound => "not_found".into(),
        }
    }
}

impl fmt::Display for ShareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Relay(RelayError::FeatureDisabled(_)) => {
                f.write_str("this relay does not offer sharing")
            }
            Self::Relay(RelayError::Remote(r)) => {
                write!(f, "the relay refused: {}", r.code.as_str())
            }
            Self::Relay(e) if e.is_transport() => f.write_str("the relay could not be reached"),
            Self::Relay(RelayError::NotEnrolled) => f.write_str("this device is not enrolled"),
            Self::Relay(_) => f.write_str("the relay request failed"),
            Self::Document(DocumentError::NotFound { .. }) => f.write_str("no such document"),
            Self::Document(DocumentError::VersionNotFound { .. }) => {
                f.write_str("no such document version")
            }
            Self::Document(_) => f.write_str("the document could not be read"),
            Self::Expiry { max_seconds } => write!(
                f,
                "the expiry must be between 1 second and {} days",
                max_seconds / 86_400
            ),
            Self::TooLarge | Self::Seal(SealError::TooLarge) => {
                f.write_str("the document is too large to share through this relay")
            }
            Self::Seal(e) => write!(f, "the document cannot be shared: {e}"),
            Self::InvalidTarget(why) => f.write_str(why),
            Self::NotFound => f.write_str("no such share"),
        }
    }
}

impl std::error::Error for ShareError {}

impl RelayClient {
    /// The mailbox on this relay, or `None` when the app hides sharing:
    /// the relay has not been reached yet, its `mailbox` flag is off, or
    /// its origin is too long for phase 3 (§3.2). Cached discovery only.
    pub fn mailbox_config(&self) -> Option<MailboxConfig> {
        let d = self.discovery()?;
        d.mailbox_usable(self.origin())
            .then(|| config_of(&d.limits))
    }

    /// [`Self::mailbox_config`], fetching discovery if the client started
    /// offline; `FeatureDisabled("mailbox")` when sharing is off.
    pub async fn require_mailbox(&self) -> Result<MailboxConfig, RelayError> {
        let d = self.inner.ensure_discovery().await?;
        if !d.mailbox_usable(self.origin()) {
            return Err(RelayError::FeatureDisabled("mailbox"));
        }
        Ok(config_of(&d.limits))
    }

    /// Documents received from now on.
    pub fn received_documents(&self) -> tokio::sync::broadcast::Receiver<DocumentReceived> {
        self.inner.mailbox.subscribe()
    }

    /// The mailbox worker's state (tests and the control).
    pub fn mailbox(&self) -> &MailboxState {
        &self.inner.mailbox
    }

    /// Share one version (`None`: the current one) of a local document
    /// with `target` (§21.3). Needs a connected client.
    pub async fn share_document(
        &self,
        db_path: &Path,
        documents_root: &Path,
        document_id: &str,
        version: Option<u32>,
        target: ShareTarget,
        expires_in_seconds: Option<u64>,
    ) -> Result<Shared, ShareError> {
        sending::share(
            self,
            sending::SendSpec {
                db_path,
                documents_root,
                document_id,
                version,
                target,
                expires_in_seconds,
            },
        )
        .await
    }

    /// Withdraw a send: every item of it the relay still holds. A copy a
    /// recipient already fetched cannot be recalled.
    pub async fn withdraw_share(
        &self,
        db_path: &Path,
        send_id: &str,
    ) -> Result<Withdrawn, ShareError> {
        sending::withdraw(self, db_path, send_id).await
    }

    /// This device's sends on this relay, with what the relay still holds.
    pub async fn shares(&self, db_path: &Path) -> Result<SharesList, ShareError> {
        sending::list(self, db_path).await
    }
}

fn config_of(limits: &super::discovery::Limits) -> MailboxConfig {
    MailboxConfig {
        item_max_bytes: limits.mailbox_item_max_bytes,
        max_recipients: limits.mailbox_max_recipients as usize,
        max_expiry_seconds: limits.mailbox_max_expiry_seconds,
    }
}
