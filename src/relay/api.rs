//! Typed client for the relay's HTTPS API (`relay/PROTOCOL.md` §3.1, §5,
//! §6.4, §7.2). It only moves JSON: token storage and refresh are in
//! [`super::tokens`], signatures and verification in
//! [`super::enrol`] and [`super::device_log`].

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::device_log::{DeviceKind, WireEntry, WireHead};
use super::discovery::{DISCOVERY_PATH, Discovery};
use super::encoding::{RelayOrigin, b64, b64_decode_fixed, parse_uuid};
use super::error::{ErrorCode, RelayError, RemoteError};
use super::http::{
    BinaryBody, HttpBackend, HttpRequest, HttpResponse, Method, RequestLimits, Secret,
};

/// A token pair as the relay returns it (§5.1).
#[derive(Debug, Clone, Deserialize)]
pub struct WireTokens {
    pub account_id: String,
    #[serde(default)]
    pub device_id: Option<String>,
    pub access_token: Secret,
    pub access_expires_in: u64,
    pub refresh_token: Secret,
    pub refresh_expires_in: u64,
}

/// `account` in a sign-in answer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountSummary {
    pub account_id: String,
    pub display_name: String,
    #[serde(default)]
    pub created: bool,
}

/// Answer to an invite or OIDC sign-in: pre-enrolment tokens.
#[derive(Debug, Clone, Deserialize)]
pub struct SignInResult {
    pub tokens: WireTokens,
    pub account: AccountSummary,
}

/// A started OIDC login (§5.3 step 1). The caller opens `browser_url` and
/// shows `user_code`; `poll_secret` is never shown.
#[derive(Debug, Clone, Serialize)]
pub struct OidcLogin {
    #[serde(serialize_with = "super::encoding::serialize_uuid")]
    pub login_id: Uuid,
    #[serde(skip)]
    pub poll_secret: Secret,
    pub browser_url: String,
    pub user_code: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// One OIDC poll (§5.3 step 4). `410 login_expired` and `429 slow_down`
/// come back as [`RelayError::Remote`].
#[derive(Debug, Clone)]
pub enum OidcPoll {
    Pending,
    Complete(SignInResult),
    Denied,
}

/// `GET /api/v1/account`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountInfo {
    pub account_id: String,
    pub display_name: String,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub head: Option<WireHead>,
    #[serde(default)]
    pub oidc_linked: bool,
}

/// `POST /api/v1/devices/root` answer.
#[derive(Debug, Clone, Deserialize)]
pub struct RootResult {
    pub tokens: WireTokens,
    pub head: WireHead,
}

/// A device's public keys as published in an enrolment request (§6.4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WireDevice {
    pub device_id: String,
    pub x25519_pub: String,
    pub binding_sig: String,
    pub device_kind: DeviceKind,
    pub name: String,
}

/// A signed `enrol_request` with the device it describes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WireEnrolRequest {
    pub device: WireDevice,
    pub request: String,
    pub signature: String,
}

/// How a new device names the ticket it redeems.
#[derive(Debug, Clone)]
pub enum TicketRef {
    /// The typed code, already normalised (see
    /// [`super::enrol::normalise_code`]).
    Code(String),
    /// The 32-byte secret from the QR code.
    Secret([u8; 32]),
}

/// Answer to a redeem or sign-in enrolment.
#[derive(Debug, Clone, Deserialize)]
pub struct EnrolmentStarted {
    pub enrolment_id: String,
    pub poll_secret: Secret,
    pub expires_in: u64,
}

/// One enrolment poll.
#[derive(Debug, Clone)]
pub enum EnrolPoll {
    Pending,
    Approved {
        tokens: WireTokens,
        log: Vec<WireEntry>,
    },
    Denied,
}

#[derive(Deserialize)]
struct WireError {
    error: WireErrorBody,
}

