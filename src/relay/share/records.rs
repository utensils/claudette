//! The local rows behind sharing (#1282): share threads and the items
//! posted for them (`relay_shares`, `relay_share_items`), and the replay
//! records of received items (`relay_mailbox_seen`). Plain SQL; the rules
//! live in [`super::sending`] and [`super::incoming`].
//!
//! `share_id` and `item_id` never leave this module towards the UI: the
//! rows the UI sees carry the local handles only.

use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::db::Database;

/// Who a share thread is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShareTarget {
    /// This account's other desktops.
    OwnDevices,
    /// One person's desktops.
    Person {
        #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
        account_id: Uuid,
    },
    /// The eligible members of a team, at send time.
    Team {
        #[serde(serialize_with = "crate::relay::encoding::serialize_uuid")]
        team_id: Uuid,
    },
}

impl ShareTarget {
    fn columns(&self) -> (&'static str, String) {
        match self {
            Self::OwnDevices => ("own_devices", String::new()),
            Self::Person { account_id } => ("person", account_id.to_string()),
            Self::Team { team_id } => ("team", team_id.to_string()),
        }
    }

    fn from_columns(kind: &str, id: &str) -> Option<Self> {
        match kind {
            "own_devices" => Some(Self::OwnDevices),
            "person" => Uuid::parse_str(id)
                .ok()
                .map(|account_id| Self::Person { account_id }),
            "team" => Uuid::parse_str(id)
                .ok()
                .map(|team_id| Self::Team { team_id }),
            _ => None,
        }
    }
}

/// A share thread: its local handle and its `share_id`.
#[derive(Clone)]
pub(crate) struct Thread {
    pub id: String,
    pub share_id: Uuid,
}

/// The thread for this document and audience, made on first use with a
/// fresh random `share_id` (§21.1). Never the local document id (D81).
pub(crate) fn thread_for(
    db: &Database,
    origin: &str,
    account: Uuid,
    document_id: &str,
    target: &ShareTarget,
) -> rusqlite::Result<Thread> {
    let (kind, target_id) = target.columns();
    let fresh = Thread {
        id: Uuid::new_v4().to_string(),
        share_id: Uuid::new_v4(),
    };
    db.relay_shares_conn().execute(
        "INSERT INTO relay_shares (id, relay_origin, account_id, share_id, document_id,
             target_kind, target_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (relay_origin, account_id, document_id, target_kind, target_id) DO NOTHING",
        params![
            fresh.id,
            origin,
            account.to_string(),
            fresh.share_id.to_string(),
            document_id,
            kind,
            target_id
        ],
    )?;
    db.relay_shares_conn().query_row(
        "SELECT id, share_id FROM relay_shares
         WHERE relay_origin = ?1 AND account_id = ?2 AND document_id = ?3
           AND target_kind = ?4 AND target_id = ?5",
        params![origin, account.to_string(), document_id, kind, target_id],
        |r| {
            let share: String = r.get(1)?;
            Ok(Thread {
                id: r.get(0)?,
                share_id: Uuid::parse_str(&share).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        e.into(),
                    )
                })?,
            })
        },
    )
}

/// An item about to be posted.
pub(crate) struct NewItem<'a> {
    pub origin: &'a str,
    pub item_id: Uuid,
    pub thread: &'a str,
    pub send_id: &'a str,
    pub doc_version: u32,
    pub recipients: usize,
    pub created_at: u64,
    pub expires_at: u64,
}

pub(crate) fn insert_item(db: &Database, item: &NewItem<'_>) -> rusqlite::Result<()> {
    db.relay_shares_conn().execute(
        "INSERT INTO relay_share_items (item_id, relay_origin, share_ref, send_id, doc_version,
             recipients, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            item.item_id.to_string(),
            item.origin,
            item.thread,
            item.send_id,
            item.doc_version,
            item.recipients as i64,
            item.created_at as i64,
            item.expires_at as i64,
        ],
    )?;
    Ok(())
}

/// The states an item may move to `state` from. An item only moves
/// forward: `posting` to `posted`, `failed` or `withdrawn`, and `posted`
/// to `withdrawn`. A `withdrawn` or `failed` item never comes back, so a
/// late answer to a post cannot undo a withdraw.
fn from_states(state: &str) -> &'static [&'static str] {
    match state {
        "posted" | "failed" => &["posting"],
        "withdrawn" => &["posting", "posted"],
        _ => &[],
    }
}

