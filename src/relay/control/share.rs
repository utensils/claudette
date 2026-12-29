//! Sharing documents through the relay mailbox as the desktop drives it
//! (#1282): thin wrappers over [`crate::relay::share`] and
//! [`crate::documents::received`] for the `relay_doc_*` and
//! `relay_received_doc*` Tauri commands, which are local-only (D79).
//!
//! Shares stay out of [`super::RelayStatus`]: nothing about them reaches a
//! status event, and their errors are returned to the command that asked
//! (fixed text, no ids), not kept as the control's last error.
//!
//! Received documents are readable and deletable with the relay off or
//! its mailbox switched off (§3.2): those calls need no client.

use uuid::Uuid;

use super::RelayControl;
use super::error::{RelayUiError, code};
use crate::documents::error::DocumentError;
use crate::documents::received::{
    ReceivedDocument, ReceivedDocumentDetail, ReceivedStore, root_beside,
};
use crate::relay::share::{ShareError, ShareTarget, Shared, SharesList, Withdrawn};

/// A `target_kind` / `target_id` pair the UI should never send.
pub const INVALID_TARGET: &str = "invalid_target";

impl From<ShareError> for RelayUiError {
    fn from(e: ShareError) -> Self {
        let mut ui = RelayUiError::new(&e.code(), e.to_string());
        if let ShareError::Unconfirmed { send_id } = e {
            ui.send_id = Some(send_id);
        }
        ui
    }
}

fn document_error(e: DocumentError) -> RelayUiError {
    match e {
        DocumentError::NotFound { .. } | DocumentError::VersionNotFound { .. } => {
            RelayUiError::new("not_found", "no such received document")
        }
        e => RelayUiError::new(code::DATABASE, e.to_string()),
    }
}

/// The audience of a share, from the command's arguments: `own_devices`
/// (no id), `person` (an account id) or `team` (a team id).
pub fn parse_target(kind: &str, id: Option<&str>) -> Result<ShareTarget, RelayUiError> {
    let uuid = || {
        id.and_then(|i| Uuid::parse_str(i).ok())
            .ok_or_else(|| RelayUiError::new(INVALID_TARGET, "the target needs a valid id"))
    };
    match kind {
        "own_devices" => Ok(ShareTarget::OwnDevices),
        "person" => Ok(ShareTarget::Person {
            account_id: uuid()?,
        }),
        "team" => Ok(ShareTarget::Team { team_id: uuid()? }),
        _ => Err(RelayUiError::new(
            INVALID_TARGET,
            "the target must be own_devices, person or team",
        )),
    }
}

impl RelayControl {
    /// Share a document version (`None`: the current one) with `target`.
    /// `expires_in_seconds` defaults to 7 days, at most 30 (D81).
    pub async fn doc_share(
        &self,
        document_id: &str,
        version: Option<u32>,
        target: ShareTarget,
        expires_in_seconds: Option<u64>,
    ) -> Result<Shared, RelayUiError> {
        let client = self.joined_client().await?;
        let root = crate::path::documents_dir();
        Ok(client
            .share_document(
                &self.db_path,
                &root,
                document_id,
                version,
                target,
                expires_in_seconds,
            )
            .await?)
    }

    /// Withdraw a send. Only copies not yet fetched are stopped.
    pub async fn doc_withdraw(&self, send_id: &str) -> Result<Withdrawn, RelayUiError> {
        let client = self.client()?;
        Ok(client.withdraw_share(&self.db_path, send_id).await?)
    }

    /// This device's sends on the configured relay. With the relay off or
    /// not running, an empty, unavailable list: nothing is read or sent.
    ///
    /// The list takes the mailbox's share lock, as a share and a withdraw
    /// do (#1304), so a send's state is never read between a post and the
    /// row its answer updates. It can therefore wait behind a whole share:
    /// about 2.5 minutes per post of an 8 MiB item (30 s + 1 s per 64 KiB),
    /// up to two posts per item and per reseal, and more when the
    /// recipients split into several items. The UI (#1284) must show a
    /// loading state.
    pub async fn doc_shares(&self) -> Result<SharesList, RelayUiError> {
        let Ok(client) = self.client() else {
            return Ok(SharesList {
                available: false,
                synced: false,
                sends: Vec::new(),
            });
        };
        Ok(client.shares(&self.db_path).await?)
    }

    /// Every received document. Database only: works with the relay off.
    pub fn received_docs(&self) -> Result<Vec<ReceivedDocument>, RelayUiError> {
        let db = super::open_db(&self.db_path)?;
        ReceivedStore::new(&db, root_beside(&self.db_path))
            .list()
            .map_err(document_error)
    }

    /// One received document and its versions. Database only.
    pub fn received_doc(&self, id: &str) -> Result<ReceivedDocumentDetail, RelayUiError> {
        let db = super::open_db(&self.db_path)?;
        ReceivedStore::new(&db, root_beside(&self.db_path))
            .get(id)
            .map_err(document_error)
    }

    /// Delete a received document and its files. Database only.
    pub fn received_doc_delete(&self, id: &str) -> Result<bool, RelayUiError> {
        let db = super::open_db(&self.db_path)?;
        ReceivedStore::new(&db, root_beside(&self.db_path))
            .delete(id)
            .map_err(document_error)
    }
}
