//! Public pages and private links as the desktop drives them (#1283):
//! thin wrappers over [`crate::relay::pages::outgoing`] for the
//! `relay_page_*` Tauri commands, which are local-only (D79).
//!
//! Pages stay out of [`super::RelayStatus`] and the control's state, so
//! nothing about them reaches a status event. Their errors are not
//! recorded as the control's last error either: each is returned to the
//! command that asked, with fixed text (D83).

use std::path::PathBuf;

use super::RelayControl;
use super::error::{RelayUiError, code};
use crate::relay::pages::outgoing::{
    self, PagesContext, PagesError, PagesList, PublishMode, Published, RelayReadable, Republished,
};

/// A public page asked for without the confirmation that the relay can
/// read it (§22).
pub const CONFIRMATION_REQUIRED: &str = "confirmation_required";

impl From<PagesError> for RelayUiError {
    fn from(e: PagesError) -> Self {
        RelayUiError::new(&e.code(), e.to_string())
    }
}

impl RelayControl {
    fn documents_root(&self) -> PathBuf {
        crate::path::documents_dir()
    }

    /// Publish a document version (`None`: the current one) as `mode`,
    /// `public` or `private_link`. A public page needs
    /// `relay_readable_confirmed`: the person confirmed that the relay
    /// operator can read it. The reply's `link` is the only copy of a
    /// private link's key.
    pub async fn page_publish(
        &self,
        document_id: &str,
        version: Option<u32>,
        mode: &str,
        relay_readable_confirmed: bool,
        expires_in_seconds: Option<u64>,
    ) -> Result<Published, RelayUiError> {
        let mode = match (mode, relay_readable_confirmed) {
            ("public", true) => PublishMode::Public(RelayReadable::confirmed_by_user()),
            ("public", false) => {
                return Err(RelayUiError::new(
                    CONFIRMATION_REQUIRED,
                    "confirm that the relay operator can read a public page",
                ));
            }
            ("private_link", _) => PublishMode::PrivateLink,
            _ => {
                return Err(RelayUiError::new(
                    code::INVALID_REQUEST,
                    "mode must be public or private_link",
                ));
            }
        };
        let _pages = self.pages_lock.lock().await;
        let client = self.client()?;
        let root = self.documents_root();
        let ctx = PagesContext {
            db_path: &self.db_path,
            documents_root: &root,
        };
        Ok(outgoing::publish(
            &client,
            &ctx,
            document_id,
            version,
            mode,
            expires_in_seconds,
        )
        .await?)
    }

    /// Republish page `id` with a newer version (D80). A public page needs
    /// `relay_readable_confirmed` again. For a private link,
    /// `pasted_link` updates it in place; without it a new link is made
    /// and the old page named for the person to unpublish (D85).
    pub async fn page_republish(
        &self,
        id: &str,
        version: Option<u32>,
        pasted_link: Option<&str>,
        relay_readable_confirmed: bool,
        expires_in_seconds: Option<u64>,
    ) -> Result<Republished, RelayUiError> {
        let confirmed = relay_readable_confirmed.then(RelayReadable::confirmed_by_user);
        let _pages = self.pages_lock.lock().await;
        let client = self.client()?;
        let root = self.documents_root();
        let ctx = PagesContext {
            db_path: &self.db_path,
            documents_root: &root,
        };
        Ok(outgoing::republish(
            &client,
            &ctx,
            id,
            version,
            pasted_link,
            confirmed,
            expires_in_seconds,
        )
        .await?)
    }

    pub async fn page_unpublish(&self, id: &str) -> Result<(), RelayUiError> {
        let _pages = self.pages_lock.lock().await;
        let client = self.client()?;
        let root = self.documents_root();
        let ctx = PagesContext {
            db_path: &self.db_path,
            documents_root: &root,
        };
        Ok(outgoing::unpublish(&client, &ctx, id).await?)
    }

    /// This account's pages. With the relay off or not running, an empty,
    /// unavailable list: nothing is read or sent.
    pub async fn pages(&self) -> Result<PagesList, RelayUiError> {
        let _pages = self.pages_lock.lock().await;
        let Ok(client) = self.client() else {
            return Ok(PagesList {
                available: false,
                synced: false,
                pages: Vec::new(),
            });
        };
        let root = self.documents_root();
        let ctx = PagesContext {
            db_path: &self.db_path,
            documents_root: &root,
        };
        Ok(outgoing::list(&client, &ctx).await?)
    }
}
