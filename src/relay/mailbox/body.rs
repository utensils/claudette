//! `document_body` and its padding (`relay/PROTOCOL.md` §21.2).

use std::fmt;

use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::documents::rules::{
    MAX_DESCRIPTION_CHARS, MAX_HTML_BYTES, MAX_TAG_CHARS, MAX_TITLE_CHARS,
};
use crate::relay::encoding::{EncodingError, LayoutReader, LayoutWriter};

/// The smallest bucket, 64 KiB.
pub const MIN_BUCKET: u32 = 65_536;
/// The largest bucket, 8 MiB. A body that needs more cannot be sent.
pub const MAX_BUCKET: u32 = 8_388_608;
/// The ChaCha20-Poly1305 tag.
pub const TAG_LEN: usize = 16;

const MAX_TITLE_BYTES: usize = 800;
const MAX_DESCRIPTION_BYTES: usize = 8000;
/// Tags a body carries at most; a sender sends the first 32.
pub const MAX_TAGS: usize = 32;
const MAX_TAG_BYTES: usize = 160;

/// The plaintext of a `content_kind = 1` item (§21.2). It carries nothing
/// else (D81).
#[derive(Clone, PartialEq, Eq)]
pub struct DocumentBody {
    pub share_id: Uuid,
    /// 1 or more.
    pub doc_version: u32,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub html: String,
}

impl fmt::Debug for DocumentBody {
    // Document contents stay out of logs.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentBody")
            .field("doc_version", &self.doc_version)
            .field("html_len", &self.html.len())
            .finish_non_exhaustive()
    }
}

impl DocumentBody {
    /// The `document_body` bytes. Keeps the first 32 tags (§21.2) and
    /// refuses anything else outside the layout's limits.
    pub fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>, EncodingError> {
        let tags = &self.tags[..self.tags.len().min(MAX_TAGS)];
        check_fields(self.doc_version, &self.title, &self.description, tags)?;
        check_text("html", &self.html, 1, MAX_HTML_BYTES, usize::MAX)?;
        let content_hash: [u8; 32] = Sha256::digest(self.html.as_bytes()).into();
        let mut w = LayoutWriter::raw()
            .uuid(&self.share_id)
            .u32(self.doc_version)
            .str16(&self.title)
            .str16(&self.description)
            .u8(tags.len() as u8);
        for t in tags {
            w = w.str16(t);
        }
        let out = w
            .bytes(&content_hash)
            .u32(self.html.len() as u32)
            .bytes(self.html.as_bytes())
            .finish();
        Ok(Zeroizing::new(out))
    }

    /// Parse `document_body` exactly, and check `SHA-256(html) ==
    /// content_hash` (§21.9 step 8). The recipient applies its own
    /// document rules on top (D82).
    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::raw(bytes);
        let share_id = r.uuid("share_id")?;
        let doc_version = r.u32("doc_version")?;
        let title = r.str16("title", 1, MAX_TITLE_BYTES)?;
        let description = r.str16("description", 0, MAX_DESCRIPTION_BYTES)?;
        let tag_count = usize::from(r.u8("tag_count")?);
        if tag_count > MAX_TAGS {
            return Err(EncodingError::UnknownValue {
                field: "tag_count",
                value: tag_count as u64,
            });
        }
        let mut tags = Vec::with_capacity(tag_count);
        for _ in 0..tag_count {
            tags.push(r.str16("tags", 1, MAX_TAG_BYTES)?);
        }
        let content_hash: [u8; 32] = r.array("content_hash")?;
        let html_len = r.u32("html_len")? as usize;
        if html_len == 0 || html_len > MAX_HTML_BYTES {
            return Err(EncodingError::Text { field: "html" });
        }
        let html = std::str::from_utf8(r.take(html_len, "html")?)
            .map_err(|_| EncodingError::Text { field: "html" })?
            .to_owned();
        r.finish()?;
        check_fields(doc_version, &title, &description, &tags)?;
        let actual: [u8; 32] = Sha256::digest(html.as_bytes()).into();
        if actual != content_hash {
            return Err(EncodingError::UnknownValue {
                field: "content_hash",
                value: 0,
            });
        }
        Ok(Self {
            share_id,
            doc_version,
            title,
            description,
            tags,
            html,
        })
    }
}

fn check_fields(
    doc_version: u32,
    title: &str,
    description: &str,
    tags: &[String],
) -> Result<(), EncodingError> {
    if doc_version == 0 {
        return Err(EncodingError::UnknownValue {
            field: "doc_version",
            value: 0,
        });
    }
    check_text("title", title, 1, MAX_TITLE_BYTES, MAX_TITLE_CHARS)?;
    check_text(
        "description",
        description,
        0,
        MAX_DESCRIPTION_BYTES,
        MAX_DESCRIPTION_CHARS,
    )?;
    if tags.len() > MAX_TAGS {
        return Err(EncodingError::UnknownValue {
            field: "tag_count",
            value: tags.len() as u64,
        });
    }
    for t in tags {
        check_text("tags", t, 1, MAX_TAG_BYTES, MAX_TAG_CHARS)?;
    }
    Ok(())
}

fn check_text(
    field: &'static str,
    s: &str,
    min_bytes: usize,
    max_bytes: usize,
    max_chars: usize,
) -> Result<(), EncodingError> {
    if s.len() < min_bytes || s.len() > max_bytes || s.chars().count() > max_chars {
        return Err(EncodingError::Text { field });
    }
    Ok(())
}

/// The bucket for a `document_body` of `body_len` bytes: the smallest
/// power of two that is at least [`MIN_BUCKET`] and at least
/// `4 + body_len + 16`, or `None` above [`MAX_BUCKET`].
pub fn bucket_for(body_len: usize) -> Option<u32> {
    let need = body_len.checked_add(4 + TAG_LEN)?;
    let bucket = need.max(MIN_BUCKET as usize).checked_next_power_of_two()?;
    u32::try_from(bucket).ok().filter(|b| *b <= MAX_BUCKET)
}

/// True if `size` is one of the eight buckets.
pub fn is_bucket(size: u32) -> bool {
    (MIN_BUCKET..=MAX_BUCKET).contains(&size) && size.is_power_of_two()
}

/// `padded_plaintext` (§21.2): the length, the body, then zeros up to
/// `bucket - 16` bytes.
pub fn pad(document_body: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let bucket = bucket_for(document_body.len())? as usize;
    let mut out = Zeroizing::new(Vec::with_capacity(bucket));
    out.extend_from_slice(&(document_body.len() as u32).to_be_bytes());
    out.extend_from_slice(document_body);
    out.resize(bucket - TAG_LEN, 0);
    Some(out)
}

/// The `document_body` inside `padded_plaintext` (§21.9 step 7):
/// `body_len ≤ padded_size − 20` and every padding byte zero.
pub fn unpad(padded: &[u8]) -> Result<&[u8], EncodingError> {
    let mut r = LayoutReader::raw(padded);
    let body_len = r.u32("body_len")? as usize;
    // `padded` is `padded_size - 16` bytes, so this is the spec's
    // `body_len <= padded_size - 20`.
    if body_len > r.remaining() {
        return Err(EncodingError::Truncated {
            field: "document_body",
        });
    }
    let body = r.take(body_len, "document_body")?;
    let padding = r.take(r.remaining(), "padding")?;
    if padding.iter().any(|b| *b != 0) {
        return Err(EncodingError::UnknownValue {
            field: "padding",
            value: 0,
        });
    }
    Ok(body)
}
