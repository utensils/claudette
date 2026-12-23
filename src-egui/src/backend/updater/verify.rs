//! Minisign verification of update artifacts, the way
//! `tauri-plugin-updater` does it: the configured public key and each
//! manifest `signature` are base64 of the minisign key / `.minisig` text.

use std::io::Read;
use std::path::Path;

use base64::Engine;
use minisign_verify::{PublicKey, Signature};

/// The updater public key every release has shipped (minisign key id
/// `256D0ABDCDDDEC9B`). Release CI signs every artifact with its secret.
pub const UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDI1NkQwQUJEQ0REREVDOUIKUldTYjdOM052UXB0SmZMdFNVRnhXQmJMTitTaGtUZjdjcWNQWmFsR0JJUmxVYTV6STVxN0F3TVUK";

fn b64_text(raw: &str, what: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|e| format!("{what} is not base64: {e}"))?;
    String::from_utf8(bytes).map_err(|_| format!("{what} is not text"))
}

pub fn decode_pubkey(b64: &str) -> Result<PublicKey, String> {
    let text = b64_text(b64, "updater public key")?;
    PublicKey::decode(&text).map_err(|e| format!("updater public key: {e}"))
}

pub fn decode_signature(b64: &str) -> Result<Signature, String> {
    let text = b64_text(b64, "update signature")?;
    Signature::decode(&text).map_err(|e| format!("update signature: {e}"))
}

/// Verify the file at `path` (at most `cap` bytes) against `sig_b64`.
/// Prehashed signatures stream; legacy ones are read whole, as Tauri's
/// `verify(.., allow_legacy = true)` does.
pub fn verify_file(pubkey_b64: &str, sig_b64: &str, path: &Path, cap: u64) -> Result<(), String> {
    let key = decode_pubkey(pubkey_b64)?;
    let sig = decode_signature(sig_b64)?;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let bad = |e: minisign_verify::Error| format!("signature verification failed: {e}");
    match key.verify_stream(&sig) {
        Ok(mut stream) => {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = file
                    .read(&mut buf)
                    .map_err(|e| format!("read {}: {e}", path.display()))?;
                if n == 0 {
                    break;
                }
                stream.update(&buf[..n]);
            }
            stream.finalize().map_err(bad)
        }
        Err(minisign_verify::Error::UnsupportedLegacyMode) => {
            let mut bytes = Vec::new();
            file.take(cap.saturating_add(1))
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            if bytes.len() as u64 > cap {
                return Err("update is larger than the size limit".into());
            }
            key.verify(&bytes, &sig, true).map_err(bad)
        }
        Err(e) => Err(bad(e)),
    }
}

/// Compare an expected sha256 (hex, any case, optional `sha256:` prefix).
pub fn check_digest(expected: &str, actual_hex: &str) -> Result<(), String> {
    let want = expected.trim();
    let want = want.strip_prefix("sha256:").unwrap_or(want);
    if want.eq_ignore_ascii_case(actual_hex) {
        Ok(())
    } else {
        Err(format!(
            "sha256 mismatch: manifest {want}, downloaded {actual_hex}"
        ))
    }
}
