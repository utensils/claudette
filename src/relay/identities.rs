//! One device identity per relay origin (issue #1176, D68).
//!
//! Each relay this instance uses gets its own device key, so two relay
//! operators cannot link the user's devices by a shared public key. The
//! key for an origin lives in the OS keychain under an account derived
//! from the instance's base account ([`RelayDeps::identity_account`],
//! which also names the relay tokens) and the origin:
//! `<base>:origin-<16 hex>`, the hex being the first 8 bytes of SHA-256 of
//! the canonical origin.
//!
//! **Upgrade.** Before #1176 an instance had one key, filed under the base
//! account itself. The migration that added `relay_identity_schemes`
//! recorded every relay that may know that key (each one this instance is
//! enrolled with, and the configured one) as `legacy`. Those relays keep
//! the old key under the old account, so nothing re-enrols and existing
//! tokens and pairings keep working; the keychain item is never copied or
//! renamed. Every other relay, and a legacy one after the user removes the
//! relay from this device, gets its own new key. Nothing marks a relay
//! `legacy` later, and a missing item is never looked up under another
//! account: a retired key is never brought back (§6.3 rule 7).
//!
//! Resolving an account reads the database only. Loading the key still
//! happens only when a relay client starts, never at app launch.
//!
//! [`RelayDeps::identity_account`]: super::RelayDeps::identity_account

use std::collections::BTreeSet;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::encoding::RelayOrigin;
use super::error::RelayError;
use crate::db::{Database, RELAY_IDENTITY_LEGACY};

fn db_err(e: rusqlite::Error) -> RelayError {
    RelayError::Db(e.to_string())
}

/// The keychain account of `origin`'s own device key on the instance whose
/// base account is `instance_account`.
pub fn origin_account(instance_account: &str, origin: &RelayOrigin) -> String {
    let digest = Sha256::digest(origin.as_str().as_bytes());
    format!("{instance_account}:origin-{}", hex::encode(&digest[..8]))
}

/// Re-key scheme rows stored under a non-canonical spelling of their
/// origin (the migration copies `relay_url` as stored) to the canonical
/// one, so lookups and retirement match. Rows that are not an origin at
/// all are left alone. Database only; a no-op once done.
pub fn canonicalize_schemes(db: &Database) -> Result<(), RelayError> {
    for (stored, _) in db.relay_identity_schemes().map_err(db_err)? {
        if let Ok(origin) = RelayOrigin::parse(&stored)
            && origin.as_str() != stored
        {
            db.relay_identity_rekey(&stored, origin.as_str())
                .map_err(db_err)?;
        }
    }
    Ok(())
}

/// Every relay this instance has a recorded device key for: each one a
/// relay client started with since #1176, and each one the migration
/// recorded as knowing the pre-#1176 key. Canonical, sorted.
pub fn known_origins(db: &Database) -> Result<Vec<RelayOrigin>, RelayError> {
    canonicalize_schemes(db)?;
    Ok(db
        .relay_identity_schemes()
        .map_err(db_err)?
        .iter()
        .filter_map(|(o, _)| RelayOrigin::parse(o).ok())
        .collect())
}

/// The keychain account holding the device key this instance uses with
/// `origin`: the base account for a relay that already knew the instance's
/// pre-#1176 key, its own [`origin_account`] otherwise. Database only.
pub fn identity_account(
    db: &Database,
    instance_account: &str,
    origin: &RelayOrigin,
) -> Result<String, RelayError> {
    canonicalize_schemes(db)?;
    let legacy = db
        .relay_identity_scheme(origin.as_str())
        .map_err(db_err)?
        .is_some_and(|s| s == RELAY_IDENTITY_LEGACY);
    Ok(if legacy {
        instance_account.to_string()
    } else {
        origin_account(instance_account, origin)
    })
}

/// [`identity_account`] for the database at `db_path`, recording an
/// origin with no scheme row as using its own key, so every key this
/// instance makes can be found and retired later ([`known_origins`]). Call
/// it right before the key is loaded or created.
pub fn identity_account_at(
    db_path: &Path,
    instance_account: &str,
    origin: &RelayOrigin,
) -> Result<String, RelayError> {
    let db = Database::open(db_path).map_err(db_err)?;
    let account = identity_account(&db, instance_account, origin)?;
    db.relay_identity_record_own(origin.as_str())
        .map_err(db_err)?;
    Ok(account)
}

/// The device-key items to delete when this instance stops using its keys
/// for `origins` (Sign out, Remove relay from this device). Each origin's
/// own key goes. The pre-#1176 key goes only when no relay outside
/// `origins` still uses it: deleting it would otherwise sign this device
/// out of those relays too. Database only; nothing is deleted here.
pub fn identity_items_to_retire(
    db: &Database,
    instance_account: &str,
    origins: &[RelayOrigin],
) -> Result<Vec<String>, RelayError> {
    canonicalize_schemes(db)?;
    let mut items = BTreeSet::new();
    let mut uses_legacy = false;
    for origin in origins {
        let account = identity_account(db, instance_account, origin)?;
        if account == instance_account {
            uses_legacy = true;
        } else {
            items.insert(account);
        }
    }
    if uses_legacy {
        let leaving: BTreeSet<&str> = origins.iter().map(RelayOrigin::as_str).collect();
        let others_keep_it = db
            .relay_identity_legacy_origins()
            .map_err(db_err)?
            .iter()
            .any(|o| !leaving.contains(o.as_str()));
        if !others_keep_it {
            items.insert(instance_account.to_string());
        }
    }
    Ok(items.into_iter().collect())
}

