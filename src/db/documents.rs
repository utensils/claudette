//! Connection access for `crate::documents`, which keeps its SQL beside the
//! rules it enforces (limits, base-version check, blob ordering) so every
//! caller goes through one module.

use rusqlite::Connection;

use super::Database;

impl Database {
    /// The underlying connection, for the document store's transactions.
    pub(crate) fn documents_conn(&self) -> &Connection {
        &self.conn
    }
}
