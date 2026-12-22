//! A document version as a public page or a private link (§22, D79 to
//! D85), and the local `relay_pages` rows that remember them.
//!
//! - **Payload (D81, D96).** The page is the document's HTML as exported
//!   (D10: a byte order mark, the meta policy, then the stored HTML) and
//!   nothing else: no repository, workspace, chat or harness name, not the
//!   local document id, and not the version's block resources (#1220), so
//!   no workspace file excerpt or image leaves the machine.
//! - **Nothing follows (D80).** A newer version reaches a page only through
//!   [`republish`], which the person starts.
//! - **Public pages need a confirmation** ([`RelayReadable`]) that the
//!   relay operator can read them (§22).
//! - **Private links (D83, D85).** The key is generated here, returned once
//!   inside the link, and never stored. Republishing in place needs the
//!   link pasted back; otherwise [`republish`] makes a new link and names
//!   the old page, which stays live until the person unpublishes it.
//! - **Rows** are keyed by relay origin and account, and carry a local
//!   random handle, the only id the UI sees. The page id stays in the row.

use std::path::Path;

use serde::Serialize;
use uuid::Uuid;

use super::{PageAccepted, PageRequest, PagesConfig, RemotePage, SignedPageOp};
use crate::db::{Database, RelayPageRow, RelayPageState};
use crate::documents::store::DocumentStore;
use crate::relay::RelayClient;
use crate::relay::error::RelayError;
use crate::relay::http::Secret;
use crate::relay::mailbox::SKEW_MS;
use crate::relay::mailbox::pages::MIN_LINK_BLOB_LEN;
use crate::relay::mailbox::{
    LinkKey, PageId, PageMode, PageOpKind, open_link, parse_private_link, private_link_url,
    public_page_url, seal_link,
};

/// The app's default expiry: 7 days (§22.6).
pub const DEFAULT_EXPIRY_SECONDS: u64 = 7 * 24 * 60 * 60;

/// Proof that the person confirmed that the relay operator can read a
/// public page (§22). Only the UI should make one, on the person's click.
#[derive(Debug, Clone, Copy)]
pub struct RelayReadable(());

impl RelayReadable {
    /// The person confirmed that the relay can read this page.
    pub fn confirmed_by_user() -> Self {
        Self(())
    }
}

/// How to publish.
#[derive(Debug, Clone, Copy)]
pub enum PublishMode {
    Public(RelayReadable),
    PrivateLink,
}

/// Why a page operation failed. `Display` is fixed text: it never holds a
/// page id, a URL, a link or a key (D83).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PagesError {
    /// The relay is off, pages are off on it, or its content origin is
    /// unusable (§3.2, §22.2).
    PagesOff,
    /// New content for a public page without the person's confirmation
    /// that the relay operator can read it (§22).
    ConfirmationRequired,
    NotEnrolled,
    UnknownDocument,
    /// No page with this handle for this relay and account.
    UnknownPage,
    /// A republish must carry a newer version than the page has (D80).
    NotNewer,
    /// Larger than the relay's `page_max_bytes`.
    TooLarge,
    /// The expiry is zero or past the relay's `page_max_expiry_seconds`.
    Expiry,
    /// The account is at `account_live_pages` or `account_page_bytes`.
    TooManyPages,
    /// The relay took the page down (§22.6).
    TakenDown,
    /// A publish was sent but no answer came back, and the clean-up
    /// unpublish did not go through either: the page may be live. Its row
    /// stays `pending`, for the person to unpublish.
    PublishUnconfirmed,
    /// The pasted link is not a link to this page on this relay.
    LinkMismatch,
    /// The pasted link's key does not open the page's current blob.
    LinkKeyWrong,
    Document(&'static str),
    Database,
    /// The relay's answer, without its free text.
    Relay(RelayError),
}

