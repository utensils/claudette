//! This install's relay device identity.
//!
//! A device identity is two keypairs:
//!
//! - an **Ed25519** signing key: the device's long-term identity, which
//!   signs relay requests and enrolment statements;
//! - an **X25519** key-agreement key: the static key for the encrypted
//!   (Noise) handshake between devices. Its public half is signed by the
//!   Ed25519 key (the *binding signature*), so a peer that pins the
//!   Ed25519 key can tell whether a relay substituted the X25519 key.
//!
//! Private keys live only in the OS keychain (see [`store`]), never in
//! SQLite or a file. The identity is created lazily, the first time
//! something calls [`DeviceIdentity::load_or_create`], which only the
//! relay-enable path should do. Nothing at app launch may call it: on
//! macOS a keychain read can show a permission prompt.
//!
//! # Wire formats (protocol v1)
//!
//! These layouts are part of the relay protocol (`relay/PROTOCOL.md`).
//! Changing any byte is a protocol version bump.
//!
//! **Binding signature.** Ed25519 (RFC 8032, pure, no prehash) over
//! [`binding_message`], 98 bytes:
//!
//! ```text
//! "claudette-relay" 00 "x25519-binding" 00 "v1" 00   34 bytes, ASCII (prefix("x25519-binding"))
//! ed25519_public                                     32 bytes
//! x25519_public                                      32 bytes
//! ```
//!
//! Verifiers use `verify_strict` (rejects non-canonical signatures and
//! small-order components), reject a weak Ed25519 key (`is_weak`), and
//! reject an all-zero or small-order X25519 public key. The signature is
//! 64 bytes.
//!
//! **Fingerprint.** For out-of-band comparison of the Ed25519 key:
//!
//! ```text
//! H = SHA-256("claudette-relay" 00 "fingerprint" 00 "v1" 00 || ed25519_public)
//! for i in 0..6: n_i = big-endian u40 of H[5i .. 5i+5], mod 100000
//! fingerprint = the six n_i, each zero-padded to 5 digits, joined by one space
//! ```
//!
//! That gives six groups of five decimal digits, for example
//! `"01234 56789 01234 56789 01234 56789"`, about 99.7 bits (10^30 values).
//!
//! **Text encoding.** Keys and signatures in JSON are base64url without
//! padding (RFC 4648 §5). The device id is the base64url encoding of the
//! Ed25519 public key (43 characters); see [`PublicIdentity::device_id`].
//!
//! **Known-answer vector** (pinned by `known_answer_vector` in the tests).
//! Ed25519 seed from RFC 8032 test 1, X25519 secret from RFC 7748 §6.1
//! (Alice):
//!
//! ```text
//! ed25519 seed    9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60
//! ed25519 public  d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a
//! x25519 secret   77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a
//! x25519 public   8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a
//! binding sig     173995e1865558f714e1a5a47b8278df6888057b255d074ce06c2618423b003c
//!                 816f5e0b059b16021d0a90b8aa6c865adbbb7ad521782595f24eb7f0ac345708
//! fingerprint     27405 63613 69943 49478 80698 52107
//! device id       11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo
//! ```
//!
//! The signature and fingerprint were cross-checked with Python's
//! `cryptography` and `hashlib`.
//!
//! # Keychain item (local only, not protocol)
//!
//! One generic-password item per Claudette instance and relay origin,
//! service [`KEYCHAIN_SERVICE`]. The account is derived from the
//! instance's [`keychain_account`] (scoped by the instance's data
//! directory, so a dev or `--clone` instance never shares the installed
//! app's device key) and the relay origin, so two relays never see the same
//! key: see `crate::relay::identities` (#1176). Relays enrolled before
//! #1176 keep the key filed under the instance account itself. Each item
//! holds 65 bytes: a storage version byte (`0x01`),
//! the 32-byte Ed25519 seed, then the 32-byte X25519 secret. One item
//! means the two keys are written together; there is no state with one
//! key stored and the other missing. The binding signature is not stored:
//! Ed25519 is deterministic, so it is recomputed on load.

pub mod store;

use std::fmt;
use std::path::Path;
use std::sync::Mutex;

use base64::Engine;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use rand::RngCore;
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey as X25519Public, StaticSecret};
use zeroize::Zeroizing;

pub use store::{KeychainStore, MemoryStore, SecretStore};

