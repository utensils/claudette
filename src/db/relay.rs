//! Relay device-log pin storage on `Database` (`relay/PROTOCOL.md` §6.6).
//!
//! Plain rows only: verification lives in `crate::relay::pins`, which
//! re-verifies every stored log on load. Pins are public data (keys and
//! signatures), never secrets.

use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};

use super::Database;

/// One stored log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPinEntryRow {
    pub seq: u64,
    pub record: Vec<u8>,
    pub signature: Vec<u8>,
}

/// A stored pin with all its entries, `0 ..= head_seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPinRow {
    pub relay_origin: String,
    pub account_id: String,
    pub root_device_id: String,
    pub head_seq: u64,
    pub head_hash: String,
    pub is_own: bool,
    pub display_name: Option<String>,
    pub entries: Vec<RelayPinEntryRow>,
}

fn seq_to_sql(seq: u64) -> Result<i64, rusqlite::Error> {
    i64::try_from(seq).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, i64::MAX))
}

fn seq_from_sql(row: &rusqlite::Row, idx: usize) -> Result<u64, rusqlite::Error> {
    let v: i64 = row.get(idx)?;
    u64::try_from(v).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(idx, v))
}

impl Database {
    /// Load the pin for `(relay_origin, account_id)` with its entries, both
    /// from one snapshot: another connection may be moving the head (#1469).
    pub fn relay_pin_load(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<Option<RelayPinRow>, rusqlite::Error> {
        self.relay_pin_load_with(relay_origin, account_id, || {})
    }

    /// [`Self::relay_pin_load`]; `between` runs between its two reads, for
    /// a test to write there.
    fn relay_pin_load_with(
        &self,
        relay_origin: &str,
        account_id: &str,
        between: impl FnOnce(),
    ) -> Result<Option<RelayPinRow>, rusqlite::Error> {
        // Deferred, not this connection's default, which would take the
        // write lock. Rolled back when dropped.
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let head = tx
            .query_row(
                "SELECT root_device_id, head_seq, head_hash, is_own, display_name
                 FROM relay_pins WHERE relay_origin = ?1 AND account_id = ?2",
                params![relay_origin, account_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        seq_from_sql(row, 1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)? != 0,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((root_device_id, head_seq, head_hash, is_own, display_name)) = head else {
            return Ok(None);
        };
        between();
        let mut stmt = tx.prepare(
            "SELECT seq, record, signature FROM relay_pin_entries
             WHERE relay_origin = ?1 AND account_id = ?2 ORDER BY seq",
        )?;
        let entries = stmt
            .query_map(params![relay_origin, account_id], |row| {
                Ok(RelayPinEntryRow {
                    seq: seq_from_sql(row, 0)?,
                    record: row.get(1)?,
                    signature: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(RelayPinRow {
            relay_origin: relay_origin.to_string(),
            account_id: account_id.to_string(),
            root_device_id,
            head_seq,
            head_hash,
            is_own,
            display_name,
            entries,
        }))
    }

    /// Store a first pin. Returns `false`, writing nothing, if a pin for
    /// the account already exists (another writer pinned it first).
    pub fn relay_pin_insert(&self, pin: &RelayPinRow) -> Result<bool, rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO relay_pins
               (relay_origin, account_id, root_device_id, head_seq, head_hash, is_own, display_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                pin.relay_origin,
                pin.account_id,
                pin.root_device_id,
                seq_to_sql(pin.head_seq)?,
                pin.head_hash,
                pin.is_own as i64,
                pin.display_name,
            ],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        insert_entries(&tx, &pin.relay_origin, &pin.account_id, &pin.entries)?;
        tx.commit()?;
        Ok(true)
    }

    /// Move a pin's head forward and add the new entries, but only if the
    /// stored head is still `(expected_seq, expected_hash)`. Returns
    /// `false`, writing nothing, if another writer moved it first: the
    /// caller re-reads and re-checks. The compare and the write are one
    /// transaction, so the head never goes backwards.
    #[allow(clippy::too_many_arguments)]
    pub fn relay_pin_advance(
        &self,
        relay_origin: &str,
        account_id: &str,
        expected_seq: u64,
        expected_hash: &str,
        new_head_seq: u64,
        new_head_hash: &str,
        new_entries: &[RelayPinEntryRow],
    ) -> Result<bool, rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        let updated = tx.execute(
            "UPDATE relay_pins SET head_seq = ?1, head_hash = ?2, updated_at = datetime('now')
             WHERE relay_origin = ?3 AND account_id = ?4 AND head_seq = ?5 AND head_hash = ?6",
            params![
                seq_to_sql(new_head_seq)?,
                new_head_hash,
                relay_origin,
                account_id,
                seq_to_sql(expected_seq)?,
                expected_hash,
            ],
        )?;
        if updated == 0 {
            return Ok(false);
        }
        insert_entries(&tx, relay_origin, account_id, new_entries)?;
        tx.commit()?;
        Ok(true)
    }

    /// Replace a pin outright. Only for an identity change the user has
    /// explicitly re-verified (§6.7). `fingerprint` is the new identity's:
    /// what any other one started stops in the same transaction (#1487).
    pub fn relay_pin_replace(
        &self,
        pin: &RelayPinRow,
        fingerprint: &str,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM relay_pin_entries WHERE relay_origin = ?1 AND account_id = ?2",
            params![pin.relay_origin, pin.account_id],
        )?;
        tx.execute(
            "DELETE FROM relay_pins WHERE relay_origin = ?1 AND account_id = ?2",
            params![pin.relay_origin, pin.account_id],
        )?;
        tx.execute(
            "INSERT INTO relay_pins
               (relay_origin, account_id, root_device_id, head_seq, head_hash, is_own, display_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                pin.relay_origin,
                pin.account_id,
                pin.root_device_id,
                seq_to_sql(pin.head_seq)?,
                pin.head_hash,
                pin.is_own as i64,
                pin.display_name,
            ],
        )?;
        insert_entries(&tx, &pin.relay_origin, &pin.account_id, &pin.entries)?;
        let removed = super::remote_work::replace_identity_in(
            &tx,
            &pin.relay_origin,
            &pin.account_id,
            fingerprint,
        )?;
        tx.commit()?;
        crate::remote_work::access_changed(removed);
        Ok(())
    }

    /// Delete a pin and its entries.
    pub fn relay_pin_delete(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM relay_pin_entries WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id],
        )?;
        tx.execute(
            "DELETE FROM relay_pins WHERE relay_origin = ?1 AND account_id = ?2",
            params![relay_origin, account_id],
        )?;
        tx.commit()
    }

    /// Account ids pinned for `relay_origin`, own account first.
    pub fn relay_pin_accounts(&self, relay_origin: &str) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT account_id FROM relay_pins WHERE relay_origin = ?1
             ORDER BY is_own DESC, account_id",
        )?;
        stmt.query_map(params![relay_origin], |row| row.get(0))?
            .collect()
    }

    /// Every own-account pin, on any relay: `(relay_origin, account_id)`.
    pub fn relay_own_pins(&self) -> Result<Vec<(String, String)>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT relay_origin, account_id FROM relay_pins WHERE is_own = 1
             ORDER BY relay_origin, account_id",
        )?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
    }

    /// Every relay origin with at least one pin.
    pub fn relay_pin_origins(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT relay_origin FROM relay_pins ORDER BY relay_origin")?;
        stmt.query_map([], |row| row.get(0))?.collect()
    }
}

