//! Per-relay device identity and settings (issue #1176, D68): which
//! keychain scheme each relay origin's device key uses, and the parked
//! per-relay settings of relays other than the configured one. Plain rows;
//! the rules live in `crate::relay::identities`.

use rusqlite::{OptionalExtension, params};

use super::Database;

/// `relay_identity_schemes.scheme` of an origin whose key is the instance's
/// pre-#1176 key, filed under the instance-wide keychain account.
pub const RELAY_IDENTITY_LEGACY: &str = "legacy";

/// `relay_identity_schemes.scheme` of an origin with its own per-origin
/// key, recorded when the key is first used so every key this instance
/// made can be found again (Remove with no relay URL saved).
pub const RELAY_IDENTITY_ORIGIN: &str = "origin";

impl Database {
    /// The keychain scheme recorded for `relay_origin`, if any. No row means
    /// the origin's own per-origin keychain account.
    pub fn relay_identity_scheme(
        &self,
        relay_origin: &str,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT scheme FROM relay_identity_schemes WHERE relay_origin = ?1",
                params![relay_origin],
                |r| r.get(0),
            )
            .optional()
    }

    /// Every origin still using the instance-wide (legacy) key.
    pub fn relay_identity_legacy_origins(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT relay_origin FROM relay_identity_schemes WHERE scheme = ?1
             ORDER BY relay_origin",
        )?;
        stmt.query_map(params![RELAY_IDENTITY_LEGACY], |r| r.get(0))?
            .collect()
    }

    /// Every scheme row: `(relay_origin, scheme)`, as stored.
    pub fn relay_identity_schemes(&self) -> Result<Vec<(String, String)>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT relay_origin, scheme FROM relay_identity_schemes ORDER BY relay_origin",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Record that `relay_origin` uses its own per-origin key, unless a row
    /// already says which key it uses. Never writes `legacy`.
    pub fn relay_identity_record_own(&self, relay_origin: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR IGNORE INTO relay_identity_schemes (relay_origin, scheme)
             VALUES (?1, ?2)",
            params![relay_origin, RELAY_IDENTITY_ORIGIN],
        )?;
        Ok(())
    }

    /// Re-key a row stored under a non-canonical spelling (`from`) to the
    /// canonical origin (`to`), in one transaction. A row already under
    /// `to` wins; the other is dropped.
    pub fn relay_identity_rekey(&self, from: &str, to: &str) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE OR IGNORE relay_identity_schemes SET relay_origin = ?2 WHERE relay_origin = ?1",
            params![from, to],
        )?;
        tx.execute(
            "DELETE FROM relay_identity_schemes WHERE relay_origin = ?1",
            params![from],
        )?;
        tx.commit()
    }

    /// Drop every scheme row (a phone's install is being retired).
    pub fn relay_identity_forget_all(&self) -> Result<(), rusqlite::Error> {
        self.conn
            .execute("DELETE FROM relay_identity_schemes", [])?;
        Ok(())
    }

    /// Test support for other crates: record `relay_origin` as using the
    /// instance's pre-#1176 key, as the migration does for an install
    /// enrolled before it. Production code never writes `legacy`.
    #[cfg(any(test, feature = "relay-test-support"))]
    pub fn relay_identity_seed_legacy_for_test(
        &self,
        relay_origin: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR REPLACE INTO relay_identity_schemes (relay_origin, scheme) VALUES (?1, ?2)",
            params![relay_origin, RELAY_IDENTITY_LEGACY],
        )?;
        Ok(())
    }

    /// Drop `relay_origin`'s scheme row: its next key is a new one under
    /// its own per-origin keychain account.
    pub fn relay_identity_forget(&self, relay_origin: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_identity_schemes WHERE relay_origin = ?1",
            params![relay_origin],
        )?;
        Ok(())
    }

    /// Save the relay URL `url_key` = `new_url` (empty: unset) and swap the
    /// per-relay settings `keys` in one transaction. The configured relay's
    /// values live in `app_settings`: the old relay's (`old_origin`) are
    /// parked in `relay_origin_settings`, and the new relay's
    /// (`new_origin`) are restored from there. A key the new relay has no
    /// parked value for is cleared (its default) when another relay was
    /// configured, and kept when none was, so a value chosen before any
    /// relay URL was saved applies to the first one.
    pub fn relay_switch_origin(
        &self,
        url_key: &str,
        new_url: &str,
        old_origin: Option<&str>,
        new_origin: Option<&str>,
        keys: &[&str],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for key in keys {
            let active: Option<String> = tx
                .query_row(
                    "SELECT value FROM app_settings WHERE key = ?1",
                    params![key],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old_origin {
                match &active {
                    Some(v) => tx.execute(
                        "INSERT INTO relay_origin_settings (relay_origin, key, value)
                         VALUES (?1, ?2, ?3)
                         ON CONFLICT (relay_origin, key) DO UPDATE
                           SET value = excluded.value, updated_at = datetime('now')",
                        params![old, key, v],
                    )?,
                    None => tx.execute(
                        "DELETE FROM relay_origin_settings WHERE relay_origin = ?1 AND key = ?2",
                        params![old, key],
                    )?,
                };
            }
            let parked: Option<String> = match new_origin {
                Some(new) => tx
                    .query_row(
                        "SELECT value FROM relay_origin_settings
                         WHERE relay_origin = ?1 AND key = ?2",
                        params![new, key],
                        |r| r.get(0),
                    )
                    .optional()?,
                None => None,
            };
            match parked {
                Some(v) => {
                    tx.execute(
                        "INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)",
                        params![key, v],
                    )?;
                }
                None if old_origin.is_some() => {
                    tx.execute("DELETE FROM app_settings WHERE key = ?1", params![key])?;
                }
                None => {}
            }
            if let Some(new) = new_origin {
                // Its values are active now; a parked copy would go stale.
                tx.execute(
                    "DELETE FROM relay_origin_settings WHERE relay_origin = ?1 AND key = ?2",
                    params![new, key],
                )?;
            }
        }
        if new_url.is_empty() {
            tx.execute("DELETE FROM app_settings WHERE key = ?1", params![url_key])?;
        } else {
            tx.execute(
                "INSERT OR REPLACE INTO app_settings (key, value) VALUES (?1, ?2)",
                params![url_key, new_url],
            )?;
        }
        tx.commit()
    }

    /// The per-relay settings parked for `relay_origin` (not the configured
    /// relay), sorted by key.
    pub fn relay_origin_settings(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<(String, String)>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT key, value FROM relay_origin_settings WHERE relay_origin = ?1 ORDER BY key",
        )?;
        stmt.query_map(params![relay_origin], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Drop every parked setting of `relay_origin`.
    pub fn relay_origin_settings_forget(&self, relay_origin: &str) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_origin_settings WHERE relay_origin = ?1",
            params![relay_origin],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::migrations::MIGRATIONS;

    const A: &str = "https://a.example.com";
    const B: &str = "https://b.example.com";
    const URL: &str = "relay_url";
    const K1: &str = "relay_direct_connections";
    const K2: &str = "relay_ask_before_join";

    fn before(id: &str) -> Database {
        let mut conn = Connection::open_in_memory().unwrap();
        Database::configure_connection(&mut conn, true).unwrap();
        let db = Database { conn };
        let pos = MIGRATIONS
            .iter()
            .position(|m| m.id == id)
            .unwrap_or_else(|| panic!("{id} registered"));
        db.migrate_with(&MIGRATIONS[..pos]).unwrap();
        db
    }

    fn own_pin(db: &Database, origin: &str, account: &str, own: bool) {
        db.conn()
            .execute(
                "INSERT INTO relay_pins (relay_origin, account_id, root_device_id, head_seq,
                   head_hash, is_own) VALUES (?1, ?2, 'root', 0, 'h', ?3)",
                params![origin, account, own as i64],
            )
            .unwrap();
    }

    /// The migration marks every origin with an own pin as legacy; a relay
    /// only pinned as a teammate's is not. The configured relay is not
    /// either when the install is enrolled elsewhere: it never saw the key.
    #[test]
    fn the_migration_keeps_the_old_key_for_enrolled_relays_only() {
        let db = before("20261210172517_relay_identity_per_origin");
        own_pin(&db, A, "acct-a", true);
        own_pin(&db, "https://teammate.example.com", "acct-t", false);
        db.set_app_setting(URL, B).unwrap();
        db.set_app_setting(K1, "false").unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(
            db.relay_identity_legacy_origins().unwrap(),
            vec![A.to_string()]
        );
        assert_eq!(db.relay_identity_scheme(B).unwrap(), None);
        // The configured relay's settings stay where they were.
        assert_eq!(db.get_app_setting(K1).unwrap().as_deref(), Some("false"));
    }

    /// An install enrolled nowhere keeps the old key for the configured
    /// relay, which may have seen it in a sign-in that had not finished.
    #[test]
    fn the_migration_keeps_the_old_key_for_the_configured_relay_of_an_unenrolled_install() {
        let db = before("20261210172517_relay_identity_per_origin");
        db.set_app_setting(URL, A).unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(
            db.relay_identity_legacy_origins().unwrap(),
            vec![A.to_string()]
        );
    }

    /// Enrolled on two relays: the settings, which used to apply to both,
    /// stay active for the configured one and are parked for the other.
    #[test]
    fn the_migration_parks_the_settings_for_each_other_enrolled_relay() {
        let db = before("20261210172517_relay_identity_per_origin");
        own_pin(&db, A, "acct-a", true);
        own_pin(&db, B, "acct-b", true);
        // Stored with a trailing slash: still the configured relay.
        db.set_app_setting(URL, &format!("{B}/")).unwrap();
        db.set_app_setting(K1, "false").unwrap();
        db.set_app_setting(K2, "true").unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(
            db.relay_origin_settings(A).unwrap(),
            vec![
                (K2.to_string(), "true".to_string()),
                (K1.to_string(), "false".to_string()),
            ]
        );
        assert!(db.relay_origin_settings(B).unwrap().is_empty());
        assert_eq!(db.get_app_setting(K1).unwrap().as_deref(), Some("false"));
        // Switching to A keeps its values.
        db.relay_switch_origin(URL, A, Some(B), Some(A), &[K1, K2])
            .unwrap();
        assert_eq!(db.get_app_setting(K1).unwrap().as_deref(), Some("false"));
        assert_eq!(db.get_app_setting(K2).unwrap().as_deref(), Some("true"));
    }

    /// The configured relay's row uses the same spelling as the parking
    /// comparison: surrounding spaces and a trailing slash are dropped.
    #[test]
    fn the_migration_stores_the_configured_relay_trimmed() {
        let db = before("20261210172517_relay_identity_per_origin");
        db.set_app_setting(URL, &format!(" {A}/ ")).unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert_eq!(
            db.relay_identity_legacy_origins().unwrap(),
            vec![A.to_string()]
        );
    }

    #[test]
    fn the_migration_marks_nothing_on_a_fresh_install() {
        let db = before("20261210172517_relay_identity_per_origin");
        db.set_app_setting(URL, " / ").unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert!(db.relay_identity_legacy_origins().unwrap().is_empty());
    }

    #[test]
    fn switching_relays_parks_and_restores_their_settings() {
        let db = Database::open_in_memory().unwrap();
        // A value chosen before any relay was saved applies to the first.
        db.set_app_setting(K1, "false").unwrap();
        db.relay_switch_origin(URL, A, None, Some(A), &[K1, K2])
            .unwrap();
        assert_eq!(db.get_app_setting(K1).unwrap().as_deref(), Some("false"));
        db.set_app_setting(K2, "true").unwrap();

        // B starts with the defaults; A's values are parked.
        db.relay_switch_origin(URL, B, Some(A), Some(B), &[K1, K2])
            .unwrap();
        assert_eq!(db.get_app_setting(URL).unwrap().as_deref(), Some(B));
        assert_eq!(db.get_app_setting(K1).unwrap(), None);
        assert_eq!(db.get_app_setting(K2).unwrap(), None);
        assert_eq!(
            db.relay_origin_settings(A).unwrap(),
            vec![
                (K2.to_string(), "true".to_string()),
                (K1.to_string(), "false".to_string()),
            ]
        );
        db.set_app_setting(K1, "true").unwrap();

        // Back to A restores A's values and parks B's.
        db.relay_switch_origin(URL, A, Some(B), Some(A), &[K1, K2])
            .unwrap();
        assert_eq!(db.get_app_setting(K1).unwrap().as_deref(), Some("false"));
        assert_eq!(db.get_app_setting(K2).unwrap().as_deref(), Some("true"));
        assert!(db.relay_origin_settings(A).unwrap().is_empty());
        assert_eq!(
            db.relay_origin_settings(B).unwrap(),
            vec![(K1.to_string(), "true".to_string())]
        );

        // Clearing the URL parks A's values and clears the active ones.
        db.relay_switch_origin(URL, "", Some(A), None, &[K1, K2])
            .unwrap();
        assert_eq!(db.get_app_setting(URL).unwrap(), None);
        assert_eq!(db.get_app_setting(K1).unwrap(), None);
        assert_eq!(db.relay_origin_settings(A).unwrap().len(), 2);
    }

    #[test]
    fn forgetting_an_identity_scheme_drops_only_that_origin() {
        let db = Database::open_in_memory().unwrap();
        for o in [A, B] {
            db.conn()
                .execute(
                    "INSERT INTO relay_identity_schemes (relay_origin, scheme) VALUES (?1, 'legacy')",
                    params![o],
                )
                .unwrap();
        }
        db.relay_identity_forget(A).unwrap();
        assert_eq!(db.relay_identity_scheme(A).unwrap(), None);
        assert_eq!(
            db.relay_identity_scheme(B).unwrap().as_deref(),
            Some(RELAY_IDENTITY_LEGACY)
        );
    }
}
