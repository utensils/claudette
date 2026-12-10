//! Public pages and private links from the app (`relay/PROTOCOL.md` §22,
//! issue #1283, D79 to D85).
//!
//! Two layers:
//! - This file: the relay calls on [`RelayClient`]. Whether pages are on
//!   ([`RelayClient::pages_config`]), one signed page operation
//!   ([`RelayClient::page_operation`]), the account's list
//!   ([`RelayClient::pages_on_relay`]), and a private link's blob read back
//!   from the content host ([`RelayClient::fetch_link_blob`]).
//! - [`outgoing`]: a document version published as a page, republished,
//!   unpublished and listed, with the local `relay_pages` rows.
//!
//! Page ids, page URLs, link keys and link fragments are secrets (D83):
//! nothing here logs them, and no error or `Debug` string carries one. The
//! relay's own error text is dropped on page calls, so a relay cannot echo
//! a page id into an error either.
//!
//! Nothing here runs unless the user acts: there is no background task,
//! and launch never touches pages.

pub mod outgoing;

use std::sync::Arc;

use uuid::Uuid;

use super::RelayClient;
use super::api::{PageAnswer, WirePage};
use super::discovery::Limits;
use super::encoding::{RelayOrigin, b64};
use super::error::RelayError;
use super::http::{HttpRequest, Method, RequestLimits};
use super::mailbox::{PageId, PageMode, PageOp, PageOpKind};
use crate::device_identity::DeviceIdentity;

/// Pages as this relay offers them: the validated content origin (§22.2)
/// and the limits (§22.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagesConfig {
    pub content_origin: RelayOrigin,
    pub limits: Limits,
}

impl PagesConfig {
    /// The longest expiry the app may sign, in milliseconds.
    pub fn max_expiry_ms(&self) -> u64 {
        self.limits.page_max_expiry_seconds.saturating_mul(1000)
    }
}

/// One page operation to sign and send (§22.5).
pub struct PageRequest<'a> {
    pub op: PageOpKind,
    pub page_id: PageId,
    pub mode: PageMode,
    /// 1 on publish; the new revision on republish; the current one on
    /// unpublish.
    pub revision: u32,
    /// How long after `issued_at` the page expires; ignored on unpublish.
    pub expires_in_ms: u64,
    /// The HTML for a public page, the `link_blob` for a private link;
    /// empty on unpublish.
    pub content: &'a [u8],
}

/// A signed `page_upload`, ready to send (and to resend unchanged).
/// `Debug` shows neither the page id nor the content.
#[derive(Clone)]
pub struct SignedPageOp {
    unpublish: bool,
    pub revision: u32,
    /// The signed time, milliseconds since the epoch.
    pub issued_at: u64,
    /// The signed expiry; 0 on unpublish.
    pub expires_at: u64,
    upload: Vec<u8>,
}

impl std::fmt::Debug for SignedPageOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedPageOp")
            .field("revision", &self.revision)
            .field("issued_at", &self.issued_at)
            .finish_non_exhaustive()
    }
}

/// What the relay accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageAccepted {
    pub revision: u32,
    /// The signed expiry, milliseconds since the epoch; 0 on unpublish.
    pub expires_at: u64,
}

/// One page of the account as the relay lists it (§22.5). `Debug` hides
/// the page id.
#[derive(Clone, PartialEq, Eq)]
pub struct RemotePage {
    pub page_id: PageId,
    pub mode: PageMode,
    pub revision: u32,
    pub expires_at: u64,
    pub taken_down: bool,
}

impl std::fmt::Debug for RemotePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemotePage")
            .field("mode", &self.mode)
            .field("revision", &self.revision)
            .field("expires_at", &self.expires_at)
            .field("taken_down", &self.taken_down)
            .finish_non_exhaustive()
    }
}

/// Fixed text for an answer that breaks the protocol. It never quotes
/// the answer, which may hold a page id.
fn bad_answer() -> RelayError {
    RelayError::Protocol("the relay's page answer does not match the operation".into())
}

impl RelayClient {
    /// Pages on this relay, or `None` when the app hides them: the relay
    /// has not been reached yet, its `pages` flag is off, or its content
    /// origin is missing or invalid (§3.2, §22.2). Reads the cached
    /// discovery only.
    pub fn pages_config(&self) -> Option<PagesConfig> {
        let d = self.discovery()?;
        Some(PagesConfig {
            content_origin: d.pages_content_origin(self.origin())?,
            limits: d.limits,
        })
    }

    /// [`Self::pages_config`], fetching discovery if the client started
    /// offline; `FeatureDisabled("pages")` when the app hides pages.
    pub async fn require_pages(&self) -> Result<PagesConfig, RelayError> {
        let d = self.inner.ensure_discovery().await?;
        let content_origin = d
            .pages_content_origin(self.origin())
            .ok_or(RelayError::FeatureDisabled("pages"))?;
        Ok(PagesConfig {
            content_origin,
            limits: d.limits,
        })
    }

    /// Who signs page operations: the enrolled account and this device's
    /// identity for this relay (one per relay origin, #1176). The one
    /// place pages read the identity.
    fn page_signer(&self) -> Result<(Uuid, Arc<DeviceIdentity>), RelayError> {
        let account = self.own_account().ok_or(RelayError::NotEnrolled)?;
        Ok((account, Arc::clone(&self.inner.identity)))
    }

    /// Sign one page operation as this device and send it (§22.5): see
    /// [`Self::sign_page_operation`] and [`Self::send_page_operation`].
    pub async fn page_operation(&self, req: PageRequest<'_>) -> Result<PageAccepted, RelayError> {
        let signed = self.sign_page_operation(req).await?;
        self.send_page_operation(&signed).await
    }

