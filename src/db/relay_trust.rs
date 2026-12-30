//! What a device knows about other accounts and teams on a relay besides
//! their pins (`relay/PROTOCOL.md` §12.3, #1125, D71): the fingerprint an
//! invite link named for an account, a refusal after one of its invites
//! failed, how its pin was confirmed, and teams in quarantine. Plain rows;
//! the rules live in `crate::relay`.

use rusqlite::{OptionalExtension, params};

use super::Database;

/// One account's row in `relay_contact_trust`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayTrustRow {
    pub expected_fingerprint: Option<String>,
    /// A redeem whose checks passed confirmed `expected_fingerprint`
    /// (#1256). Until then the binding is tentative: a later link may
    /// replace it.
    pub expected_confirmed: bool,
    pub refused_reason: Option<String>,
    pub verified_by: Option<String>,
}

/// What [`Database::relay_trust_set_expected`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindOutcome {
    /// The fingerprint is bound now (it was unbound, the same, or replaced
    /// a tentative binding).
    Bound,
    /// Another fingerprint is bound and confirmed: nothing changed.
    Conflict { bound: String },
}

impl Database {
    pub fn relay_trust_load(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<Option<RelayTrustRow>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT expected_fingerprint, refused_reason, verified_by, expected_confirmed
                 FROM relay_contact_trust WHERE relay_origin = ?1 AND account_id = ?2",
                params![relay_origin, account_id],
                |r| {
                    Ok(RelayTrustRow {
                        expected_fingerprint: r.get(0)?,
                        refused_reason: r.get(1)?,
                        verified_by: r.get(2)?,
                        expected_confirmed: r.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()
    }

    /// Bind the fingerprint a link named for this account (#1256): set it
    /// when none is bound, keep it when it is the same, and replace a
    /// tentative (unconfirmed) one. A confirmed binding is never replaced:
    /// the answer names it. One transaction, so two links racing cannot
    /// both win.
    pub fn relay_trust_set_expected(
        &self,
        relay_origin: &str,
        account_id: &str,
        fingerprint: &str,
    ) -> Result<BindOutcome, rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        let current: Option<(Option<String>, bool)> = tx
            .query_row(
                "SELECT expected_fingerprint, expected_confirmed FROM relay_contact_trust
                 WHERE relay_origin = ?1 AND account_id = ?2",
                params![relay_origin, account_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
            )
            .optional()?;
        let outcome = match current {
            Some((Some(bound), true)) if bound != fingerprint => BindOutcome::Conflict { bound },
            Some((Some(bound), _)) if bound == fingerprint => BindOutcome::Bound,
            _ => {
                tx.execute(
                    "INSERT INTO relay_contact_trust
                       (relay_origin, account_id, expected_fingerprint, expected_confirmed)
                     VALUES (?1, ?2, ?3, 0)
                     ON CONFLICT (relay_origin, account_id) DO UPDATE
                       SET expected_fingerprint = excluded.expected_fingerprint,
                           expected_confirmed = 0,
                           updated_at = datetime('now')",
                    params![relay_origin, account_id, fingerprint],
                )?;
                BindOutcome::Bound
            }
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// Confirm the binding of `fingerprint` to this account, after a redeem
    /// whose checks passed. Returns false (and changes nothing) when
    /// another fingerprint is bound.
    pub fn relay_trust_confirm_expected(
        &self,
        relay_origin: &str,
        account_id: &str,
        fingerprint: &str,
    ) -> Result<bool, rusqlite::Error> {
        Ok(self.conn.execute(
            "UPDATE relay_contact_trust
                SET expected_confirmed = 1, updated_at = datetime('now')
              WHERE relay_origin = ?1 AND account_id = ?2 AND expected_fingerprint = ?3",
            params![relay_origin, account_id, fingerprint],
        )? > 0)
    }

    /// Forget the fingerprint bound to this account, confirmed or not (the
    /// user's local "forget this binding"). Pins, refusals and
    /// `verified_by` are kept. Returns whether one was bound.
    pub fn relay_trust_forget_expected(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<bool, rusqlite::Error> {
        Ok(self.conn.execute(
            "UPDATE relay_contact_trust
                SET expected_fingerprint = NULL, expected_confirmed = 0,
                    updated_at = datetime('now')
              WHERE relay_origin = ?1 AND account_id = ?2
                AND expected_fingerprint IS NOT NULL",
            params![relay_origin, account_id],
        )? > 0)
    }

    /// The user compared `fingerprint` with the person out of band (D74):
    /// bind it as confirmed in place of any other, lift a refusal and
    /// record `verified_by`, in one transaction (#1298). The same result as
    /// forgetting the binding, binding and confirming `fingerprint`,
    /// lifting the refusal and setting `verified_by` one after another,
    /// with no moment in between where the account is unbound.
    pub fn relay_trust_compared(
        &self,
        relay_origin: &str,
        account_id: &str,
        fingerprint: &str,
        verified_by: &str,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO relay_contact_trust
               (relay_origin, account_id, expected_fingerprint, expected_confirmed,
                refused_reason, verified_by)
             VALUES (?1, ?2, ?3, 1, NULL, ?4)
             ON CONFLICT (relay_origin, account_id) DO UPDATE
               SET expected_fingerprint = excluded.expected_fingerprint,
                   expected_confirmed = 1,
                   refused_reason = NULL,
                   verified_by = excluded.verified_by,
                   updated_at = datetime('now')",
            params![relay_origin, account_id, fingerprint, verified_by],
        )?;
        tx.commit()
    }

    /// Set (`Some`) or lift (`None`) a refusal.
    pub fn relay_trust_set_refused(
        &self,
        relay_origin: &str,
        account_id: &str,
        reason: Option<&str>,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO relay_contact_trust (relay_origin, account_id, refused_reason)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (relay_origin, account_id) DO UPDATE
               SET refused_reason = excluded.refused_reason,
                   updated_at = datetime('now')",
            params![relay_origin, account_id, reason],
        )?;
        Ok(())
    }

    pub fn relay_trust_set_verified_by(
        &self,
        relay_origin: &str,
        account_id: &str,
        verified_by: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO relay_contact_trust (relay_origin, account_id, verified_by)
             VALUES (?1, ?2, ?3)
             ON CONFLICT (relay_origin, account_id) DO UPDATE
               SET verified_by = excluded.verified_by,
                   updated_at = datetime('now')",
            params![relay_origin, account_id, verified_by],
        )?;
        Ok(())
    }

    /// Quarantine a team. It is no longer a known team (#1268).
    pub fn relay_quarantine_add(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO relay_team_quarantine (relay_origin, team_id) VALUES (?1, ?2)",
            params![relay_origin, team_id],
        )?;
        tx.execute(
            "DELETE FROM relay_known_teams WHERE relay_origin = ?1 AND team_id = ?2",
            params![relay_origin, team_id],
        )?;
        tx.commit()
    }

    /// Remember teams this account was seen in (#1268).
    pub fn relay_known_teams_add(
        &self,
        relay_origin: &str,
        team_ids: &[String],
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for t in team_ids {
            tx.execute(
                "INSERT OR IGNORE INTO relay_known_teams (relay_origin, team_id) VALUES (?1, ?2)",
                params![relay_origin, t],
            )?;
        }
        tx.commit()
    }

    /// Forget a known team (the user left it), and that its leave was
    /// unconfirmed.
    pub fn relay_known_team_remove(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for sql in [
            "DELETE FROM relay_known_teams WHERE relay_origin = ?1 AND team_id = ?2",
            "DELETE FROM relay_unconfirmed_leaves WHERE relay_origin = ?1 AND team_id = ?2",
        ] {
            tx.execute(sql, params![relay_origin, team_id])?;
        }
        tx.commit()
    }

    /// The user asked to leave a team; the relay has not confirmed it.
    pub fn relay_unconfirmed_leave_add(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR IGNORE INTO relay_unconfirmed_leaves (relay_origin, team_id)
             VALUES (?1, ?2)",
            params![relay_origin, team_id],
        )?;
        Ok(())
    }

    /// That leave is over: refused, or the account joined again.
    pub fn relay_unconfirmed_leave_remove(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_unconfirmed_leaves WHERE relay_origin = ?1 AND team_id = ?2",
            params![relay_origin, team_id],
        )?;
        Ok(())
    }

