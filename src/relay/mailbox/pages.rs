//! Page ids and URLs (`relay/PROTOCOL.md` §22.1), private-link sealing
//! (§22.4) and signed page operations (§22.5).
//!
//! Page ids, link keys, link fragments and page URLs are secrets (D83):
//! none of them appears in a `Debug` or error string here.

use std::fmt;

use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use super::{MAX_EXPIRY_MS, PAGE_LINK_LABEL, PAGE_OP_LABEL, PHASE3_MAX_ORIGIN_LEN};
use crate::device_identity::DeviceIdentity;
use crate::relay::encoding::{
    EncodingError, LayoutReader, LayoutWriter, RelayOrigin, b64, b64_decode_fixed,
};
use crate::relay::layouts::{SignatureError, verify_device_signature};

/// The private-link format version (§22.1, §22.4).
pub const LINK_VERSION: u8 = 1;
/// The default `page_max_bytes` (§22.7): the largest HTML or link blob.
pub const PAGE_MAX_BYTES: usize = 8_388_608;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// The shortest blob: the version, the nonce and the tag.
pub const MIN_LINK_BLOB_LEN: usize = 1 + NONCE_LEN + TAG_LEN;

/// A page id (§2.1, §22.1): 16 random bytes, a capability.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageId([u8; 16]);

impl fmt::Debug for PageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PageId(..)")
    }
}

impl PageId {
    /// A fresh id from the OS CSPRNG.
    pub fn generate() -> Self {
        let mut id = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut id);
        Self(id)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Base64url without padding, 22 characters.
    pub fn to_b64(&self) -> String {
        b64(&self.0)
    }

    /// Strict base64url of exactly 16 bytes (§2.1).
    pub fn parse(text: &str) -> Result<Self, EncodingError> {
        b64_decode_fixed::<16>("page_id", text).map(Self)
    }
}

/// A private link's AES-256 key (§22.4). Wiped on drop. No `PartialEq`,
/// so nothing compares keys in variable time; compare
/// [`LinkKey::as_bytes`] in tests.
#[derive(Clone)]
pub struct LinkKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkKey(..)")
    }
}

impl LinkKey {
    /// A fresh key from the OS CSPRNG, made for one page.
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(key.as_mut());
        Self(key)
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The link fragment without the `#`: `v=1&k=<key>` (§22.1).
    pub fn fragment(&self) -> Zeroizing<String> {
        let k = Zeroizing::new(b64(self.0.as_ref()));
        Zeroizing::new(format!("v={LINK_VERSION}&k={}", k.as_str()))
    }
}

/// `<content_origin>/p/<page_id>` (§22.1), or `None` when the content
/// origin is longer than [`PHASE3_MAX_ORIGIN_LEN`] (§2.2, §22.2).
pub fn public_page_url(
    content_origin: &RelayOrigin,
    page_id: &PageId,
) -> Option<Zeroizing<String>> {
    if content_origin.as_str().len() > PHASE3_MAX_ORIGIN_LEN {
        return None;
    }
    let id = Zeroizing::new(page_id.to_b64());
    let path = Zeroizing::new(format!("/p/{}", id.as_str()));
    Some(Zeroizing::new(content_origin.http_url(&path)))
}

/// `<content_origin>/l/<page_id>#v=1&k=<key>` (§22.1), or `None` when
/// the content origin is longer than [`PHASE3_MAX_ORIGIN_LEN`].
pub fn private_link_url(
    content_origin: &RelayOrigin,
    page_id: &PageId,
    key: &LinkKey,
) -> Option<Zeroizing<String>> {
    if content_origin.as_str().len() > PHASE3_MAX_ORIGIN_LEN {
        return None;
    }
    let fragment = key.fragment();
    let id = Zeroizing::new(page_id.to_b64());
    let path = Zeroizing::new(format!("/l/{}#{}", id.as_str(), fragment.as_str()));
    Some(Zeroizing::new(content_origin.http_url(&path)))
}