fn insert_entries(
    tx: &rusqlite::Transaction<'_>,
    relay_origin: &str,
    account_id: &str,
    entries: &[RelayPinEntryRow],
) -> Result<(), rusqlite::Error> {
    let mut stmt = tx.prepare(
        "INSERT INTO relay_pin_entries (relay_origin, account_id, seq, record, signature)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for e in entries {
        stmt.execute(params![
            relay_origin,
            account_id,
            seq_to_sql(e.seq)?,
            e.record,
            e.signature
        ])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(head_seq: u64, hash: &str) -> RelayPinRow {
        RelayPinRow {
            relay_origin: "https://relay.example.com".into(),
            account_id: "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e".into(),
            root_device_id: "root".into(),
            head_seq,
            head_hash: hash.into(),
            is_own: true,
            display_name: None,
            entries: (0..=head_seq)
                .map(|seq| RelayPinEntryRow {
                    seq,
                    record: vec![seq as u8],
                    signature: vec![0; 64],
                })
                .collect(),
        }
    }

    #[test]
    fn relay_pin_insert_is_first_writer_wins() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.relay_pin_insert(&row(0, "h0")).unwrap());
        assert!(!db.relay_pin_insert(&row(1, "other")).unwrap());
        let got = db
            .relay_pin_load("https://relay.example.com", &row(0, "").account_id)
            .unwrap()
            .unwrap();
        assert_eq!(got, row(0, "h0"));
    }

    #[test]
    fn relay_pin_advance_refuses_a_stale_head() {
        let db = Database::open_in_memory().unwrap();
        let r = row(0, "h0");
        db.relay_pin_insert(&r).unwrap();
        let e1 = RelayPinEntryRow {
            seq: 1,
            record: vec![1],
            signature: vec![0; 64],
        };
        assert!(
            db.relay_pin_advance(
                &r.relay_origin,
                &r.account_id,
                0,
                "h0",
                1,
                "h1",
                std::slice::from_ref(&e1)
            )
            .unwrap()
        );
        // A writer still holding head 0 must not overwrite head 1.
        assert!(
            !db.relay_pin_advance(&r.relay_origin, &r.account_id, 0, "h0", 1, "hX", &[e1])
                .unwrap()
        );
        let got = db
            .relay_pin_load(&r.relay_origin, &r.account_id)
            .unwrap()
            .unwrap();
        assert_eq!((got.head_seq, got.head_hash.as_str()), (1, "h1"));
        assert_eq!(got.entries.len(), 2);
    }

    /// #1469: another connection moves the pin between the two reads of a
    /// load. The load returns the pin from before, whole, never the old
    /// head with the new entries, and does not hold the writer up.
    #[test]
    fn relay_pin_load_reads_head_and_entries_from_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let (reader, writer) = (
            Database::open(&path).unwrap(),
            Database::open(&path).unwrap(),
        );
        writer.set_busy_timeout_for_test(std::time::Duration::ZERO);
        let old = row(0, "h0");
        writer.relay_pin_insert(&old).unwrap();
        let (origin, account) = (old.relay_origin.as_str(), old.account_id.as_str());
        let new = row(1, "h1");
        let load = |between: &dyn Fn()| {
            reader
                .relay_pin_load_with(origin, account, between)
                .unwrap()
                .unwrap()
        };
        let advance = || {
            let moved =
                writer.relay_pin_advance(origin, account, 0, "h0", 1, "h1", &new.entries[1..]);
            assert!(moved.unwrap());
        };
        assert_eq!(load(&advance), old);
        assert_eq!(load(&|| {}), new, "the next load sees the update");

        // A replaced pin (another root, fewer entries) is no mix either.
        let replaced = row(0, "other root");
        assert_eq!(
            load(&|| writer.relay_pin_replace(&replaced, "fp").unwrap()),
            new
        );
        assert_eq!(load(&|| {}), replaced);
    }
}