/// The domain-separation prefix for a signed or hashed layout of protocol
/// v1: `"claudette-relay" 00 <label> 00 "v1" 00`. Every layout the relay
/// protocol signs or hashes starts with one of these, each with its own
/// label (`"x25519-binding"`, `"fingerprint"`, ...), so a signature made
/// for one layout can never verify as another. Use this rather than
/// writing a prefix out by hand.
pub fn prefix(label: &str) -> Vec<u8> {
    debug_assert!(!label.as_bytes().contains(&0), "label must not contain NUL");
    let mut out = Vec::with_capacity(16 + label.len() + 4);
    out.extend_from_slice(b"claudette-relay\0");
    out.extend_from_slice(label.as_bytes());
    out.extend_from_slice(b"\0v1\0");
    out
}

/// [`prefix`] label of the binding-signature message.
pub const BINDING_LABEL: &str = "x25519-binding";

/// [`prefix`] label of the fingerprint hash input.
pub const FINGERPRINT_LABEL: &str = "fingerprint";

/// Keychain service name the identity is filed under. Other relay
/// secrets (e.g. session tokens) go under this service too, each with its
/// own account name, never the identity's account.
pub const KEYCHAIN_SERVICE: &str = "com.claudette.app";

/// Prefix of the keychain account name; see [`keychain_account`].
pub const KEYCHAIN_ACCOUNT_PREFIX: &str = "relay-device-identity";

/// Keychain account name for the instance whose data directory is
/// `data_dir`: `relay-device-identity:<16 hex>`, the hex being the first
/// 8 bytes of SHA-256 of the canonical path.
///
/// Each instance (installed app, dev build, `$CLAUDETTE_DATA_DIR`
/// instance) gets its own identity: two instances sharing one key would
/// look like one device to the relay. The name is stable across launches
/// because the data directory is.
///
/// Non-test callers must name the identity item with this function (or
/// go through [`DeviceIdentity::load_or_create`]), never with a literal.
///
/// The directory must exist: if it cannot be canonicalized this returns
/// [`IdentityError::DataDir`] rather than hashing the path as given,
/// since `dir/`, a relative path or a symlinked path would hash
/// differently from the canonical one and silently give a second
/// identity. [`instance_account`] creates the directory first.
pub fn keychain_account(data_dir: &Path) -> Result<String, IdentityError> {
    let canonical = std::fs::canonicalize(data_dir).map_err(|e| {
        IdentityError::DataDir(format!("cannot resolve {}: {e}", data_dir.display()))
    })?;
    let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
    Ok(format!(
        "{KEYCHAIN_ACCOUNT_PREFIX}:{}",
        hex::encode(&digest[..8])
    ))
}

/// Create `data_dir` if needed, then return its [`keychain_account`].
pub fn instance_account(data_dir: &Path) -> Result<String, IdentityError> {
    std::fs::create_dir_all(data_dir).map_err(|e| {
        IdentityError::DataDir(format!("cannot create {}: {e}", data_dir.display()))
    })?;
    keychain_account(data_dir)
}

/// Keychain account name for one install of a sandboxed app:
/// `relay-device-identity:install-<32 hex>`.
///
/// For the iOS app (#1122), whose data container path can change across
/// app updates, so [`keychain_account`]'s path hash would silently give
/// the phone a new identity. The caller generates `install_id` once and
/// keeps it in the app's data directory: updates keep it, and an
/// uninstall removes it while the keychain item survives, so a reinstall
/// gets a fresh key instead of one the account already lists (a device
/// key can never be added twice, `relay/PROTOCOL.md` §6.3 rule 7).
pub fn install_account(install_id: &uuid::Uuid) -> String {
    format!("{KEYCHAIN_ACCOUNT_PREFIX}:install-{}", install_id.simple())
}

/// Version byte at the start of the keychain item.
const STORAGE_VERSION: u8 = 1;
const STORAGE_LEN: usize = 1 + 32 + 32;

/// Serialises [`DeviceIdentity::load_or_create_in`] within this process, so
/// two callers racing on first use cannot each generate and store a
/// different identity.
static LOAD_OR_CREATE: Mutex<()> = Mutex::new(());

/// Why the device identity could not be loaded or created.
///
/// No variant carries key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityError {
    /// There is no usable OS keychain (e.g. Linux without a Secret
    /// Service, or an unsupported platform). The identity is never
    /// written anywhere else instead.
    KeychainUnavailable(String),
    /// The keychain exists but refused access (locked, or the user
    /// denied the prompt).
    KeychainLocked(String),
    /// Any other keychain failure.
    Keychain(String),
    /// The instance's data directory could not be created or resolved,
    /// so the keychain account name cannot be derived.
    DataDir(String),
    /// The stored item exists but is not a valid identity. It is left
    /// untouched; a new identity is not generated over it.
    Corrupt(String),
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeychainUnavailable(m) => write!(f, "no OS keychain is available: {m}"),
            Self::KeychainLocked(m) => write!(f, "the OS keychain refused access: {m}"),
            Self::Keychain(m) => write!(f, "OS keychain error: {m}"),
            Self::DataDir(m) => write!(f, "instance data directory: {m}"),
            Self::Corrupt(m) => write!(f, "stored device identity is invalid: {m}"),
        }
    }
}