/// Why a private-link fragment was refused (§22.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FragmentError {
    /// A pair has no `=` (this includes an empty pair from `&&` or a
    /// trailing `&`).
    MissingEquals,
    DuplicateName,
    /// A name other than `v` and `k`.
    UnknownName,
    /// `v` is missing or not exactly `1`.
    Version,
    /// `k` is missing or is not strict base64url of 32 bytes.
    Key,
}

impl fmt::Display for FragmentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingEquals => "link fragment has a field without '='",
            Self::DuplicateName => "link fragment repeats a field",
            Self::UnknownName => "link fragment has an unknown field",
            Self::Version => "link fragment has no supported version",
            Self::Key => "link fragment has no valid key",
        })
    }
}

impl std::error::Error for FragmentError {}

/// Parse a private-link fragment, the text after `#` (§22.1). Pairs may
/// come in any order; anything the protocol calls malformed is refused.
pub fn parse_link_fragment(fragment: &str) -> Result<LinkKey, FragmentError> {
    let mut v: Option<&str> = None;
    let mut k: Option<&str> = None;
    for pair in fragment.split('&') {
        let (name, value) = pair.split_once('=').ok_or(FragmentError::MissingEquals)?;
        let slot = match name {
            "v" => &mut v,
            "k" => &mut k,
            _ => return Err(FragmentError::UnknownName),
        };
        if slot.replace(value).is_some() {
            return Err(FragmentError::DuplicateName);
        }
    }
    if v != Some("1") {
        return Err(FragmentError::Version);
    }
    let k = k.ok_or(FragmentError::Key)?;
    // Strict base64url (§2.1) straight into a wiped buffer. 43 characters
    // are 32 bytes; `decode_slice` wants room for its 33-byte estimate.
    if k.len() != 43 {
        return Err(FragmentError::Key);
    }
    let mut buf = Zeroizing::new([0u8; 33]);
    let n = URL_SAFE_NO_PAD
        .decode_slice(k, buf.as_mut())
        .map_err(|_| FragmentError::Key)?;
    if n != 32 {
        return Err(FragmentError::Key);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&buf[..32]);
    Ok(LinkKey(key))
}

/// Parse a whole private link, `<content_origin>/l/<page_id>#<fragment>`,
/// as pasted back to republish it in place (D85). The origin must be
/// exactly `content_origin`, the page id strict base64url of 16 bytes and
/// the fragment valid (§22.1). `None` for anything else; the reason is
/// not reported, so nothing echoes the link.
pub fn parse_private_link(content_origin: &RelayOrigin, link: &str) -> Option<(PageId, LinkKey)> {
    if content_origin.as_str().len() > PHASE3_MAX_ORIGIN_LEN {
        return None;
    }
    let rest = link.strip_prefix(content_origin.as_str())?;
    let rest = rest.strip_prefix("/l/")?;
    let (page_id, fragment) = rest.split_once('#')?;
    let page_id = PageId::parse(page_id).ok()?;
    let key = parse_link_fragment(fragment).ok()?;
    Some((page_id, key))
}

/// Why a private link could not be sealed or opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkError {
    /// The blob would exceed [`PAGE_MAX_BYTES`].
    TooLarge,
    /// The blob is shorter than its version, nonce and tag.
    Truncated,
    /// The version byte is not 1.
    Version,
    /// Wrong key, wrong page, or a changed byte.
    Decrypt,
    Encrypt,
}

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "private link content is too large",
            Self::Truncated => "private link blob is truncated",
            Self::Version => "private link blob has an unknown version",
            Self::Decrypt => "private link is damaged or changed",
            Self::Encrypt => "private link encryption failed",
        })
    }
}

impl std::error::Error for LinkError {}

/// `link_aad` (§22.4), 46 bytes.
pub fn link_aad(page_id: &PageId) -> Vec<u8> {
    LayoutWriter::new(PAGE_LINK_LABEL)
        .u8(LINK_VERSION)
        .bytes(&page_id.0)
        .finish()
}

