//! Sealing an item (`relay/PROTOCOL.md` §21.3), the upload and delivery
//! framings (§21.5) and the recipient's checks (§21.9).

use std::fmt;

use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag};
use rand::RngCore;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use super::body::{self, DocumentBody, TAG_LEN};
use super::header::{
    ContentKind, MailboxHeader, body_aad, header_hash, is_valid_device_id, wrap_prologue,
};
use super::wrap::{WRAP_LEN, WrapError, unwrap_key, wrap_key};
use super::{MAX_EXPIRY_MS, MAX_RECIPIENTS, PHASE3_MAX_ORIGIN_LEN, SKEW_MS};
use crate::device_identity::{DeviceIdentity, is_low_order_x25519};
use crate::relay::device_log::VerifiedLog;
use crate::relay::encoding::{EncodingError, LayoutReader, LayoutWriter, RelayOrigin};
use crate::relay::layouts::{SignatureError, verify_device_signature};

/// A recipient device, with its keys from a log the sender has just
/// fetched and validated (§21.4, §21.8), binding signature checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recipient {
    pub device_id: [u8; 32],
    pub x25519_pub: [u8; 32],
}

/// The sender device as the recipient's step 2 found it (§21.9): the
/// account whose validated log it looked up, and a device active in that
/// log now with its X25519 key. Built only by [`SenderDevice::from_log`].
/// [`ItemDelivery::open`] refuses an item whose header names another
/// account or device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SenderDevice {
    account_id: Uuid,
    device_id: [u8; 32],
    x25519_pub: [u8; 32],
}

impl SenderDevice {
    /// `device_id` as an active device of the validated `log`, with the
    /// log's account and the device's X25519 key (binding checked when the
    /// log was validated). `None` when it is not active in the log now.
    pub fn from_log(log: &VerifiedLog, device_id: &[u8; 32]) -> Option<Self> {
        let device = log.state().active_device(device_id)?;
        Some(Self {
            account_id: log.account_id(),
            device_id: device.device_id,
            x25519_pub: device.x25519_pub,
        })
    }

    #[cfg(test)]
    pub(crate) fn new_for_testing(
        account_id: Uuid,
        device_id: [u8; 32],
        x25519_pub: [u8; 32],
    ) -> Self {
        Self {
            account_id,
            device_id,
            x25519_pub,
        }
    }

    pub fn account_id(&self) -> Uuid {
        self.account_id
    }

    pub fn device_id(&self) -> &[u8; 32] {
        &self.device_id
    }

    pub fn x25519_pub(&self) -> &[u8; 32] {
        &self.x25519_pub
    }
}

/// What the sender seals (§21.3). The sender device is the identity passed
/// to [`seal_item`].
#[derive(Debug, Clone, Copy)]
pub struct SealRequest<'a> {
    pub relay_origin: &'a RelayOrigin,
    pub sender_account_id: Uuid,
    pub created_at: u64,
    /// After `created_at`, at most 30 days later.
    pub expires_at: u64,
    /// 1 to [`MAX_RECIPIENTS`] devices, in any order, no duplicates. A
    /// relay's lower `mailbox_max_recipients` is the caller's to honour.
    pub recipients: &'a [Recipient],
    pub body: &'a DocumentBody,
}

/// Why an item could not be sealed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealError {
    /// The origin is longer than 255 bytes (§2.2).
    OriginTooLong,
    /// No recipient, more than [`MAX_RECIPIENTS`], or one listed twice.
    RecipientCount,
    DuplicateRecipient,
    /// A recipient's device id is not a valid Ed25519 key, or its X25519
    /// key is non-contributory (§4.1).
    WeakRecipientKey,
    /// `expires_at` is not after `created_at`, or more than 30 days after.
    Expiry,
    /// The document does not fit the layout (§21.2).
    Body(EncodingError),
    /// The padded body needs more than the 8 MiB bucket.
    TooLarge,
    Wrap(WrapError),
    /// The AEAD refused to seal.
    Encrypt,
}

