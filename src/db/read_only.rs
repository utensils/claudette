//! Reading the database with every write refused, for code that must only
//! watch.

use rusqlite::{Connection, Transaction, TransactionBehavior};

use super::Database;

impl Database {
    /// Run `read` on one snapshot of the database, with SQLite itself
    /// refusing writes on this connection until it returns or panics.
    pub(crate) fn read_only<T>(&self, read: impl FnOnce(&Self) -> T) -> rusqlite::Result<T> {
        let _refuse_writes = RefuseWrites::new(&self.conn)?;
        // Rolled back when dropped. Deferred, not this connection's default,
        // which would take the write lock.
        let _snapshot = Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        Ok(read(self))
    }

    /// The id of the factory's newest event, or 0. Reads one index entry.
    pub(crate) fn last_factory_event_id(&self, factory_id: &str) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM factory_events WHERE factory_id = ?1",
            [factory_id],
            |r| r.get(0),
        )
    }
}

struct RefuseWrites<'a> {
    conn: &'a Connection,
    before: bool,
}

impl<'a> RefuseWrites<'a> {
    fn new(conn: &'a Connection) -> rusqlite::Result<Self> {
        let before = conn.pragma_query_value(None, "query_only", |r| r.get(0))?;
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self { conn, before })
    }
}

impl Drop for RefuseWrites<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.conn.pragma_update(None, "query_only", self.before) {
            tracing::error!(
                target: "claudette::db",
                error = %e,
                "could not make a connection writable again"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    fn write(db: &Database) -> rusqlite::Result<usize> {
        db.conn().execute("CREATE TABLE scratch (id INTEGER)", [])
    }

    #[test]
    fn writes_are_refused_until_the_read_returns_or_panics() {
        let db = Database::open_in_memory().unwrap();
        let refused = db.read_only(write).unwrap().unwrap_err();
        assert_eq!(
            refused.sqlite_error_code(),
            Some(rusqlite::ErrorCode::ReadOnly)
        );
        let panicked = catch_unwind(AssertUnwindSafe(|| db.read_only(|_| panic!("on purpose"))));
        assert!(panicked.is_err());
        // Writable again, and in no transaction.
        assert!(db.conn().is_autocommit());
        write(&db).unwrap();
    }

    #[test]
    fn a_read_takes_no_write_lock_and_sees_one_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let (db, other) = (
            Database::open(&path).unwrap(),
            Database::open(&path).unwrap(),
        );
        other.set_busy_timeout_for_test(std::time::Duration::ZERO);
        let tables = |db: &Database| -> i64 {
            let sql = "SELECT COUNT(*) FROM sqlite_master WHERE name = 'scratch'";
            db.conn().query_row(sql, [], |r| r.get(0)).unwrap()
        };
        db.read_only(|db| {
            assert_eq!(tables(db), 0);
            write(&other).unwrap();
            assert_eq!(tables(db), 0);
        })
        .unwrap();
        assert_eq!(tables(&db), 1);
    }
}
