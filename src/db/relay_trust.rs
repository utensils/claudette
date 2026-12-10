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

    pub fn relay_quarantine_add(
        &self,
        relay_origin: &str,
        team_id: &str,
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT OR IGNORE INTO relay_team_quarantine (relay_origin, team_id) VALUES (?1, ?2)",
            params![relay_origin, team_id],
        )?;
        Ok(())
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
    /// every pin (own or not) with its entries, trust rows and quarantined
    /// teams. Used when this device is removed from its account there.
    pub fn relay_forget_origin(&self, relay_origin: &str) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for sql in [
            "DELETE FROM relay_pin_entries WHERE relay_origin = ?1",
            "DELETE FROM relay_pins WHERE relay_origin = ?1",
            "DELETE FROM relay_contact_trust WHERE relay_origin = ?1",
            "DELETE FROM relay_team_quarantine WHERE relay_origin = ?1",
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
