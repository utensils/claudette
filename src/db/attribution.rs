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
    /// One of [`ACTIONS`].
    pub action: String,
    pub message_id: Option<String>,
    pub tool_use_id: Option<String>,
    /// One of [`AUTHOR_KINDS`]. Rows written by a later release may hold
    /// a kind this one does not know.
    pub author_kind: String,
    pub session_id: Option<String>,
    /// Empty for authors that are not devices (stored as NULL).
    pub device_name: String,
    pub account_id: Option<String>,
    pub account_fingerprint: Option<String>,
    pub device_id: Option<String>,
    pub display_name: Option<String>,
    pub own_account: bool,
    /// The author acted as this machine's owner
    /// ([`crate::remote_access::CallerContext::is_owner_acting`]). `false`
    /// on rows from before this was recorded. Not enough to quote the row as
    /// the owner's word: see [`crate::attribution::is_the_owners`].
    pub owner_acting: bool,
}

/// Why a message attribution was not claimed.
#[derive(Debug)]
pub enum ClaimMessageError {
    /// A chat message with this id exists: the chat it is in, and its
    /// attribution (`None`: the local user's).
    Stored {
        chat_session_id: String,
        attribution: Option<Box<AttributionRow>>,
    },
    /// An attribution holds this id, and no message is written under it.
    Claimed(Box<AttributionRow>),
    Db(rusqlite::Error),
}

impl From<rusqlite::Error> for ClaimMessageError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

/// The actions a row may record. The table has no CHECK on `action`, so
/// [`Database`] validates it here.
pub const ACTIONS: &[&str] = &[
    "prompt",
    "steer",
    "answer",
    "approval",
    "plan_approval",
    "rename",
];

/// The author kinds a row may record. `agent` and `factory` are reserved
/// for factory and agent attribution; so far only a rename is an `agent`'s
/// (`crate::attribution::record_agent_rename`). The table
/// has no CHECK on `author_kind`, so a later release can add kinds without
/// rebuilding it.
pub const AUTHOR_KINDS: &[&str] = &["paired_device", "relay", "agent", "factory"];

fn invalid(what: &str, value: &str) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(format!("invalid attribution {what}: {value:?}").into())
}

const COLS: &str = "chat_session_id, action, message_id, tool_use_id, author_kind, session_id, \
     device_name, account_id, account_fingerprint, device_id, display_name, own_account, \
     owner_acting";

/// The end of [`COLS`]: who it was.
const AUTHOR_COLS: &str = "author_kind, session_id, device_name, account_id, \
     account_fingerprint, device_id, display_name, own_account, owner_acting";

fn parse_row(row: &rusqlite::Row) -> rusqlite::Result<AttributionRow> {
    Ok(AttributionRow {
        chat_session_id: row.get(0)?,
        action: row.get(1)?,
        message_id: row.get(2)?,
        tool_use_id: row.get(3)?,
        author_kind: row.get(4)?,
        session_id: row.get(5)?,
        device_name: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        account_id: row.get(7)?,
        account_fingerprint: row.get(8)?,
        device_id: row.get(9)?,
        display_name: row.get(10)?,
        own_account: row.get::<_, i64>(11)? != 0,
        owner_acting: row.get::<_, i64>(12)? != 0,
    })
}

impl Database {
    fn insert_attribution(&self, row: &AttributionRow, or_ignore: bool) -> rusqlite::Result<usize> {
        if !ACTIONS.contains(&row.action.as_str()) {
            return Err(invalid("action", &row.action));
        }
        if !AUTHOR_KINDS.contains(&row.author_kind.as_str()) {
            return Err(invalid("author kind", &row.author_kind));
        }
        let verb = if or_ignore {
            "INSERT OR IGNORE"
        } else {
            "INSERT"
        };
        self.conn.execute(
            &format!(
                "{verb} INTO chat_attributions ({COLS}) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
            ),
            params![
                row.chat_session_id,
                row.action,
                row.message_id,
                row.tool_use_id,
                row.author_kind,
                row.session_id,
                Some(row.device_name.as_str()).filter(|n| !n.is_empty()),
                row.account_id,
                row.account_fingerprint,
                row.device_id,
                row.display_name,
                i64::from(row.own_account),
                i64::from(row.owner_acting),
            ],
        )
    }