fn aes_key(key: &LinkKey) -> LessSafeKey {
    LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, key.0.as_ref()).expect("AES-256 key is 32 bytes"),
    )
}

/// Seal `html` (the document as exported, D10) into a `link_blob`
/// (§22.4) with a fresh random nonce. Republishing in place reseals under
/// the same key; this draws a new nonce every call.
pub fn seal_link(key: &LinkKey, page_id: &PageId, html: &[u8]) -> Result<Vec<u8>, LinkError> {
    if html.len() > PAGE_MAX_BYTES - MIN_LINK_BLOB_LEN {
        return Err(LinkError::TooLarge);
    }
    let mut nonce = [0u8; NONCE_LEN];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let mut blob = Vec::with_capacity(MIN_LINK_BLOB_LEN + html.len());
    blob.push(LINK_VERSION);
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(html);
    let sealed = aes_key(key).seal_in_place_separate_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(link_aad(page_id)),
        &mut blob[1 + NONCE_LEN..],
    );
    let Ok(tag) = sealed else {
        // The buffer may still hold plaintext.
        blob.zeroize();
        return Err(LinkError::Encrypt);
    };
    blob.extend_from_slice(tag.as_ref());
    Ok(blob)
}

/// [`seal_link`] with a fixed nonce, to reproduce the §19 blob. Tests
/// only: a reused nonce under one key breaks AES-GCM.
#[cfg(test)]
pub(super) fn seal_link_with_nonce(
    key: &LinkKey,
    page_id: &PageId,
    html: &[u8],
    nonce: [u8; NONCE_LEN],
) -> Result<Vec<u8>, LinkError> {
    let mut blob = vec![LINK_VERSION];
    blob.extend_from_slice(&nonce);
    let mut sealed = html.to_vec();
    aes_key(key)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(link_aad(page_id)),
            &mut sealed,
        )
        .map_err(|_| LinkError::Encrypt)?;
    blob.extend_from_slice(&sealed);
    Ok(blob)
}

/// Open a `link_blob` (§22.4): the app's side of what the browser reader
/// does, used to check a pasted link before republishing in place.
pub fn open_link(
    key: &LinkKey,
    page_id: &PageId,
    blob: &[u8],
) -> Result<Zeroizing<Vec<u8>>, LinkError> {
    if blob.len() < MIN_LINK_BLOB_LEN {
        return Err(LinkError::Truncated);
    }
    if blob.len() > PAGE_MAX_BYTES {
        return Err(LinkError::TooLarge);
    }
    if blob[0] != LINK_VERSION {
        return Err(LinkError::Version);
    }
    let nonce: [u8; NONCE_LEN] = blob[1..1 + NONCE_LEN].try_into().expect("checked length");
    let mut buf = Zeroizing::new(blob[1 + NONCE_LEN..].to_vec());
    let n = aes_key(key)
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(link_aad(page_id)),
            buf.as_mut_slice(),
        )
        .map_err(|_| LinkError::Decrypt)?
        .len();
    buf.truncate(n);
    Ok(buf)
}

/// `op` of a `page_op` (§22.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOpKind {
    Publish = 1,
    Republish = 2,
    Unpublish = 3,
}

/// `mode` of a `page_op` (§22.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageMode {
    Public = 1,
    PrivateLink = 2,
}

/// `page_op` (§22.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageOp {
    pub op: PageOpKind,
    pub relay_origin: String,
    pub page_id: PageId,
    pub mode: PageMode,
    pub account_id: Uuid,
    pub device_id: [u8; 32],
    pub issued_at: u64,
    /// 1 on publish; the new revision on republish; the current one on
    /// unpublish.
    pub revision: u32,
    /// 0 on unpublish.
    pub expires_at: u64,
    /// 0 on unpublish.
    pub content_size: u32,
    /// SHA-256 of the content; zero on unpublish.
    pub content_hash: [u8; 32],
}

