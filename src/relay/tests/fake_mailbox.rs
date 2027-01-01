//! The fake relay's mailbox (§21.6, §21.7): enough to drive the client's
//! sending, receiving, withdraw and sent list, with hooks for tests to make
//! the relay refuse recipients, tamper with deliveries or inject items.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::fake::{FakeState, err, ok};
use crate::relay::encoding::{RelayOrigin, b64};
use crate::relay::http::{HttpRequest, HttpResponse, Method};
use crate::relay::layouts::verify_device_signature;
use crate::relay::mailbox::ItemUpload;
use crate::relay::share::api::ITEM_CONTENT_TYPE;

/// One stored item.
pub struct StoredItem {
    pub upload: ItemUpload,
    pub sender_account: Uuid,
    /// Recipient devices that have not acknowledged.
    pub pending: HashSet<[u8; 32]>,
}

#[derive(Default)]
pub struct MailboxFake {
    pub items: HashMap<Uuid, StoredItem>,
    /// In insertion order, for the sent list and the pending list.
    pub order: Vec<Uuid>,
    /// Raw deliveries injected for one device, served instead of the
    /// stored item's (a relay moving or forging items).
    pub raw: HashMap<(Uuid, [u8; 32]), Vec<u8>>,
    /// Every upload the relay accepted, in order.
    pub posted: Vec<ItemUpload>,
    pub post_calls: usize,
    pub pending_calls: usize,
    /// Refuse the pending list for its rate, with a `retry_after` of 1 s.
    pub refuse_pending: bool,
    pub fetches: HashMap<(Uuid, [u8; 32]), u32>,
    pub acks: Vec<(Uuid, [u8; 32])>,
    pub withdrawn: Vec<Uuid>,
    /// Devices the relay refuses to address (`not_reachable`).
    pub not_reachable: HashSet<[u8; 32]>,
    /// Devices whose mailbox is full (`mailbox_full`).
    pub full: HashSet<[u8; 32]>,
    /// Flip a byte of every delivered ciphertext.
    pub corrupt_deliveries: bool,
    /// How to answer the next posts, in order; a post with none left is
    /// answered normally.
    pub post_answers: VecDeque<PostScript>,
    /// Set by a post scripted [`PostScript::Lost`]: the fake's HTTP side
    /// then fails the request after it was handled.
    pub lose_answer: bool,
    /// Hold every post (after it is handled) until released.
    pub post_gate: Option<std::sync::Arc<super::fake_pages::ListGate>>,
    /// Withdraws answered `404 not_found`, whatever the relay holds.
    pub withdraw_not_found: bool,
    /// Fetches answered `429 rate_limited` with a short `retry_after`, as
    /// the device's fetch rate is (not the item's cap).
    pub fetch_rate_limited: bool,
    /// The rate's `retry_after`, in place of 30 s.
    pub rate_retry_after: Option<u64>,
    /// Answer the item's fetch cap as a relay from before `fetch_limit`
    /// did: `429 rate_limited`, with the time to expiry as `retry_after`.
    pub legacy_fetch_cap: bool,
    /// The cap's `retry_after`, in place of the time to expiry.
    pub cap_retry_after: Option<u64>,
}

/// A scripted answer to one post.
#[derive(Debug, Clone, Copy)]
pub enum PostScript {
    /// Refuse it before storing anything.
    Refuse(u16, &'static str),
    /// Store it, then answer with this status as an error.
    StoredThen(u16),
    /// Store it, then answer `201` with a body that is not the protocol's.
    StoredMalformed,
    /// Store it, then lose the answer (a network error).
    Lost,
}

impl MailboxFake {
    /// Store `upload` as if posted and deliver it to its recipients, without
    /// any of the post's checks (a malicious or buggy relay).
    pub fn inject(&mut self, upload: ItemUpload) {
        let id = upload.header.item_id;
        let pending = upload.header.recipient_device_ids.iter().copied().collect();
        self.items.insert(
            id,
            StoredItem {
                sender_account: upload.header.sender_account_id,
                upload,
                pending,
            },
        );
        if !self.order.contains(&id) {
            self.order.push(id);
        }
    }

    /// Serve `bytes` to `device` as item `item_id`, whatever it holds.
    pub fn inject_raw(&mut self, item_id: Uuid, device: [u8; 32], bytes: Vec<u8>) {
        self.raw.insert((item_id, device), bytes);
        if !self.order.contains(&item_id) {
            self.order.push(item_id);
        }
    }

