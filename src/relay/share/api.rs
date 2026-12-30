//! The mailbox endpoints (`relay/PROTOCOL.md` §21.6) on [`RelayApi`].
//!
//! Mailbox paths carry item ids, which stay out of logs and errors: no
//! error here quotes a path, an answer or the relay's own message, only
//! the error code and fixed text. A code this client does not know is
//! replaced by the HTTP status, so a relay cannot carry an id in it.

use serde::Deserialize;
use uuid::Uuid;

use crate::relay::api::{RelayApi, remote_error};
use crate::relay::encoding::{b64_decode_fixed, parse_uuid};
use crate::relay::error::{ErrorCode, RelayError, RemoteError};
use crate::relay::http::{BinaryBody, HttpResponse, Method, RequestLimits, Secret};

/// `Content-Type` of `item_upload` and `item_delivery` (§21.5).
pub const ITEM_CONTENT_TYPE: &str = "application/vnd.claudette.mailbox-item";

/// Largest `item_delivery` read back: the largest body bucket (8 MiB,
/// §21.2) plus room for the header, signature and one wrap.
const MAX_DELIVERY_BYTES: usize = 8 * 1024 * 1024 + 64 * 1024;

/// Mailbox codes [`ErrorCode`] has no variant for (§16, §21.6).
const MAILBOX_CODES: &[&str] = &["not_found", "mailbox_full", "item_too_large"];

/// A post the relay refused because some recipients cannot be addressed
/// (`not_reachable`) or are full (`mailbox_full`): the devices it named
/// (§21.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unaddressable {
    pub code: String,
    pub device_ids: Vec<[u8; 32]>,
}

/// How a post ended.
#[derive(Debug)]
pub enum PostOutcome {
    Stored(PostAnswer),
    Unaddressable(Unaddressable),
}

/// `201` to a post (§21.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PostAnswer {
    pub item_id: Uuid,
    pub expires_at: u64,
    pub recipients: u64,
}

/// One entry of the pending list (§21.6). Hints only: everything acted on
/// comes from the verified header.
#[derive(Clone)]
pub struct PendingItem {
    pub item_id: Uuid,
    pub sender_account_id: Option<Uuid>,
}

impl std::fmt::Debug for PendingItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingItem").finish_non_exhaustive()
    }
}

/// One entry of the sent list (§21.6).
#[derive(Clone)]
pub struct SentItem {
    pub item_id: Uuid,
    pub pending_devices: usize,
}

impl std::fmt::Debug for SentItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SentItem")
            .field("pending_devices", &self.pending_devices)
            .finish_non_exhaustive()
    }
}

/// One page of the sent list.
#[derive(Debug, Clone)]
pub struct SentPage {
    pub items: Vec<SentItem>,
    /// The cursor for the next page, when there is one.
    pub next: Option<String>,
}

/// A fetch's outcome (§21.6).
pub enum Fetched {
    Item(Vec<u8>),
    /// Unknown, expired, withdrawn, acknowledged or not for this device.
    NotFound,
    /// `429 fetch_limit`: this device has used its three fetches of the
    /// item (§21.6). The count never resets, so it can never be read.
    Exhausted,
    /// `429 rate_limited`: the device's fetch rate. A relay from before
    /// `fetch_limit` also answers the item's cap this way; for the cap,
    /// `retry_after` is the time until the item expires, for the rate it is
    /// under a minute. The caller tells them apart.
    TooMany {
        retry_after: Option<u64>,
    },
}

/// The relay's error, with its message dropped and unknown codes
/// replaced by the status.
fn sanitized(resp: &HttpResponse) -> RelayError {
    match remote_error(resp) {
        RelayError::Remote(mut r) => {
            r.message.clear();
            if let ErrorCode::Other(c) = &r.code
                && !MAILBOX_CODES.contains(&c.as_str())
            {
                r.code = ErrorCode::Other(format!("http_{}", resp.status));
            }
            RelayError::Remote(r)
        }
        other => other,
    }
}