    /// Every leave on this relay is over.
    pub fn relay_unconfirmed_leaves_clear(
        &self,
        relay_origin: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_unconfirmed_leaves WHERE relay_origin = ?1",
            params![relay_origin],
        )?;
        Ok(())
    }

    pub fn relay_unconfirmed_leaves_list(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT team_id FROM relay_unconfirmed_leaves WHERE relay_origin = ?1
             ORDER BY team_id",
        )?;
        stmt.query_map(params![relay_origin], |r| r.get(0))?
            .collect()
    }

    pub fn relay_known_teams_list(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT team_id FROM relay_known_teams WHERE relay_origin = ?1 ORDER BY team_id",
        )?;
        stmt.query_map(params![relay_origin], |r| r.get(0))?
            .collect()
    }

    pub fn relay_quarantine_remove(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_team_quarantine WHERE relay_origin = ?1 AND team_id = ?2",
            params![relay_origin, team_id],
        )?;
        Ok(())
    }

    pub fn relay_quarantine_list(
        &self,
        relay_origin: &str,
    ) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT team_id FROM relay_team_quarantine WHERE relay_origin = ?1 ORDER BY team_id",
        )?;
        stmt.query_map(params![relay_origin], |r| r.get(0))?
            .collect()
    }

    /// Mark a stored pin as the own account's (an own enrolment whose log
    /// extends a pin first stored for a teammate).
    pub fn relay_pin_set_own(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE relay_pins SET is_own = 1, updated_at = datetime('now')
             WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id],
        )?;
        Ok(())
    }

    /// Forget everything about other accounts and teams on `relay_origin`:
    /// every pin (own or not) with its entries, trust rows, quarantined and
    /// known teams, unconfirmed leaves. Used when this device is removed from its account there.
    pub fn relay_forget_origin(&self, relay_origin: &str) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for sql in [
            "DELETE FROM relay_pin_entries WHERE relay_origin = ?1",
            "DELETE FROM relay_pins WHERE relay_origin = ?1",
            "DELETE FROM relay_contact_trust WHERE relay_origin = ?1",
            "DELETE FROM relay_team_quarantine WHERE relay_origin = ?1",
            "DELETE FROM relay_known_teams WHERE relay_origin = ?1",
            "DELETE FROM relay_unconfirmed_leaves WHERE relay_origin = ?1",
        ] {
            tx.execute(sql, params![relay_origin])?;
        }
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: &str = "https://relay.example.com";
    const A: &str = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";

    /// #1298: the one-transaction comparison leaves every starting state
    /// exactly as the old five separate writes did.
    #[test]
    fn a_compared_fingerprint_matches_the_separate_writes_from_every_state() {
        let fp = "1".repeat(30);
        let other = "2".repeat(30);
        type Setup = fn(&Database, &str);
        let states: [(&str, Setup); 6] = [
            ("no row", |_, _| {}),
            ("tentative other", |db, o| {
                db.relay_trust_set_expected(O, A, o).unwrap();
            }),
            ("confirmed other", |db, o| {
                db.relay_trust_set_expected(O, A, o).unwrap();
                assert!(db.relay_trust_confirm_expected(O, A, o).unwrap());
            }),
            ("refused", |db, o| {
                db.relay_trust_set_expected(O, A, o).unwrap();
                db.relay_trust_set_refused(O, A, Some("log contradicts link"))
                    .unwrap();
            }),
            ("refused, no binding, first use", |db, _| {
                db.relay_trust_set_refused(O, A, Some("bad")).unwrap();
                db.relay_trust_set_verified_by(O, A, "first_use").unwrap();
            }),
            ("same, tentative", |db, _| {
                db.relay_trust_set_expected(O, A, &"1".repeat(30)).unwrap();
            }),
        ];
        for (name, setup) in states {
            let old = Database::open_in_memory().unwrap();
            setup(&old, &other);
            old.relay_trust_forget_expected(O, A).unwrap();
            assert_eq!(
                old.relay_trust_set_expected(O, A, &fp).unwrap(),
                BindOutcome::Bound
            );
            old.relay_trust_confirm_expected(O, A, &fp).unwrap();
            old.relay_trust_set_refused(O, A, None).unwrap();
            old.relay_trust_set_verified_by(O, A, "compared").unwrap();

            let new = Database::open_in_memory().unwrap();
            setup(&new, &other);
            new.relay_trust_compared(O, A, &fp, "compared").unwrap();

            let row = new.relay_trust_load(O, A).unwrap();
            assert_eq!(row, old.relay_trust_load(O, A).unwrap(), "{name}");
            let row = row.unwrap();
            assert_eq!(row.expected_fingerprint.as_deref(), Some(fp.as_str()));
            assert!(row.expected_confirmed, "{name}");
            assert_eq!(row.refused_reason, None, "{name}");
            assert_eq!(row.verified_by.as_deref(), Some("compared"), "{name}");
        }
    }

    #[test]
    fn trust_columns_are_set_independently() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.relay_trust_load(O, A).unwrap(), None);
        let one = "1".repeat(30);
        assert_eq!(
            db.relay_trust_set_expected(O, A, &one).unwrap(),
            BindOutcome::Bound
        );
        // The same fingerprint again is fine.
        assert_eq!(
            db.relay_trust_set_expected(O, A, &one).unwrap(),
            BindOutcome::Bound
        );
        assert!(db.relay_trust_confirm_expected(O, A, &one).unwrap());
        // Once confirmed, another one never replaces it.
        assert_eq!(
            db.relay_trust_set_expected(O, A, "2".repeat(30).as_str())
                .unwrap(),
            BindOutcome::Conflict { bound: one.clone() }
        );
        db.relay_trust_set_refused(O, A, Some("bad")).unwrap();
        db.relay_trust_set_verified_by(O, A, "link").unwrap();
        let row = db.relay_trust_load(O, A).unwrap().unwrap();
        assert_eq!(
            row.expected_fingerprint.as_deref(),
            Some("1".repeat(30).as_str())
        );
        assert_eq!(row.refused_reason.as_deref(), Some("bad"));
        assert_eq!(row.verified_by.as_deref(), Some("link"));
        db.relay_trust_set_refused(O, A, None).unwrap();
        let row = db.relay_trust_load(O, A).unwrap().unwrap();
        assert_eq!(row.refused_reason, None);
        assert!(row.expected_fingerprint.is_some(), "kept");
        assert!(row.expected_confirmed);
    }

    /// #1256: a tentative binding is replaced by a later link; a confirmed
    /// one is not; forgetting drops either and keeps the rest of the row.
    #[test]
    fn a_tentative_binding_is_replaced_and_a_confirmed_one_is_not() {
        let db = Database::open_in_memory().unwrap();
        let (one, two, three) = ("1".repeat(30), "2".repeat(30), "3".repeat(30));
        db.relay_trust_set_expected(O, A, &one).unwrap();
        assert_eq!(
            db.relay_trust_set_expected(O, A, &two).unwrap(),
            BindOutcome::Bound,
            "a tentative binding is replaced"
        );
        let row = db.relay_trust_load(O, A).unwrap().unwrap();
        assert_eq!(row.expected_fingerprint.as_deref(), Some(two.as_str()));
        assert!(!row.expected_confirmed);
        // Confirming another fingerprint than the bound one does nothing.
        assert!(!db.relay_trust_confirm_expected(O, A, &one).unwrap());
        assert!(db.relay_trust_confirm_expected(O, A, &two).unwrap());
        assert_eq!(
            db.relay_trust_set_expected(O, A, &three).unwrap(),
            BindOutcome::Conflict { bound: two.clone() }
        );
        db.relay_trust_set_refused(O, A, Some("bad")).unwrap();
        db.relay_trust_set_verified_by(O, A, "link").unwrap();
        assert!(db.relay_trust_forget_expected(O, A).unwrap());
        assert!(
            !db.relay_trust_forget_expected(O, A).unwrap(),
            "nothing left"
        );
        let row = db.relay_trust_load(O, A).unwrap().unwrap();
        assert_eq!(row.expected_fingerprint, None);
        assert!(!row.expected_confirmed);
        assert_eq!(row.refused_reason.as_deref(), Some("bad"), "kept");
        assert_eq!(row.verified_by.as_deref(), Some("link"), "kept");
        assert_eq!(
            db.relay_trust_set_expected(O, A, &three).unwrap(),
            BindOutcome::Bound
        );
    }

    #[test]
    fn forgetting_an_origin_drops_its_rows_only() {
        let db = Database::open_in_memory().unwrap();
        let other = "https://other.example.com";
        for o in [O, other] {
            db.relay_trust_set_refused(o, A, Some("x")).unwrap();
            db.relay_quarantine_add(o, A).unwrap();
        }
        db.relay_forget_origin(O).unwrap();
        assert_eq!(db.relay_trust_load(O, A).unwrap(), None);
        assert!(db.relay_quarantine_list(O).unwrap().is_empty());
        assert!(db.relay_trust_load(other, A).unwrap().is_some());
        assert_eq!(
            db.relay_quarantine_list(other).unwrap(),
            vec![A.to_string()]
        );
    }
}

