//! Outgoing pages on `Database` (issue #1283, `relay/PROTOCOL.md` §22).
//!
//! Plain rows; the rules live in `crate::relay::pages`. A row's page id is
//! a capability (D83): [`RelayPageRow`]'s `Debug` hides it, and no error
//! here carries a value. No private-link key is ever stored (D83, D85).

use rusqlite::{OptionalExtension, Row, params};

use super::Database;
use crate::relay::mailbox::{PageId, PageMode};

/// One row of `relay_pages`.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayPageRow {
    /// Local random handle, the only id the UI sees.
    pub id: String,
    pub relay_origin: String,
    pub account_id: String,
    pub page_id: PageId,
    pub mode: PageMode,
    pub document_id: String,
    pub document_version: u32,
    pub revision: u32,
    /// Milliseconds since the epoch, as last signed.
    pub expires_at: u64,
    /// The signed `issued_at` of the last operation, milliseconds.
    pub issued_at: u64,
    pub state: RelayPageState,
}

/// Where a page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayPageState {
    Live,
    /// The relay took the page down (§22.6).
    TakenDown,
    /// A publish was sent and its answer is not known: the page may be
    /// live.
    Pending,
}

impl RelayPageState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::TakenDown => "taken_down",
            Self::Pending => "pending",
        }
    }
}

impl std::fmt::Debug for RelayPageRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayPageRow")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("document_version", &self.document_version)
            .field("revision", &self.revision)
            .field("expires_at", &self.expires_at)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

fn mode_str(mode: PageMode) -> &'static str {
    match mode {
        PageMode::Public => "public",
        PageMode::PrivateLink => "private_link",
    }
}

/// A conversion error that names the column, never the value.
fn bad(column: usize) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        rusqlite::types::Type::Text,
        "invalid relay page column".into(),
    )
}

fn row(r: &Row<'_>) -> Result<RelayPageRow, rusqlite::Error> {
    let page_id: String = r.get(3)?;
    let mode: String = r.get(4)?;
    let state: String = r.get(9)?;
    Ok(RelayPageRow {
        id: r.get(0)?,
        relay_origin: r.get(1)?,
        account_id: r.get(2)?,
        page_id: PageId::parse(&page_id).map_err(|_| bad(3))?,
        mode: match mode.as_str() {
            "public" => PageMode::Public,
            "private_link" => PageMode::PrivateLink,
            _ => return Err(bad(4)),
        },
        document_id: r.get(5)?,
        document_version: r.get(6)?,
        revision: r.get(7)?,
        expires_at: u64::try_from(r.get::<_, i64>(8)?).map_err(|_| bad(8))?,
        state: match state.as_str() {
            "live" => RelayPageState::Live,
            "taken_down" => RelayPageState::TakenDown,
            "pending" => RelayPageState::Pending,
            _ => return Err(bad(9)),
        },
        issued_at: u64::try_from(r.get::<_, i64>(10)?).map_err(|_| bad(10))?,
    })
}

const COLUMNS: &str = "id, relay_origin, account_id, page_id, mode, document_id, \
                       document_version, revision, expires_at, state, issued_at";

