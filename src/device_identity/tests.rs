use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;

use super::*;

const ACCOUNT: &str = "test-account";

// RFC 8032 §7.1 test 1 and RFC 7748 §6.1 (Alice).
const KAT_ED25519_SEED: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const KAT_ED25519_PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const KAT_X25519_SECRET: &str = "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a";
const KAT_X25519_PUBLIC: &str = "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";
const KAT_BINDING_SIGNATURE_HEX: &str = "173995e1865558f714e1a5a47b8278df6888057b255d074ce06c2618423b003c816f5e0b059b16021d0a90b8aa6c865adbbb7ad521782595f24eb7f0ac345708";
const KAT_FINGERPRINT: &str = "27405 63613 69943 49478 80698 52107";

fn arr32(hex_str: &str) -> [u8; 32] {
    hex::decode(hex_str).unwrap().try_into().unwrap()
}

fn kat_identity() -> DeviceIdentity {
    DeviceIdentity::from_secrets(&arr32(KAT_ED25519_SEED), &arr32(KAT_X25519_SECRET))
}

/// A store that counts writes and can be told to fail reads or to be slow.
#[derive(Default)]
struct ProbeStore {
    inner: MemoryStore,
    writes: AtomicUsize,
    read_error: Option<IdentityError>,
    read_delay: Option<Duration>,
    /// Simulates another process writing between our write and read-back.
    concurrent_writer: Option<Vec<u8>>,
}

impl SecretStore for ProbeStore {
    fn get(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, IdentityError> {
        if let Some(e) = &self.read_error {
            return Err(e.clone());
        }
        if let Some(d) = self.read_delay {
            std::thread::sleep(d);
        }
        self.inner.get(account)
    }

    fn set(&self, account: &str, secret: &[u8]) -> Result<(), IdentityError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.inner.set(account, secret)?;
        if let Some(theirs) = &self.concurrent_writer {
            self.inner.set(account, theirs)?;
        }
        Ok(())
    }
}

#[test]
fn round_trip_through_the_store_returns_the_same_identity() {
    let store = MemoryStore::new();
    let created = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    let loaded = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    assert_eq!(created.public_identity(), loaded.public_identity());
    let msg = b"hello";
    assert_eq!(created.sign(msg), loaded.sign(msg));
    loaded.with_x25519_secret(|a| created.with_x25519_secret(|b| assert_eq!(a, b)));
}

#[test]
fn stored_item_is_versioned_and_holds_both_secrets() {
    let store = MemoryStore::new();
    let id = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    let raw = store.get(ACCOUNT).unwrap().unwrap();
    assert_eq!(raw.len(), 65);
    assert_eq!(raw[0], 1);
    assert_eq!(&raw[1..33], id.signing.as_bytes());
    id.with_x25519_secret(|x| assert_eq!(&raw[33..65], x));
}

#[test]
fn binding_signature_verifies() {
    let store = MemoryStore::new();
    let id = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    id.public_identity().verify_binding().unwrap();
}

#[test]
fn tampered_or_substituted_binding_is_rejected() {
    let store = MemoryStore::new();
    let id = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    let other = DeviceIdentity::generate();

    // A relay swaps in its own X25519 key but keeps the victim's signature.
    let mut swapped = id.public_identity().clone();
    swapped.x25519_public = other.public_identity().x25519_public;
    assert_eq!(swapped.verify_binding(), Err(BindingError::BadSignature));

    // ...or presents a signature from a different Ed25519 key.
    let mut foreign_sig = id.public_identity().clone();
    foreign_sig.binding_signature = other.public_identity().binding_signature;
    assert_eq!(
        foreign_sig.verify_binding(),
        Err(BindingError::BadSignature)
    );

    // One flipped bit in the signature.
    let mut flipped = id.public_identity().clone();
    flipped.binding_signature[10] ^= 0x01;
    assert_eq!(flipped.verify_binding(), Err(BindingError::BadSignature));
}

#[test]
fn binding_signature_is_domain_separated() {
    // A signature over the bare key concatenation (no prefix) must not pass.
    let id = kat_identity();
    let p = id.public_identity();
    let mut bare = Vec::new();
    bare.extend_from_slice(&p.ed25519_public);
    bare.extend_from_slice(&p.x25519_public);
    let sig = id.sign(&bare);
    assert_eq!(
        verify_binding(&p.ed25519_public, &p.x25519_public, &sig),
        Err(BindingError::BadSignature)
    );
}