fn bad_answer(what: &'static str) -> RelayError {
    RelayError::Protocol(format!(
        "the relay's {what} answer does not match the protocol"
    ))
}

fn is_ok(resp: &HttpResponse) -> bool {
    (200..300).contains(&resp.status)
}

fn code_of(resp: &HttpResponse) -> Option<String> {
    #[derive(Deserialize)]
    struct W {
        error: B,
    }
    #[derive(Deserialize)]
    struct B {
        code: String,
    }
    serde_json::from_slice::<W>(&resp.body)
        .ok()
        .map(|w| w.error.code)
}

impl RelayApi {
    /// `POST /mailbox/items` with a sealed `item_upload`.
    pub async fn mailbox_post(
        &self,
        access: &Secret,
        upload: Vec<u8>,
    ) -> Result<PostOutcome, RelayError> {
        // Up to 8 MiB: the timeout grows with the upload.
        let limits = RequestLimits {
            timeout: Some(RequestLimits::for_transfer(upload.len())),
            max_response_bytes: None,
        };
        let resp = self
            .send(
                Method::Post,
                "/mailbox/items",
                Some(access),
                None,
                Some(BinaryBody {
                    content_type: ITEM_CONTENT_TYPE,
                    bytes: upload,
                }),
                limits,
            )
            .await?;
        if is_ok(&resp) {
            #[derive(Deserialize)]
            struct W {
                item_id: String,
                expires_at: u64,
                recipients: u64,
            }
            let w: W = serde_json::from_slice(&resp.body).map_err(|_| bad_answer("post"))?;
            return Ok(PostOutcome::Stored(PostAnswer {
                item_id: parse_uuid("item_id", &w.item_id).map_err(|_| bad_answer("post"))?,
                expires_at: w.expires_at,
                recipients: w.recipients,
            }));
        }
        if let Some(code) = code_of(&resp)
            && (code == "not_reachable" || code == "mailbox_full")
        {
            #[derive(Deserialize)]
            struct W {
                error: B,
            }
            #[derive(Deserialize)]
            struct B {
                #[serde(default)]
                device_ids: Vec<String>,
            }
            let w: W = serde_json::from_slice(&resp.body).map_err(|_| bad_answer("post"))?;
            let device_ids = w
                .error
                .device_ids
                .iter()
                .map(|d| b64_decode_fixed::<32>("device_id", d))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| bad_answer("post"))?;
            return Ok(PostOutcome::Unaddressable(Unaddressable {
                code,
                device_ids,
            }));
        }
        Err(sanitized(&resp))
    }

    /// `GET /mailbox/items`: this device's pending deliveries, oldest
    /// first. An entry whose id does not parse is skipped.
    pub async fn mailbox_pending(&self, access: &Secret) -> Result<Vec<PendingItem>, RelayError> {
        #[derive(Deserialize)]
        struct W {
            items: Vec<E>,
        }
        #[derive(Deserialize)]
        struct E {
            item_id: String,
            #[serde(default)]
            sender_account_id: Option<String>,
        }
        let resp = self
            .send(
                Method::Get,
                "/mailbox/items",
                Some(access),
                None,
                None,
                RequestLimits::default(),
            )
            .await?;
        if !is_ok(&resp) {
            return Err(sanitized(&resp));
        }
        let w: W = serde_json::from_slice(&resp.body).map_err(|_| bad_answer("pending list"))?;
        Ok(w.items
            .into_iter()
            .filter_map(|e| {
                Some(PendingItem {
                    item_id: Uuid::parse_str(&e.item_id).ok()?,
                    sender_account_id: e.sender_account_id.and_then(|a| Uuid::parse_str(&a).ok()),
                })
            })
            .collect())
    }

    /// `GET /mailbox/items/<item_id>`.
    pub async fn mailbox_fetch(
        &self,
        access: &Secret,
        item_id: &Uuid,
    ) -> Result<Fetched, RelayError> {
        let resp = self
            .send(
                Method::Get,
                &format!("/mailbox/items/{item_id}"),
                Some(access),
                None,
                None,
                RequestLimits {
                    timeout: Some(RequestLimits::for_transfer(MAX_DELIVERY_BYTES)),
                    max_response_bytes: Some(MAX_DELIVERY_BYTES),
                },
            )
            .await?;
        if is_ok(&resp) {
            return Ok(Fetched::Item(resp.body));
        }
        match (resp.status, code_of(&resp).as_deref()) {
            (404, Some("not_found")) => Ok(Fetched::NotFound),
            (429, Some("fetch_limit")) => Ok(Fetched::Exhausted),
            (429, _) => Ok(Fetched::TooMany {
                retry_after: match remote_error(&resp) {
                    RelayError::Remote(r) => r.retry_after,
                    _ => None,
                },
            }),
            _ => Err(sanitized(&resp)),
        }
    }

    /// `POST /mailbox/items/<item_id>/ack`. `not_found` counts as done:
    /// the item is gone either way.
    pub async fn mailbox_ack(&self, access: &Secret, item_id: &Uuid) -> Result<(), RelayError> {
        let resp = self
            .send(
                Method::Post,
                &format!("/mailbox/items/{item_id}/ack"),
                Some(access),
                Some(serde_json::json!({})),
                None,
                RequestLimits::default(),
            )
            .await?;
        if is_ok(&resp) || code_of(&resp).as_deref() == Some("not_found") {
            return Ok(());
        }
        Err(sanitized(&resp))
    }

    /// `DELETE /mailbox/items/<item_id>`: how many deliveries the relay
    /// deleted, or `None` when it no longer holds the item.
    pub async fn mailbox_withdraw(
        &self,
        access: &Secret,
        item_id: &Uuid,
    ) -> Result<Option<u64>, RelayError> {
        #[derive(Deserialize)]
        struct W {
            pending: u64,
        }
        let resp = self
            .send(
                Method::Delete,
                &format!("/mailbox/items/{item_id}"),
                Some(access),
                None,
                None,
                RequestLimits::default(),
            )
            .await?;
        if is_ok(&resp) {
            let w: W = serde_json::from_slice(&resp.body).map_err(|_| bad_answer("withdraw"))?;
            return Ok(Some(w.pending));
        }
        if code_of(&resp).as_deref() == Some("not_found") {
            return Ok(None);
        }
        Err(sanitized(&resp))
    }

    /// `GET /mailbox/sent`: one page of the account's stored items,
    /// newest first.
    pub async fn mailbox_sent(
        &self,
        access: &Secret,
        before: Option<&str>,
    ) -> Result<SentPage, RelayError> {
        #[derive(Deserialize)]
        struct W {
            items: Vec<E>,
            #[serde(default)]
            next: Option<String>,
            #[serde(default)]
            more: bool,
        }
        #[derive(Deserialize)]
        struct E {
            item_id: String,
            #[serde(default)]
            pending_device_ids: Vec<String>,
        }
        let path = match before {
            Some(c) => format!(
                "/mailbox/sent?before={}",
                url::form_urlencoded::byte_serialize(c.as_bytes()).collect::<String>()
            ),
            None => "/mailbox/sent".to_string(),
        };
        let resp = self
            .send(
                Method::Get,
                &path,
                Some(access),
                None,
                None,
                RequestLimits::default(),
            )
            .await?;
        if !is_ok(&resp) {
            return Err(sanitized(&resp));
        }
        let w: W = serde_json::from_slice(&resp.body).map_err(|_| bad_answer("sent list"))?;
        Ok(SentPage {
            items: w
                .items
                .into_iter()
                .filter_map(|e| {
                    Some(SentItem {
                        item_id: Uuid::parse_str(&e.item_id).ok()?,
                        pending_devices: e.pending_device_ids.len(),
                    })
                })
                .collect(),
            next: if w.more { w.next } else { None },
        })
    }
}

/// The relay's mailbox error code, if `e` is one.
pub fn mailbox_code(e: &RelayError) -> Option<&str> {
    match e {
        RelayError::Remote(RemoteError { code, .. }) => Some(code.as_str()),
        _ => None,
    }
}