impl fmt::Display for SealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OriginTooLong => f.write_str("relay origin longer than 255 bytes"),
            Self::RecipientCount => {
                write!(f, "an item needs 1 to {MAX_RECIPIENTS} recipient devices")
            }
            Self::DuplicateRecipient => f.write_str("a recipient device is listed twice"),
            Self::WeakRecipientKey => f.write_str("a recipient device has an invalid key"),
            Self::Expiry => f.write_str("expiry must be after creation and at most 30 days later"),
            Self::Body(e) => write!(f, "document does not fit a share: {e}"),
            Self::TooLarge => f.write_str("document is too large to share (8 MiB at most)"),
            Self::Wrap(e) => write!(f, "key wrap failed: {e}"),
            Self::Encrypt => f.write_str("body encryption failed"),
        }
    }
}

impl std::error::Error for SealError {}

/// A sealed item, ready to post (§21.5). Read-only: the parts are bound
/// to each other by the signature and the wrap prologues.
#[derive(Clone)]
pub struct SealedItem {
    item_id: Uuid,
    header: MailboxHeader,
    header_bytes: Vec<u8>,
    header_hash: [u8; 32],
    signature: [u8; 64],
    wraps: Vec<[u8; WRAP_LEN]>,
    ciphertext: Vec<u8>,
    tags_truncated: bool,
}

impl fmt::Debug for SealedItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedItem")
            .field("item_id", &self.item_id)
            .field("recipients", &self.wraps.len())
            .field("padded_size", &self.ciphertext.len())
            .finish_non_exhaustive()
    }
}

impl SealedItem {
    pub fn item_id(&self) -> Uuid {
        self.item_id
    }

    pub fn header(&self) -> &MailboxHeader {
        &self.header
    }

    pub fn header_bytes(&self) -> &[u8] {
        &self.header_bytes
    }

    pub fn header_hash(&self) -> &[u8; 32] {
        &self.header_hash
    }

    pub fn signature(&self) -> &[u8; 64] {
        &self.signature
    }

    /// One per recipient, in the header's (sorted) recipient order.
    pub fn wraps(&self) -> &[[u8; WRAP_LEN]] {
        &self.wraps
    }

    pub fn ciphertext(&self) -> &[u8] {
        &self.ciphertext
    }

    /// True when the document had more than 32 tags and only the first 32
    /// were sealed (§21.2), so the sender can say so.
    pub fn tags_truncated(&self) -> bool {
        self.tags_truncated
    }

    /// `item_upload` (§21.5), the body of `POST /api/v1/mailbox/items`.
    pub fn upload_bytes(&self) -> Vec<u8> {
        let mut w = LayoutWriter::raw()
            .u32(self.header_bytes.len() as u32)
            .bytes(&self.header_bytes)
            .bytes(&self.signature);
        for wrap in &self.wraps {
            w = w.bytes(wrap);
        }
        w.bytes(&self.ciphertext).finish()
    }
}

/// Seal `req.body` from `sender` to every recipient (§21.3). Draws the
/// content key and `item_id` from the OS CSPRNG, and each wrap's ephemeral
/// key through snow; the content key is wiped before this returns.
pub fn seal_item(sender: &DeviceIdentity, req: &SealRequest<'_>) -> Result<SealedItem, SealError> {
    let mut content_key = Zeroizing::new([0u8; 32]);
    rand::rngs::OsRng.fill_bytes(content_key.as_mut());
    seal_with(
        sender,
        req,
        Uuid::new_v4(),
        &content_key,
        #[cfg(test)]
        None,
    )
}

/// [`seal_item`] with a fixed `item_id`, content key and ephemerals (one
/// per recipient in sorted order), to reproduce the §19 vectors.
#[cfg(test)]
pub(crate) fn seal_item_for_testing(
    sender: &DeviceIdentity,
    req: &SealRequest<'_>,
    item_id: Uuid,
    content_key: &[u8; 32],
    ephemerals: &[[u8; 32]],
) -> Result<SealedItem, SealError> {
    seal_with(sender, req, item_id, content_key, Some(ephemerals))
}

