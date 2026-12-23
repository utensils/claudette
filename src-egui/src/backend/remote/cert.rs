//! The share's self-signed TLS certificate, written by this shell so the
//! server crate's `rcgen` generator (and its `yasna` / `pem` / `time`
//! dependencies) stays out of the binary. Same files and shape as
//! `claudette_server::tls`: `cert.pem` + `key.pem` (PKCS#8) in the server's
//! config dir, an ECDSA P-256 / SHA-256 certificate for the hostname and
//! `localhost`, valid 1975-01-01 to 4096-01-01 (rcgen's defaults). Clients
//! pin its SHA-256 fingerprint (TOFU), so only its structure matters.

use std::path::Path;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;

/// `ecdsa-with-SHA256` (1.2.840.10045.4.3.2).
const ECDSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02];
/// `id-ecPublicKey` (1.2.840.10045.2.1).
const EC_PUBLIC_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
/// `prime256v1` (1.2.840.10045.3.1.7).
const P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];
/// `commonName` (2.5.4.3).
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
/// `subjectAltName` (2.5.29.17).
const SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1d, 0x11];

/// One DER TLV.
fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len
            .to_be_bytes()
            .into_iter()
            .skip_while(|&b| b == 0)
            .collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    out.extend_from_slice(content);
    out
}

fn seq(parts: &[&[u8]]) -> Vec<u8> {
    tlv(0x30, &parts.concat())
}

fn oid(bytes: &[u8]) -> Vec<u8> {
    tlv(0x06, bytes)
}

fn bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut content = vec![0];
    content.extend_from_slice(bytes);
    tlv(0x03, &content)
}

fn name(cn: &str) -> Vec<u8> {
    let atv = seq(&[&oid(COMMON_NAME), &tlv(0x0c, cn.as_bytes())]);
    seq(&[&tlv(0x31, &atv)])
}

/// The DER certificate for `key` and `dns_names`, signed by `key`.
pub fn self_signed_der(
    key: &EcdsaKeyPair,
    dns_names: &[&str],
    rng: &dyn SecureRandom,
) -> Result<Vec<u8>, String> {
    let alg = seq(&[&oid(ECDSA_SHA256)]);
    let mut serial = [0u8; 16];
    rng.fill(&mut serial).map_err(|_| "random serial failed")?;
    // Positive and minimal: clear the top bit, keep the first byte non-zero.
    serial[0] = (serial[0] & 0x7f) | 0x01;
    let issuer = name(dns_names.first().copied().unwrap_or("Claudette"));
    let validity = seq(&[&tlv(0x17, b"750101000000Z"), &tlv(0x18, b"40960101000000Z")]);
    let spki = seq(&[
        &seq(&[&oid(EC_PUBLIC_KEY), &oid(P256)]),
        &bit_string(key.public_key().as_ref()),
    ]);
    let general_names: Vec<u8> = dns_names
        .iter()
        .flat_map(|n| tlv(0x82, n.as_bytes()))
        .collect();
    let san = seq(&[
        &oid(SUBJECT_ALT_NAME),
        &tlv(0x04, &tlv(0x30, &general_names)),
    ]);
    let extensions = tlv(0xa3, &seq(&[&san]));
    let tbs = seq(&[
        &tlv(0xa0, &tlv(0x02, &[2])),
        &tlv(0x02, &serial),
        &alg,
        &issuer,
        &validity,
        &issuer,
        &spki,
        &extensions,
    ]);
    let sig = key
        .sign(rng, &tbs)
        .map_err(|_| "signing the certificate failed")?;
    Ok(seq(&[&tbs, &alg, &bit_string(sig.as_ref())]))
}

/// PEM armour, 64 columns.
pub fn pem(label: &str, der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// Write `cert.pem` / `key.pem` into `dir` unless a valid, consistent pair
/// already exists (a certificate made by the Tauri app or `claudette-server`
/// is kept so paired devices' pins stay valid; any overly permissive `key.pem`
/// from older builds is tightened to `0600` on Unix).
pub fn ensure(dir: &Path) -> Result<(), String> {
    let (cert_path, key_path) = (dir.join("cert.pem"), dir.join("key.pem"));
    if existing_pair_valid(&cert_path, &key_path) {
        tighten_key_permissions(&key_path)?;
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
        .map_err(|_| "key generation failed")?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref())
        .map_err(|_| "key generation failed")?;
    let hostname = gethostname::gethostname().to_string_lossy().to_string();
    let der = self_signed_der(&key, &[hostname.as_str(), "localhost"], &rng)?;
    claudette_server::fs_atomic::write_private(
        &key_path,
        pem("PRIVATE KEY", pkcs8.as_ref()).as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    claudette_server::fs_atomic::write_atomic(&cert_path, pem("CERTIFICATE", &der).as_bytes())
        .map_err(|e| e.to_string())
}

fn existing_pair_valid(cert_path: &Path, key_path: &Path) -> bool {
    let Ok(cert) = std::fs::read_to_string(cert_path) else {
        return false;
    };
    let Ok(key) = std::fs::read_to_string(key_path) else {
        return false;
    };
    cert.contains("-----BEGIN CERTIFICATE-----")
        && cert.contains("-----END CERTIFICATE-----")
        && key.contains("PRIVATE KEY-----")
        && key.contains("-----END ")
}

fn tighten_key_permissions(key_path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(key_path).map_err(|e| e.to_string())?;
        if (meta.permissions().mode() & 0o077) != 0 {
            std::fs::set_permissions(key_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
    }
    #[cfg(not(unix))]
    let _ = key_path;
    Ok(())
}
