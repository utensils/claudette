//! Raw writes for `crate::factory::dev_seed` (debug builds only): it moves
//! timestamps back and re-arms runs, which no ordinary path does.

use crate::db::Database;

impl Database {
    /// Run one statement for the dev seed. Never call it from app code.
    pub(crate) fn dev_seed_execute(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> rusqlite::Result<usize> {
        self.conn.execute(sql, params)
    }

    /// The newest factory event id, or 0.
    pub(crate) fn dev_seed_max_event_id(&self) -> rusqlite::Result<i64> {
        self.conn
            .query_row("SELECT COALESCE(MAX(id), 0) FROM factory_events", [], |r| {
                r.get(0)
            })
    }
}