fn ms(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl Database {
    pub fn relay_page_insert(&self, page: &RelayPageRow) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "INSERT INTO relay_pages (id, relay_origin, account_id, page_id, mode, document_id, \
             document_version, revision, expires_at, state, issued_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                page.id,
                page.relay_origin,
                page.account_id,
                page.page_id.to_b64(),
                mode_str(page.mode),
                page.document_id,
                page.document_version,
                page.revision,
                ms(page.expires_at),
                page.state.as_str(),
                ms(page.issued_at),
            ],
        )?;
        Ok(())
    }

    /// One page of `account_id` on `relay_origin`, by its local handle.
    pub fn relay_page_get(
        &self,
        relay_origin: &str,
        account_id: &str,
        id: &str,
    ) -> Result<Option<RelayPageRow>, rusqlite::Error> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {COLUMNS} FROM relay_pages \
                     WHERE relay_origin = ?1 AND account_id = ?2 AND id = ?3"
                ),
                params![relay_origin, account_id, id],
                row,
            )
            .optional()
    }

    /// The pages of `account_id` on `relay_origin`, newest first.
    pub fn relay_pages_list(
        &self,
        relay_origin: &str,
        account_id: &str,
    ) -> Result<Vec<RelayPageRow>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM relay_pages WHERE relay_origin = ?1 AND account_id = ?2 \
             ORDER BY created_at DESC, rowid DESC"
        ))?;
        stmt.query_map(params![relay_origin, account_id], row)?
            .collect()
    }

    /// After an operation, or after reading the relay's list: the new
    /// revision, expiry, version, state and signed time.
    pub fn relay_page_update(&self, page: &RelayPageRow) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "UPDATE relay_pages SET document_version = ?2, revision = ?3, expires_at = ?4, \
             state = ?5, issued_at = ?6, updated_at = datetime('now') WHERE id = ?1",
            params![
                page.id,
                page.document_version,
                page.revision,
                ms(page.expires_at),
                page.state.as_str(),
                ms(page.issued_at),
            ],
        )?;
        Ok(())
    }

    pub fn relay_page_delete(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.conn
            .execute("DELETE FROM relay_pages WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Forget every page of `relay_origin` whose last signed expiry is at
    /// or before `now_ms`: the relay deleted it (§22.6). This holds for a
    /// pending row too: whatever its publish did, the page is gone.
    pub fn relay_pages_prune_expired(
        &self,
        relay_origin: &str,
        now_ms: u64,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM relay_pages WHERE relay_origin = ?1 AND expires_at <= ?2",
            params![relay_origin, ms(now_ms)],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, origin: &str, account: &str, expires_at: u64) -> RelayPageRow {
        RelayPageRow {
            id: id.into(),
            relay_origin: origin.into(),
            account_id: account.into(),
            page_id: PageId::generate(),
            mode: PageMode::PrivateLink,
            document_id: "doc".into(),
            document_version: 1,
            revision: 1,
            expires_at,
            issued_at: 1,
            state: RelayPageState::Live,
        }
    }

    #[test]
    fn rows_are_keyed_by_origin_and_account() {
        let db = Database::open_in_memory().unwrap();
        let a = page("a", "https://r1", "acct", 10_000);
        let b = page("b", "https://r2", "acct", 10_000);
        let c = page("c", "https://r1", "other", 10_000);
        for p in [&a, &b, &c] {
            db.relay_page_insert(p).unwrap();
        }
        assert_eq!(
            db.relay_pages_list("https://r1", "acct").unwrap(),
            vec![a.clone()]
        );
        assert!(
            db.relay_page_get("https://r2", "acct", "a")
                .unwrap()
                .is_none()
        );
        assert!(
            db.relay_page_get("https://r1", "other", "a")
                .unwrap()
                .is_none()
        );

        let mut a2 = a.clone();
        a2.revision = 2;
        a2.document_version = 4;
        a2.state = RelayPageState::Pending;
        a2.issued_at = 7;
        db.relay_page_update(&a2).unwrap();
        assert_eq!(
            db.relay_page_get("https://r1", "acct", "a").unwrap(),
            Some(a2)
        );

        assert_eq!(
            db.relay_pages_prune_expired("https://r1", 10_000).unwrap(),
            2
        );
        assert_eq!(db.relay_pages_list("https://r2", "acct").unwrap().len(), 1);
        db.relay_page_delete("b").unwrap();
        assert!(
            db.relay_pages_list("https://r2", "acct")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn debug_hides_the_page_id() {
        let p = page("a", "https://r1", "acct", 1);
        assert!(!format!("{p:?}").contains(&p.page_id.to_b64()));
    }
}