#[derive(Deserialize)]
struct WireErrorBody {
    code: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    retry_after: Option<u64>,
}

#[derive(Deserialize)]
struct StatusOnly {
    status: String,
}

#[derive(Deserialize)]
struct NonceAnswer {
    nonce: String,
}

#[derive(Deserialize)]
struct Revoked {
    revoked: u64,
}

/// `Content-Type` of a `page_upload` (§22.5).
pub const PAGE_OP_CONTENT_TYPE: &str = "application/vnd.claudette.page-op";

/// The answer to a page operation (§22.5). Unpublish answers `{}`. The
/// relay's `url` is not read: the app builds page URLs itself from the
/// validated content origin.
#[derive(Clone, Copy, Deserialize)]
pub struct PageAnswer {
    #[serde(default)]
    pub revision: Option<u32>,
    #[serde(default)]
    pub expires_at: Option<u64>,
}

/// One entry of `GET /pages` (§22.5). `page_id` is a secret: `Debug`
/// does not show it.
#[derive(Clone, Deserialize)]
pub struct WirePage {
    pub page_id: String,
    pub mode: String,
    pub revision: u32,
    pub expires_at: u64,
    pub state: String,
    #[serde(default)]
    pub device_id: Option<String>,
}

impl std::fmt::Debug for WirePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WirePage")
            .field("mode", &self.mode)
            .field("revision", &self.revision)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// The relay's error answer as a [`RelayError::Remote`].
pub(super) fn remote_error(resp: &HttpResponse) -> RelayError {
    RelayError::Remote(match serde_json::from_slice::<WireError>(&resp.body) {
        Ok(w) => RemoteError {
            status: Some(resp.status),
            code: ErrorCode::parse(&w.error.code),
            message: w.error.message,
            retry_after: w.error.retry_after,
        },
        Err(_) => RemoteError {
            status: Some(resp.status),
            code: ErrorCode::Other(format!("http_{}", resp.status)),
            message: String::new(),
            retry_after: None,
        },
    })
}

/// The codes a page operation may answer (§22.5) that [`ErrorCode`] has
/// no variant for.
const PAGE_CODES: &[&str] = &[
    "not_found",
    "revision_conflict",
    "too_many_pages",
    "page_taken_down",
    "page_too_large",
];

/// Drop the relay's free-text message, keeping the code: for answers
/// that must never echo anything back (pages, D83). A code this client
/// does not know is replaced by the HTTP status, so a relay cannot carry
/// a page id in it either.
pub(crate) fn without_message(e: RelayError) -> RelayError {
    match e {
        RelayError::Remote(mut r) => {
            r.message.clear();
            if let ErrorCode::Other(c) = &r.code
                && !PAGE_CODES.contains(&c.as_str())
            {
                r.code = ErrorCode::Other(format!("http_{}", r.status.unwrap_or(0)));
            }
            RelayError::Remote(r)
        }
        other => other,
    }
}

/// The relay's HTTPS API for one origin and protocol version.
#[derive(Clone)]
pub struct RelayApi {
    origin: RelayOrigin,
    http: Arc<dyn HttpBackend>,
    version: u32,
}

impl std::fmt::Debug for RelayApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayApi")
            .field("origin", &self.origin)
            .field("version", &self.version)
            .finish()
    }
}

impl RelayApi {
    pub fn new(origin: RelayOrigin, http: Arc<dyn HttpBackend>, version: u32) -> Self {
        Self {
            origin,
            http,
            version,
        }
    }

    pub fn origin(&self) -> &RelayOrigin {
        &self.origin
    }

