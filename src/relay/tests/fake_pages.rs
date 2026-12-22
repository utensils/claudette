//! The fake relay's pages (§22.5) and content host (§22.2): enough to
//! drive the client, with every upload kept as bytes so tests can look
//! inside, and switches to make the relay misbehave.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use uuid::Uuid;

use super::fake::{FakeState, err, ok};
use crate::relay::encoding::{RelayOrigin, b64};
use crate::relay::http::{HttpRequest, HttpResponse, Method};
use crate::relay::mailbox::{PageId, PageMode, PageOpKind, PageUpload};

pub struct FakePage {
    pub account: Uuid,
    pub mode: PageMode,
    pub revision: u32,
    pub expires_at: u64,
    pub content: Vec<u8>,
    pub taken_down: bool,
}

#[derive(Default)]
pub struct PagesFake {
    pub pages: HashMap<[u8; 16], FakePage>,
    /// Every body posted to `POST /api/v1/pages`, with its content type.
    pub uploads: Vec<(String, Vec<u8>)>,
    pub list_calls: usize,
    pub blob_fetches: usize,
    /// Answer the next posts with these errors, in order.
    pub fail_next: VecDeque<(u16, &'static str)>,
    /// Answer the next post with this body (status 200).
    pub answer_override: Option<Vec<u8>>,
    /// A hostile relay: put the page id and the content into every error
    /// message and into an unknown error code.
    pub echo_secrets: bool,
    /// Pages whose `expires_at` is at or before this are gone.
    pub now_ms: u64,
    /// List every page with this `state` instead of its own.
    pub list_state_override: Option<&'static str>,
    /// Lose the answers to the next posts: each is handled, then the
    /// caller sees a network error.
    pub drop_answers: usize,
    /// Refuse the post with this index in `uploads` (counting from 0)
    /// with this error, whatever it is.
    pub fail_at: HashMap<usize, (u16, &'static str)>,
    /// Refuse the next unpublish with this error.
    pub fail_unpublish: Option<(u16, &'static str)>,
    /// Hold the next list's answer (computed at once) until released.
    pub list_gate: Option<std::sync::Arc<ListGate>>,
    /// The publish bytes each page was made with: the identical bytes
    /// again get the same `200` (§22.5).
    pub published_with: HashMap<[u8; 16], Vec<u8>>,
}

/// Holds a list answer: `arrived` fires once the answer is computed, and
/// it is returned only after `release`.
#[derive(Default)]
pub struct ListGate {
    pub arrived: tokio::sync::Notify,
    pub release: tokio::sync::Notify,
}

impl PagesFake {
    pub fn live(&self) -> usize {
        self.pages
            .values()
            .filter(|p| p.expires_at > self.now_ms)
            .count()
    }
}

/// Turn pages on with `content_origin`.
pub fn enable_pages(st: &mut FakeState, content_origin: &str) {
    st.discovery["features"]["pages"] = json!(true);
    st.discovery["pages"] = json!({"content_origin": content_origin});
}

fn pages_on(st: &FakeState) -> Option<String> {
    if st.discovery["features"]["pages"] != json!(true) {
        return None;
    }
    st.discovery["pages"]["content_origin"]
        .as_str()
        .map(str::to_string)
}

fn mode_name(m: PageMode) -> &'static str {
    match m {
        PageMode::Public => "public",
        PageMode::PrivateLink => "private_link",
    }
}

/// Answer page routes on the relay origin (`path` already stripped) and
/// on the content host (`req.url` whole); `None` for anything else.
pub fn route(
    origin: &RelayOrigin,
    st: &mut FakeState,
    req: &HttpRequest,
    path: &str,
    bearer: Option<&str>,
) -> Option<HttpResponse> {
    if path == "/api/v1/pages" {
        if pages_on(st).is_none() {
            return Some(err(404, "feature_disabled"));
        }
        return Some(match req.method {
            Method::Post => post(origin, st, req, bearer),
            Method::Get => list(st, bearer),
            Method::Delete => err(404, "not_found"),
        });
    }
    let content = pages_on(st)?;
    let rest = req.url.strip_prefix(&content)?;
    Some(content_host(st, rest))
}

fn content_host(st: &mut FakeState, rest: &str) -> HttpResponse {
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    let (kind, id, what) = match parts.as_slice() {
        [k, id, w] => (*k, *id, *w),
        _ => return not_found(),
    };
    let Ok(id) = PageId::parse(id) else {
        return not_found();
    };
    let now = st.pages_fake.now_ms;
    let Some(page) = st.pages_fake.pages.get(id.as_bytes()) else {
        return not_found();
    };
    if page.expires_at <= now {
        return not_found();
    }
    if page.taken_down {
        return HttpResponse {
            status: 410,
            body: b"removed".to_vec(),
        };
    }
    match (kind, what, page.mode) {
        ("l", "blob", PageMode::PrivateLink) => {
            st.pages_fake.blob_fetches += 1;
            HttpResponse {
                status: 200,
                body: page.content.clone(),
            }
        }
        ("p", "doc", PageMode::Public) => HttpResponse {
            status: 200,
            body: page.content.clone(),
        },
        _ => not_found(),
    }
}

fn not_found() -> HttpResponse {
    HttpResponse {
        status: 404,
        body: b"not found".to_vec(),
    }
}

fn list(st: &mut FakeState, bearer: Option<&str>) -> HttpResponse {
    let Some(rec) = st.access(bearer) else {
        return err(401, "token_expired");
    };
    if rec.device.is_none() {
        return err(403, "pre_enrolment_only");
    }
    st.pages_fake.list_calls += 1;
    let now = st.pages_fake.now_ms;
    let pages: Vec<Value> = st
        .pages_fake
        .pages
        .iter()
        .filter(|(_, p)| p.account == rec.account && p.expires_at > now)
        .map(|(id, p)| {
            json!({"page_id": b64(id), "mode": mode_name(p.mode), "revision": p.revision,
                   "expires_at": p.expires_at,
                   "state": st.pages_fake.list_state_override
                       .unwrap_or(if p.taken_down { "taken_down" } else { "live" }),
                   "device_id": b64(&rec.device.unwrap())})
        })
        .collect();
    ok(json!({"pages": pages}))
}

fn post(
    origin: &RelayOrigin,
    st: &mut FakeState,
    req: &HttpRequest,
    bearer: Option<&str>,
) -> HttpResponse {
    let Some(rec) = st.access(bearer) else {
        return err(401, "token_expired");
    };
    let Some(device) = rec.device else {
        return err(403, "pre_enrolment_only");
    };
    let Some(binary) = &req.binary else {
        return err(400, "invalid_request");
    };
    st.pages_fake
        .uploads
        .push((binary.content_type.to_string(), binary.bytes.clone()));
    let Ok(upload) = PageUpload::parse(&binary.bytes) else {
        return err(400, "invalid_request");
    };
    let fail = |st: &FakeState, status: u16, code: &'static str| {
        if st.pages_fake.echo_secrets {
            let secret = format!(
                "{} {}",
                upload.op.page_id.to_b64(),
                String::from_utf8_lossy(&upload.content)
            );
            HttpResponse {
                status,
                body: json!({"error": {"code": format!("{code} {secret}"), "message": secret}})
                    .to_string()
                    .into_bytes(),
            }
        } else {
            err(status, code)
        }
    };
    if let Some((status, code)) = st.pages_fake.fail_next.pop_front() {
        return fail(st, status, code);
    }
    let index = st.pages_fake.uploads.len() - 1;
    if let Some((status, code)) = st.pages_fake.fail_at.remove(&index) {
        return fail(st, status, code);
    }
    if binary.content_type != crate::relay::api::PAGE_OP_CONTENT_TYPE {
        return fail(st, 400, "invalid_request");
    }
    let op = &upload.op;
    if op.relay_origin != origin.as_str() || op.account_id != rec.account || op.device_id != device
    {
        return fail(st, 400, "invalid_request");
    }
    if upload.verify().is_err() {
        return fail(st, 403, "signature_invalid");
    }
    let now = st.pages_fake.now_ms;
    let id = *op.page_id.as_bytes();
    let existing = st
        .pages_fake
        .pages
        .get(&id)
        .filter(|p| p.expires_at > now && p.account == op.account_id && p.mode == op.mode);
    match op.op {
        PageOpKind::Publish => {
            if st.pages_fake.pages.contains_key(&id) {
                if st.pages_fake.published_with.get(&id) != Some(&binary.bytes) {
                    return fail(st, 400, "invalid_request");
                }
            } else {
                st.pages_fake
                    .published_with
                    .insert(id, binary.bytes.clone());
            }
            st.pages_fake.pages.insert(
                id,
                FakePage {
                    account: op.account_id,
                    mode: op.mode,
                    revision: 1,
                    expires_at: op.expires_at,
                    content: upload.content.clone(),
                    taken_down: false,
                },
            );
        }
        PageOpKind::Republish => {
            let Some(p) = existing else {
                return fail(st, 404, "not_found");
            };
            if p.taken_down {
                return fail(st, 410, "page_taken_down");
            }
            if op.revision != p.revision + 1 {
                return fail(st, 409, "revision_conflict");
            }
            let p = st.pages_fake.pages.get_mut(&id).unwrap();
            p.revision = op.revision;
            p.expires_at = op.expires_at;
            p.content = upload.content.clone();
        }
        PageOpKind::Unpublish => {
            if let Some((status, code)) = st.pages_fake.fail_unpublish.take() {
                return fail(st, status, code);
            }
            let Some(p) = existing else {
                return fail(st, 404, "not_found");
            };
            if op.revision != p.revision {
                return fail(st, 409, "revision_conflict");
            }
            if !p.taken_down {
                st.pages_fake.pages.remove(&id);
            }
            return ok(json!({}));
        }
    }
    if let Some(body) = st.pages_fake.answer_override.take() {
        return HttpResponse { status: 200, body };
    }
    let content = pages_on(st).unwrap_or_default();
    let letter = if op.mode == PageMode::Public {
        "p"
    } else {
        "l"
    };
    ok(
        json!({"url": format!("{content}/{letter}/{}", op.page_id.to_b64()),
              "revision": op.revision, "expires_at": op.expires_at}),
    )
}