    /// Sign one page operation as this device, now. The content is checked
    /// against `page_max_bytes` and the expiry against the relay's limit
    /// before anything is signed. The result can be sent more than once:
    /// the relay answers an identical publish of a live page with the same
    /// `200` while `issued_at` is within its skew (§22.5).
    pub async fn sign_page_operation(
        &self,
        req: PageRequest<'_>,
    ) -> Result<SignedPageOp, RelayError> {
        let config = self.require_pages().await?;
        let (account_id, identity) = self.page_signer()?;
        let unpublish = req.op == PageOpKind::Unpublish;
        if req.content.len() as u64 > config.limits.page_max_bytes {
            return Err(RelayError::Protocol(
                "the page is larger than this relay accepts".into(),
            ));
        }
        if !unpublish && (req.expires_in_ms == 0 || req.expires_in_ms > config.max_expiry_ms()) {
            return Err(RelayError::Protocol(
                "the page expiry is outside what this relay accepts".into(),
            ));
        }
        let issued_at = (self.inner.clock)();
        let (content_size, content_hash, expires_at) = if unpublish {
            (0, [0; 32], 0)
        } else {
            let (size, hash) = PageOp::content_fields(req.content).map_err(|_| {
                RelayError::Protocol("the page content is empty or too large".into())
            })?;
            (size, hash, issued_at + req.expires_in_ms)
        };
        let op = PageOp {
            op: req.op,
            relay_origin: self.origin().as_str().to_string(),
            page_id: req.page_id,
            mode: req.mode,
            account_id,
            device_id: identity.public_identity().ed25519_public,
            issued_at,
            revision: req.revision,
            expires_at,
            content_size,
            content_hash,
        };
        let upload = op
            .sign_upload(&identity, req.content)
            .map_err(|e| RelayError::Protocol(format!("page operation: {e}")))?;
        Ok(SignedPageOp {
            unpublish,
            revision: req.revision,
            issued_at,
            expires_at,
            upload,
        })
    }

    /// Send a signed page operation and check the answer.
    pub async fn send_page_operation(
        &self,
        signed: &SignedPageOp,
    ) -> Result<PageAccepted, RelayError> {
        let answer: PageAnswer = self
            .inner
            .with_token(|token| {
                let api = self.inner.api.clone();
                let upload = signed.upload.clone();
                async move { api.page_upload(&token, upload).await }
            })
            .await?;
        if signed.unpublish {
            return Ok(PageAccepted {
                revision: signed.revision,
                expires_at: 0,
            });
        }
        // The relay echoes what it accepted, which is what was signed.
        if answer.revision != Some(signed.revision) || answer.expires_at != Some(signed.expires_at)
        {
            return Err(bad_answer());
        }
        Ok(PageAccepted {
            revision: signed.revision,
            expires_at: signed.expires_at,
        })
    }

    /// `GET /pages` (§22.5): the account's unexpired pages, live or taken
    /// down. An entry that does not parse fails the call.
    pub async fn pages_on_relay(&self) -> Result<Vec<RemotePage>, RelayError> {
        self.require_pages().await?;
        self.page_signer()?;
        let wire: Vec<WirePage> = self
            .inner
            .with_token(|token| {
                let api = self.inner.api.clone();
                async move { api.pages_list(&token).await }
            })
            .await?;
        // One entry the client cannot read fails the whole list, so a
        // caller never takes an unread page for one the relay dropped.
        wire.into_iter()
            .map(|w| {
                Some(RemotePage {
                    page_id: PageId::parse(&w.page_id).ok()?,
                    mode: match w.mode.as_str() {
                        "public" => PageMode::Public,
                        "private_link" => PageMode::PrivateLink,
                        _ => return None,
                    },
                    revision: w.revision,
                    expires_at: w.expires_at,
                    taken_down: match w.state.as_str() {
                        "live" => false,
                        "taken_down" => true,
                        _ => return None,
                    },
                })
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                RelayError::Protocol("the relay's page list has an unreadable entry".into())
            })
    }

    /// A private link's current blob from the content host
    /// (`GET <content_origin>/l/<page_id>/blob`, §22.4), to check a pasted
    /// link before republishing it in place (D85). No token is sent.
    pub async fn fetch_link_blob(
        &self,
        config: &PagesConfig,
        page_id: &PageId,
    ) -> Result<Vec<u8>, RelayError> {
        let cap = usize::try_from(config.limits.page_max_bytes).unwrap_or(usize::MAX);
        let id = zeroize::Zeroizing::new(b64(page_id.as_bytes()));
        let url = zeroize::Zeroizing::new(
            config
                .content_origin
                .http_url(&format!("/l/{}/blob", id.as_str())),
        );
        let resp = self
            .inner
            .http
            .send(HttpRequest {
                method: Method::Get,
                url: url.to_string(),
                bearer: None,
                body: None,
                binary: None,
                // A blob is up to `page_max_bytes`: a larger cap and a
                // timeout that grows with it, for this request only.
                limits: RequestLimits {
                    timeout: Some(RequestLimits::for_transfer(cap)),
                    max_response_bytes: Some(cap),
                },
            })
            .await
            .map_err(RelayError::Network)?;
        match resp.status {
            200 => Ok(resp.body),
            status => Err(RelayError::Remote(super::error::RemoteError {
                status: Some(status),
                code: super::error::ErrorCode::Other(match status {
                    404 => "not_found".into(),
                    410 => "page_taken_down".into(),
                    s => format!("http_{s}"),
                }),
                message: String::new(),
                retry_after: None,
            })),
        }
    }
}