#[test]
fn known_answer_vector() {
    let id = kat_identity();
    let p = id.public_identity();
    assert_eq!(hex::encode(p.ed25519_public), KAT_ED25519_PUBLIC);
    assert_eq!(hex::encode(p.x25519_public), KAT_X25519_PUBLIC);

    let msg = binding_message(&p.ed25519_public, &p.x25519_public);
    let expected_msg = [
        b"claudette-relay\0x25519-binding\0v1\0".as_slice(),
        &arr32(KAT_ED25519_PUBLIC),
        &arr32(KAT_X25519_PUBLIC),
    ]
    .concat();
    assert_eq!(msg.as_slice(), expected_msg.as_slice());

    assert_eq!(hex::encode(p.binding_signature), KAT_BINDING_SIGNATURE_HEX);
    assert_eq!(p.fingerprint, KAT_FINGERPRINT);
    assert_eq!(p.device_id(), "11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo");
}

#[test]
fn fingerprint_is_stable_and_formatted() {
    let id = kat_identity();
    let fp = &id.public_identity().fingerprint;
    assert_eq!(fp, &fingerprint(&id.public_identity().ed25519_public));
    let groups: Vec<&str> = fp.split(' ').collect();
    assert_eq!(groups.len(), 6);
    assert!(
        groups
            .iter()
            .all(|g| g.len() == 5 && g.bytes().all(|b| b.is_ascii_digit()))
    );
    // A different key gives a different fingerprint.
    let other = DeviceIdentity::generate();
    assert_ne!(&other.public_identity().fingerprint, fp);
}

#[test]
fn debug_never_prints_private_material() {
    let id = kat_identity();
    let seed = arr32(KAT_ED25519_SEED);
    let x = arr32(KAT_X25519_SECRET);
    let shown = format!("{id:?} {id:#?}");
    for secret in [seed, x] {
        assert!(!shown.contains(&hex::encode(secret)), "{shown}");
        assert!(!shown.contains(&hex::encode_upper(secret)), "{shown}");
        // `[u8; 32]` Debug form, e.g. "157, 97, 177".
        let dec = format!("{}, {}, {}", secret[0], secret[1], secret[2]);
        assert!(!shown.contains(&dec), "{shown}");
        assert!(!shown.contains(&b64url(&secret)), "{shown}");
    }
    assert!(shown.contains(&id.public_identity().fingerprint));
}

#[test]
fn locked_keychain_is_an_error_and_never_rotates_the_identity() {
    let store = ProbeStore {
        read_error: Some(IdentityError::KeychainLocked("locked".into())),
        ..Default::default()
    };
    let err = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap_err();
    assert!(matches!(err, IdentityError::KeychainLocked(_)), "{err:?}");
    assert_eq!(store.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn corrupt_item_is_an_error_and_is_left_untouched() {
    for bad in [vec![1u8; 10], {
        let mut v = vec![0u8; 65];
        v[0] = 2; // unknown storage version
        v
    }] {
        let store = ProbeStore::default();
        store.inner.set(ACCOUNT, &bad).unwrap();
        let err = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap_err();
        assert!(matches!(err, IdentityError::Corrupt(_)), "{err:?}");
        assert_eq!(store.writes.load(Ordering::SeqCst), 0);
        assert_eq!(store.inner.get(ACCOUNT).unwrap().unwrap().as_slice(), bad);
    }
}

#[test]
fn concurrent_first_use_creates_exactly_one_identity() {
    const N: usize = 8;
    let store = Arc::new(ProbeStore {
        read_delay: Some(Duration::from_millis(20)),
        ..Default::default()
    });
    let barrier = Arc::new(Barrier::new(N));
    let handles: Vec<_> = (0..N)
        .map(|_| {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                DeviceIdentity::load_or_create_in(store.as_ref(), ACCOUNT)
                    .unwrap()
                    .public_identity()
                    .clone()
            })
        })
        .collect();
    let ids: Vec<PublicIdentity> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(store.writes.load(Ordering::SeqCst), 1);
    assert!(ids.iter().all(|p| p == &ids[0]));
}

#[test]
fn returns_the_identity_the_store_kept_after_writing() {
    // Another process stores its identity right after ours: both must end
    // up using the stored one, not the one each generated.
    let theirs = kat_identity();
    let store = ProbeStore {
        concurrent_writer: Some(theirs.encode().to_vec()),
        ..Default::default()
    };
    let ours = DeviceIdentity::load_or_create_in(&store, ACCOUNT).unwrap();
    assert_eq!(ours.public_identity(), theirs.public_identity());
}

#[test]
fn sign_produces_a_strictly_valid_signature() {
    let id = kat_identity();
    let msg = b"connect request";
    let sig = ed25519_dalek::Signature::from_bytes(&id.sign(msg));
    let key = VerifyingKey::from_bytes(&id.public_identity().ed25519_public).unwrap();
    key.verify_strict(msg, &sig).unwrap();
    assert!(key.verify_strict(b"other", &sig).is_err());
}

#[test]
fn x25519_secret_agrees_with_a_peer() {
    let a = kat_identity();
    let b = DeviceIdentity::generate();
    let ab = a.with_x25519_secret(|s| {
        StaticSecret::from(*s)
            .diffie_hellman(&X25519Public::from(b.public_identity().x25519_public))
            .to_bytes()
    });
    let ba = b.with_x25519_secret(|s| {
        StaticSecret::from(*s)
            .diffie_hellman(&X25519Public::from(a.public_identity().x25519_public))
            .to_bytes()
    });
    assert_eq!(ab, ba);
}