/// After [`identity_items_to_retire`]'s items were deleted: `origins` no
/// longer use the pre-#1176 key, so their next key is their own.
pub fn forget_identities(db: &Database, origins: &[RelayOrigin]) -> Result<(), RelayError> {
    for origin in origins {
        db.relay_identity_forget(origin.as_str()).map_err(db_err)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "relay-device-identity:0011223344556677";

    fn origin(s: &str) -> RelayOrigin {
        RelayOrigin::parse(s).unwrap()
    }

    fn mark_legacy(db: &Database, o: &str) {
        db.conn()
            .execute(
                "INSERT INTO relay_identity_schemes (relay_origin, scheme) VALUES (?1, 'legacy')",
                [o],
            )
            .unwrap();
    }

    #[test]
    fn each_origin_gets_its_own_account_and_the_base_only_for_legacy_relays() {
        let db = Database::open_in_memory().unwrap();
        let a = origin("https://a.example.com");
        let b = origin("https://b.example.com");
        let acct_a = identity_account(&db, BASE, &a).unwrap();
        let acct_b = identity_account(&db, BASE, &b).unwrap();
        assert_ne!(acct_a, acct_b);
        assert!(acct_a.starts_with(&format!("{BASE}:origin-")), "{acct_a}");
        assert_eq!(acct_a, origin_account(BASE, &a));
        // Any spelling of the origin names the same account.
        assert_eq!(
            identity_account(&db, BASE, &origin("HTTPS://A.example.com:443/")).unwrap(),
            acct_a
        );
        mark_legacy(&db, a.as_str());
        assert_eq!(identity_account(&db, BASE, &a).unwrap(), BASE);
        assert_eq!(identity_account(&db, BASE, &b).unwrap(), acct_b);
    }

    #[test]
    fn retiring_keeps_the_old_key_while_another_relay_still_uses_it() {
        let db = Database::open_in_memory().unwrap();
        let a = origin("https://a.example.com");
        let b = origin("https://b.example.com");
        let c = origin("https://c.example.com");
        mark_legacy(&db, a.as_str());
        mark_legacy(&db, b.as_str());
        // A leaves: B still uses the old key, so it stays.
        assert!(
            identity_items_to_retire(&db, BASE, std::slice::from_ref(&a))
                .unwrap()
                .is_empty()
        );
        forget_identities(&db, std::slice::from_ref(&a)).unwrap();
        assert_eq!(
            identity_account(&db, BASE, &a).unwrap(),
            origin_account(BASE, &a),
            "A's next key is its own"
        );
        // B and C leave: the old key and C's own go.
        assert_eq!(
            identity_items_to_retire(&db, BASE, &[b.clone(), c.clone()]).unwrap(),
            {
                let mut v = vec![BASE.to_string(), origin_account(BASE, &c)];
                v.sort();
                v
            }
        );
    }

    /// The migration copies `relay_url` as stored: a row under a raw
    /// spelling still names the relay's key, and retiring it matches.
    #[test]
    fn a_legacy_row_under_a_raw_url_is_found_and_retired() {
        let db = Database::open_in_memory().unwrap();
        mark_legacy(&db, "http://127.0.0.1:4000/");
        let o = origin("http://127.0.0.1:4000");
        assert_ne!(o.as_str(), "http://127.0.0.1:4000/");
        assert_eq!(identity_account(&db, BASE, &o).unwrap(), BASE);
        assert_eq!(
            db.relay_identity_legacy_origins().unwrap(),
            vec![o.as_str().to_string()],
            "re-keyed once to the canonical origin"
        );
        assert_eq!(
            identity_items_to_retire(&db, BASE, std::slice::from_ref(&o)).unwrap(),
            vec![BASE.to_string()]
        );
        forget_identities(&db, std::slice::from_ref(&o)).unwrap();
        assert!(db.relay_identity_schemes().unwrap().is_empty());
    }

    /// A raw row next to a canonical one for the same relay: one row stays.
    #[test]
    fn canonicalizing_keeps_one_row_per_relay() {
        let db = Database::open_in_memory().unwrap();
        mark_legacy(&db, "http://127.0.0.1:4000/");
        db.relay_identity_record_own("http://127.0.0.1:4000")
            .unwrap();
        canonicalize_schemes(&db).unwrap();
        assert_eq!(
            db.relay_identity_schemes().unwrap(),
            vec![("http://127.0.0.1:4000".to_string(), "origin".to_string())]
        );
    }

    #[test]
    fn using_a_key_records_it_so_it_can_be_found_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.db");
        let a = origin("https://a.example.com");
        let acct = identity_account_at(&path, BASE, &a).unwrap();
        assert_eq!(acct, origin_account(BASE, &a));
        let db = Database::open(&path).unwrap();
        assert_eq!(known_origins(&db).unwrap(), vec![a.clone()]);
        // Recording never turns a relay legacy.
        assert_eq!(identity_account(&db, BASE, &a).unwrap(), acct);
    }
}
