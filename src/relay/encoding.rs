//! Wire encodings shared by every relay layout (`relay/PROTOCOL.md` §2).
//!
//! - [`b64_decode`] / [`b64_decode_fixed`]: strict base64url without
//!   padding (§2.1). Padding, characters outside the alphabet,
//!   non-canonical trailing bits and wrong lengths are all rejected.
//! - [`LayoutWriter`] / [`LayoutReader`]: the fixed binary layouts that
//!   get signed or hashed (§2.2), each starting with
//!   [`crate::device_identity::prefix`].
//! - [`RelayOrigin`]: the canonical relay origin (§2.4) that signed
//!   layouts bind to.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use uuid::Uuid;

use crate::device_identity::prefix;

/// Why bytes or text from the relay did not decode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodingError {
    /// Not strict base64url without padding.
    Base64 { field: &'static str },
    /// Decoded to the wrong number of bytes.
    Length {
        field: &'static str,
        expected: usize,
        found: usize,
    },
    /// Not a hyphenated UUID string.
    Uuid { field: &'static str },
    /// A layout does not start with the expected domain-separation prefix.
    Prefix { label: &'static str },
    /// A layout ended before `field`.
    Truncated { field: &'static str },
    /// A layout has bytes after its last field.
    TrailingBytes { count: usize },
    /// A `str16` field is not UTF-8 or is outside its length limits.
    Text { field: &'static str },
    /// A field holds a value this version does not define.
    UnknownValue { field: &'static str, value: u64 },
}

impl fmt::Display for EncodingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Base64 { field } => write!(f, "{field}: not base64url without padding"),
            Self::Length {
                field,
                expected,
                found,
            } => write!(f, "{field}: expected {expected} bytes, found {found}"),
            Self::Uuid { field } => write!(f, "{field}: not a UUID"),
            Self::Prefix { label } => write!(f, "layout does not start with prefix({label})"),
            Self::Truncated { field } => write!(f, "layout ends before {field}"),
            Self::TrailingBytes { count } => write!(f, "{count} trailing bytes after layout"),
            Self::Text { field } => write!(f, "{field}: invalid text or length"),
            Self::UnknownValue { field, value } => write!(f, "{field}: unknown value {value}"),
        }
    }
}

impl std::error::Error for EncodingError {}

/// Base64url without padding (§2.1).
pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Strictly decode base64url without padding. `URL_SAFE_NO_PAD` in
/// `base64` 0.22 rejects padding (`DecodePaddingMode::RequireNone`) and
/// non-canonical trailing bits; both are pinned by tests.
pub fn b64_decode(field: &'static str, text: &str) -> Result<Vec<u8>, EncodingError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| EncodingError::Base64 { field })
}

/// [`b64_decode`] into exactly `N` bytes.
pub fn b64_decode_fixed<const N: usize>(
    field: &'static str,
    text: &str,
) -> Result<[u8; N], EncodingError> {
    let bytes = b64_decode(field, text)?;
    <[u8; N]>::try_from(bytes.as_slice()).map_err(|_| EncodingError::Length {
        field,
        expected: N,
        found: bytes.len(),
    })
}

/// Parse a lowercase hyphenated UUID from JSON (§2.1).
pub fn parse_uuid(field: &'static str, text: &str) -> Result<Uuid, EncodingError> {
    let id = Uuid::try_parse(text).map_err(|_| EncodingError::Uuid { field })?;
    // Only the canonical lowercase hyphenated form is valid on the wire.
    if id.hyphenated().to_string() != text {
        return Err(EncodingError::Uuid { field });
    }
    Ok(id)
}

/// Builder for a signed layout (§2.2). Starts with `prefix(label)`.
pub struct LayoutWriter(Vec<u8>);

impl LayoutWriter {
    pub fn new(label: &str) -> Self {
        Self(prefix(label))
    }

    /// A writer with no prefix, for framings that are not signed on their
    /// own (the phase 3 bodies and upload framings).
    pub fn raw() -> Self {
        Self(Vec::new())
    }

    pub fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }

    pub fn u16(mut self, v: u16) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn u64(mut self, v: u64) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }

    pub fn bytes(mut self, v: &[u8]) -> Self {
        self.0.extend_from_slice(v);
        self
    }

    pub fn uuid(self, v: &Uuid) -> Self {
        self.bytes(v.as_bytes())
    }

    /// `str16`: a big-endian `u16` byte length, then the UTF-8 bytes.
    ///
    /// # Panics
    /// If `v` is longer than 65535 bytes. Every caller passes a value
    /// whose length it has already bounded (origins, device names).
    pub fn str16(self, v: &str) -> Self {
        let len = u16::try_from(v.len()).expect("str16 field longer than 65535 bytes");
        self.u16(len).bytes(v.as_bytes())
    }

    pub fn finish(self) -> Vec<u8> {
        self.0
    }
}

