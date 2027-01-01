//! An in-process fake relay for tests: [`FakeRelay`] answers the HTTPS API
//! as an [`HttpBackend`], and [`FakePhoenix`] is a local WebSocket server
//! speaking Phoenix Channels v2 frames, authenticating sockets exactly as
//! §7.2 says. Both share one state, and tests can make the relay
//! misbehave (substitute logs, ignore heartbeats, drop sockets).
//!
//! It is deliberately small: enough protocol to drive the client, not a
//! second relay implementation. The real relay is `relay/` (#1117); the
//! end-to-end harness (#1123) runs the client against it.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use uuid::Uuid;

use crate::relay::device_log::{
    DeviceRecord, LogEntry, RecordBody, VerifiedLog, WireEntry, decode_wire,
};
use crate::relay::encoding::{RelayOrigin, b64, b64_decode, b64_decode_fixed};
use crate::relay::http::{HttpBackend, HttpRequest, HttpResponse, Method};
use crate::relay::layouts::{TokenOpKind, socket_auth, token_op, verify_device_signature};

#[derive(Debug, Clone)]
pub struct AccessRec {
    pub account: Uuid,
    pub device: Option<[u8; 32]>,
    pub family: u64,
    pub expired: bool,
}

#[derive(Debug, Clone)]
pub struct RefreshRec {
    pub account: Uuid,
    pub device: Option<[u8; 32]>,
    pub family: u64,
    pub consumed: bool,
}

pub enum TokenTamper {
    /// Issue for another account.
    Account(Uuid),
    /// Bind to another device, or to none.
    Device(Option<[u8; 32]>),
}

/// How the relay answers a device that revokes itself. `Pretended` and
/// `AckedUnappended` append nothing, the others append the entry; every
/// one refuses the device's tokens, pushes `device_revoked` and closes its
/// socket.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelfRevoke {
    /// The relay as specified (§6.5, #1421): the reply, then the close.
    #[default]
    Acked,
    /// The close comes first, so the reply never arrives (a relay from
    /// before #1421, or a reply lost on the way).
    Unacked,
    /// An `ok` reply whose head hash is not the entry the device signed.
    WrongHead,
    /// An `ok` reply with the entry's hash under another seq.
    WrongSeq,
    /// An `ok` reply naming the entry, which the relay did not append.
    AckedUnappended,
    /// Nothing is appended and nothing is answered: the relay only says
    /// the device is revoked.
    Pretended,
}