    /// Record the author of a message before it is written, so the message
    /// never exists without its author. Refused when a chat message or an
    /// attribution already uses the id: a caller must not be able to claim
    /// someone else's message.
    pub fn claim_message_attribution(&self, row: &AttributionRow) -> Result<(), ClaimMessageError> {
        self.claim_message_attribution_replacing(row, |_| false)
    }

    /// [`Self::claim_message_attribution`], except that a claim no message
    /// was written under is replaced when `replace` says so of it.
    pub fn claim_message_attribution_replacing(
        &self,
        row: &AttributionRow,
        replace: impl FnOnce(&AttributionRow) -> bool,
    ) -> Result<(), ClaimMessageError> {
        let Some(message_id) = row.message_id.as_deref() else {
            return Err(invalid("message id", "").into());
        };
        let tx = self.conn.unchecked_transaction()?;
        let held = self.message_attributions(&[message_id])?.remove(message_id);
        if let Some(chat_session_id) = self.chat_session_of_message(message_id)? {
            return Err(ClaimMessageError::Stored {
                chat_session_id,
                attribution: held.map(Box::new),
            });
        }
        if let Some(held) = held {
            if !replace(&held) {
                return Err(ClaimMessageError::Claimed(Box::new(held)));
            }
            tx.execute(
                "DELETE FROM chat_attributions WHERE message_id = ?1",
                params![message_id],
            )?;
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

    /// Record who answered or approved a tool call, or renamed the chat
    /// (`tool_use_id` is then `crate::attribution`'s key for the rename).
    /// The first record for a key and action wins.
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
        let rows = self.chat_attributions_with_time(chat_session_id)?;
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    }

    /// [`Self::chat_attributions`], each with when it was recorded: the
    /// database's clock and format, as in `chat_messages.created_at`.
    pub fn chat_attributions_with_time(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Vec<(String, AttributionRow)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLS}, created_at FROM chat_attributions
              WHERE chat_session_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map(params![chat_session_id], |row| {
            Ok((row.get("created_at")?, parse_row(row)?))
        })?;
        rows.collect()
    }

    /// Record the author of `from` as the author of its copy `to` in another
    /// chat. Nothing when it has none. The row is copied as it is, so an
    /// author kind of a later release stays what it was.
    pub fn copy_message_attribution(
        &self,
        from: &str,
        to: &str,
        to_chat_session_id: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO chat_attributions ({COLS}, created_at)
                 SELECT ?3, action, ?2, tool_use_id, {AUTHOR_COLS}, created_at
                   FROM chat_attributions WHERE message_id = ?1"
            ),
            params![from, to, to_chat_session_id],
        )?;
        Ok(())
    }

    /// Record the answers and verdicts of a chat, up to the message
    /// `last_message_id`, in another one. Their keys name the chat they came
    /// from: a tool call of the new chat may have the same id, and its answer
    /// has its own author.
    pub fn copy_tool_attributions(
        &self,
        from_chat_session_id: &str,
        to_chat_session_id: &str,
        last_message_id: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO chat_attributions ({COLS}, created_at)
                 SELECT ?2, action, NULL, 'fork:' || ?1 || ':' || tool_use_id, {AUTHOR_COLS},
                        created_at
                   FROM chat_attributions
                  WHERE chat_session_id = ?1 AND tool_use_id IS NOT NULL AND action <> 'rename'
                    AND created_at <= (SELECT created_at FROM chat_messages WHERE id = ?3)
                  ORDER BY id"
            ),
            params![from_chat_session_id, to_chat_session_id, last_message_id],
        )?;
        Ok(())
    }
}