/// Parser for a signed layout (§2.2). Checks the prefix up front and, in
/// [`LayoutReader::finish`], that nothing trails the last field.
pub struct LayoutReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> LayoutReader<'a> {
    pub fn new(buf: &'a [u8], label: &'static str) -> Result<Self, EncodingError> {
        let p = prefix(label);
        if !buf.starts_with(&p) {
            return Err(EncodingError::Prefix { label });
        }
        Ok(Self { buf, pos: p.len() })
    }

    /// A reader with no prefix to check, for framings that are not signed
    /// on their own.
    pub fn raw(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// The next `n` bytes, or [`EncodingError::Truncated`].
    pub fn take(&mut self, n: usize, field: &'static str) -> Result<&'a [u8], EncodingError> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.buf.len())
            .ok_or(EncodingError::Truncated { field })?;
        let out = &self.buf[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    pub fn u8(&mut self, field: &'static str) -> Result<u8, EncodingError> {
        Ok(self.take(1, field)?[0])
    }

    pub fn u16(&mut self, field: &'static str) -> Result<u16, EncodingError> {
        let b = self.array::<2>(field)?;
        Ok(u16::from_be_bytes(b))
    }

    pub fn u32(&mut self, field: &'static str) -> Result<u32, EncodingError> {
        let b = self.array::<4>(field)?;
        Ok(u32::from_be_bytes(b))
    }

    pub fn u64(&mut self, field: &'static str) -> Result<u64, EncodingError> {
        let b = self.array::<8>(field)?;
        Ok(u64::from_be_bytes(b))
    }

    pub fn array<const N: usize>(&mut self, field: &'static str) -> Result<[u8; N], EncodingError> {
        let s = self.take(N, field)?;
        let mut out = [0u8; N];
        out.copy_from_slice(s);
        Ok(out)
    }

    pub fn uuid(&mut self, field: &'static str) -> Result<Uuid, EncodingError> {
        Ok(Uuid::from_bytes(self.array::<16>(field)?))
    }

    /// A `str16` of `min..=max` bytes of valid UTF-8.
    pub fn str16(
        &mut self,
        field: &'static str,
        min: usize,
        max: usize,
    ) -> Result<String, EncodingError> {
        let len = usize::from(self.u16(field)?);
        let bytes = self.take(len, field)?;
        if len < min || len > max {
            return Err(EncodingError::Text { field });
        }
        String::from_utf8(bytes.to_vec()).map_err(|_| EncodingError::Text { field })
    }

    /// How many bytes are left.
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Fail if any byte is left.
    pub fn finish(self) -> Result<(), EncodingError> {
        let rest = self.buf.len() - self.pos;
        if rest != 0 {
            return Err(EncodingError::TrailingBytes { count: rest });
        }
        Ok(())
    }
}

/// Maximum origin length accepted inside a parsed layout. Generous for any
/// real host name; it only bounds memory for hostile input.
pub const MAX_ORIGIN_LEN: usize = 512;

/// Why a relay URL is not usable as a relay origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginError {
    Unparseable(String),
    /// Only `https://`, or `http://` to a loopback host, is allowed (§2.4).
    Scheme(String),
    /// User info, a path, a query or a fragment.
    NotAnOrigin,
}

impl fmt::Display for OriginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unparseable(m) => write!(f, "not a URL: {m}"),
            Self::Scheme(s) => write!(
                f,
                "relay URL must use https:// (http:// only for localhost), got {s}://"
            ),
            Self::NotAnOrigin => {
                f.write_str("relay URL must be an origin: no user name, path, query or fragment")
            }
        }
    }
}

impl std::error::Error for OriginError {}

/// A relay's canonical origin (§2.4): `https://` + lowercase host, then
/// `:port` only when the port is not 443. Signed layouts embed
/// [`RelayOrigin::as_str`], so two spellings of one relay must produce the
/// same string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelayOrigin {
    origin: String,
    insecure: bool,
}

impl RelayOrigin {
    pub fn parse(input: &str) -> Result<Self, OriginError> {
        let url =
            url::Url::parse(input.trim()).map_err(|e| OriginError::Unparseable(e.to_string()))?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
        {
            return Err(OriginError::NotAnOrigin);
        }
        let host = url
            .host_str()
            .ok_or(OriginError::NotAnOrigin)?
            .to_ascii_lowercase();
        let insecure = match url.scheme() {
            "https" => false,
            "http" if is_loopback_host(&host) => true,
            other => return Err(OriginError::Scheme(other.to_string())),
        };
        url.port_or_known_default()
            .ok_or(OriginError::NotAnOrigin)?;
        let mut origin = format!("{}://{host}", url.scheme());
        // §2.4: the port appears only when it is not the scheme's default
        // (443 for https; 80 for a loopback http origin, as the relay
        // normalises it). `Url::port` is `None` for the default port.
        if let Some(port) = url.port() {
            origin.push_str(&format!(":{port}"));
        }
        if origin.len() > MAX_ORIGIN_LEN {
            return Err(OriginError::NotAnOrigin);
        }
        Ok(Self { origin, insecure })
    }

    pub fn as_str(&self) -> &str {
        &self.origin
    }

    /// True for a plain `http://` localhost relay, which the UI must show
    /// as insecure (§2.4).
    pub fn is_insecure(&self) -> bool {
        self.insecure
    }

