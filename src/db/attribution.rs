//! Rows of `chat_attributions` (issue #1127): who, other than the local
//! user, sent a prompt or steer, or answered or approved a tool call.
//! What the rows mean is decided in `crate::attribution`.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, params};

use super::Database;

/// One stored attribution, as written and read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributionRow {
    pub chat_session_id: String,
    /// `prompt`, `steer`, `answer`, `approval` or `plan_approval`.
    pub action: String,
    pub message_id: Option<String>,
    pub tool_use_id: Option<String>,
    /// `paired_device` or `relay`.
    pub author_kind: String,
    pub session_id: Option<String>,
    pub device_name: String,
    pub account_id: Option<String>,
    pub account_fingerprint: Option<String>,
    pub device_id: Option<String>,
    pub display_name: Option<String>,
    pub own_account: bool,
}

/// Why a message attribution was not claimed.
#[derive(Debug)]
pub enum ClaimMessageError {
    /// A chat message or an attribution with this id already exists.
    Taken,
    Db(rusqlite::Error),
}

impl From<rusqlite::Error> for ClaimMessageError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

const COLS: &str = "chat_session_id, action, message_id, tool_use_id, author_kind, session_id, \
     device_name, account_id, account_fingerprint, device_id, display_name, own_account";

fn parse_row(row: &rusqlite::Row) -> rusqlite::Result<AttributionRow> {
    Ok(AttributionRow {
        chat_session_id: row.get(0)?,
        action: row.get(1)?,
        message_id: row.get(2)?,
        tool_use_id: row.get(3)?,
        author_kind: row.get(4)?,
        session_id: row.get(5)?,
        device_name: row.get(6)?,
        account_id: row.get(7)?,
        account_fingerprint: row.get(8)?,
        device_id: row.get(9)?,
        display_name: row.get(10)?,
        own_account: row.get::<_, i64>(11)? != 0,
    })
}

impl Database {
    fn insert_attribution(&self, row: &AttributionRow, or_ignore: bool) -> rusqlite::Result<usize> {
        let verb = if or_ignore {
            "INSERT OR IGNORE"
        } else {
            "INSERT"
        };
        self.conn.execute(
            &format!(
                "{verb} INTO chat_attributions ({COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                row.chat_session_id,
                row.action,
                row.message_id,
                row.tool_use_id,
                row.author_kind,
                row.session_id,
                row.device_name,
                row.account_id,
                row.account_fingerprint,
                row.device_id,
                row.display_name,
                i64::from(row.own_account),
            ],
        )
    }

    /// Record the author of a message before it is written, so the message
    /// never exists without its author. Refused when a chat message or an
    /// attribution already uses the id: a caller must not be able to claim
    /// someone else's message.
    pub fn claim_message_attribution(&self, row: &AttributionRow) -> Result<(), ClaimMessageError> {
        let Some(message_id) = row.message_id.as_deref() else {
            return Err(ClaimMessageError::Taken);
        };
        let tx = self.conn.unchecked_transaction()?;
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM chat_messages WHERE id = ?1) \
                 OR EXISTS (SELECT 1 FROM chat_attributions WHERE message_id = ?1)",
            params![message_id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(ClaimMessageError::Taken);
        }
        self.insert_attribution(row, false)?;
        tx.commit()?;
        Ok(())
    }

    /// Drop a claimed message attribution whose message was never written
    /// (the send failed before persisting it).
    pub fn release_unused_message_attribution(&self, message_id: &str) -> rusqlite::Result<()> {
        self.conn.execute(
            "DELETE FROM chat_attributions WHERE message_id = ?1 \
               AND NOT EXISTS (SELECT 1 FROM chat_messages WHERE id = ?1)",
            params![message_id],
        )?;
        Ok(())
    }

    /// Record who answered or approved a tool call. The first record for
    /// a tool call and action wins.
    pub fn record_tool_attribution(&self, row: &AttributionRow) -> rusqlite::Result<()> {
        self.insert_attribution(row, true)?;
        Ok(())
    }

    /// The attributions of these messages, by message id. Messages without
    /// one were the local user's.
    pub fn message_attributions(
        &self,
        message_ids: &[&str],
    ) -> rusqlite::Result<HashMap<String, AttributionRow>> {
        let mut out = HashMap::new();
        if message_ids.is_empty() {
            return Ok(out);
        }
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {COLS} FROM chat_attributions WHERE message_id = ?1"
        ))?;
        for id in message_ids {
            if let Some(row) = stmt.query_row(params![id], parse_row).optional()? {
                out.insert((*id).to_string(), row);
            }
        }
        Ok(out)
    }

    /// Every attribution of a chat, oldest first.
    pub fn chat_attributions(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Vec<AttributionRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS} FROM chat_attributions WHERE chat_session_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![chat_session_id], parse_row)?;
        rows.collect()
    }
}