#[derive(Default)]
pub struct FakeState {
    /// Hold the next successful reply to this push event (computed at
    /// once) until released. Later frames on the socket are still answered
    /// meanwhile.
    pub reply_gate: Option<(&'static str, std::sync::Arc<super::fake_pages::ListGate>)>,
    pub discovery: Value,
    pub discovery_fetches: usize,
    pub accounts: HashMap<Uuid, (String, Vec<LogEntry>)>,
    /// Per account: `device_log_get` serves this instead of the real log.
    pub served_logs: HashMap<Uuid, Vec<LogEntry>>,
    /// Page size for `device_log_get` (the relay pages at 1000).
    pub log_page_size: Option<usize>,
    /// Answer each `device_log_get` only after this delay.
    pub log_reply_delay: Option<std::time::Duration>,
    pub log_get_calls: usize,
    /// Never answer this many of the next `device_log_get`s.
    pub drop_log_replies: usize,
    /// Refuse every `device_log_get` with this code.
    pub log_get_error: Option<&'static str>,
    /// The `retry_after` of every error reply on the control socket.
    pub retry_after: Option<u64>,
    /// Serve from seq 0 whatever `since_seq` asks for.
    pub ignore_since: bool,
    /// Tamper with the tokens the refresh and device-key endpoints issue.
    pub tamper_tokens: Option<TokenTamper>,
    /// Every HTTP request fails as if the relay were unreachable.
    pub unreachable: bool,
    /// Answer the next refresh with this status and error code.
    pub refresh_error: Option<(u16, String)>,
    /// `browser_url` returned by `POST /login/oidc`.
    pub oidc_browser_url: Option<String>,
    pub access: HashMap<String, AccessRec>,
    pub refresh: HashMap<String, RefreshRec>,
    pub revoked_families: HashSet<u64>,
    pub next_family: u64,
    pub next_token: u64,
    pub refresh_calls: usize,
    pub token_device_calls: usize,
    /// Refuse every `POST /tokens/device` with `403` and this code.
    pub refuse_device_tokens: Option<&'static str>,
    pub socket_nonce_calls: usize,
    pub invites: HashSet<String>,
    pub token_nonces: HashMap<[u8; 32], (Uuid, [u8; 32])>,
    /// nonce -> (account, device, the access token that fetched it).
    pub socket_nonces: HashMap<[u8; 32], (Uuid, [u8; 32], String)>,
    pub revoked_devices: HashSet<[u8; 32]>,
    /// What the relay does when a device revokes itself (§6.5).
    pub self_revoke: SelfRevoke,
    /// Append a revocation of another device without cutting that device
    /// off, so it can still read the log that shows it (a relay whose
    /// clean-up failed).
    pub revokes_without_cut_off: bool,
    pub enrolments: HashMap<String, Enrolment>,
    /// Hold the next answer to a redeemed ticket (computed at once) until
    /// released.
    pub redeem_gate: Option<std::sync::Arc<super::fake_pages::ListGate>>,
    /// ticket id -> (account, creator, SHA-256 of code, SHA-256 of secret).
    pub tickets: HashMap<String, TicketRow>,
    /// The `Sec-WebSocket-Protocol` header of every socket upgrade.
    pub seen_protocols: Vec<String>,
    pub socket_rejections: Vec<String>,
    /// Refuse the next sockets with this code, this many times.
    pub refuse_sockets: Option<(&'static str, u32)>,
    pub connections: usize,
    pub ignore_heartbeats: bool,
    /// Answer heartbeats only after this delay (a slow relay or network).
    pub heartbeat_delay: Option<std::time::Duration>,
    pub sockets: HashMap<[u8; 32], mpsc::UnboundedSender<Message>>,
    pub socket_accounts: HashMap<[u8; 32], Uuid>,
    /// Answer no `phx_join` until this is true.
    pub join_gate: Option<tokio::sync::watch::Receiver<bool>>,
    /// Close the socket with `1013` instead of answering a `phx_join` of a
    /// topic with this prefix (§7.3: the relay cannot check it).
    pub joins_unavailable: Option<&'static str>,
    pub joins: Vec<(String, Value)>,
    /// Every `phx_join`, by topic and joining device.
    pub joins_by: Vec<(String, [u8; 32])>,
    pub pushes: Vec<(String, String, Value)>,
    /// Rejoin payloads: the frames a socket sent, in order.
    pub frames: Vec<Value>,
    /// `enrol_request` payloads sent to approving devices, in order.
    pub enrol_pushes: Vec<Value>,
    /// Lifetime of new enrolment tickets (600 s when `None`).
    pub ticket_expires_in: Option<u64>,
    /// Answers to `POST /login/poll`, in order (`"pending"`, `"denied"`,
    /// or an error code such as `"slow_down"`); `pending` once empty.
    pub oidc_script: std::collections::VecDeque<&'static str>,
    /// When each `POST /login/poll` arrived.
    pub oidc_polls: Vec<tokio::time::Instant>,
    /// Teams, invites and team presence (`fake_teams`).
    pub teams_fake: super::fake_teams::TeamsFake,
    /// Pages and the content host (`fake_pages`).
    pub pages_fake: super::fake_pages::PagesFake,
    /// The mailbox (`fake_mailbox`).
    pub mailbox_fake: super::fake_mailbox::MailboxFake,
}

impl FakeState {
    /// What the relay does to a revoked device (§6.5): refuse its tokens,
    /// tell it, and close its socket with `4010`.
    pub fn cut_off(&mut self, device: &[u8; 32]) {
        if let Some(tx) = self.sockets.get(device) {
            let id = b64(device);
            let push =
                json!([null, null, format!("device:{id}"), "device_revoked", {"device_id": id}]);
            let _ = tx.send(Message::Text(push.to_string().into()));
        }
        self.cut_off_unannounced(device);
    }

    /// [`Self::cut_off`] with no `device_revoked` push.
    pub fn cut_off_unannounced(&mut self, device: &[u8; 32]) {
        self.revoked_devices.insert(*device);
        let families: Vec<u64> = (self.access.values())
            .filter(|r| r.device == Some(*device))
            .map(|r| r.family)
            .chain(
                (self.refresh.values())
                    .filter(|r| r.device == Some(*device))
                    .map(|r| r.family),
            )
            .collect();
        self.revoked_families.extend(families);
        if let Some(tx) = self.sockets.get(device) {
            // The writer stops at a close: frames queued after it are lost.
            let _ = tx.send(Message::Close(Some(CloseFrame {
                code: CloseCode::from(4010),
                reason: "token_revoked".into(),
            })));
        }
    }

    /// `device_log_updated` with the account's head to every socket of it
    /// (§6.6, `Devices.announce`). The real relay also tells recent peers
    /// in other accounts; the fake does not.
    fn announce_log(&self, account: Uuid) {
        let Some(head) = self.accounts.get(&account).and_then(|(_, log)| log.last()) else {
            return;
        };
        let push = json!([null, null, format!("user:{account}"), "device_log_updated",
            {"account_id": account.to_string(),
             "head": {"seq": head.seq, "hash": b64(&head.hash())}}]);
        for (device, tx) in &self.sockets {
            if self.socket_accounts.get(device) == Some(&account) {
                let _ = tx.send(Message::Text(push.to_string().into()));
            }
        }
    }

    /// The rest of an append after its reply went out ([`AfterReply`]).
    fn finish_append(&mut self, after: AfterReply) {
        if let Some(device) = after.cut {
            self.cut_off(&device);
        }
        if let Some(account) = after.announce {
            self.announce_log(account);
        }
    }

    /// Whether discovery offers teams (off by default, as before #1166).
    pub fn teams_enabled(&self) -> bool {
        self.discovery["features"]["teams"] == json!(true)
    }

    fn tamper(&self, mut issued: Value) -> Value {
        match &self.tamper_tokens {
            Some(TokenTamper::Account(a)) => issued["account_id"] = json!(a.to_string()),
            Some(TokenTamper::Device(d)) => issued["device_id"] = json!(d.map(|d| b64(&d))),
            None => {}
        }
        issued
    }

    pub fn issue(&mut self, account: Uuid, device: Option<[u8; 32]>, family: Option<u64>) -> Value {
        let family = family.unwrap_or_else(|| {
            self.next_family += 1;
            self.next_family
        });
        self.next_token += 1;
        let access = format!("cra_{:043}", self.next_token);
        let refresh = format!("crr_{:043}", self.next_token);
        self.access.insert(
            access.clone(),
            AccessRec {
                account,
                device,
                family,
                expired: false,
            },
        );
        self.refresh.insert(
            refresh.clone(),
            RefreshRec {
                account,
                device,
                family,
                consumed: false,
            },
        );
        json!({
            "account_id": account.to_string(),
            "device_id": device.map(|d| b64(&d)),
            "access_token": access,
            "access_expires_in": 3600,
            "refresh_token": refresh,
            "refresh_expires_in": 5184000,
        })
    }

    pub(super) fn access(&self, token: Option<&str>) -> Option<AccessRec> {
        let rec = self.access.get(token?)?;
        if rec.expired || self.revoked_families.contains(&rec.family) {
            return None;
        }
        Some(rec.clone())
    }

    /// Mark every access token as expired (forces a refresh).
    pub fn expire_access_tokens(&mut self) {
        for a in self.access.values_mut() {
            a.expired = true;
        }
    }

    /// Whether any account's log ever named `device` (§6.4).
    fn known_device(&self, device: &[u8; 32]) -> bool {
        self.accounts
            .values()
            .flat_map(|(_, log)| log)
            .any(|e| DeviceRecord::parse(&e.record).is_ok_and(|r| r.subject == *device))
    }

    fn active_in_log(&self, account: Uuid, device: &[u8; 32]) -> bool {
        self.accounts.get(&account).is_some_and(|(_, log)| {
            VerifiedLog::verify(account, log)
                .is_ok_and(|v| v.state().active_device(device).is_some())
        })
    }
}

pub struct Enrolment {
    pub account: Uuid,
    pub device: [u8; 32],
    pub poll_secret: String,
    pub approved_log: Option<Vec<LogEntry>>,
    pub denied: bool,
}

/// The fake relay's HTTPS side.
#[derive(Clone)]
pub struct FakeRelay {
    pub origin: RelayOrigin,
    pub state: Arc<Mutex<FakeState>>,
}

pub(super) fn err(status: u16, code: &str) -> HttpResponse {
    HttpResponse {
        status,
        body: json!({"error": {"code": code, "message": code}})
            .to_string()
            .into_bytes(),
    }
}

pub(super) fn ok(v: Value) -> HttpResponse {
    HttpResponse {
        status: 200,
        body: v.to_string().into_bytes(),
    }
}

pub fn discovery_doc() -> Value {
    json!({
        "protocol": "claudette-relay", "versions": [1], "server_version": "0.0.0-test",
        "features": {"pipe": true, "direct_wss": true, "oidc": true, "invite_codes": true},
        "limits": {}
    })
}

impl FakeRelay {
    pub fn new(origin: RelayOrigin) -> Self {
        let state = FakeState {
            discovery: discovery_doc(),
            ..Default::default()
        };
        Self {
            origin,
            state: Arc::new(Mutex::new(state)),
        }
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().unwrap()
    }

    fn handle(&self, req: &HttpRequest) -> HttpResponse {
        let path = req
            .url
            .strip_prefix(self.origin.as_str())
            .unwrap_or(&req.url)
            .to_string();
        let body = req.body.clone().unwrap_or(Value::Null);
        let s = |k: &str| {
            body.get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let bearer = req.bearer.as_ref().map(|b| b.expose().to_string());
        let mut st = self.lock();
        if let Some(resp) =
            super::fake_pages::route(&self.origin, &mut st, req, &path, bearer.as_deref()).or_else(
                || super::fake_mailbox::route(&self.origin, &mut st, req, &path, bearer.as_deref()),
            )
        {
            return resp;
        }
        match (req.method, path.as_str()) {
            (Method::Get, "/.well-known/claudette-relay") => {
                st.discovery_fetches += 1;
                ok(st.discovery.clone())
            }
            (Method::Post, "/api/v1/login/invite") => {
                if !st.invites.remove(&s("code")) {
                    return err(400, "invalid_invite");
                }
                let account = Uuid::new_v4();
                st.accounts.insert(account, (s("display_name"), Vec::new()));
                let tokens = st.issue(account, None, None);
                ok(json!({"tokens": tokens, "account": {
                    "account_id": account.to_string(), "display_name": s("display_name"), "created": true}}))
            }
            (Method::Post, "/api/v1/tokens/refresh") => {
                st.refresh_calls += 1;
                if let Some((status, code)) = st.refresh_error.take() {
                    return err(status, &code);
                }
                let token = s("refresh_token");
                let Some(rec) = st.refresh.get(&token).cloned() else {
                    return err(401, "token_invalid");
                };
                if rec.consumed {
                    // §5.1: reuse revokes the whole family.
                    st.revoked_families.insert(rec.family);
                    return err(401, "refresh_reused");
                }
                if st.revoked_families.contains(&rec.family) {
                    return err(401, "token_revoked");
                }
                st.refresh.get_mut(&token).unwrap().consumed = true;
                let issued = st.issue(rec.account, rec.device, Some(rec.family));
                ok(st.tamper(issued))
            }
            (Method::Post, "/api/v1/tokens/revoke") => {
                let Some(rec) = st.access(bearer.as_deref()) else {
                    return err(401, "token_invalid");
                };
                if s("scope") == "all_devices" {
                    // §5.1: needs a device signature over token_op, op 2.
                    let Some(device) = rec.device else {
                        return err(403, "pre_enrolment_only");
                    };
                    let Ok(nonce) = b64_decode_fixed::<32>("n", &s("nonce")) else {
                        return err(403, "nonce_invalid");
                    };
                    if st.token_nonces.remove(&nonce) != Some((rec.account, device)) {
                        return err(403, "nonce_invalid");
                    }
                    let sig = b64_decode_fixed::<64>("s", &s("signature")).unwrap_or([0; 64]);
                    let msg = token_op(
                        TokenOpKind::RevokeAllDevices,
                        &self.origin,
                        &nonce,
                        &rec.account,
                        &device,
                    );
                    if verify_device_signature(&device, &msg, &sig).is_err() {
                        return err(403, "signature_invalid");
                    }
                    let families: Vec<u64> = st
                        .access
                        .values()
                        .filter(|a| a.account == rec.account)
                        .map(|a| a.family)
                        .collect();
                    st.revoked_families.extend(families);
                    return ok(json!({"revoked": 7}));
                }
                st.revoked_families.insert(rec.family);
                ok(json!({"revoked": 2}))
            }
            (Method::Post, "/api/v1/tokens/nonce") => {
                let account = Uuid::parse_str(&s("account_id")).unwrap();
                let device = b64_decode_fixed::<32>("d", &s("device_id")).unwrap();
                let nonce: [u8; 32] = rand::random();
                st.token_nonces.insert(nonce, (account, device));
                ok(json!({"nonce": b64(&nonce), "expires_in": 60}))
            }
            (Method::Post, "/api/v1/tokens/device") => {
                st.token_device_calls += 1;
                if let Some(code) = st.refuse_device_tokens {
                    return err(403, code);
                }
                let account = Uuid::parse_str(&s("account_id")).unwrap();
                let device = b64_decode_fixed::<32>("d", &s("device_id")).unwrap();
                let nonce = b64_decode_fixed::<32>("n", &s("nonce")).unwrap();
                if st.token_nonces.remove(&nonce) != Some((account, device)) {
                    return err(403, "nonce_invalid");
                }
                if st.revoked_devices.contains(&device) || !st.active_in_log(account, &device) {
                    return err(403, "device_revoked");
                }
                let sig = b64_decode_fixed::<64>("s", &s("signature")).unwrap();
                let msg = token_op(
                    TokenOpKind::IssueTokens,
                    &self.origin,
                    &nonce,
                    &account,
                    &device,
                );
                if verify_device_signature(&device, &msg, &sig).is_err() {
                    return err(403, "signature_invalid");
                }
                let issued = st.issue(account, Some(device), None);
                ok(st.tamper(issued))
            }
            (Method::Get, "/api/v1/account") => {
                let Some(rec) = st.access(bearer.as_deref()) else {
                    return err(401, "token_expired");
                };
                let (name, log) = st.accounts.get(&rec.account).cloned().unwrap();
                let head = log
                    .last()
                    .map(|e| json!({"seq": e.seq, "hash": b64(&e.hash())}));
                ok(
                    json!({"account_id": rec.account.to_string(), "display_name": name,
                          "device_id": rec.device.map(|d| b64(&d)), "head": head, "oidc_linked": false}),
                )
            }
            (Method::Post, "/api/v1/devices/root") => {
                let Some(rec) = st.access(bearer.as_deref()) else {
                    return err(401, "token_expired");
                };
                let wire: WireEntry = serde_json::from_value(body["entry"].clone()).unwrap();
                let entries = decode_wire(&[wire]).unwrap();
                let Ok(v) = VerifiedLog::verify(rec.account, &entries) else {
                    return err(400, "device_log_invalid");
                };
                // A key any account's log ever named, as in `Devices.append`.
                if st.known_device(&v.root()) {
                    return err(400, "device_log_invalid");
                }
                let acct = st.accounts.get_mut(&rec.account).unwrap();
                if !acct.1.is_empty() {
                    return err(409, "log_not_empty");
                }
                acct.1 = entries.clone();
                let tokens = st.issue(rec.account, Some(v.root()), None);
                ok(json!({"tokens": tokens, "head": {"seq": 0, "hash": b64(&entries[0].hash())}}))
            }
            (Method::Post, "/api/v1/enrolments/redeem") => {
                use sha2::{Digest, Sha256};
                let hash: [u8; 32] = if body.get("code").is_some() {
                    Sha256::digest(s("code").as_bytes()).into()
                } else {
                    let secret = b64_decode_fixed::<32>("s", &s("secret")).unwrap_or([0; 32]);
                    Sha256::digest(secret).into()
                };
                let found = st
                    .tickets
                    .iter()
                    .find(|(_, t)| t.2 == hash || t.3 == hash)
                    .map(|(id, t)| (id.clone(), *t));
                let Some((ticket_id, (account, creator, _, _))) = found else {
                    return err(400, "invalid_ticket");
                };
                let request = b64_decode("r", &s("request")).unwrap_or_default();
                let device =
                    b64_decode_fixed::<32>("d", body["device"]["device_id"].as_str().unwrap_or(""))
                        .unwrap_or([0; 32]);
                let sig = b64_decode_fixed::<64>("s", &s("signature")).unwrap_or([0; 64]);
                if verify_device_signature(&device, &request, &sig).is_err() {
                    return err(400, "signature_invalid");
                }
                // §6.4: a key any account's log ever named, checked before
                // the ticket is used up.
                if st.known_device(&device) {
                    return err(409, "device_known");
                }
                st.tickets.remove(&ticket_id);
                let enrolment_id = Uuid::new_v4().to_string();
                let poll_secret = b64(&rand::random::<[u8; 32]>());
                st.enrolments.insert(
                    enrolment_id.clone(),
                    Enrolment {
                        account,
                        device,
                        poll_secret: poll_secret.clone(),
                        approved_log: None,
                        denied: false,
                    },
                );
                let payload = json!({"enrolment_id": enrolment_id, "via": "ticket", "ticket_id": ticket_id,
                     "device": body["device"], "request": s("request"), "signature": s("signature"),
                     "expires_in": 600});
                st.enrol_pushes.push(payload.clone());
                if let Some(tx) = st.sockets.get(&creator) {
                    let push = json!([
                        null,
                        null,
                        format!("device:{}", b64(&creator)),
                        "enrol_request",
                        payload
                    ]);
                    let _ = tx.send(Message::Text(push.to_string().into()));
                }
                ok(
                    json!({"enrolment_id": enrolment_id, "poll_secret": poll_secret, "expires_in": 600}),
                )
            }
            (Method::Post, "/api/v1/enrolments/poll") => {
                let id = s("enrolment_id");
                let Some(e) = st.enrolments.get(&id) else {
                    return err(410, "enrolment_expired");
                };
                if e.poll_secret != s("poll_secret") {
                    return err(410, "enrolment_expired");
                }
                if e.denied {
                    return ok(json!({"status": "denied"}));
                }
                let Some(log) = e.approved_log.clone() else {
                    return ok(json!({"status": "pending"}));
                };
                let (account, device) = (e.account, e.device);
                st.enrolments.remove(&id);
                let tokens = st.issue(account, Some(device), None);
                let wire: Vec<WireEntry> = log.iter().map(LogEntry::to_wire).collect();
                ok(json!({"status": "approved", "tokens": tokens, "log": wire}))
            }
            (Method::Post, "/api/v1/login/oidc") => {
                let url = st
                    .oidc_browser_url
                    .clone()
                    .unwrap_or_else(|| format!("{}/login/oidc/1", self.origin.as_str()));
                ok(
                    json!({"login_id": Uuid::new_v4().to_string(), "poll_secret": "p",
                          "browser_url": url, "user_code": "482-913",
                          "expires_in": 600, "interval": 5}),
                )
            }
            (Method::Post, "/api/v1/login/poll") => {
                st.oidc_polls.push(tokio::time::Instant::now());
                match st.oidc_script.pop_front().unwrap_or("pending") {
                    status @ ("pending" | "denied") => ok(json!({"status": status})),
                    code => err(400, code),
                }
            }
            (Method::Post, "/api/v1/socket/nonce") => {
                st.socket_nonce_calls += 1;
                let Some(rec) = st.access(bearer.as_deref()) else {
                    return err(401, "token_expired");
                };
                let Some(device) = rec.device else {
                    return err(403, "pre_enrolment_only");
                };
                let nonce: [u8; 32] = rand::random();
                st.socket_nonces.insert(
                    nonce,
                    (rec.account, device, bearer.clone().unwrap_or_default()),
                );
                ok(json!({"nonce": b64(&nonce), "expires_in": 60}))
            }
            _ => err(404, "unsupported_version"),
        }
    }
}

#[async_trait::async_trait]
impl HttpBackend for FakeRelay {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        if self.lock().unreachable {
            return Err("connection refused".into());
        }
        let response = self.handle(&request);
        if request.url.ends_with("/api/v1/enrolments/redeem") {
            let gate = self.lock().redeem_gate.take();
            if let Some(gate) = gate {
                gate.arrived.notify_one();
                gate.release.notified().await;
            }
        }
        if request.url.ends_with("/api/v1/mailbox/items") && request.method == Method::Post {
            let (lost, gate) = {
                let mut st = self.lock();
                (
                    std::mem::take(&mut st.mailbox_fake.lose_answer),
                    st.mailbox_fake.post_gate.clone(),
                )
            };
            if let Some(gate) = gate {
                gate.arrived.notify_one();
                gate.release.notified().await;
            }
            if lost {
                return Err("connection reset".into());
            }
        }
        if request.url.ends_with("/api/v1/pages") {
            let gate = {
                let mut st = self.lock();
                match request.method {
                    Method::Post if st.pages_fake.drop_answers > 0 => {
                        st.pages_fake.drop_answers -= 1;
                        return Err("connection reset".into());
                    }
                    Method::Get => st.pages_fake.list_gate.take(),
                    _ => None,
                }
            };
            if let Some(gate) = gate {
                gate.arrived.notify_one();
                gate.release.notified().await;
            }
        }
        Ok(response)
    }
}

/// The fake relay's Phoenix side.
pub struct FakePhoenix {
    pub relay: FakeRelay,
    pub task: tokio::task::JoinHandle<()>,
}

impl Drop for FakePhoenix {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakePhoenix {
    /// Bind on loopback. The relay origin is `http://127.0.0.1:<port>`.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = RelayOrigin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let relay = FakeRelay::new(origin);
        let r = relay.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let r = r.clone();
                tokio::spawn(async move { serve_socket(r, tcp).await });
            }
        });
        Self { relay, task }
    }

    pub fn ws_url(&self) -> String {
        format!("{}/socket/v1/websocket", self.relay.origin.ws_origin())
    }

    /// Push an event to a device's socket on `device:<id>`.
    pub fn push_to(&self, device: &[u8; 32], event: &str, payload: Value) -> bool {
        let st = self.relay.lock();
        let Some(tx) = st.sockets.get(device) else {
            return false;
        };
        let frame = json!([
            null,
            null,
            format!("device:{}", b64(device)),
            event,
            payload
        ]);
        tx.send(Message::Text(frame.to_string().into())).is_ok()
    }

    /// Send a raw frame to a device's socket.
    pub fn send_raw(&self, device: &[u8; 32], frame: Value) -> bool {
        let st = self.relay.lock();
        st.sockets
            .get(device)
            .is_some_and(|tx| tx.send(Message::Text(frame.to_string().into())).is_ok())
    }

    /// Close every socket (the relay restarting).
    pub fn drop_all(&self) {
        let mut st = self.relay.lock();
        for (_, tx) in st.sockets.drain() {
            let _ = tx.send(Message::Close(None));
        }
    }
}