/// Upgrades over a database written by the previous migrations (#1268).
#[cfg(test)]
mod upgrade_tests {
    use rusqlite::{Connection, params};

    use crate::db::Database;
    use crate::migrations::MIGRATIONS;

    const O: &str = "https://relay.example.com";

    /// A database migrated up to, not including, `id`.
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

    /// 041000 backfills `expected_confirmed`: a pin confirmed through a
    /// link had its binding checked (1); a binding on a pin confirmed any
    /// other way, or with no pin, is tentative (0). Rows survive.
    #[test]
    fn the_binding_confirmed_migration_backfills_link_verified_bindings() {
        let db = before("20261210041000_relay_binding_confirmed");
        let rows = [
            ("a1", Some("111"), Some("link")),
            ("a2", Some("222"), Some("first_use")),
            ("a3", Some("333"), None),
            ("a4", None, Some("link")),
        ];
        for (account, fp, by) in rows {
            db.conn()
                .execute(
                    "INSERT INTO relay_contact_trust
                       (relay_origin, account_id, expected_fingerprint, verified_by)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![O, account, fp, by],
                )
                .unwrap();
        }
        db.migrate_with(MIGRATIONS).unwrap();
        let load = |a: &str| db.relay_trust_load(O, a).unwrap().unwrap();
        assert!(load("a1").expected_confirmed);
        assert_eq!(load("a1").expected_fingerprint.as_deref(), Some("111"));
        assert!(!load("a2").expected_confirmed);
        assert!(!load("a3").expected_confirmed);
        assert_eq!(load("a3").expected_fingerprint.as_deref(), Some("333"));
        assert!(!load("a4").expected_confirmed, "no binding to confirm");
        assert_eq!(load("a4").verified_by.as_deref(), Some("link"));
    }

