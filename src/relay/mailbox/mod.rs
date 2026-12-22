//! The phase 3 envelope (`relay/PROTOCOL.md` §21.2 to §21.5, §21.9) and
//! page sealing (§22.1, §22.4, §22.5). Pure code: no I/O, no clock, no
//! keychain. Callers pass in the device identity, the peers' keys from a
//! validated log, and the time.
//!
//! - [`header`]: the signed `mailbox_header`, `body_aad` and
//!   `wrap_prologue` layouts.
//! - [`body`]: `document_body` and its padding to a bucket.
//! - [`wrap`]: the per-recipient key wrap, one Noise `K` message.
//! - [`item`]: sealing an item, the upload and delivery framings, and the
//!   recipient's checks (§21.9 steps 1 and 3 to 8).
//! - [`pages`]: page ids, private-link blobs and fragments, and signed
//!   page operations.
//!
//! Sending (#1282) is [`item::seal_item`] then [`item::SealedItem::upload_bytes`].
//! Receiving is [`item::ItemDelivery::parse`], then
//! [`item::ItemDelivery::check_addressed`] and the sender's log (§21.9
//! step 2, the caller's I/O), then [`item::ItemDelivery::open`].
//!
//! Content keys, link keys and page ids are secrets (D83): none of them
//! appears in a `Debug` or error string here.

pub mod body;
pub mod header;
pub mod item;
pub mod pages;
pub mod wrap;

#[cfg(test)]
mod tests;

pub use body::DocumentBody;
pub use header::{ContentKind, MailboxHeader};
pub use item::{
    ItemDelivery, ItemUpload, OpenError, OpenedItem, Recipient, SealError, SealRequest, SealedItem,
    SenderDevice, seal_item,
};
pub use pages::{
    FragmentError, LinkError, LinkKey, PageId, PageMode, PageOp, PageOpError, PageOpKind,
    PageUpload, open_link, parse_link_fragment, parse_private_link, private_link_url,
    public_page_url, seal_link,
};

pub const MAILBOX_ITEM_LABEL: &str = "mailbox-item";
pub const MAILBOX_BODY_LABEL: &str = "mailbox-body";
pub const MAILBOX_WRAP_LABEL: &str = "mailbox-wrap";
pub const PAGE_OP_LABEL: &str = "page-op";
pub const PAGE_LINK_LABEL: &str = "page-link";

/// The longest `relay_origin` (or content origin) a phase 3 layout may
/// carry (§2.2); clients refuse phase 3 features above it. Tighter than [`super::encoding::MAX_ORIGIN_LEN`], which
/// the earlier layouts use.
pub const PHASE3_MAX_ORIGIN_LEN: usize = 255;

/// The protocol's `mailbox_max_recipients` default (§21.10). A relay may
/// advertise a lower cap, which the sender honours by splitting a share
/// into several items; nothing parses an item with more than this.
pub const MAX_RECIPIENTS: usize = 256;

/// The longest expiry after `created_at` a client accepts or signs:
/// 30 days (§21.9 step 4, §21.10, §22.7).
pub const MAX_EXPIRY_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// The skew allowed on signed times (§2.5).
pub const SKEW_MS: u64 = super::encoding::CLOCK_SKEW_MS;