/// What a push still has to do once its reply is sent. It belongs to the
/// socket that sent the push, so no other socket's push can run it early.
#[derive(Default)]
struct AfterReply {
    /// The device that revoked itself: cut off after its reply (§6.5).
    cut: Option<[u8; 32]>,
    /// The account whose log grew with it, told after the cut.
    announce: Option<Uuid>,
}

pub struct Authed {
    pub account: Uuid,
    pub device: [u8; 32],
}

fn reject(code: &str) -> ErrorResponse {
    let mut resp = ErrorResponse::new(Some(
        json!({"error": {"code": code, "message": code}}).to_string(),
    ));
    *resp.status_mut() = StatusCode::FORBIDDEN;
    resp
}

/// §7.2 socket authentication, as the relay does it.
fn authenticate(relay: &FakeRelay, req: &Request) -> Result<Authed, &'static str> {
    let protocols = req
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    relay.lock().seen_protocols.push(protocols.clone());
    let parts: Vec<&str> = protocols.split(',').map(str::trim).collect();
    if !parts.contains(&"phoenix") {
        return Err("token_invalid");
    }
    let bearer: Vec<&str> = parts
        .iter()
        .filter_map(|p| p.strip_prefix("base64url.bearer.phx."))
        .collect();
    let [encoded] = bearer.as_slice() else {
        return Err("token_invalid");
    };
    // Phoenix: Base.decode64(_, padding: false), standard alphabet.
    let token = STANDARD_NO_PAD
        .decode(encoded)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .ok_or("token_invalid")?;
    let query: HashMap<String, String> =
        url::form_urlencoded::parse(req.uri().query().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
    if query.get("vsn").map(String::as_str) != Some("2.0.0") {
        return Err("invalid_request");
    }
    let mut st = relay.lock();
    let rec = st.access(Some(&token)).ok_or("token_expired")?;
    let device = rec.device.ok_or("token_invalid")?;
    let q_device = b64_decode_fixed::<32>("d", query.get("device_id").map_or("", |v| v))
        .map_err(|_| "token_invalid")?;
    if q_device != device {
        return Err("token_invalid");
    }
    if st.revoked_devices.contains(&device) {
        return Err("device_revoked");
    }
    if let Some((code, left)) = st.refuse_sockets.filter(|(_, left)| *left > 0) {
        st.refuse_sockets = Some((code, left - 1));
        return Err(code);
    }
    let nonce = b64_decode_fixed::<32>("n", query.get("nonce").map_or("", |v| v))
        .map_err(|_| "nonce_invalid")?;
    // The nonce is bound to the token that fetched it.
    if st.socket_nonces.remove(&nonce) != Some((rec.account, device, token.clone())) {
        return Err("nonce_invalid");
    }
    let sig = b64_decode_fixed::<64>("s", query.get("sig").map_or("", |v| v))
        .map_err(|_| "signature_invalid")?;
    let msg = socket_auth(&relay.origin, &nonce, &rec.account, &device);
    verify_device_signature(&device, &msg, &sig).map_err(|_| "signature_invalid")?;
    Ok(Authed {
        account: rec.account,
        device,
    })
}