    /// Fetch and validate the discovery document (§3.1).
    pub async fn discover(
        origin: &RelayOrigin,
        http: &dyn HttpBackend,
    ) -> Result<Discovery, RelayError> {
        let resp = http
            .send(HttpRequest {
                method: Method::Get,
                url: origin.http_url(DISCOVERY_PATH),
                bearer: None,
                body: None,
                binary: None,
                limits: Default::default(),
            })
            .await
            .map_err(RelayError::Network)?;
        if resp.status >= 500 {
            // Unavailable rather than wrong: callers treat it as offline.
            return Err(RelayError::Network(format!(
                "{DISCOVERY_PATH} answered HTTP {}",
                resp.status
            )));
        }
        if resp.status != 200 {
            return Err(RelayError::Discovery(format!(
                "{DISCOVERY_PATH} answered HTTP {}",
                resp.status
            )));
        }
        Discovery::parse(&resp.body)
    }

    async fn call<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&Secret>,
        body: Option<Value>,
    ) -> Result<T, RelayError> {
        let resp = self
            .send(method, path, bearer, body, None, RequestLimits::default())
            .await?;
        if (200..300).contains(&resp.status) {
            return serde_json::from_slice(&resp.body)
                .map_err(|e| RelayError::Protocol(format!("{path}: unexpected answer: {e}")));
        }
        Err(remote_error(&resp))
    }

    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        bearer: Option<&Secret>,
        body: Option<Value>,
        binary: Option<BinaryBody>,
        limits: RequestLimits,
    ) -> Result<HttpResponse, RelayError> {
        let url = self
            .origin
            .http_url(&format!("/api/v{}{path}", self.version));
        self.http
            .send(HttpRequest {
                method,
                url,
                bearer: bearer.cloned(),
                body,
                binary,
                limits,
            })
            .await
            .map_err(RelayError::Network)
    }

    /// `POST /pages` (§22.5) with a signed `page_upload`. Page answers can
    /// hold a page id, so no error here quotes the answer or the relay's
    /// message: only its code and fixed text (D83).
    pub async fn page_upload(
        &self,
        access: &Secret,
        upload: Vec<u8>,
    ) -> Result<PageAnswer, RelayError> {
        // Up to 8 MiB: the timeout grows with the upload.
        let limits = RequestLimits {
            timeout: Some(RequestLimits::for_transfer(upload.len())),
            max_response_bytes: None,
        };
        let resp = self
            .send(
                Method::Post,
                "/pages",
                Some(access),
                None,
                Some(BinaryBody {
                    content_type: PAGE_OP_CONTENT_TYPE,
                    bytes: upload,
                }),
                limits,
            )
            .await?;
        if !(200..300).contains(&resp.status) {
            return Err(without_message(remote_error(&resp)));
        }
        serde_json::from_slice(&resp.body)
            .map_err(|_| RelayError::Protocol("/pages: unexpected answer".into()))
    }

    /// `GET /pages` (§22.5): the account's live and taken-down pages, as
    /// the relay sent them. Errors as in [`Self::page_upload`].
    pub async fn pages_list(&self, access: &Secret) -> Result<Vec<WirePage>, RelayError> {
        #[derive(Deserialize)]
        struct W {
            pages: Vec<WirePage>,
        }
        let resp = self
            .send(
                Method::Get,
                "/pages",
                Some(access),
                None,
                None,
                RequestLimits::default(),
            )
            .await?;
        if !(200..300).contains(&resp.status) {
            return Err(without_message(remote_error(&resp)));
        }
        serde_json::from_slice::<W>(&resp.body)
            .map(|w| w.pages)
            .map_err(|_| RelayError::Protocol("/pages: unexpected answer".into()))
    }

    /// `POST /login/invite` (§5.2). `code` is normalised here.
    pub async fn login_invite(
        &self,
        code: &str,
        display_name: &str,
    ) -> Result<SignInResult, RelayError> {
        let code = super::enrol::normalise_code(code);
        self.call(
            Method::Post,
            "/login/invite",
            None,
            Some(json!({"code": code, "display_name": display_name})),
        )
        .await
    }

    /// `POST /login/oidc` (§5.3 step 1). Refuses a `browser_url` that is not
    /// on this relay, so a relay cannot send the user's browser elsewhere.
    pub async fn login_oidc_start(&self, device_name: &str) -> Result<OidcLogin, RelayError> {
        #[derive(Deserialize)]
        struct W {
            login_id: String,
            poll_secret: Secret,
            browser_url: String,
            user_code: String,
            expires_in: u64,
            interval: u64,
        }
        let w: W = self
            .call(
                Method::Post,
                "/login/oidc",
                None,
                Some(json!({"device_name": device_name})),
            )
            .await?;
        let prefix = format!("{}/", self.origin.as_str());
        if !w.browser_url.starts_with(&prefix) {
            return Err(RelayError::Protocol(
                "OIDC browser_url is not on the relay's origin".into(),
            ));
        }
        Ok(OidcLogin {
            login_id: parse_uuid("login_id", &w.login_id)?,
            poll_secret: w.poll_secret,
            browser_url: w.browser_url,
            user_code: w.user_code,
            expires_in: w.expires_in,
            interval: w.interval.max(1),
        })
    }

    /// `POST /login/poll` (§5.3 step 4).
    pub async fn login_oidc_poll(&self, login: &OidcLogin) -> Result<OidcPoll, RelayError> {
        let v: Value = self
            .call(
                Method::Post,
                "/login/poll",
                None,
                Some(json!({
                    "login_id": login.login_id.to_string(),
                    "poll_secret": login.poll_secret.expose(),
                })),
            )
            .await?;
        let status: StatusOnly = serde_json::from_value(v.clone())
            .map_err(|e| RelayError::Protocol(format!("login poll: {e}")))?;
        match status.status.as_str() {
            "pending" => Ok(OidcPoll::Pending),
            "denied" => Ok(OidcPoll::Denied),
            "complete" => serde_json::from_value(v)
                .map(OidcPoll::Complete)
                .map_err(|e| RelayError::Protocol(format!("login poll: {e}"))),
            other => Err(RelayError::Protocol(format!(
                "login poll: unknown status {other:?}"
            ))),
        }
    }

    /// `POST /tokens/refresh` (§5.1).
    pub async fn refresh(&self, refresh_token: &Secret) -> Result<WireTokens, RelayError> {
        self.call(
            Method::Post,
            "/tokens/refresh",
            None,
            Some(json!({"refresh_token": refresh_token.expose()})),
        )
        .await
    }

    /// `POST /tokens/revoke` with `this_device` (§5.1).
    pub async fn revoke_this_device(&self, access: &Secret) -> Result<u64, RelayError> {
        let r: Revoked = self
            .call(
                Method::Post,
                "/tokens/revoke",
                Some(access),
                Some(json!({"scope": "this_device"})),
            )
            .await?;
        Ok(r.revoked)
    }

    /// `POST /tokens/revoke` with `all_devices` and a `token_op` (op 2)
    /// signature (§5.1, §5.4).
    pub async fn revoke_all_devices(
        &self,
        access: &Secret,
        nonce: &[u8; 32],
        signature: &[u8; 64],
    ) -> Result<u64, RelayError> {
        let r: Revoked = self
            .call(
                Method::Post,
                "/tokens/revoke",
                Some(access),
                Some(json!({
                    "scope": "all_devices",
                    "nonce": b64(nonce),
                    "signature": b64(signature),
                })),
            )
            .await?;
        Ok(r.revoked)
    }

    /// `POST /tokens/nonce` (§5.4).
    pub async fn token_nonce(
        &self,
        account_id: &Uuid,
        device_id: &[u8; 32],
    ) -> Result<[u8; 32], RelayError> {
        let n: NonceAnswer = self
            .call(
                Method::Post,
                "/tokens/nonce",
                None,
                Some(json!({"account_id": account_id.to_string(), "device_id": b64(device_id)})),
            )
            .await?;
        Ok(b64_decode_fixed("nonce", &n.nonce)?)
    }

    /// `POST /tokens/device` (§5.4): device-bound tokens from the device
    /// key alone.
    pub async fn token_device(
        &self,
        account_id: &Uuid,
        device_id: &[u8; 32],
        nonce: &[u8; 32],
        signature: &[u8; 64],
    ) -> Result<WireTokens, RelayError> {
        self.call(
            Method::Post,
            "/tokens/device",
            None,
            Some(json!({
                "account_id": account_id.to_string(),
                "device_id": b64(device_id),
                "nonce": b64(nonce),
                "signature": b64(signature),
            })),
        )
        .await
    }

    /// `GET /account` (§7.6).
    pub async fn account(&self, access: &Secret) -> Result<AccountInfo, RelayError> {
        self.call(Method::Get, "/account", Some(access), None).await
    }

    /// `POST /devices/root` (§6.4).
    pub async fn post_root(
        &self,
        access: &Secret,
        entry: &WireEntry,
    ) -> Result<RootResult, RelayError> {
        self.call(
            Method::Post,
            "/devices/root",
            Some(access),
            Some(json!({"entry": entry})),
        )
        .await
    }

    /// `POST /enrolments` (sign-in enrolment, §6.4).
    pub async fn enrol_sign_in(
        &self,
        access: &Secret,
        request: &WireEnrolRequest,
    ) -> Result<EnrolmentStarted, RelayError> {
        self.call(
            Method::Post,
            "/enrolments",
            Some(access),
            Some(serde_json::to_value(request).expect("serialisable")),
        )
        .await
    }

    /// `POST /enrolments/redeem` (§6.4), with no token.
    pub async fn enrol_redeem(
        &self,
        ticket: &TicketRef,
        request: &WireEnrolRequest,
    ) -> Result<EnrolmentStarted, RelayError> {
        let mut body = serde_json::to_value(request).expect("serialisable");
        let obj = body.as_object_mut().expect("object");
        match ticket {
            TicketRef::Code(code) => obj.insert("code".into(), json!(code)),
            TicketRef::Secret(secret) => obj.insert("secret".into(), json!(b64(secret))),
        };
        self.call(Method::Post, "/enrolments/redeem", None, Some(body))
            .await
    }

    /// `POST /enrolments/poll` (§6.4).
    pub async fn enrol_poll(
        &self,
        enrolment_id: &str,
        poll_secret: &Secret,
    ) -> Result<EnrolPoll, RelayError> {
        #[derive(Deserialize)]
        struct Approved {
            tokens: WireTokens,
            log: Vec<WireEntry>,
        }
        let v: Value = self
            .call(
                Method::Post,
                "/enrolments/poll",
                None,
                Some(json!({"enrolment_id": enrolment_id, "poll_secret": poll_secret.expose()})),
            )
            .await?;
        let status: StatusOnly = serde_json::from_value(v.clone())
            .map_err(|e| RelayError::Protocol(format!("enrolment poll: {e}")))?;
        match status.status.as_str() {
            "pending" => Ok(EnrolPoll::Pending),
            "denied" => Ok(EnrolPoll::Denied),
            "approved" => {
                let a: Approved = serde_json::from_value(v)
                    .map_err(|e| RelayError::Protocol(format!("enrolment poll: {e}")))?;
                Ok(EnrolPoll::Approved {
                    tokens: a.tokens,
                    log: a.log,
                })
            }
            other => Err(RelayError::Protocol(format!(
                "enrolment poll: unknown status {other:?}"
            ))),
        }
    }

    /// `POST /socket/nonce` (§7.2).
    pub async fn socket_nonce(&self, access: &Secret) -> Result<[u8; 32], RelayError> {
        let n: NonceAnswer = self
            .call(Method::Post, "/socket/nonce", Some(access), None)
            .await?;
        Ok(b64_decode_fixed("nonce", &n.nonce)?)
    }
}