impl PagesError {
    /// A stable code for the UI: the relay's §16 code where one applies.
    pub fn code(&self) -> String {
        match self {
            Self::PagesOff => "feature_disabled".into(),
            Self::ConfirmationRequired => "confirmation_required".into(),
            Self::NotEnrolled => "not_enrolled".into(),
            Self::UnknownDocument => "unknown_document".into(),
            Self::UnknownPage => "unknown_page".into(),
            Self::NotNewer => "not_newer".into(),
            Self::TooLarge => "page_too_large".into(),
            Self::Expiry => "invalid_expiry".into(),
            Self::TooManyPages => "too_many_pages".into(),
            Self::TakenDown => "page_taken_down".into(),
            Self::PublishUnconfirmed => "publish_unconfirmed".into(),
            Self::LinkMismatch => "link_mismatch".into(),
            Self::LinkKeyWrong => "link_key_wrong".into(),
            Self::Document(code) => (*code).into(),
            Self::Database => "database".into(),
            Self::Relay(e) => match e {
                RelayError::Remote(r) => r.code.as_str().to_string(),
                RelayError::Network(_) => "unreachable".into(),
                RelayError::NotEnrolled => "not_enrolled".into(),
                RelayError::SignInRequired => "sign_in_required".into(),
                RelayError::FeatureDisabled(_) => "feature_disabled".into(),
                other => other.code().unwrap_or("protocol_error").to_string(),
            },
        }
    }
}

impl std::fmt::Display for PagesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::PagesOff => "this relay does not offer public pages or private links",
            Self::ConfirmationRequired => "confirm that the relay operator can read a public page",
            Self::NotEnrolled => "this device is not signed in to the relay",
            Self::UnknownDocument => "the document or version does not exist",
            Self::UnknownPage => "the page no longer exists",
            Self::NotNewer => "choose a newer version than the page has",
            Self::TooLarge => "the document is larger than this relay accepts for a page",
            Self::Expiry => "the expiry is outside what this relay accepts",
            Self::TooManyPages => {
                "the account has as many pages, or as many bytes of pages, as this relay allows"
            }
            Self::PublishUnconfirmed => {
                "the relay did not confirm the page; it may be live, so unpublish it"
            }
            Self::TakenDown => "the relay operator took this page down",
            Self::LinkMismatch => "that is not the private link of this page",
            Self::LinkKeyWrong => "that link does not open this page",
            Self::Document(_) => "the document could not be read",
            Self::Database => "the local database could not be read or written",
            Self::Relay(e) => {
                return match e {
                    RelayError::Remote(r) => write!(f, "the relay refused: {}", r.code.as_str()),
                    RelayError::Network(_) => f.write_str("the relay is unreachable"),
                    _ => f.write_str("the relay's answer could not be used"),
                };
            }
        };
        f.write_str(text)
    }
}

impl std::error::Error for PagesError {}

impl From<RelayError> for PagesError {
    fn from(e: RelayError) -> Self {
        // Whatever path the error took (a token refresh included), the
        // relay's text goes and only a known code stays (D83).
        match crate::relay::api::without_message(e) {
            RelayError::FeatureDisabled(_) => Self::PagesOff,
            RelayError::NotEnrolled => Self::NotEnrolled,
            RelayError::Remote(r) if r.code.as_str() == "page_taken_down" => Self::TakenDown,
            RelayError::Remote(r) if r.code.as_str() == "page_too_large" => Self::TooLarge,
            RelayError::Remote(r) if r.code.as_str() == "too_many_pages" => Self::TooManyPages,
            other => Self::Relay(other),
        }
    }
}

fn db_err(_: rusqlite::Error) -> PagesError {
    PagesError::Database
}

/// No usable answer: the operation may or may not have taken effect.
fn inconclusive(e: &RelayError) -> bool {
    match e {
        RelayError::Network(_) | RelayError::Protocol(_) => true,
        RelayError::Remote(r) => r.status.is_some_and(|s| s >= 500),
        _ => false,
    }
}

fn is_code(e: &PagesError, code: &str) -> bool {
    matches!(e, PagesError::Relay(RelayError::Remote(r)) if r.code.as_str() == code)
}