/// (account, creator, SHA-256 of code, SHA-256 of secret).
pub type TicketRow = (Uuid, [u8; 32], [u8; 32], [u8; 32]);

async fn serve_socket(relay: FakeRelay, tcp: tokio::net::TcpStream) {
    let mut authed: Option<Authed> = None;
    let r2 = relay.clone();
    // The handshake callback's `Err` type is fixed by tungstenite.
    #[allow(clippy::result_large_err)]
    let callback = |req: &Request, mut resp: Response| match authenticate(&r2, req) {
        Ok(a) => {
            authed = Some(a);
            resp.headers_mut().insert(
                "sec-websocket-protocol",
                HeaderValue::from_static("phoenix"),
            );
            Ok(resp)
        }
        Err(code) => {
            r2.lock().socket_rejections.push(code.to_string());
            Err(reject(code))
        }
    };
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(tcp, callback).await else {
        return;
    };
    let Some(me) = authed else { return };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    {
        let mut st = relay.lock();
        st.connections += 1;
        st.sockets.insert(me.device, tx.clone());
        st.socket_accounts.insert(me.device, me.account);
    }
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            let close = matches!(m, Message::Close(_));
            if sink.send(m).await.is_err() || close {
                break;
            }
        }
    });
    let device_topic = format!("device:{}", b64(&me.device));
    let user_topic = format!("user:{}", me.account);
    let send = |v: Value| {
        let _ = tx.send(Message::Text(v.to_string().into()));
    };
    while let Some(Ok(msg)) = stream.next().await {
        let Message::Text(text) = msg else { continue };
        let frame: Value = serde_json::from_str(&text).unwrap();
        relay.lock().frames.push(frame.clone());
        let [join_ref, r, topic, event, payload] = [0, 1, 2, 3, 4].map(|i| frame[i].clone());
        let topic_s = topic.as_str().unwrap_or("").to_string();
        let reply = |status: &str, response: Value| json!([join_ref, r, topic, "phx_reply", {"status": status, "response": response}]);
        match event.as_str().unwrap_or("") {
            "heartbeat" => {
                let (ignore, delay) = {
                    let st = relay.lock();
                    (st.ignore_heartbeats, st.heartbeat_delay)
                };
                if ignore {
                    continue;
                }
                if let Some(delay) = delay {
                    let tx = tx.clone();
                    let frame = reply("ok", json!({}));
                    tokio::spawn(async move {
                        tokio::time::sleep(delay).await;
                        let _ = tx.send(Message::Text(frame.to_string().into()));
                    });
                } else {
                    send(reply("ok", json!({})));
                }
            }
            "phx_join" => {
                let gate = relay.lock().join_gate.clone();
                if let Some(mut gate) = gate {
                    let _ = gate.wait_for(|open| *open).await;
                }
                {
                    let mut st = relay.lock();
                    st.joins.push((topic_s.clone(), payload.clone()));
                    st.joins_by.push((topic_s.clone(), me.device));
                    if st.joins_unavailable.is_some_and(|p| topic_s.starts_with(p)) {
                        let _ = tx.send(Message::Close(Some(CloseFrame {
                            code: 1013.into(),
                            reason: "unavailable".into(),
                        })));
                        continue;
                    }
                }
                if topic_s == device_topic {
                    send(reply("ok", json!({})));
                } else if topic_s == user_topic {
                    send(reply("ok", json!({})));
                    let meta = json!({"phx_ref": "ref-self", "device_id": b64(&me.device),
                                      "online_at": 1, "connectable": false,
                                      "app_version": payload.get("app_version")});
                    send(json!([join_ref, null, user_topic, "presence_state",
                                {b64(&me.device): {"metas": [meta.clone()]}}]));
                    let st = relay.lock();
                    for (dev, acct) in &st.socket_accounts {
                        if *acct == me.account
                            && *dev != me.device
                            && let Some(other) = st.sockets.get(dev)
                        {
                            let diff = json!([null, null, user_topic, "presence_diff",
                                {"joins": {b64(&me.device): {"metas": [meta]}}, "leaves": {}}]);
                            let _ = other.send(Message::Text(diff.to_string().into()));
                        }
                    }
                } else if topic_s.starts_with("team:") {
                    let joined = super::fake_teams::join(&mut relay.lock(), &me, &topic_s);
                    match joined {
                        Ok(state) => {
                            send(reply("ok", json!({})));
                            send(json!([join_ref, null, topic_s, "presence_state", state]));
                        }
                        Err(code) => send(reply("error", json!({"code": code}))),
                    }
                } else {
                    send(reply("error", json!({"code": "unauthorized_topic"})));
                }
            }
            "phx_leave" => {
                if let Ok(team) = Uuid::parse_str(topic_s.strip_prefix("team:").unwrap_or("")) {
                    let mut st = relay.lock();
                    if let Some(j) = st.teams_fake.joined.get_mut(&team) {
                        j.remove(&me.device);
                    }
                }
                send(reply("ok", json!({})));
            }
            // Never answered: lets tests exercise the reply timeout.
            "black_hole" => {}
            ev => {
                relay
                    .lock()
                    .pushes
                    .push((topic_s.clone(), ev.to_string(), payload.clone()));
                let mut after = AfterReply::default();
                let response = handle_push(&relay, &me, ev, &payload, &mut after);
                let dropped = match ev {
                    "team_invite_redeem" => relay.lock().teams_fake.drop_redeem_reply,
                    "team_create" => relay.lock().teams_fake.drop_create_reply,
                    _ => false,
                };
                // Only a reply that succeeded uses the gate up.
                let gate = match &response {
                    Ok(_) => relay.lock().reply_gate.take_if(|(e, _)| *e == ev),
                    Err(_) => None,
                };
                if let (Some((_, gate)), Ok(v)) = (gate, &response) {
                    // Answered, but the answer is held: the read loop goes
                    // on, so pushes sent meanwhile are answered first.
                    let (tx, relay) = (tx.clone(), relay.clone());
                    let frame = reply("ok", v.clone());
                    tokio::spawn(async move {
                        gate.arrived.notify_one();
                        gate.release.notified().await;
                        let _ = tx.send(Message::Text(frame.to_string().into()));
                        relay.lock().finish_append(after);
                    });
                    continue;
                }
                let slow = (ev == "device_log_get")
                    .then(|| relay.lock().log_reply_delay)
                    .flatten();
                if let Some(delay) = slow {
                    tokio::time::sleep(delay).await;
                }
                let dropped = dropped
                    || ev == "device_log_get" && {
                        let left = &mut relay.lock().drop_log_replies;
                        std::mem::replace(left, left.saturating_sub(1)) > 0
                    };
                match response {
                    _ if dropped => {}
                    Ok(v) => send(reply("ok", v)),
                    Err(code) => {
                        let mut error = json!({"code": code, "message": code});
                        if let Some(secs) = relay.lock().retry_after {
                            error["retry_after"] = json!(secs);
                        }
                        send(reply("error", error));
                    }
                }
                relay.lock().finish_append(after);
            }
        }
    }
    {
        let mut st = relay.lock();
        if st
            .sockets
            .get(&me.device)
            .is_some_and(|t| t.same_channel(&tx))
        {
            st.sockets.remove(&me.device);
            for j in st.teams_fake.joined.values_mut() {
                j.remove(&me.device);
            }
        }
    }
    drop(tx);
    writer.abort();
}

