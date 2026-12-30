//! The content-key wrap: one Noise `K` one-way handshake message per
//! recipient (`relay/PROTOCOL.md` §21.4).

use std::fmt;

use snow::Builder;
use zeroize::Zeroizing;

use crate::device_identity::{DeviceIdentity, is_low_order_x25519};

/// The wrap's Noise protocol name. Exactly 32 bytes, so it is Noise's
/// initial `h` as is.
pub const NOISE_K_PARAMS: &str = "Noise_K_25519_ChaChaPoly_BLAKE2s";

/// A wrap: the ephemeral key (32), the encrypted content key (32) and its
/// tag (16).
pub const WRAP_LEN: usize = 80;

/// Why a wrap could not be made or read. Carries no key material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapError {
    /// The peer's static X25519 key is non-contributory (§4.1).
    WeakStaticKey,
    /// The wrap's ephemeral key is non-contributory (§4.1, §21.4).
    WeakEphemeralKey,
    /// The Noise message did not decrypt: a wrong key, prologue or byte.
    Decrypt,
    /// The payload was not exactly 32 bytes.
    PayloadLength,
    /// snow refused to build the handshake or write the message.
    Noise,
}

impl fmt::Display for WrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::WeakStaticKey => "the peer's X25519 key is non-contributory",
            Self::WeakEphemeralKey => "the wrap's ephemeral key is non-contributory",
            Self::Decrypt => "the wrap does not decrypt",
            Self::PayloadLength => "the wrap's payload is not 32 bytes",
            Self::Noise => "Noise handshake setup failed",
        })
    }
}

impl std::error::Error for WrapError {}

/// Wrap `content_key` from `sender` to the recipient whose X25519 key is
/// `recipient_x25519` (from a validated log, binding checked), bound to
/// `prologue` ([`super::header::wrap_prologue`]). snow draws a fresh
/// ephemeral key for every call.
pub(crate) fn wrap_key(
    sender: &DeviceIdentity,
    recipient_x25519: &[u8; 32],
    prologue: &[u8],
    content_key: &[u8; 32],
    #[cfg(test)] fixed_ephemeral: Option<&[u8; 32]>,
) -> Result<[u8; WRAP_LEN], WrapError> {
    if is_low_order_x25519(recipient_x25519) {
        return Err(WrapError::WeakStaticKey);
    }
    let params = NOISE_K_PARAMS.parse().map_err(|_| WrapError::Noise)?;
    let mut hs = sender
        .with_x25519_secret(|secret| {
            let b = Builder::new(params)
                .local_private_key(secret)?
                .remote_public_key(recipient_x25519)?
                .prologue(prologue)?;
            // Tests only (§21.4): pins the ephemeral to reproduce §19.
            #[cfg(test)]
            let b = match fixed_ephemeral {
                Some(e) => b.fixed_ephemeral_key_for_testing_only(e),
                None => b,
            };
            b.build_initiator()
        })
        .map_err(|_| WrapError::Noise)?;
    let mut out = [0u8; WRAP_LEN];
    let n = hs
        .write_message(content_key, &mut out)
        .map_err(|_| WrapError::Noise)?;
    if n != WRAP_LEN {
        return Err(WrapError::Noise);
    }
    Ok(out)
}

/// Read a wrap as `recipient`, from the sender device whose X25519 key is
/// `sender_x25519` (from the sender's validated log, §21.9 step 2).
/// Applies the §4.1 test to the ephemeral key before snow sees it: snow's
/// `read_message` alone opens a wrap with an all-zero ephemeral.
pub(crate) fn unwrap_key(
    recipient: &DeviceIdentity,
    sender_x25519: &[u8; 32],
    prologue: &[u8],
    wrap: &[u8; WRAP_LEN],
) -> Result<Zeroizing<[u8; 32]>, WrapError> {
    if is_low_order_x25519(sender_x25519) {
        return Err(WrapError::WeakStaticKey);
    }
    let ephemeral: &[u8; 32] = wrap[..32].try_into().expect("wrap is 80 bytes");
    if is_low_order_x25519(ephemeral) {
        return Err(WrapError::WeakEphemeralKey);
    }
    let params = NOISE_K_PARAMS.parse().map_err(|_| WrapError::Noise)?;
    let mut hs = recipient
        .with_x25519_secret(|secret| {
            Builder::new(params)
                .local_private_key(secret)?
                .remote_public_key(sender_x25519)?
                .prologue(prologue)?
                .build_responder()
        })
        .map_err(|_| WrapError::Noise)?;
    // Room for a longer payload, so a wrong length is seen, not truncated.
    let mut payload = Zeroizing::new([0u8; WRAP_LEN]);
    let n = hs
        .read_message(wrap, payload.as_mut())
        .map_err(|_| WrapError::Decrypt)?;
    if n != 32 {
        return Err(WrapError::PayloadLength);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&payload[..32]);
    Ok(key)
}