    fn pending_for(&self, device: &[u8; 32]) -> Vec<Uuid> {
        self.order
            .iter()
            .filter(|id| {
                self.raw.contains_key(&(**id, *device))
                    || self
                        .items
                        .get(id)
                        .is_some_and(|i| i.pending.contains(device))
            })
            .copied()
            .collect()
    }
}

fn status(code: u16, v: Value) -> HttpResponse {
    HttpResponse {
        status: code,
        body: v.to_string().into_bytes(),
    }
}

/// Answer a mailbox request, or `None` for any other path.
pub fn route(
    origin: &RelayOrigin,
    st: &mut FakeState,
    req: &HttpRequest,
    path: &str,
    bearer: Option<&str>,
) -> Option<HttpResponse> {
    let rest = path.strip_prefix("/api/v1/mailbox")?;
    // §21.6 (D88): the feature first, then the token.
    if st.discovery["features"]["mailbox"] != json!(true) {
        return Some(err(404, "feature_disabled"));
    }
    let Some(rec) = st.access(bearer) else {
        return Some(err(401, "token_invalid"));
    };
    let Some(device) = rec.device else {
        return Some(err(403, "pre_enrolment_only"));
    };
    let account = rec.account;
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    Some(match (req.method, rest) {
        (Method::Post, "/items") => post(origin, st, req, account, device),
        (Method::Get, "/items") => {
            st.mailbox_fake.pending_calls += 1;
            if st.mailbox_fake.refuse_pending {
                let mut refused = err(429, "rate_limited");
                refused.body = json!({"error": {"code": "rate_limited", "message": "",
                                                "retry_after": 1}})
                .to_string()
                .into_bytes();
                return Some(refused);
            }
            let items: Vec<Value> = st
                .mailbox_fake
                .pending_for(&device)
                .iter()
                .map(|id| {
                    let sender = st
                        .mailbox_fake
                        .items
                        .get(id)
                        .map(|i| i.sender_account.to_string());
                    json!({"item_id": id.to_string(), "sender_account_id": sender})
                })
                .collect();
            ok(json!({ "items": items }))
        }
        (Method::Get, "/sent") => {
            let before = url::form_urlencoded::parse(query.as_bytes())
                .find(|(k, _)| k == "before")
                .map(|(_, v)| v.into_owned());
            let mine: Vec<Uuid> = st
                .mailbox_fake
                .order
                .iter()
                .rev()
                .filter(|id| {
                    st.mailbox_fake
                        .items
                        .get(id)
                        .is_some_and(|i| i.sender_account == account)
                })
                .copied()
                .collect();
            // One item per page, so the client's cursor is exercised.
            let start = match before {
                Some(b) => mine
                    .iter()
                    .position(|id| id.to_string() == b)
                    .map_or(mine.len(), |p| p + 1),
                None => 0,
            };
            let page: Vec<Value> = mine
                .iter()
                .skip(start)
                .take(1)
                .map(|id| {
                    let i = &st.mailbox_fake.items[id];
                    json!({"item_id": id.to_string(),
                           "pending_device_ids": i.pending.iter().map(|d| b64(d)).collect::<Vec<_>>()})
                })
                .collect();
            let more = start + 1 < mine.len();
            let next = more.then(|| mine[start].to_string());
            ok(json!({"items": page, "more": more, "next": next}))
        }
        (method, item_path) => {
            let (id, action) = match item_path.strip_prefix("/items/") {
                Some(p) => p.split_once('/').unwrap_or((p, "")),
                None => return Some(err(404, "not_found")),
            };
            let Ok(id) = Uuid::parse_str(id) else {
                return Some(err(404, "not_found"));
            };
            match (method, action) {
                (Method::Get, "") => fetch(st, id, device),
                (Method::Post, "ack") => {
                    st.mailbox_fake.acks.push((id, device));
                    let raw = st.mailbox_fake.raw.remove(&(id, device)).is_some();
                    let had = match st.mailbox_fake.items.get_mut(&id) {
                        Some(i) => i.pending.remove(&device),
                        None => false,
                    };
                    if st
                        .mailbox_fake
                        .items
                        .get(&id)
                        .is_some_and(|i| i.pending.is_empty())
                    {
                        st.mailbox_fake.items.remove(&id);
                    }
                    if had || raw {
                        ok(json!({}))
                    } else {
                        err(404, "not_found")
                    }
                }
                (Method::Delete, "") if st.mailbox_fake.withdraw_not_found => err(404, "not_found"),
                (Method::Delete, "") => {
                    let mine = st
                        .mailbox_fake
                        .items
                        .get(&id)
                        .is_some_and(|i| i.sender_account == account);
                    if !mine {
                        return Some(err(404, "not_found"));
                    }
                    let item = st.mailbox_fake.items.remove(&id).unwrap();
                    st.mailbox_fake.withdrawn.push(id);
                    ok(json!({"pending": item.pending.len()}))
                }
                _ => err(404, "not_found"),
            }
        }
    })
}

fn fetch(st: &mut FakeState, id: Uuid, device: [u8; 32]) -> HttpResponse {
    if st.mailbox_fake.fetch_rate_limited {
        let secs = st.mailbox_fake.rate_retry_after.unwrap_or(30);
        return status(
            429,
            json!({"error": {"code": "rate_limited", "message": "x", "retry_after": secs}}),
        );
    }
    let n = st.mailbox_fake.fetches.entry((id, device)).or_default();
    *n += 1;
    if *n > 3 {
        // As the relay: `retry_after` is the time until the item expires.
        let to_expiry = st.mailbox_fake.items.get(&id).map_or(1, |i| {
            (i.upload
                .header
                .expires_at
                .saturating_sub(crate::relay::encoding::now_ms())
                / 1000)
                .max(1)
        });
        let secs = st.mailbox_fake.cap_retry_after.unwrap_or(to_expiry);
        let code = if st.mailbox_fake.legacy_fetch_cap {
            "rate_limited"
        } else {
            "fetch_limit"
        };
        return status(
            429,
            json!({"error": {"code": code, "message": "x", "retry_after": secs}}),
        );
    }
    if let Some(raw) = st.mailbox_fake.raw.get(&(id, device)) {
        return HttpResponse {
            status: 200,
            body: raw.clone(),
        };
    }
    let Some(item) = st.mailbox_fake.items.get(&id) else {
        return err(404, "not_found");
    };
    if !item.pending.contains(&device) {
        return err(404, "not_found");
    }
    let mut bytes = item.upload.delivery_bytes(&device).unwrap();
    if st.mailbox_fake.corrupt_deliveries {
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
    }
    HttpResponse {
        status: 200,
        body: bytes,
    }
}

fn post(
    origin: &RelayOrigin,
    st: &mut FakeState,
    req: &HttpRequest,
    account: Uuid,
    device: [u8; 32],
) -> HttpResponse {
    st.mailbox_fake.post_calls += 1;
    if let Some(PostScript::Refuse(code, what)) = st.mailbox_fake.post_answers.front().copied() {
        st.mailbox_fake.post_answers.pop_front();
        return err(code, what);
    }
    let Some(body) = req.binary.as_ref() else {
        return err(400, "invalid_request");
    };
    if body.content_type != ITEM_CONTENT_TYPE {
        return err(400, "invalid_request");
    }
    let Ok(upload) = ItemUpload::parse(&body.bytes) else {
        return err(400, "invalid_request");
    };
    let h = &upload.header;
    if h.relay_origin != origin.as_str()
        || h.sender_account_id != account
        || h.sender_device_id != device
    {
        return err(400, "invalid_request");
    }
    if verify_device_signature(&h.sender_device_id, &upload.header_bytes, &upload.signature)
        .is_err()
    {
        return err(403, "signature_invalid");
    }
    if let Some(existing) = st.mailbox_fake.items.get(&h.item_id) {
        // An identical re-post answers the same (§21.6 step 6).
        if existing.upload.header_bytes == upload.header_bytes {
            return status(
                201,
                json!({"item_id": h.item_id.to_string(), "expires_at": h.expires_at,
                       "recipients": h.recipient_device_ids.len()}),
            );
        }
        return err(400, "invalid_request");
    }
    let max = st.discovery["limits"]["mailbox_max_recipients"]
        .as_u64()
        .unwrap_or(256) as usize;
    if h.recipient_device_ids.len() > max {
        return err(400, "invalid_request");
    }
    for (set, code) in [
        (&st.mailbox_fake.not_reachable, "not_reachable"),
        (&st.mailbox_fake.full, "mailbox_full"),
    ] {
        let failing: Vec<String> = h
            .recipient_device_ids
            .iter()
            .filter(|d| set.contains(*d))
            .map(|d| b64(d))
            .collect();
        if !failing.is_empty() {
            let status_code = if code == "not_reachable" { 403 } else { 409 };
            return status(
                status_code,
                json!({"error": {"code": code, "message": code, "device_ids": failing}}),
            );
        }
    }
    let id = h.item_id;
    let event = json!({"item_id": id.to_string(), "sender_account_id": account.to_string(),
                       "sender_device_id": b64(&device), "padded_size": h.padded_size,
                       "expires_at": h.expires_at});
    let answer = json!({"item_id": id.to_string(), "expires_at": h.expires_at,
                        "recipients": h.recipient_device_ids.len()});
    for r in &h.recipient_device_ids {
        if let Some(tx) = st.sockets.get(r) {
            let frame = json!([
                null,
                null,
                format!("device:{}", b64(r)),
                "mailbox_item",
                event
            ]);
            let _ = tx.send(Message::Text(frame.to_string().into()));
        }
    }
    st.mailbox_fake.posted.push(upload.clone());
    st.mailbox_fake.inject(upload);
    match st.mailbox_fake.post_answers.pop_front() {
        Some(PostScript::StoredThen(code)) => err(code, "internal"),
        Some(PostScript::StoredMalformed) => status(201, json!({"stored": true})),
        Some(PostScript::Lost) => {
            st.mailbox_fake.lose_answer = true;
            status(201, answer)
        }
        Some(r @ PostScript::Refuse(..)) => {
            st.mailbox_fake.post_answers.push_front(r);
            status(201, answer)
        }
        None => status(201, answer),
    }
}
