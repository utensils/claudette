//! The signed mailbox header and the two layouts derived from it
//! (`relay/PROTOCOL.md` §21.2, §21.4).

use ed25519_dalek::VerifyingKey;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    MAILBOX_BODY_LABEL, MAILBOX_ITEM_LABEL, MAILBOX_WRAP_LABEL, MAX_RECIPIENTS,
    PHASE3_MAX_ORIGIN_LEN,
};
use crate::relay::encoding::{EncodingError, LayoutReader, LayoutWriter};

/// `content_kind` (§21.2). Only a document version is defined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    DocumentVersion = 1,
}

impl ContentKind {
    fn from_u8(v: u8) -> Result<Self, EncodingError> {
        match v {
            1 => Ok(Self::DocumentVersion),
            v => Err(EncodingError::UnknownValue {
                field: "content_kind",
                value: u64::from(v),
            }),
        }
    }
}

/// `mailbox_header` (§21.2). Every value a recipient acts on comes from a
/// header parsed with [`MailboxHeader::parse`] and verified, never from
/// the relay's JSON hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailboxHeader {
    pub relay_origin: String,
    pub item_id: Uuid,
    pub content_kind: ContentKind,
    pub sender_account_id: Uuid,
    pub sender_device_id: [u8; 32],
    pub created_at: u64,
    pub expires_at: u64,
    /// The body ciphertext's length, a bucket (§21.2).
    pub padded_size: u32,
    /// SHA-256 of the body ciphertext.
    pub body_hash: [u8; 32],
    /// Sorted ascending by raw bytes, no duplicates, 1 to
    /// [`MAX_RECIPIENTS`] entries.
    pub recipient_device_ids: Vec<[u8; 32]>,
}

impl MailboxHeader {
    /// The layout's bytes. Crate-internal: the caller has checked the
    /// invariants that [`MailboxHeader::parse`] enforces
    /// ([`super::item::seal_item`] does), so the length conversions below
    /// cannot fail.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let count = u16::try_from(self.recipient_device_ids.len())
            .expect("recipient count bounded by MAX_RECIPIENTS");
        let mut w = LayoutWriter::new(MAILBOX_ITEM_LABEL)
            .str16(&self.relay_origin)
            .uuid(&self.item_id)
            .u8(self.content_kind as u8)
            .uuid(&self.sender_account_id)
            .bytes(&self.sender_device_id)
            .u64(self.created_at)
            .u64(self.expires_at)
            .u32(self.padded_size)
            .bytes(&self.body_hash)
            .u16(count);
        for id in &self.recipient_device_ids {
            w = w.bytes(id);
        }
        w.finish()
    }

    /// Parse exactly (§21.2): no trailing byte, a known `content_kind`,
    /// 1 to [`MAX_RECIPIENTS`] recipients in strictly ascending order.
    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, MAILBOX_ITEM_LABEL)?;
        let relay_origin = r.str16("relay_origin", 1, PHASE3_MAX_ORIGIN_LEN)?;
        let item_id = r.uuid("item_id")?;
        let content_kind = ContentKind::from_u8(r.u8("content_kind")?)?;
        let sender_account_id = r.uuid("sender_account_id")?;
        let sender_device_id = r.array("sender_device_id")?;
        let created_at = r.u64("created_at")?;
        let expires_at = r.u64("expires_at")?;
        let padded_size = r.u32("padded_size")?;
        let body_hash = r.array("body_hash")?;
        let count = usize::from(r.u16("recipient_count")?);
        if count == 0 || count > MAX_RECIPIENTS {
            return Err(EncodingError::UnknownValue {
                field: "recipient_count",
                value: count as u64,
            });
        }
        let mut recipient_device_ids: Vec<[u8; 32]> = Vec::with_capacity(count);
        for _ in 0..count {
            let id: [u8; 32] = r.array("recipient_device_ids")?;
            if recipient_device_ids.last().is_some_and(|prev| *prev >= id) {
                return Err(EncodingError::UnknownValue {
                    field: "recipient_device_ids",
                    value: 0,
                });
            }
            recipient_device_ids.push(id);
        }
        r.finish()?;
        Ok(Self {
            relay_origin,
            item_id,
            content_kind,
            sender_account_id,
            sender_device_id,
            created_at,
            expires_at,
            padded_size,
            body_hash,
            recipient_device_ids,
        })
    }
}

/// `header_hash` = SHA-256 of the header bytes (§21.2).
pub fn header_hash(header_bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(header_bytes).into()
}

/// `body_aad` (§21.2).
pub fn body_aad(relay_origin: &str, item_id: &Uuid, sender_device_id: &[u8; 32]) -> Vec<u8> {
    LayoutWriter::new(MAILBOX_BODY_LABEL)
        .str16(relay_origin)
        .uuid(item_id)
        .bytes(sender_device_id)
        .finish()
}

/// `wrap_prologue` (§21.4).
pub fn wrap_prologue(
    relay_origin: &str,
    item_id: &Uuid,
    sender_device_id: &[u8; 32],
    recipient_device_id: &[u8; 32],
    header_hash: &[u8; 32],
) -> Vec<u8> {
    LayoutWriter::new(MAILBOX_WRAP_LABEL)
        .str16(relay_origin)
        .uuid(item_id)
        .bytes(sender_device_id)
        .bytes(recipient_device_id)
        .bytes(header_hash)
        .finish()
}

/// True if `device_id` is a valid Ed25519 point that is not small-order
/// (§4.1).
pub(crate) fn is_valid_device_id(device_id: &[u8; 32]) -> bool {
    VerifyingKey::from_bytes(device_id).is_ok_and(|k| !k.is_weak())
}