/// Move an item to `state` if [`from_states`] allows it. Returns whether
/// it moved.
pub(crate) fn set_item_state(
    db: &Database,
    origin: &str,
    item_id: &Uuid,
    state: &str,
) -> rusqlite::Result<bool> {
    let from = from_states(state);
    let n = db.relay_shares_conn().execute(
        "UPDATE relay_share_items SET state = ?3
         WHERE relay_origin = ?1 AND item_id = ?2 AND state IN (?4, ?5)",
        params![
            origin,
            item_id.to_string(),
            state,
            from.first().copied().unwrap_or(""),
            from.get(1).copied().unwrap_or(""),
        ],
    )?;
    Ok(n == 1)
}

/// The items of one send on `origin` that may still be stored on the
/// relay, for a withdraw.
pub(crate) fn live_items_of_send(
    db: &Database,
    origin: &str,
    account: Uuid,
    send_id: &str,
) -> rusqlite::Result<Vec<Uuid>> {
    let mut stmt = db.relay_shares_conn().prepare(
        "SELECT i.item_id FROM relay_share_items i
         JOIN relay_shares s ON s.id = i.share_ref
         WHERE i.relay_origin = ?1 AND s.account_id = ?2 AND i.send_id = ?3
           AND i.state IN ('posting', 'posted')",
    )?;
    let rows = stmt.query_map(params![origin, account.to_string(), send_id], |r| {
        r.get::<_, String>(0)
    })?;
    let mut out = Vec::new();
    for r in rows {
        let r: String = r?;
        if let Ok(id) = Uuid::parse_str(&r) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Whether `send_id` names a send of this account on `origin`.
pub(crate) fn send_exists(
    db: &Database,
    origin: &str,
    account: Uuid,
    send_id: &str,
) -> rusqlite::Result<bool> {
    db.relay_shares_conn().query_row(
        "SELECT EXISTS (SELECT 1 FROM relay_share_items i JOIN relay_shares s ON s.id = i.share_ref
             WHERE i.relay_origin = ?1 AND s.account_id = ?2 AND i.send_id = ?3)",
        params![origin, account.to_string(), send_id],
        |r| r.get(0),
    )
}

/// One send as the UI lists it: one document version to one audience,
/// possibly several items. No share or item id.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SendRow {
    /// The local handle `relay_doc_withdraw` takes.
    pub send_id: String,
    /// The local handle of the share thread.
    pub share: String,
    /// The local document this was shared from.
    pub document_id: String,
    pub version: u32,
    pub target: ShareTarget,
    pub recipients: u64,
    /// Milliseconds since the epoch.
    pub created_at: u64,
    pub expires_at: u64,
    /// `posted` (an item is stored on the relay), `unconfirmed` (a post
    /// got no clear answer: an item may be stored, so withdraw it to be
    /// sure), `withdrawn`, or `failed` (no item of the send was stored).
    pub state: String,
    #[serde(skip)]
    pub(crate) item_ids: Vec<Uuid>,
}

/// This account's sends on `origin`, newest first.
pub(crate) fn list_sends(
    db: &Database,
    origin: &str,
    account: Uuid,
) -> rusqlite::Result<Vec<SendRow>> {
    let mut stmt = db.relay_shares_conn().prepare(
        "SELECT i.send_id, s.id, s.document_id, i.doc_version, s.target_kind, s.target_id,
                i.recipients, i.created_at, i.expires_at, i.state, i.item_id
         FROM relay_share_items i JOIN relay_shares s ON s.id = i.share_ref
         WHERE i.relay_origin = ?1 AND s.account_id = ?2
         ORDER BY i.created_at DESC, i.send_id, i.item_id",
    )?;
    let rows = stmt.query_map(params![origin, account.to_string()], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, u32>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, i64>(6)?,
            r.get::<_, i64>(7)?,
            r.get::<_, i64>(8)?,
            r.get::<_, String>(9)?,
            r.get::<_, String>(10)?,
        ))
    })?;
    // One send's items in order, merged after: (row, its items' states
    // and recipient counts).
    let mut out: Vec<(SendRow, Vec<(String, u64)>)> = Vec::new();
    for row in rows {
        let (send, share, doc, version, kind, tid, n, created, expires, state, item) = row?;
        let Some(target) = ShareTarget::from_columns(&kind, &tid) else {
            continue;
        };
        let item = Uuid::parse_str(&item).ok();
        let n = n.max(0) as u64;
        if let Some((existing, items)) = out.iter_mut().find(|(s, _)| s.send_id == send) {
            existing.item_ids.extend(item);
            items.push((state, n));
            continue;
        }
        out.push((
            SendRow {
                send_id: send,
                share,
                document_id: doc,
                version,
                target,
                recipients: 0,
                created_at: created.max(0) as u64,
                expires_at: expires.max(0) as u64,
                state: String::new(),
                item_ids: item.into_iter().collect(),
            },
            vec![(state, n)],
        ));
    }
    Ok(out
        .into_iter()
        .map(|(mut row, items)| {
            (row.state, row.recipients) = merge_states(&items);
            row
        })
        .collect())
}