/// A page as the UI shows it. `url` is a public page's address, which is
/// what the person shares; a private link's address is never kept.
#[derive(Clone, Serialize)]
pub struct OutgoingPage {
    /// The local handle for republish and unpublish.
    pub id: String,
    /// `public` or `private_link`.
    pub mode: &'static str,
    pub document_id: String,
    /// `None` once the document is gone.
    pub document_title: Option<String>,
    pub document_version: u32,
    pub revision: u32,
    /// Milliseconds since the epoch.
    pub expires_at: u64,
    /// `live`, `taken_down`, or `pending`: a publish whose answer never
    /// came, which may be live and should be unpublished.
    pub state: &'static str,
    /// A public page's URL; `None` for a private link.
    pub url: Option<Secret>,
}

impl std::fmt::Debug for OutgoingPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingPage")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("document_version", &self.document_version)
            .field("revision", &self.revision)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// The pages of this account on this relay.
#[derive(Debug, Clone, Serialize)]
pub struct PagesList {
    /// Pages are on and usable on this relay. When `false`, the UI hides
    /// publishing; `pages` still lists what was published before (§3.2).
    pub available: bool,
    /// The list was checked against the relay just now.
    pub synced: bool,
    pub pages: Vec<OutgoingPage>,
}

/// A publish: the page, and its address, shown once. For a private link
/// the address holds the key, which is kept nowhere else (D83).
#[derive(Debug, Clone, Serialize)]
pub struct Published {
    pub page: OutgoingPage,
    pub link: Secret,
}

/// A republish.
#[derive(Debug, Clone, Serialize)]
pub struct Republished {
    pub page: OutgoingPage,
    /// A new private link, shown once, when the old one was not pasted
    /// back (D85). `None` when the page was updated in place.
    pub link: Option<Secret>,
    /// The handle of the old page a new link replaces. It stays live
    /// until the person unpublishes it; the app only offers to.
    pub replaces: Option<String>,
}

/// Where a page operation reads and writes locally.
#[derive(Debug, Clone, Copy)]
pub struct PagesContext<'a> {
    pub db_path: &'a Path,
    pub documents_root: &'a Path,
}

impl PagesContext<'_> {
    fn open(&self) -> Result<Database, PagesError> {
        Database::open(self.db_path).map_err(|_| PagesError::Database)
    }
}

fn mode_name(mode: PageMode) -> &'static str {
    match mode {
        PageMode::Public => "public",
        PageMode::PrivateLink => "private_link",
    }
}

fn view(row: &RelayPageRow, title: Option<String>, config: Option<&PagesConfig>) -> OutgoingPage {
    let url = match (row.mode, config) {
        (PageMode::Public, Some(c)) => {
            public_page_url(&c.content_origin, &row.page_id).map(|u| Secret::new(u.as_str()))
        }
        _ => None,
    };
    OutgoingPage {
        id: row.id.clone(),
        mode: mode_name(row.mode),
        document_id: row.document_id.clone(),
        document_title: title,
        document_version: row.document_version,
        revision: row.revision,
        expires_at: row.expires_at,
        state: row.state.as_str(),
        url,
    }
}

fn title_of(db: &Database, root: &Path, document_id: &str) -> Option<String> {
    DocumentStore::new(db, root.to_path_buf())
        .get(document_id)
        .ok()
        .map(|d| d.title)
}

/// The exported HTML of a version (`None`: the current one) without its
/// block resources (D96), its number and the document's title. Every
/// publish and republish takes its bytes from here.
fn export(
    ctx: &PagesContext<'_>,
    document_id: &str,
    version: Option<u32>,
) -> Result<(Vec<u8>, u32, String), PagesError> {
    let db = ctx.open()?;
    let store = DocumentStore::new(&db, ctx.documents_root.to_path_buf());
    let doc = store.get(document_id).map_err(|e| match e.code() {
        "not_found" => PagesError::UnknownDocument,
        code => PagesError::Document(code),
    })?;
    let number = version.unwrap_or(doc.current_version);
    let exported = store
        .export_html_without_resources(document_id, Some(number))
        .map_err(|e| match e.code() {
            "not_found" => PagesError::UnknownDocument,
            code => PagesError::Document(code),
        })?;
    Ok((exported.html.into_bytes(), number, doc.title))
}