fn seal_with(
    sender: &DeviceIdentity,
    req: &SealRequest<'_>,
    item_id: Uuid,
    content_key: &[u8; 32],
    #[cfg(test)] ephemerals: Option<&[[u8; 32]]>,
) -> Result<SealedItem, SealError> {
    let origin = req.relay_origin.as_str();
    if origin.len() > PHASE3_MAX_ORIGIN_LEN {
        return Err(SealError::OriginTooLong);
    }
    if req.recipients.is_empty() || req.recipients.len() > MAX_RECIPIENTS {
        return Err(SealError::RecipientCount);
    }
    let mut recipients = req.recipients.to_vec();
    recipients.sort_by_key(|r| r.device_id);
    if recipients
        .windows(2)
        .any(|w| w[0].device_id == w[1].device_id)
    {
        return Err(SealError::DuplicateRecipient);
    }
    if recipients
        .iter()
        .any(|r| !is_valid_device_id(&r.device_id) || is_low_order_x25519(&r.x25519_pub))
    {
        return Err(SealError::WeakRecipientKey);
    }
    check_expiry(req.created_at, req.expires_at).map_err(|_| SealError::Expiry)?;

    // Steps 1 to 4: body, padding, encryption, hash.
    let sender_device_id = sender.public_identity().ed25519_public;
    let document = req.body.to_bytes().map_err(SealError::Body)?;
    let padded = body::pad(&document).ok_or(SealError::TooLarge)?;
    let mut ciphertext = Vec::with_capacity(padded.len() + TAG_LEN);
    ciphertext.extend_from_slice(&padded);
    drop(padded);
    let aad = body_aad(origin, &item_id, &sender_device_id);
    let sealed = ChaCha20Poly1305::new_from_slice(content_key)
        .ok()
        .and_then(|cipher| {
            cipher
                .encrypt_inout_detached(&Nonce::default(), &aad, ciphertext.as_mut_slice().into())
                .ok()
        });
    let Some(tag) = sealed else {
        // The buffer may still hold plaintext.
        ciphertext.zeroize();
        return Err(SealError::Encrypt);
    };
    ciphertext.extend_from_slice(&tag);
    let body_hash: [u8; 32] = Sha256::digest(&ciphertext).into();

    // Steps 5 and 6: the header, its signature and hash.
    let header = MailboxHeader {
        relay_origin: origin.to_owned(),
        item_id,
        content_kind: ContentKind::DocumentVersion,
        sender_account_id: req.sender_account_id,
        sender_device_id,
        created_at: req.created_at,
        expires_at: req.expires_at,
        padded_size: ciphertext.len() as u32,
        body_hash,
        recipient_device_ids: recipients.iter().map(|r| r.device_id).collect(),
    };
    let header_bytes = header.to_bytes();
    let signature = sender.sign(&header_bytes);
    let header_hash = header_hash(&header_bytes);

    // Step 7: one wrap per recipient, in header order.
    let mut wraps = Vec::with_capacity(recipients.len());
    for (i, r) in recipients.iter().enumerate() {
        #[cfg(not(test))]
        let _ = i;
        let prologue = wrap_prologue(
            origin,
            &item_id,
            &sender_device_id,
            &r.device_id,
            &header_hash,
        );
        let wrap = wrap_key(
            sender,
            &r.x25519_pub,
            &prologue,
            content_key,
            #[cfg(test)]
            ephemerals.map(|e| &e[i]),
        )
        .map_err(SealError::Wrap)?;
        wraps.push(wrap);
    }
    Ok(SealedItem {
        item_id,
        header,
        header_bytes,
        header_hash,
        signature,
        wraps,
        ciphertext,
        tags_truncated: req.body.tags.len() > body::MAX_TAGS,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpiryError {
    NotAfterCreation,
    TooLong,
}

fn check_expiry(created_at: u64, expires_at: u64) -> Result<(), ExpiryError> {
    if expires_at <= created_at {
        return Err(ExpiryError::NotAfterCreation);
    }
    if expires_at - created_at > MAX_EXPIRY_MS {
        return Err(ExpiryError::TooLong);
    }
    Ok(())
}

/// Why a received item was discarded. [`OpenError::step`] is the §21.9
/// step that failed; a step before 4 means the item's times were never
/// checked, which the replay record's retention depends on (§21.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// Step 1: the framing or the header does not parse exactly.
    Malformed(EncodingError),
    /// Step 1: the header names another relay.
    WrongOrigin,
    /// Step 1: the header's `item_id` is not the one fetched.
    WrongItemId,
    /// Step 1: this device is not among the recipients.
    NotARecipient,
    /// Step 2: the header's sender account or device is not the one the
    /// caller validated.
    WrongSender,
    /// Step 3: the signature does not verify, or the sender key is weak.
    Signature(SignatureError),
    /// Step 4: `created_at` is more than 120 s in the future.
    CreatedInFuture,
    /// Step 4: `expires_at` is not after `created_at`, or more than 30
    /// days after it.
    BadExpiry,
    /// Step 4: `expires_at` + 120 s has passed.
    Expired,
    /// Step 5: `padded_size` is not a bucket or not the ciphertext's
    /// length.
    PaddedSize,
    /// Step 5: `SHA-256(ciphertext) != body_hash`.
    BodyHash,
    /// Step 6: the wrap does not open.
    Wrap(WrapError),
    /// Step 7: the body does not decrypt.
    BodyDecrypt,
    /// Step 7: `body_len` is too long, or a padding byte is not zero.
    Padding(EncodingError),
    /// Step 8: the document body does not parse exactly, or its
    /// `content_hash` does not match.
    Document(EncodingError),
}

impl OpenError {
    /// Until when the replay record of an item dropped with this error is
    /// kept (§21.9 "Replays and versions"). Once step 4 has validated
    /// `expires_at` (for [`OpenError::Expired`] and for errors at step 5
    /// or later), `expires_at` + 120 s, which is already bounded by
    /// `created_at` + 30 days. Before that (including `CreatedInFuture`
    /// and `BadExpiry`, also step 4) `expires_at` may be anything, so the
    /// record is kept `first_seen_ms` + 30 days. `header` is `None` when
    /// the item did not parse.
    pub fn retain_until(&self, header: Option<&MailboxHeader>, first_seen_ms: u64) -> u64 {
        let validated = matches!(self, Self::Expired) || self.step() >= 5;
        match header {
            Some(h) if validated => h.expires_at.saturating_add(SKEW_MS),
            _ => first_seen_ms.saturating_add(MAX_EXPIRY_MS),
        }
    }

    /// The step of §21.9 that failed.
    pub fn step(&self) -> u8 {
        match self {
            Self::Malformed(_) | Self::WrongOrigin | Self::WrongItemId | Self::NotARecipient => 1,
            Self::WrongSender => 2,
            Self::Signature(_) => 3,
            Self::CreatedInFuture | Self::BadExpiry | Self::Expired => 4,
            Self::PaddedSize | Self::BodyHash => 5,
            Self::Wrap(_) => 6,
            Self::BodyDecrypt | Self::Padding(_) => 7,
            Self::Document(_) => 8,
        }
    }
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "mailbox item rejected at step {}: ", self.step())?;
        match self {
            Self::Malformed(e) => write!(f, "malformed: {e}"),
            Self::WrongOrigin => f.write_str("addressed to another relay"),
            Self::WrongItemId => f.write_str("item id differs from the one fetched"),
            Self::NotARecipient => f.write_str("this device is not a recipient"),
            Self::WrongSender => f.write_str("sender differs from the validated sender device"),
            Self::Signature(e) => write!(f, "{e}"),
            Self::CreatedInFuture => f.write_str("created in the future"),
            Self::BadExpiry => f.write_str("invalid expiry"),
            Self::Expired => f.write_str("expired"),
            Self::PaddedSize => f.write_str("padded size is not a valid bucket"),
            Self::BodyHash => f.write_str("body hash mismatch"),
            Self::Wrap(e) => write!(f, "{e}"),
            Self::BodyDecrypt => f.write_str("body does not decrypt"),
            Self::Padding(e) => write!(f, "invalid padding: {e}"),
            Self::Document(e) => write!(f, "invalid document: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// The parts common to both framings.
struct Framed {
    header_bytes: Vec<u8>,
    header: MailboxHeader,
    signature: [u8; 64],
    wraps: Vec<[u8; WRAP_LEN]>,
    ciphertext: Vec<u8>,
}

/// Parse a framing exactly (§21.5): `header_len` must be the header's own
/// length, and the ciphertext exactly `padded_size` bytes.
fn parse_framing(bytes: &[u8], one_wrap: bool) -> Result<Framed, EncodingError> {
    let mut r = LayoutReader::raw(bytes);
    let header_len = r.u32("header_len")? as usize;
    let header_bytes = r.take(header_len, "header")?;
    // `parse` rejects a header shorter or longer than its own layout, so a
    // `header_len` that disagrees with it fails here.
    let header = MailboxHeader::parse(header_bytes)?;
    let signature = r.array("signature")?;
    let count = if one_wrap {
        1
    } else {
        header.recipient_device_ids.len()
    };
    let mut wraps = Vec::with_capacity(count);
    for _ in 0..count {
        wraps.push(r.array::<WRAP_LEN>("wrap")?);
    }
    let ciphertext = r.take(header.padded_size as usize, "ciphertext")?.to_vec();
    r.finish()?;
    Ok(Framed {
        header_bytes: header_bytes.to_vec(),
        header,
        signature,
        wraps,
        ciphertext,
    })
}

/// A parsed `item_upload` (§21.5). The relay's side of the framing, kept
/// here so tests and in-process fakes can turn an upload into each
/// recipient's delivery.
#[derive(Clone)]
pub struct ItemUpload {
    pub header_bytes: Vec<u8>,
    pub header: MailboxHeader,
    pub signature: [u8; 64],
    pub wraps: Vec<[u8; WRAP_LEN]>,
    pub ciphertext: Vec<u8>,
}

impl fmt::Debug for ItemUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItemUpload")
            .field("item_id", &self.header.item_id)
            .field("recipients", &self.wraps.len())
            .finish_non_exhaustive()
    }
}

impl ItemUpload {
    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let f = parse_framing(bytes, false)?;
        Ok(Self {
            header_bytes: f.header_bytes,
            header: f.header,
            signature: f.signature,
            wraps: f.wraps,
            ciphertext: f.ciphertext,
        })
    }

    /// The `item_delivery` (§21.5) for `device_id`, or `None` when it is
    /// not a recipient.
    pub fn delivery_bytes(&self, device_id: &[u8; 32]) -> Option<Vec<u8>> {
        let i = self
            .header
            .recipient_device_ids
            .iter()
            .position(|id| id == device_id)?;
        Some(
            LayoutWriter::raw()
                .u32(self.header_bytes.len() as u32)
                .bytes(&self.header_bytes)
                .bytes(&self.signature)
                .bytes(&self.wraps[i])
                .bytes(&self.ciphertext)
                .finish(),
        )
    }
}

/// A fetched `item_delivery` (§21.5), parsed but not yet trusted.
#[derive(Clone)]
pub struct ItemDelivery {
    header_bytes: Vec<u8>,
    header: MailboxHeader,
    signature: [u8; 64],
    wrap: [u8; WRAP_LEN],
    ciphertext: Vec<u8>,
}

impl fmt::Debug for ItemDelivery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ItemDelivery")
            .field("item_id", &self.header.item_id)
            .finish_non_exhaustive()
    }
}

