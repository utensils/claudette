//! Who started each factory (`factory_starters`), and pausing the
//! factories of a person who lost the whole machine (#1210, D102). Policy
//! and why it is safe under races: `crate::factory::starter`.
//!
//! The `*_in` functions run inside the caller's IMMEDIATE transaction.

use rusqlite::{Connection, OptionalExtension, params};

use super::ops::{change_status_in, get_factory_in};
use super::{insert_event_in, now};
use crate::db::{Database, retry_on_busy};
use crate::factory::outcome::FactoryStatusOutcome;
use crate::factory::starter::{
    PersonKey, ResumedBy, STARTER_REMOVED, STARTER_REMOVED_BODY, Starter,
};
use crate::model::{FactoryEventKind, FactoryStatus};

/// Whether `s` (a `factory_starters` or `remote_work` row) is of somebody who
/// was removed: a person whose grant does not give the identity that started
/// the work the whole machine now, or who has another identity since, or a
/// paired device that is no longer paired. The role is left out on purpose:
/// lowering an Owner pauses nothing (D102).
pub(in crate::db) const LOST_ACCESS_SQL: &str = "((s.kind = 'person' AND (NOT EXISTS (
    SELECT 1 FROM relay_person_grants g
     WHERE g.relay_origin = s.relay_origin AND g.account_id = s.account_id
       AND g.account_fingerprint = s.account_fingerprint AND g.whole_machine = 1)
    OR EXISTS (SELECT 1 FROM relay_replaced_identities i
     WHERE i.relay_origin = s.relay_origin AND i.account_id = s.account_id
       AND i.account_fingerprint = s.account_fingerprint)))
  OR (s.kind = 'paired_device' AND EXISTS (SELECT 1 FROM paired_sessions p
     WHERE p.session_id = s.device_id AND p.ended_at IS NOT NULL)))";

fn starter_lost_access_in(conn: &Connection, factory_id: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM factory_starters s
              WHERE s.factory_id = ?1 AND {LOST_ACCESS_SQL})"
        ),
        [factory_id],
        |r| r.get(0),
    )
}

/// Store `starter` as `factory_id`'s, replacing any other. Returns whether
/// they have access now; on `false` the caller must drop the transaction.
pub(in crate::db) fn record_starter_in(
    conn: &Connection,
    factory_id: &str,
    starter: &Starter,
) -> rusqlite::Result<bool> {
    let (kind, person, device): (_, Option<&PersonKey>, Option<&str>) = match starter {
        Starter::Local => ("local", None, None),
        Starter::PairedDevice { session_id } => ("paired_device", None, Some(session_id)),
        Starter::OwnDevice { device_id } => ("own_device", None, Some(device_id)),
        Starter::Person(p) => ("person", Some(p), None),
    };
    conn.execute(
        "INSERT OR REPLACE INTO factory_starters
           (factory_id, kind, relay_origin, account_id, account_fingerprint, device_id, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            factory_id,
            kind,
            person.map(|p| &p.relay_origin),
            person.map(|p| &p.account_id),
            person.map(|p| &p.account_fingerprint),
            device,
            now(),
        ],
    )?;
    Ok(!starter_lost_access_in(conn, factory_id)?)
}

/// Pause every active factory whose latest starter was removed, after an
/// access changed in the same transaction. Returns their ids. Reads and
/// writes no more of a factory than its status, so one that cannot be read
/// never blocks a removal.
pub(in crate::db) fn pause_factories_without_access_in(
    conn: &Connection,
) -> rusqlite::Result<Vec<String>> {
    let ids: Vec<String> = conn
        .prepare(&format!(
            "SELECT f.id FROM factories f JOIN factory_starters s ON s.factory_id = f.id
             WHERE f.status = 'active' AND {LOST_ACCESS_SQL}
             ORDER BY f.created_at, f.id"
        ))?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &ids {
        conn.execute(
            "UPDATE factories SET status = 'paused', updated_at = ?2 WHERE id = ?1",
            params![id, now()],
        )?;
        insert_event_in(
            conn,
            id,
            None,
            None,
            FactoryEventKind::Note,
            STARTER_REMOVED_BODY,
            Some(&serde_json::json!({
                "event": "factory_status_changed",
                "from": "active",
                "to": "paused",
                "reason": STARTER_REMOVED,
            })),
        )?;
    }
    Ok(ids)
}

impl Database {
    /// `paused` -> `active` on behalf of `by`: record the starter (an agent
    /// keeps the stored one), check they have access, change the status and
    /// write its note, all in one transaction. A refusal writes nothing.
    pub(crate) fn resume_factory_by(
        &self,
        factory_id: &str,
        by: &ResumedBy,
    ) -> rusqlite::Result<FactoryStatusOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(current) = get_factory_in(&tx, factory_id)? else {
                return Ok(FactoryStatusOutcome::NotFound);
            };
            if current.status != FactoryStatus::Paused {
                return Ok(FactoryStatusOutcome::Unchanged(current));
            }
            let kept = match by {
                ResumedBy::Starter(_) => None,
                ResumedBy::Agent if starter_lost_access_in(&tx, factory_id)? => {
                    return Ok(FactoryStatusOutcome::StarterWithoutAccess);
                }
                ResumedBy::Agent => self.factory_starter(factory_id)?,
            };
            // Becoming active forgets the stored starter (a trigger, for
            // versions that do not write one), so it is written after that.
            let changed = change_status_in(&tx, factory_id, current.status, FactoryStatus::Active)?;
            let starter = match by {
                ResumedBy::Starter(starter) => Some(starter),
                ResumedBy::Agent => kept.as_ref(),
            };
            if let Some(starter) = starter
                && !record_starter_in(&tx, factory_id, starter)?
            {
                return Ok(FactoryStatusOutcome::StarterWithoutAccess);
            }
            tx.commit()?;
            Ok(FactoryStatusOutcome::Changed(changed))
        })
    }

    /// The stored starter. `None`: none is known, or a kind this build does
    /// not know.
    pub fn factory_starter(&self, factory_id: &str) -> rusqlite::Result<Option<Starter>> {
        let row = self
            .conn
            .query_row(
                "SELECT kind, relay_origin, account_id, account_fingerprint, device_id
                 FROM factory_starters WHERE factory_id = ?1",
                [factory_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|row| match row {
            (kind, None, None, None, None) if kind == "local" => Some(Starter::Local),
            (kind, None, None, None, Some(id)) if kind == "paired_device" => {
                Some(Starter::PairedDevice { session_id: id })
            }
            (kind, None, None, None, Some(id)) if kind == "own_device" => {
                Some(Starter::OwnDevice { device_id: id })
            }
            (kind, Some(relay_origin), Some(account_id), Some(account_fingerprint), None)
                if kind == "person" =>
            {
                Some(Starter::Person(PersonKey {
                    relay_origin,
                    account_id,
                    account_fingerprint,
                }))
            }
            _ => None,
        }))
    }

    /// `data.reason` of the factory's newest status-change note.
    pub(crate) fn latest_factory_status_reason(
        &self,
        factory_id: &str,
    ) -> rusqlite::Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(data_json, '$.reason') FROM factory_events
                 WHERE factory_id = ?1 AND kind = 'note'
                   AND json_extract(data_json, '$.event') = 'factory_status_changed'
                 ORDER BY id DESC LIMIT 1",
                [factory_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}