fn expiry_ms(config: &PagesConfig, expires_in_seconds: Option<u64>) -> Result<u64, PagesError> {
    let max = config.max_expiry_ms();
    let ms = match expires_in_seconds {
        Some(s) => s.checked_mul(1000).ok_or(PagesError::Expiry)?,
        None => (DEFAULT_EXPIRY_SECONDS * 1000).min(max),
    };
    if ms == 0 || ms > max {
        return Err(PagesError::Expiry);
    }
    Ok(ms)
}

/// The page's content and, for a private link, its key. Sizes are
/// checked against the relay's limit before anything is sealed or sent.
fn content(
    config: &PagesConfig,
    mode: PageMode,
    page_id: &PageId,
    key: Option<&LinkKey>,
    html: &[u8],
) -> Result<Vec<u8>, PagesError> {
    let extra = match mode {
        PageMode::Public => 0,
        PageMode::PrivateLink => MIN_LINK_BLOB_LEN,
    };
    if (html.len() + extra) as u64 > config.limits.page_max_bytes {
        return Err(PagesError::TooLarge);
    }
    match (mode, key) {
        (PageMode::Public, _) => Ok(html.to_vec()),
        (PageMode::PrivateLink, Some(key)) => {
            seal_link(key, page_id, html).map_err(|_| PagesError::TooLarge)
        }
        (PageMode::PrivateLink, None) => Err(PagesError::LinkKeyWrong),
    }
}

fn account(client: &RelayClient) -> Result<String, PagesError> {
    client
        .own_account()
        .map(|a| a.to_string())
        .ok_or(PagesError::NotEnrolled)
}