fn handle_push(
    relay: &FakeRelay,
    me: &Authed,
    event: &str,
    payload: &Value,
    after: &mut AfterReply,
) -> Result<Value, &'static str> {
    let mut st = relay.lock();
    if event.starts_with("team_") {
        return super::fake_teams::handle(&mut st, me, event, payload);
    }
    match event {
        "presence_update" => Ok(json!({})),
        // §13: the fake records the push (above) and checks only the flag.
        "push_register" | "push_wake" => {
            if st.discovery["features"]["push"] == json!(true) {
                Ok(json!({}))
            } else {
                Err("feature_disabled")
            }
        }
        "enrol_ticket_create" => {
            use sha2::{Digest, Sha256};
            let ticket_id = Uuid::new_v4().to_string();
            let code = "K7QM2XPA9DRT".to_string();
            let secret: [u8; 32] = rand::random();
            st.tickets.insert(
                ticket_id.clone(),
                (
                    me.account,
                    me.device,
                    Sha256::digest(code.as_bytes()).into(),
                    Sha256::digest(secret).into(),
                ),
            );
            Ok(
                json!({"ticket_id": ticket_id, "code": "K7QM-2XPA-9DRT", "secret": b64(&secret),
                      "expires_in": st.ticket_expires_in.unwrap_or(600)}),
            )
        }
        "device_log_get" => {
            let account = Uuid::parse_str(payload["account_id"].as_str().unwrap_or("")).unwrap();
            let since = payload["since_seq"].as_u64().unwrap_or(0) as usize;
            st.log_get_calls += 1;
            if let Some(code) = st.log_get_error {
                return Err(code);
            }
            let log = match st.served_logs.get(&account) {
                Some(o) => o.clone(),
                None => st
                    .accounts
                    .get(&account)
                    .map(|a| a.1.clone())
                    .unwrap_or_default(),
            };
            let page = st.log_page_size.unwrap_or(1000);
            let since = if st.ignore_since { 0 } else { since };
            let entries: Vec<WireEntry> = log
                .iter()
                .skip(since)
                .take(page)
                .map(LogEntry::to_wire)
                .collect();
            let head = log
                .last()
                .map(|e| json!({"seq": e.seq, "hash": b64(&e.hash())}));
            Ok(json!({"account_id": account.to_string(), "entries": entries, "head": head}))
        }
        "device_log_append" | "enrol_approve" => {
            let wire: WireEntry =
                serde_json::from_value(payload["entry"].clone()).map_err(|_| "invalid_request")?;
            let entry = decode_wire(&[wire])
                .map_err(|_| "invalid_request")?
                .remove(0);
            // §6.5: a revoked device loses its tokens and its socket with
            // the append.
            let revoked = DeviceRecord::parse(&entry.record)
                .ok()
                .filter(|r| {
                    event == "device_log_append" && matches!(r.body, RecordBody::Revoke { .. })
                })
                .map(|r| r.subject);
            let own_revoke = (revoked == Some(me.device)).then_some(st.self_revoke);
            if own_revoke == Some(SelfRevoke::Pretended) {
                st.cut_off(&me.device);
                return Err("unanswered");
            }
            let log = &mut st.accounts.get_mut(&me.account).unwrap().1;
            if entry.seq != log.len() as u64 {
                return Err("seq_conflict");
            }
            let mut next = log.clone();
            next.push(entry.clone());
            if VerifiedLog::verify(me.account, &next).is_err() {
                return Err("device_log_invalid");
            }
            if own_revoke != Some(SelfRevoke::AckedUnappended) {
                *log = next;
            }
            if event == "enrol_approve" {
                let id = payload["enrolment_id"].as_str().unwrap_or("").to_string();
                let log = log.clone();
                if let Some(e) = st.enrolments.get_mut(&id) {
                    e.approved_log = Some(log);
                }
            }
            match own_revoke {
                Some(SelfRevoke::Unacked) => {
                    st.cut_off(&me.device);
                    st.announce_log(me.account);
                }
                Some(how) => {
                    after.cut = Some(me.device);
                    after.announce = (how != SelfRevoke::AckedUnappended).then_some(me.account);
                }
                // Another device goes before the reply and before anyone
                // hears of the new log.
                None => {
                    if let Some(subject) = revoked.filter(|_| !st.revokes_without_cut_off) {
                        st.cut_off(&subject);
                    }
                    st.announce_log(me.account);
                }
            }
            if own_revoke == Some(SelfRevoke::WrongHead) {
                return Ok(json!({"head": {"seq": entry.seq, "hash": b64(&[7u8; 32])}}));
            }
            if own_revoke == Some(SelfRevoke::WrongSeq) {
                return Ok(json!({"head": {"seq": entry.seq + 1, "hash": b64(&entry.hash())}}));
            }
            Ok(json!({"head": {"seq": entry.seq, "hash": b64(&entry.hash())}}))
        }
        "connect_request" => {
            let to = b64_decode_fixed::<32>("to", payload["to_device_id"].as_str().unwrap_or(""))
                .map_err(|_| "invalid_request")?;
            let request = b64_decode("r", payload["request"].as_str().unwrap_or(""))
                .map_err(|_| "invalid_request")?;
            let parsed = crate::relay::layouts::ConnectRequest::parse(&request)
                .map_err(|_| "invalid_request")?;
            let Some(tx) = st.sockets.get(&to) else {
                return Err("device_offline");
            };
            let offer = json!([null, null, format!("device:{}", b64(&to)), "connect_offer",
                {"request": payload["request"], "signature": payload["signature"],
                 "guest": {"account_id": me.account.to_string(), "display_name": "Guest"}}]);
            let _ = tx.send(Message::Text(offer.to_string().into()));
            Ok(json!({"request_id": parsed.request_id.to_string()}))
        }
        "connect_response" => {
            let response = b64_decode("r", payload["response"].as_str().unwrap_or(""))
                .map_err(|_| "invalid_request")?;
            let parsed = crate::relay::layouts::ConnectResponse::parse(&response)
                .map_err(|_| "invalid_request")?;
            if let Some(tx) = st.sockets.get(&parsed.guest_device_id) {
                let answer = json!([
                    null,
                    null,
                    format!("device:{}", b64(&parsed.guest_device_id)),
                    "connect_answer",
                    payload
                ]);
                let _ = tx.send(Message::Text(answer.to_string().into()));
            }
            Ok(json!({}))
        }
        "connect_cancel" => Ok(json!({})),
        "enrol_deny" => {
            let id = payload["enrolment_id"].as_str().unwrap_or("").to_string();
            if let Some(e) = st.enrolments.get_mut(&id) {
                e.denied = true;
            }
            Ok(json!({}))
        }
        "enrol_ticket_revoke" => {
            let id = payload["ticket_id"].as_str().unwrap_or("");
            st.tickets.remove(id);
            Ok(json!({}))
        }
        _ => Err("invalid_request"),
    }
}