/// An item that passed every check of §21.9 but the sender's log (step
/// 2, the caller's) and the recipient's own document rules (step 8, D82).
#[derive(Debug, Clone)]
pub struct OpenedItem {
    pub header: MailboxHeader,
    pub header_hash: [u8; 32],
    pub body: DocumentBody,
}

impl OpenedItem {
    /// Until when the replay record of this accepted item is kept: its
    /// validated `expires_at` + 120 s (§21.9). Step 4 bounded `expires_at`
    /// to `created_at` + 30 days, and `created_at` to 120 s past the
    /// recipient's clock, so this is never more than 30 days and 4
    /// minutes away.
    pub fn retain_until(&self) -> u64 {
        self.header.expires_at.saturating_add(SKEW_MS)
    }
}

impl ItemDelivery {
    /// §21.9 step 1, the parse: the framing and header, exactly.
    pub fn parse(bytes: &[u8]) -> Result<Self, OpenError> {
        let f = parse_framing(bytes, true).map_err(OpenError::Malformed)?;
        Ok(Self {
            header_bytes: f.header_bytes,
            header: f.header,
            signature: f.signature,
            wrap: f.wraps[0],
            ciphertext: f.ciphertext,
        })
    }

    /// The unverified header: its sender account and device are what the
    /// caller looks up for step 2. Nothing in it is trusted until
    /// [`ItemDelivery::open`] succeeds.
    pub fn header(&self) -> &MailboxHeader {
        &self.header
    }