/// Why a page operation was refused before signing or after parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageOpError {
    Malformed(EncodingError),
    /// The fields break a rule of §22.5 for this `op` (a publish whose
    /// revision is not 1, an unpublish with content, and so on).
    Inconsistent(&'static str),
    /// The content's length or hash differs from the signed fields.
    ContentMismatch,
    /// The device signing is not `device_id`.
    WrongDevice,
    Signature(SignatureError),
}

impl fmt::Display for PageOpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(e) => write!(f, "malformed page operation: {e}"),
            Self::Inconsistent(m) => write!(f, "inconsistent page operation: {m}"),
            Self::ContentMismatch => {
                f.write_str("page content does not match its signed size or hash")
            }
            Self::WrongDevice => f.write_str("page operation names another device"),
            Self::Signature(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for PageOpError {}

impl PageOp {
    /// `content_size` and `content_hash` for `content` (the HTML for a
    /// public page, the `link_blob` for a private link).
    pub fn content_fields(content: &[u8]) -> Result<(u32, [u8; 32]), PageOpError> {
        if content.is_empty() || content.len() > PAGE_MAX_BYTES {
            return Err(PageOpError::Inconsistent("content size"));
        }
        Ok((content.len() as u32, Sha256::digest(content).into()))
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        LayoutWriter::new(PAGE_OP_LABEL)
            .u8(self.op as u8)
            .str16(&self.relay_origin)
            .bytes(&self.page_id.0)
            .u8(self.mode as u8)
            .uuid(&self.account_id)
            .bytes(&self.device_id)
            .u64(self.issued_at)
            .u32(self.revision)
            .u64(self.expires_at)
            .u32(self.content_size)
            .bytes(&self.content_hash)
            .finish()
    }

    /// Parse exactly, then check the per-`op` rules of §22.5 that need no
    /// relay state or clock.
    pub fn parse(bytes: &[u8]) -> Result<Self, PageOpError> {
        let mut r = LayoutReader::new(bytes, PAGE_OP_LABEL).map_err(PageOpError::Malformed)?;
        let m = PageOpError::Malformed;
        let op = match r.u8("op").map_err(m)? {
            1 => PageOpKind::Publish,
            2 => PageOpKind::Republish,
            3 => PageOpKind::Unpublish,
            v => {
                return Err(m(EncodingError::UnknownValue {
                    field: "op",
                    value: u64::from(v),
                }));
            }
        };
        let relay_origin = r
            .str16("relay_origin", 1, PHASE3_MAX_ORIGIN_LEN)
            .map_err(m)?;
        let page_id = PageId(r.array("page_id").map_err(m)?);
        let mode = match r.u8("mode").map_err(m)? {
            1 => PageMode::Public,
            2 => PageMode::PrivateLink,
            v => {
                return Err(m(EncodingError::UnknownValue {
                    field: "mode",
                    value: u64::from(v),
                }));
            }
        };
        let out = Self {
            op,
            relay_origin,
            page_id,
            mode,
            account_id: r.uuid("account_id").map_err(m)?,
            device_id: r.array("device_id").map_err(m)?,
            issued_at: r.u64("issued_at").map_err(m)?,
            revision: r.u32("revision").map_err(m)?,
            expires_at: r.u64("expires_at").map_err(m)?,
            content_size: r.u32("content_size").map_err(m)?,
            content_hash: r.array("content_hash").map_err(m)?,
        };
        r.finish().map_err(m)?;
        out.check()?;
        Ok(out)
    }

    /// The rules of §22.5 that hold whatever the relay stores: the
    /// revision of a publish, the zero fields of an unpublish, and a
    /// content size within [`PAGE_MAX_BYTES`].
    fn check(&self) -> Result<(), PageOpError> {
        if self.relay_origin.is_empty() || self.relay_origin.len() > PHASE3_MAX_ORIGIN_LEN {
            return Err(PageOpError::Inconsistent("relay origin"));
        }
        match self.op {
            PageOpKind::Publish | PageOpKind::Republish => {
                let want_first = self.op == PageOpKind::Publish;
                if want_first != (self.revision == 1) || self.revision == 0 {
                    return Err(PageOpError::Inconsistent("revision"));
                }
                if self.content_size == 0 || self.content_size as usize > PAGE_MAX_BYTES {
                    return Err(PageOpError::Inconsistent("content size"));
                }
                // After the operation and at most 30 days later (§22.7).
                if self.expires_at <= self.issued_at
                    || self.expires_at - self.issued_at > MAX_EXPIRY_MS
                {
                    return Err(PageOpError::Inconsistent("expiry"));
                }
            }
            PageOpKind::Unpublish => {
                if self.revision == 0 {
                    return Err(PageOpError::Inconsistent("revision"));
                }
                if self.expires_at != 0 || self.content_size != 0 || self.content_hash != [0; 32] {
                    return Err(PageOpError::Inconsistent("unpublish carries content"));
                }
            }
        }
        Ok(())
    }

    /// Sign this operation as `device` and frame it with `content` (empty
    /// for an unpublish) as a `page_upload` (§22.5).
    pub fn sign_upload(
        &self,
        device: &DeviceIdentity,
        content: &[u8],
    ) -> Result<Vec<u8>, PageOpError> {
        self.check()?;
        // Only a canonical origin (§2.4) is signed; `check` bounds its
        // length (§2.2).
        if RelayOrigin::parse(&self.relay_origin).map_or(true, |o| o.as_str() != self.relay_origin)
        {
            return Err(PageOpError::Inconsistent("relay origin"));
        }
        if device.public_identity().ed25519_public != self.device_id {
            return Err(PageOpError::WrongDevice);
        }
        check_content(self, content)?;
        let op_bytes = self.to_bytes();
        let signature = device.sign(&op_bytes);
        Ok(LayoutWriter::raw()
            .u32(op_bytes.len() as u32)
            .bytes(&op_bytes)
            .bytes(&signature)
            .bytes(content)
            .finish())
    }
}

fn check_content(op: &PageOp, content: &[u8]) -> Result<(), PageOpError> {
    if op.op == PageOpKind::Unpublish {
        return if content.is_empty() {
            Ok(())
        } else {
            Err(PageOpError::ContentMismatch)
        };
    }
    let hash: [u8; 32] = Sha256::digest(content).into();
    if content.len() != op.content_size as usize || hash != op.content_hash {
        return Err(PageOpError::ContentMismatch);
    }
    Ok(())
}

/// A parsed `page_upload` (§22.5): the relay's side, kept here for tests
/// and in-process fakes.
#[derive(Clone)]
pub struct PageUpload {
    pub op_bytes: Vec<u8>,
    pub op: PageOp,
    pub signature: [u8; 64],
    pub content: Vec<u8>,
}

impl fmt::Debug for PageUpload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageUpload")
            .field("op", &self.op.op)
            .field("content_size", &self.content.len())
            .finish_non_exhaustive()
    }
}

impl PageUpload {
    /// Parse exactly: `op_len` is the layout's own length and the content
    /// is exactly `content_size` bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, PageOpError> {
        let m = PageOpError::Malformed;
        let mut r = LayoutReader::raw(bytes);
        let op_len = r.u32("op_len").map_err(m)? as usize;
        let op_bytes = r.take(op_len, "page_op").map_err(m)?;
        let op = PageOp::parse(op_bytes)?;
        let signature = r.array("signature").map_err(m)?;
        let content = r.take(r.remaining(), "content").map_err(m)?;
        check_content(&op, content)?;
        Ok(Self {
            op_bytes: op_bytes.to_vec(),
            op,
            signature,
            content: content.to_vec(),
        })
    }

    /// The signature under `device_id` (§2.3).
    pub fn verify(&self) -> Result<(), PageOpError> {
        verify_device_signature(&self.op.device_id, &self.op_bytes, &self.signature)
            .map_err(PageOpError::Signature)
    }
}
