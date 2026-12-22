//! Connection access for the relay's sharing records
//! (`crate::relay::share::records`) and received documents
//! (`crate::documents::received`), which keep their SQL beside the rules
//! they enforce.

use rusqlite::Connection;

use super::Database;

impl Database {
    /// The underlying connection, for the sharing tables (#1282).
    pub(crate) fn relay_shares_conn(&self) -> &Connection {
        &self.conn
    }
}