    /// §21.9 step 1, the checks: this relay, this item, this device.
    pub fn check_addressed(
        &self,
        relay_origin: &RelayOrigin,
        item_id: &Uuid,
        own_device_id: &[u8; 32],
    ) -> Result<(), OpenError> {
        if self.header.relay_origin != relay_origin.as_str() {
            return Err(OpenError::WrongOrigin);
        }
        if self.header.item_id != *item_id {
            return Err(OpenError::WrongItemId);
        }
        if !self.header.recipient_device_ids.contains(own_device_id) {
            return Err(OpenError::NotARecipient);
        }
        Ok(())
    }

    /// §21.9 steps 1 to 8, in order. `sender` is what the caller's log
    /// lookup of step 2 found for the header's sender account and device;
    /// this checks the header names exactly that account and device.
    /// `now_ms` is the recipient's clock.
    pub fn open(
        &self,
        recipient: &DeviceIdentity,
        relay_origin: &RelayOrigin,
        item_id: &Uuid,
        sender: &SenderDevice,
        now_ms: u64,
    ) -> Result<OpenedItem, OpenError> {
        let own_device_id = recipient.public_identity().ed25519_public;
        self.check_addressed(relay_origin, item_id, &own_device_id)?;
        let h = &self.header;

        // Step 2, the part that needs no I/O.
        if h.sender_account_id != sender.account_id || h.sender_device_id != sender.device_id {
            return Err(OpenError::WrongSender);
        }

        // Step 3.
        verify_device_signature(&h.sender_device_id, &self.header_bytes, &self.signature)
            .map_err(OpenError::Signature)?;

        // Step 4.
        if h.created_at > now_ms.saturating_add(SKEW_MS) {
            return Err(OpenError::CreatedInFuture);
        }
        check_expiry(h.created_at, h.expires_at).map_err(|_| OpenError::BadExpiry)?;
        if now_ms > h.expires_at.saturating_add(SKEW_MS) {
            return Err(OpenError::Expired);
        }

        // Step 5.
        if !body::is_bucket(h.padded_size) || self.ciphertext.len() != h.padded_size as usize {
            return Err(OpenError::PaddedSize);
        }
        let body_hash: [u8; 32] = Sha256::digest(&self.ciphertext).into();
        if body_hash != h.body_hash {
            return Err(OpenError::BodyHash);
        }

        // Step 6.
        let header_hash = header_hash(&self.header_bytes);
        let prologue = wrap_prologue(
            &h.relay_origin,
            &h.item_id,
            &h.sender_device_id,
            &own_device_id,
            &header_hash,
        );
        let content_key = unwrap_key(recipient, &sender.x25519_pub, &prologue, &self.wrap)
            .map_err(OpenError::Wrap)?;

        // Step 7.
        let aad = body_aad(&h.relay_origin, &h.item_id, &h.sender_device_id);
        let (ct, tag) = self.ciphertext.split_at(self.ciphertext.len() - TAG_LEN);
        let tag = Tag::try_from(tag).map_err(|_| OpenError::BodyDecrypt)?;
        let mut padded = Zeroizing::new(ct.to_vec());
        let cipher = ChaCha20Poly1305::new_from_slice(content_key.as_ref())
            .map_err(|_| OpenError::BodyDecrypt)?;
        cipher
            .decrypt_inout_detached(&Nonce::default(), &aad, padded.as_mut_slice().into(), &tag)
            .map_err(|_| OpenError::BodyDecrypt)?;
        let document = body::unpad(&padded).map_err(OpenError::Padding)?;

        // Step 8.
        let body = DocumentBody::parse(document).map_err(OpenError::Document)?;
        Ok(OpenedItem {
            header: h.clone(),
            header_hash,
            body,
        })
    }
}