impl std::error::Error for IdentityError {}

/// Why a binding signature did not verify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    /// The Ed25519 public key bytes are not a valid point.
    InvalidSigningKey,
    /// The X25519 public key is all zero or of small order.
    WeakX25519Key,
    /// The signature does not cover this (Ed25519, X25519) pair.
    BadSignature,
}

impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSigningKey => f.write_str("invalid or weak Ed25519 public key"),
            Self::WeakX25519Key => f.write_str("all-zero or small-order X25519 public key"),
            Self::BadSignature => f.write_str("X25519 binding signature does not verify"),
        }
    }
}

impl std::error::Error for BindingError {}

/// The public half of a device identity, safe to share and log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicIdentity {
    pub ed25519_public: [u8; 32],
    pub x25519_public: [u8; 32],
    /// Ed25519 signature over [`binding_message`].
    pub binding_signature: [u8; 64],
    /// See the module docs for the format.
    pub fingerprint: String,
}

impl PublicIdentity {
    /// Base64url (no padding) of the Ed25519 public key.
    pub fn device_id(&self) -> String {
        b64url(&self.ed25519_public)
    }

    /// Check that `binding_signature` binds `x25519_public` to
    /// `ed25519_public`. A peer's identity must pass this before its
    /// X25519 key is used.
    pub fn verify_binding(&self) -> Result<(), BindingError> {
        verify_binding(
            &self.ed25519_public,
            &self.x25519_public,
            &self.binding_signature,
        )
    }
}

/// The bytes the binding signature covers. See the module docs.
pub fn binding_message(ed25519_public: &[u8; 32], x25519_public: &[u8; 32]) -> [u8; 98] {
    let prefix = prefix(BINDING_LABEL);
    debug_assert_eq!(prefix.len(), 34);
    let mut msg = [0u8; 98];
    msg[..34].copy_from_slice(&prefix);
    msg[34..66].copy_from_slice(ed25519_public);
    msg[66..].copy_from_slice(x25519_public);
    msg
}

/// Verify a binding signature with `verify_strict`.
pub fn verify_binding(
    ed25519_public: &[u8; 32],
    x25519_public: &[u8; 32],
    signature: &[u8; 64],
) -> Result<(), BindingError> {
    let key =
        VerifyingKey::from_bytes(ed25519_public).map_err(|_| BindingError::InvalidSigningKey)?;
    if key.is_weak() {
        return Err(BindingError::InvalidSigningKey);
    }
    if is_low_order_x25519(x25519_public) {
        return Err(BindingError::WeakX25519Key);
    }
    let sig = ed25519_dalek::Signature::from_bytes(signature);
    key.verify_strict(&binding_message(ed25519_public, x25519_public), &sig)
        .map_err(|_| BindingError::BadSignature)
}

/// True if `x25519_public` is all zero or of small order: a Diffie-Hellman
/// with it gives the all-zero shared secret whatever our scalar
/// (RFC 7748 §6.1). Detected with x25519-dalek's `was_contributory`
/// using a fixed throwaway scalar.
pub(crate) fn is_low_order_x25519(x25519_public: &[u8; 32]) -> bool {
    let probe = StaticSecret::from([0x5a; 32]);
    !probe
        .diffie_hellman(&X25519Public::from(*x25519_public))
        .was_contributory()
}

/// The human fingerprint of an Ed25519 public key. See the module docs.
pub fn fingerprint(ed25519_public: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prefix(FINGERPRINT_LABEL));
    hasher.update(ed25519_public);
    let h = hasher.finalize();
    let (chunks, _) = h[..30].as_chunks::<5>();
    let groups: Vec<String> = chunks
        .iter()
        .map(|c| {
            let n = c.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
            format!("{:05}", n % 100_000)
        })
        .collect();
    groups.join(" ")
}

/// This install's device identity, private keys included.
///
/// `Debug` shows only the public identity. There is no `Display`, no
/// `Clone` and no accessor that returns the Ed25519 secret. Both secrets
/// are zeroed on drop (`ed25519-dalek` and `x25519-dalek` `zeroize`), and
/// the buffers this module owns are `Zeroizing`.
///
/// Zeroization is best effort: `SigningKey::from_bytes` and
/// `StaticSecret::from([u8; 32])` take their input by copy, and the
/// compiler may leave those copies (and moved values) on the stack
/// unzeroed. Rust offers no way to guarantee otherwise.
pub struct DeviceIdentity {
    signing: SigningKey,
    x25519: StaticSecret,
    public: PublicIdentity,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("public", &self.public)
            .finish_non_exhaustive()
    }
}