/// A send's state and recipient count from its items' (state, recipients).
/// A `failed` item (refused, or resealed without the devices the relay
/// named) counts only when every item failed: its devices are in another
/// item or were missed.
fn merge_states(items: &[(String, u64)]) -> (String, u64) {
    let live: Vec<&(String, u64)> = items.iter().filter(|(s, _)| s != "failed").collect();
    if live.is_empty() {
        let n = items.iter().map(|(_, n)| *n).max().unwrap_or(0);
        return ("failed".into(), n);
    }
    let n = live.iter().map(|(_, n)| *n).sum();
    let has = |want: &str| live.iter().any(|(s, _)| s == want);
    let state = if has("posted") {
        "posted"
    } else if has("posting") {
        "unconfirmed"
    } else {
        "withdrawn"
    };
    (state.into(), n)
}

/// Whether `item_id` on `origin` has an unexpired replay record.
pub(crate) fn seen(
    db: &Database,
    origin: &str,
    item_id: &Uuid,
    now_ms: u64,
) -> rusqlite::Result<bool> {
    db.relay_shares_conn()
        .query_row(
            "SELECT retain_until FROM relay_mailbox_seen WHERE relay_origin = ?1 AND item_id = ?2",
            params![origin, item_id.to_string()],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map(|until| until.is_some_and(|u| u >= 0 && u as u64 >= now_ms))
}

/// Record an item as dropped (§21.9), kept until `retain_until`.
pub(crate) fn record_seen(
    db: &Database,
    origin: &str,
    item_id: &Uuid,
    retain_until: u64,
) -> rusqlite::Result<()> {
    db.relay_shares_conn().execute(
        "INSERT INTO relay_mailbox_seen (relay_origin, item_id, retain_until) VALUES (?1, ?2, ?3)
         ON CONFLICT (relay_origin, item_id)
         DO UPDATE SET retain_until = MAX(retain_until, excluded.retain_until)",
        params![origin, item_id.to_string(), retain_until as i64],
    )?;
    Ok(())
}

/// The expiry sweep: replay records past `retain_until`, and records of
/// items that expired on the relay more than a day ago (the relay holds
/// none of them any more). Share threads stay, so a later version reuses
/// its `share_id` (D80). Received documents stay until the user deletes
/// them (D81). Returns how many rows went.
pub(crate) fn sweep_expired(db: &Database, now_ms: u64) -> rusqlite::Result<usize> {
    let seen = db.relay_shares_conn().execute(
        "DELETE FROM relay_mailbox_seen WHERE retain_until < ?1",
        [now_ms as i64],
    )?;
    let items = db.relay_shares_conn().execute(
        "DELETE FROM relay_share_items WHERE expires_at < ?1",
        [now_ms.saturating_sub(24 * 60 * 60 * 1000) as i64],
    )?;
    Ok(seen + items)
}

#[cfg(test)]
mod tests {
    use super::merge_states;

    fn merge(items: &[(&str, u64)]) -> (String, u64) {
        let items: Vec<(String, u64)> = items.iter().map(|(s, n)| (s.to_string(), *n)).collect();
        merge_states(&items)
    }

    #[test]
    fn a_failed_item_counts_only_when_every_item_failed() {
        assert_eq!(merge(&[("failed", 3), ("posted", 2)]), ("posted".into(), 2));
        assert_eq!(
            merge(&[("failed", 3), ("withdrawn", 2)]),
            ("withdrawn".into(), 2)
        );
        assert_eq!(merge(&[("failed", 3), ("failed", 1)]), ("failed".into(), 3));
        assert_eq!(merge(&[("posted", 2), ("posted", 1)]), ("posted".into(), 3));
    }

    #[test]
    fn posted_wins_then_unconfirmed_then_withdrawn() {
        assert_eq!(
            merge(&[("posting", 1), ("posted", 1)]),
            ("posted".into(), 2)
        );
        assert_eq!(
            merge(&[("posting", 1), ("withdrawn", 1)]),
            ("unconfirmed".into(), 2)
        );
        assert_eq!(merge(&[("withdrawn", 1)]), ("withdrawn".into(), 1));
    }
}