    /// 041300 adds the known teams, empty, next to an existing quarantine.
    #[test]
    fn the_known_teams_migration_starts_empty() {
        let db = before("20261210041300_relay_known_teams");
        db.conn()
            .execute(
                "INSERT INTO relay_team_quarantine (relay_origin, team_id) VALUES (?1, 't1')",
                params![O],
            )
            .unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert!(db.relay_known_teams_list(O).unwrap().is_empty());
        assert_eq!(db.relay_quarantine_list(O).unwrap(), vec!["t1".to_string()]);
        db.relay_known_teams_add(O, &["t2".to_string()]).unwrap();
        assert_eq!(
            db.relay_known_teams_list(O).unwrap(),
            vec!["t2".to_string()]
        );
    }

    /// 174640 adds the unconfirmed leaves, empty, next to the known teams of
    /// the previous release. Forgetting a team takes its leave along;
    /// clearing a leave keeps the team known.
    #[test]
    fn the_unconfirmed_leaves_migration_keeps_known_teams() {
        let db = before("20261230174640_relay_unconfirmed_leaves");
        let teams = ["t1".to_string(), "t2".to_string()];
        db.relay_known_teams_add(O, &teams).unwrap();
        db.migrate_with(MIGRATIONS).unwrap();
        assert!(db.relay_unconfirmed_leaves_list(O).unwrap().is_empty());
        assert_eq!(db.relay_known_teams_list(O).unwrap(), teams);

        for t in ["t1", "t1", "t2"] {
            db.relay_unconfirmed_leave_add(O, t).unwrap();
        }
        assert_eq!(db.relay_unconfirmed_leaves_list(O).unwrap(), teams);
        db.relay_known_team_remove(O, "t1").unwrap();
        db.relay_unconfirmed_leave_remove(O, "t2").unwrap();
        assert!(db.relay_unconfirmed_leaves_list(O).unwrap().is_empty());
        assert_eq!(db.relay_known_teams_list(O).unwrap(), teams[1..]);
    }
}