fn seq32(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start + i as u8)
}

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(s)
        .unwrap()
}

/// The vectors in `relay/PROTOCOL.md` (test vectors section), produced
/// independently by the protocol author.
#[test]
fn protocol_document_vectors() {
    let a = DeviceIdentity::from_secrets(&seq32(0x00), &seq32(0x20));
    let p = a.public_identity();
    assert_eq!(
        hex::encode(p.ed25519_public),
        "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8"
    );
    assert_eq!(p.device_id(), "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg");
    assert_eq!(
        hex::encode(p.x25519_public),
        "358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254"
    );
    assert_eq!(
        p.binding_signature.as_slice(),
        b64(
            "THSQEDdmJERKvySlZOuUdqY_t7Mas2r2EnAiVX3L6GPdEdYammH2126AB5WhA3fTjCHRRJL_Wa9Qe63vKZcOAw"
        )
    );
    assert_eq!(p.fingerprint, "80550 84038 13966 57820 24000 48639");

    let b = DeviceIdentity::from_secrets(&seq32(0x40), &seq32(0x60));
    let q = b.public_identity();
    assert_eq!(q.fingerprint, "19509 52531 81339 81854 79436 48391");
    assert_eq!(
        q.binding_signature.as_slice(),
        b64(
            "IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ"
        )
    );
}

#[test]
fn weak_keys_are_rejected_even_with_a_valid_signature() {
    let id = kat_identity();
    let ed = id.public_identity().ed25519_public;

    // Small-order X25519 publics (RFC 7748: 0, 1, and an order-8 point),
    // each with a genuine signature from a strong Ed25519 key.
    let order8 = arr32("e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800");
    let mut one = [0u8; 32];
    one[0] = 1;
    for x in [[0u8; 32], one, order8] {
        let sig = id.sign(&binding_message(&ed, &x));
        assert_eq!(
            verify_binding(&ed, &x, &sig),
            Err(BindingError::WeakX25519Key),
            "{}",
            hex::encode(x)
        );
    }

    // A small-order Ed25519 key (the identity point) is refused.
    let mut identity_point = [0u8; 32];
    identity_point[0] = 1;
    let x = id.public_identity().x25519_public;
    assert_eq!(
        verify_binding(&identity_point, &x, &[0u8; 64]),
        Err(BindingError::InvalidSigningKey)
    );
}

#[test]
fn distinct_data_dirs_get_distinct_keychain_accounts() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let acct_a = keychain_account(a.path()).unwrap();
    let acct_b = keychain_account(b.path()).unwrap();
    assert_ne!(acct_a, acct_b);
    assert!(acct_a.starts_with("relay-device-identity:"), "{acct_a}");
    assert_eq!(acct_a.len(), "relay-device-identity:".len() + 16);

    // Stable for one instance, including another spelling of its path.
    assert_eq!(keychain_account(a.path()).unwrap(), acct_a);
    assert_eq!(keychain_account(&a.path().join(".")).unwrap(), acct_a);
}

#[test]
fn first_use_before_the_data_dir_exists_uses_the_later_account() {
    // `dir/` with a trailing slash, under a tempdir that on macOS sits
    // behind the /var -> /private/var symlink: hashing the raw path would
    // give a different account than every later call.
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("instance");
    let with_slash = PathBuf::from(format!("{}/", dir.display()));
    assert!(matches!(
        keychain_account(&with_slash),
        Err(IdentityError::DataDir(_))
    ));
    let first = instance_account(&with_slash).unwrap();
    assert_eq!(keychain_account(&dir).unwrap(), first);
    let canonical = std::fs::canonicalize(&dir).unwrap();
    assert_eq!(keychain_account(&canonical).unwrap(), first);
}

#[test]
fn prefix_matches_the_protocol_layouts() {
    assert_eq!(
        prefix(BINDING_LABEL),
        b"claudette-relay\0x25519-binding\0v1\0".to_vec()
    );
    assert_eq!(
        prefix(FINGERPRINT_LABEL),
        b"claudette-relay\0fingerprint\0v1\0".to_vec()
    );
}

#[test]
fn install_accounts_are_per_install_and_never_a_path_hash() {
    let a = uuid::Uuid::new_v4();
    let b = uuid::Uuid::new_v4();
    let name = install_account(&a);
    assert!(name.starts_with(&format!("{KEYCHAIN_ACCOUNT_PREFIX}:install-")));
    assert_eq!(name, install_account(&a), "stable for one install");
    assert_ne!(name, install_account(&b), "a reinstall gets its own key");
    let dir = tempfile::tempdir().unwrap();
    assert_ne!(name, keychain_account(dir.path()).unwrap());
}