    /// `<origin><path>`, `path` starting with `/`.
    pub fn http_url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    /// The same origin with the WebSocket scheme (`wss` / `ws`).
    pub fn ws_origin(&self) -> String {
        if self.insecure {
            self.origin.replacen("http://", "ws://", 1)
        } else {
            self.origin.replacen("https://", "wss://", 1)
        }
    }
}

impl fmt::Display for RelayOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.origin)
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Milliseconds since the Unix epoch, for `ts_ms` fields.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Allowed clock skew for signed timestamps (§2.5).
pub const CLOCK_SKEW_MS: u64 = 120_000;

/// True if `ts` is within [`CLOCK_SKEW_MS`] of `now`.
/// Serialize key bytes as base64url (for UI-facing types).
pub fn serialize_b64<S: serde::Serializer>(bytes: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&b64(bytes))
}

/// Serialize a UUID as its canonical string (for UI-facing types).
pub fn serialize_uuid<S: serde::Serializer>(id: &uuid::Uuid, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&id.to_string())
}

pub fn within_skew(ts: u64, now: u64) -> bool {
    ts.abs_diff(now) <= CLOCK_SKEW_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64_rejects_padding() {
        // 32 bytes encode to 43 chars; a trailing '=' is padding.
        let s = b64(&[7u8; 32]);
        assert!(b64_decode_fixed::<32>("k", &s).is_ok());
        assert_eq!(
            b64_decode_fixed::<32>("k", &format!("{s}=")),
            Err(EncodingError::Base64 { field: "k" })
        );
    }

    #[test]
    fn b64_rejects_non_canonical_trailing_bits() {
        // "AB" decodes to one byte (0x00) with 4 leftover bits; canonical
        // is "AA". "AB" sets a leftover bit.
        assert!(b64_decode("k", "AA").is_ok());
        assert_eq!(
            b64_decode("k", "AB"),
            Err(EncodingError::Base64 { field: "k" })
        );
    }

    #[test]
    fn b64_rejects_standard_alphabet() {
        assert_eq!(
            b64_decode("k", "+/+/"),
            Err(EncodingError::Base64 { field: "k" })
        );
    }

    #[test]
    fn b64_rejects_wrong_length() {
        let s = b64(&[1u8; 31]);
        assert_eq!(
            b64_decode_fixed::<32>("k", &s),
            Err(EncodingError::Length {
                field: "k",
                expected: 32,
                found: 31
            })
        );
    }

    #[test]
    fn uuid_must_be_canonical_lowercase() {
        assert!(parse_uuid("id", "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e").is_ok());
        assert!(parse_uuid("id", "0190F5A2-7C3E-7B1A-9D2E-3F4A5B6C7D8E").is_err());
        assert!(parse_uuid("id", "0190f5a27c3e7b1a9d2e3f4a5b6c7d8e").is_err());
    }

    #[test]
    fn origin_is_canonicalised() {
        let o = RelayOrigin::parse("https://Relay.Example.com:443/").unwrap();
        assert_eq!(o.as_str(), "https://relay.example.com");
        assert_eq!(o.ws_origin(), "wss://relay.example.com");
        let o = RelayOrigin::parse("https://10.0.0.5:4443").unwrap();
        assert_eq!(o.as_str(), "https://10.0.0.5:4443");
        let o = RelayOrigin::parse("http://localhost:4000").unwrap();
        assert!(o.is_insecure());
        assert_eq!(o.ws_origin(), "ws://localhost:4000");
        // The scheme's default port is omitted, as the relay does.
        let o = RelayOrigin::parse("http://127.0.0.1:80").unwrap();
        assert_eq!(o.as_str(), "http://127.0.0.1");
        let o = RelayOrigin::parse("https://relay.example.com:80").unwrap();
        assert_eq!(o.as_str(), "https://relay.example.com:80");
    }

    #[test]
    fn origin_rejects_plain_http_off_loopback_and_paths() {
        assert!(matches!(
            RelayOrigin::parse("http://relay.example.com"),
            Err(OriginError::Scheme(_))
        ));
        assert_eq!(
            RelayOrigin::parse("https://relay.example.com/api"),
            Err(OriginError::NotAnOrigin)
        );
        assert_eq!(
            RelayOrigin::parse("https://u:p@relay.example.com"),
            Err(OriginError::NotAnOrigin)
        );
    }

    #[test]
    fn reader_rejects_trailing_bytes_and_wrong_prefix() {
        let bytes = LayoutWriter::new("socket-auth").u8(1).finish();
        let mut r = LayoutReader::new(&bytes, "socket-auth").unwrap();
        r.u8("x").unwrap();
        r.finish().unwrap();

        let mut extra = bytes.clone();
        extra.push(0);
        let mut r = LayoutReader::new(&extra, "socket-auth").unwrap();
        r.u8("x").unwrap();
        assert_eq!(r.finish(), Err(EncodingError::TrailingBytes { count: 1 }));

        assert_eq!(
            LayoutReader::new(&bytes, "token-op").err(),
            Some(EncodingError::Prefix { label: "token-op" })
        );
    }
}