impl DeviceIdentity {
    /// Load the identity filed under this instance's base account from the
    /// OS keychain, creating and storing a new one if there is none. The
    /// relay client does not use this: it loads the key of one relay
    /// origin (`crate::relay::identities`).
    ///
    /// Blocks (keychain I/O, possibly an OS prompt): call it from
    /// `spawn_blocking` in async code. Only the relay-enable path
    /// should call it, never app startup.
    pub fn load_or_create() -> Result<Self, IdentityError> {
        let store = KeychainStore::native(KEYCHAIN_SERVICE)?;
        let account = instance_account(&crate::path::data_dir())?;
        Self::load_or_create_in(&store, &account)
    }

    /// Load the identity stored under `account`, or generate one and store
    /// it if the store reports no item.
    ///
    /// Only `Ok(None)` from the store leads to a new identity. A locked
    /// or failing keychain, or a stored item that does not parse, is
    /// returned as an error and the stored item is left alone, so a
    /// transient failure can never replace the device's identity.
    ///
    /// After writing a new identity it reads the item back and returns
    /// what is stored, so concurrent creators converge on one identity.
    pub fn load_or_create_in(
        store: &dyn SecretStore,
        account: &str,
    ) -> Result<Self, IdentityError> {
        let _guard = LOAD_OR_CREATE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(identity) = Self::load(store, account)? {
            return Ok(identity);
        }
        let fresh = Self::generate();
        store.set(account, fresh.encode().as_slice())?;
        Self::load(store, account)?.ok_or_else(|| {
            IdentityError::Keychain("the keychain did not keep the new device identity".into())
        })
    }

    /// Load the identity stored under `account` without creating one.
    pub fn load(store: &dyn SecretStore, account: &str) -> Result<Option<Self>, IdentityError> {
        match store.get(account)? {
            Some(bytes) => Self::decode(&bytes).map(Some),
            None => Ok(None),
        }
    }

    /// The public keys, binding signature and fingerprint.
    pub fn public_identity(&self) -> &PublicIdentity {
        &self.public
    }

    /// Sign `message` with the Ed25519 identity key (RFC 8032, pure).
    ///
    /// Callers sign protocol messages that carry their own domain
    /// separation; this does not add any.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing.sign(message).to_bytes()
    }

    /// Lend the X25519 static secret to `f`, e.g. to hand it to a Noise
    /// handshake builder. The bytes are only valid inside the closure;
    /// do not copy them out, log them or keep them.
    pub fn with_x25519_secret<R>(&self, f: impl FnOnce(&[u8; 32]) -> R) -> R {
        f(self.x25519.as_bytes())
    }

    fn generate() -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        let mut x_secret = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng.fill_bytes(seed.as_mut());
        rand::rngs::OsRng.fill_bytes(x_secret.as_mut());
        Self::from_secrets(&seed, &x_secret)
    }

    fn from_secrets(ed25519_seed: &[u8; 32], x25519_secret: &[u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(ed25519_seed);
        let x25519 = StaticSecret::from(*x25519_secret);
        let ed25519_public = signing.verifying_key().to_bytes();
        let x25519_public = X25519Public::from(&x25519).to_bytes();
        let binding_signature = signing
            .sign(&binding_message(&ed25519_public, &x25519_public))
            .to_bytes();
        let public = PublicIdentity {
            ed25519_public,
            x25519_public,
            binding_signature,
            fingerprint: fingerprint(&ed25519_public),
        };
        Self {
            signing,
            x25519,
            public,
        }
    }

    fn encode(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(STORAGE_LEN));
        out.push(STORAGE_VERSION);
        out.extend_from_slice(self.signing.as_bytes());
        out.extend_from_slice(self.x25519.as_bytes());
        out
    }

    fn decode(bytes: &[u8]) -> Result<Self, IdentityError> {
        if bytes.len() != STORAGE_LEN {
            return Err(IdentityError::Corrupt(format!(
                "expected {STORAGE_LEN} bytes, found {}",
                bytes.len()
            )));
        }
        if bytes[0] != STORAGE_VERSION {
            return Err(IdentityError::Corrupt(format!(
                "unsupported storage version {}",
                bytes[0]
            )));
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        let mut x_secret = Zeroizing::new([0u8; 32]);
        seed.copy_from_slice(&bytes[1..33]);
        x_secret.copy_from_slice(&bytes[33..65]);
        Ok(Self::from_secrets(&seed, &x_secret))
    }
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests;