/// Publish version `version` (default: current) of a document as a new
/// public page or private link.
pub async fn publish(
    client: &RelayClient,
    ctx: &PagesContext<'_>,
    document_id: &str,
    version: Option<u32>,
    mode: PublishMode,
    expires_in_seconds: Option<u64>,
) -> Result<Published, PagesError> {
    let config = client.require_pages().await?;
    let account = account(client)?;
    let mode = match mode {
        PublishMode::Public(_confirmed) => PageMode::Public,
        PublishMode::PrivateLink => PageMode::PrivateLink,
    };
    let expires_in_ms = expiry_ms(&config, expires_in_seconds)?;
    let (html, number, title) = export(ctx, document_id, version)?;
    let live = {
        let db = ctx.open()?;
        db.relay_pages_prune_expired(client.origin().as_str(), now_ms(client))
            .map_err(db_err)?;
        db.relay_pages_list(client.origin().as_str(), &account)
            .map_err(db_err)?
            .len() as u64
    };
    if live >= config.limits.account_live_pages {
        return Err(PagesError::TooManyPages);
    }
    publish_new(
        client,
        ctx,
        &config,
        &account,
        document_id,
        number,
        title,
        mode,
        &html,
        expires_in_ms,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn publish_new(
    client: &RelayClient,
    ctx: &PagesContext<'_>,
    config: &PagesConfig,
    account: &str,
    document_id: &str,
    number: u32,
    title: String,
    mode: PageMode,
    html: &[u8],
    expires_in_ms: u64,
) -> Result<Published, PagesError> {
    let page_id = PageId::generate();
    let key = (mode == PageMode::PrivateLink).then(LinkKey::generate);
    let body = content(config, mode, &page_id, key.as_ref(), html)?;
    // Built before sending, so a page is never live without its address.
    let link = match &key {
        Some(key) => private_link_url(&config.content_origin, &page_id, key),
        None => public_page_url(&config.content_origin, &page_id),
    }
    .ok_or(PagesError::PagesOff)?;
    let signed = client
        .sign_page_operation(PageRequest {
            op: PageOpKind::Publish,
            page_id,
            mode,
            revision: 1,
            expires_in_ms,
            content: &body,
        })
        .await?;
    // The row exists before anything is sent, as `pending`: if the answer
    // is lost, the page can still be found and unpublished.
    let mut row = RelayPageRow {
        id: Uuid::new_v4().to_string(),
        relay_origin: client.origin().as_str().to_string(),
        account_id: account.to_string(),
        page_id,
        mode,
        document_id: document_id.to_string(),
        document_version: number,
        revision: 1,
        expires_at: signed.expires_at,
        issued_at: signed.issued_at,
        state: RelayPageState::Pending,
    };
    ctx.open()?.relay_page_insert(&row).map_err(db_err)?;
    let error = match send_publish(client, &signed).await {
        Sent::Accepted(accepted) => {
            row.revision = accepted.revision;
            row.expires_at = accepted.expires_at;
            row.state = RelayPageState::Live;
            // Best effort: the link below is the only copy of its key, so
            // a failed write must not lose it. A row left pending is
            // promoted by the next list, which finds the page live.
            let _ = ctx
                .open()
                .and_then(|db| db.relay_page_update(&row).map_err(db_err));
            return Ok(Published {
                page: view(&row, Some(title), Some(config)),
                link: Secret::new(link.as_str()),
            });
        }
        // The first attempt was refused outright: nothing is live.
        Sent::Refused(e) => {
            ctx.open()?.relay_page_delete(&row.id).map_err(db_err)?;
            return Err(e.into());
        }
        Sent::Unconfirmed(e) => e,
    };
    // The page may be live. Take it down with a freshly signed unpublish,
    // and forget the row only once the relay confirms that. Anything else,
    // `not_found` included (the relay may still be processing the first
    // request), leaves the row pending: `list` promotes it if the relay
    // lists it, and drops it once its publish can no longer arrive.
    let cleanup = client
        .page_operation(PageRequest {
            op: PageOpKind::Unpublish,
            page_id,
            mode,
            revision: 1,
            expires_in_ms: 0,
            content: &[],
        })
        .await;
    match cleanup {
        Ok(_) => {
            ctx.open()?.relay_page_delete(&row.id).map_err(db_err)?;
            Err(error.into())
        }
        Err(_) => Err(PagesError::PublishUnconfirmed),
    }
}

/// How a publish went: see [`send_publish`].
enum Sent {
    Accepted(PageAccepted),
    /// The first attempt was refused outright: nothing was made live.
    Refused(RelayError),
    /// No confirmation either way: the page may be live.
    Unconfirmed(RelayError),
}

/// Send a signed publish; on no usable answer (a network error, a
/// malformed answer, a `5xx`), resend the identical bytes once. The relay
/// answers a repeated publish of a page it holds with the same `200`
/// (§22.5). Once the first attempt was inconclusive, any failure of the
/// resend is too: the relay checks the signed time's skew before its
/// identical-retry rule, so a late resend (after a long upload timeout)
/// gets `clock_skew` for a page that is live, and a `429` says nothing
/// about the first attempt either.
async fn send_publish(client: &RelayClient, signed: &SignedPageOp) -> Sent {
    match client.send_page_operation(signed).await {
        Ok(accepted) => Sent::Accepted(accepted),
        Err(e) if !inconclusive(&e) => Sent::Refused(e),
        Err(_) => match client.send_page_operation(signed).await {
            Ok(accepted) => Sent::Accepted(accepted),
            Err(e) => Sent::Unconfirmed(e),
        },
    }
}

fn load_row(
    ctx: &PagesContext<'_>,
    client: &RelayClient,
    account: &str,
    id: &str,
) -> Result<RelayPageRow, PagesError> {
    ctx.open()?
        .relay_page_get(client.origin().as_str(), account, id)
        .map_err(db_err)?
        .ok_or(PagesError::UnknownPage)
}

/// Bring `row` in line with the relay's list after a `revision_conflict`
/// (another device of the account changed the page). `UnknownPage` when
/// the relay no longer lists it; the row is then forgotten.
async fn refresh_row(
    client: &RelayClient,
    ctx: &PagesContext<'_>,
    row: &mut RelayPageRow,
) -> Result<(), PagesError> {
    let remote = client.pages_on_relay().await?;
    let Some(r) = remote
        .iter()
        .find(|r| r.page_id == row.page_id && r.mode == row.mode)
    else {
        ctx.open()?.relay_page_delete(&row.id).map_err(db_err)?;
        return Err(PagesError::UnknownPage);
    };
    apply_remote(row, r);
    ctx.open()?.relay_page_update(row).map_err(db_err)?;
    Ok(())
}

/// Republish page `id` with version `version` (default: current), which
/// must be newer than the page's (D80). A public page is updated in place,
/// and only with `confirmed`: the person confirmed again that the relay
/// operator can read the new content (§22).
/// A private link is updated in place only when `pasted_link` is its link;
/// otherwise a new private link is published and the old page named in
/// [`Republished::replaces`] (D85).
pub async fn republish(
    client: &RelayClient,
    ctx: &PagesContext<'_>,
    id: &str,
    version: Option<u32>,
    pasted_link: Option<&str>,
    confirmed: Option<RelayReadable>,
    expires_in_seconds: Option<u64>,
) -> Result<Republished, PagesError> {
    let config = client.require_pages().await?;
    let account = account(client)?;
    let mut row = load_row(ctx, client, &account, id)?;
    match row.state {
        RelayPageState::TakenDown => return Err(PagesError::TakenDown),
        RelayPageState::Pending => return Err(PagesError::PublishUnconfirmed),
        RelayPageState::Live => {}
    }
    if row.mode == PageMode::Public && confirmed.is_none() {
        return Err(PagesError::ConfirmationRequired);
    }
    let expires_in_ms = expiry_ms(&config, expires_in_seconds)?;
    let (html, number, title) = export(ctx, &row.document_id, version)?;
    if number <= row.document_version {
        return Err(PagesError::NotNewer);
    }

    let key = match (row.mode, pasted_link) {
        (PageMode::Public, _) => None,
        (PageMode::PrivateLink, Some(link)) => {
            let (page_id, key) = parse_private_link(&config.content_origin, link.trim())
                .ok_or(PagesError::LinkMismatch)?;
            if page_id != row.page_id {
                return Err(PagesError::LinkMismatch);
            }
            // The key must open what the link serves now, or resealing
            // under it would break the link for everyone who has it.
            let blob = client
                .fetch_link_blob(&config, &page_id)
                .await
                .map_err(|e| match PagesError::from(e) {
                    e if is_code(&e, "not_found") => PagesError::UnknownPage,
                    e => e,
                })?;
            open_link(&key, &page_id, &blob).map_err(|_| PagesError::LinkKeyWrong)?;
            Some(key)
        }
        (PageMode::PrivateLink, None) => {
            let published = publish_new(
                client,
                ctx,
                &config,
                &account,
                &row.document_id,
                number,
                title,
                PageMode::PrivateLink,
                &html,
                expires_in_ms,
            )
            .await?;
            return Ok(Republished {
                page: published.page,
                link: Some(published.link),
                replaces: Some(row.id),
            });
        }
    };

    let body = content(&config, row.mode, &row.page_id, key.as_ref(), &html)?;
    let (page_id, mode) = (row.page_id, row.mode);
    let send = |revision: u32| {
        client.page_operation(PageRequest {
            op: PageOpKind::Republish,
            page_id,
            mode,
            revision,
            expires_in_ms,
            content: &body,
        })
    };
    let accepted: PageAccepted = match send(row.revision + 1).await.map_err(PagesError::from) {
        Err(e) if is_code(&e, "revision_conflict") => {
            let mut fresh = row.clone();
            refresh_row(client, ctx, &mut fresh).await?;
            if fresh.state == RelayPageState::TakenDown {
                return Err(PagesError::TakenDown);
            }
            let accepted = send(fresh.revision + 1).await?;
            row = fresh;
            accepted
        }
        Err(e) if is_code(&e, "not_found") => {
            ctx.open()?.relay_page_delete(&row.id).map_err(db_err)?;
            return Err(PagesError::UnknownPage);
        }
        other => other?,
    };
    row.revision = accepted.revision;
    row.expires_at = accepted.expires_at;
    row.document_version = number;
    row.state = RelayPageState::Live;
    ctx.open()?.relay_page_update(&row).map_err(db_err)?;
    Ok(Republished {
        page: view(&row, Some(title), Some(&config)),
        link: None,
        replaces: None,
    })
}

/// Unpublish page `id`. A page the relay no longer has (expired, or
/// unpublished from another device) is simply forgotten.
pub async fn unpublish(
    client: &RelayClient,
    ctx: &PagesContext<'_>,
    id: &str,
) -> Result<(), PagesError> {
    client.require_pages().await?;
    let account = account(client)?;
    let mut row = load_row(ctx, client, &account, id)?;
    let (page_id, mode) = (row.page_id, row.mode);
    let send = |revision: u32| {
        client.page_operation(PageRequest {
            op: PageOpKind::Unpublish,
            page_id,
            mode,
            revision,
            expires_in_ms: 0,
            content: &[],
        })
    };
    let result = match send(row.revision).await.map_err(PagesError::from) {
        Err(e) if is_code(&e, "revision_conflict") => {
            let mut fresh = row.clone();
            match refresh_row(client, ctx, &mut fresh).await {
                Ok(()) => {
                    row = fresh;
                    send(row.revision)
                        .await
                        .map(|_| ())
                        .map_err(PagesError::from)
                }
                Err(PagesError::UnknownPage) => return Ok(()),
                Err(e) => Err(e),
            }
        }
        other => other.map(|_| ()),
    };
    match result {
        Ok(()) => {}
        Err(e) if is_code(&e, "not_found") => {}
        Err(e) => return Err(e),
    }
    ctx.open()?.relay_page_delete(&row.id).map_err(db_err)?;
    Ok(())
}

/// What the relay's list says about `row`.
fn apply_remote(row: &mut RelayPageRow, r: &RemotePage) {
    row.revision = r.revision;
    row.expires_at = r.expires_at;
    row.state = if r.taken_down {
        RelayPageState::TakenDown
    } else {
        RelayPageState::Live
    };
}

/// This account's pages on this relay. With pages on, the rows are
/// checked against the relay's list: revisions and take-downs from it are
/// kept, a pending row it lists is live, and a page it no longer has is
/// forgotten (a pending one only once its publish can no longer arrive).
/// With pages off, the stored rows are listed without asking the relay
/// (§3.2).
///
/// Only rows read *before* the relay's list was fetched are checked
/// against it, so a page published while the list was in flight is never
/// taken for one the relay dropped.
pub async fn list(client: &RelayClient, ctx: &PagesContext<'_>) -> Result<PagesList, PagesError> {
    let Some(account) = client.own_account().map(|a| a.to_string()) else {
        return Ok(PagesList {
            available: false,
            synced: false,
            pages: Vec::new(),
        });
    };
    let origin = client.origin().as_str().to_string();
    let config = client.pages_config();
    let snapshot = {
        let db = ctx.open()?;
        db.relay_pages_prune_expired(&origin, now_ms(client))
            .map_err(db_err)?;
        db.relay_pages_list(&origin, &account).map_err(db_err)?
    };
    let remote: Option<Vec<RemotePage>> = match &config {
        Some(_) => client.pages_on_relay().await.ok(),
        None => None,
    };
    let db = ctx.open()?;
    if let Some(remote) = &remote {
        let now = now_ms(client);
        for mut row in snapshot {
            match remote
                .iter()
                .find(|r| r.page_id == row.page_id && r.mode == row.mode)
            {
                Some(r) => {
                    let before = (row.revision, row.expires_at, row.state);
                    apply_remote(&mut row, r);
                    if before != (row.revision, row.expires_at, row.state) {
                        db.relay_page_update(&row).map_err(db_err)?;
                    }
                }
                // A publish still in flight may yet arrive: the relay
                // accepts it until its signed time is past the skew.
                None if row.state == RelayPageState::Pending
                    && now <= row.issued_at.saturating_add(SKEW_MS) => {}
                None => db.relay_page_delete(&row.id).map_err(db_err)?,
            }
        }
    }
    let rows = db.relay_pages_list(&origin, &account).map_err(db_err)?;
    let pages = rows
        .iter()
        .map(|row| {
            let title = title_of(&db, ctx.documents_root, &row.document_id);
            view(row, title, config.as_ref())
        })
        .collect();
    Ok(PagesList {
        available: config.is_some(),
        synced: remote.is_some(),
        pages,
    })
}

fn now_ms(client: &RelayClient) -> u64 {
    (client.inner.clock)()
}
