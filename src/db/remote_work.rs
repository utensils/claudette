//! Rows of `remote_work`: what remote people started, and asking for its
//! stop when they lose access. The rules: `crate::remote_work`.
//!
//! The `*_in` functions run inside the caller's IMMEDIATE transaction.

use rusqlite::{Connection, OptionalExtension, params};

use super::factory::starter_ops::{LOST_ACCESS_SQL, pause_factories_without_access_in};
use super::{Database, retry_on_busy};
use crate::factory::starter::Starter;
use crate::remote_work::{
    NO_ACCESS_MESSAGE, PairedSessions, ROUTINE_NOT_THE_AGENTS_MESSAGE, ROUTINE_STARTER_REMOVED,
    ROUTINE_STARTER_REMOVED_BODY, Removed, StartedBy, Work,
};
use crate::scheduling::ScheduledTask;

/// Rows as they were at one moment. One that was written again since is not
/// among them any more.
#[derive(Debug, Default)]
pub struct Rows(Vec<(i64, String)>);

impl Rows {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn remove(&mut self, others: &Self) {
        self.0.retain(|row| !others.0.contains(row));
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

/// The identity columns of a row, in table order from `kind`.
type Identity<'a> = [&'a str; 5];

/// `None` for the machine's owner, whose work has no rows.
fn identity(starter: &Starter) -> Option<Identity<'_>> {
    match starter {
        Starter::Local | Starter::OwnDevice { .. } => None,
        Starter::PairedDevice { session_id } => Some(["paired_device", "", "", "", session_id]),
        Starter::Person(p) => Some([
            "person",
            &p.relay_origin,
            &p.account_id,
            &p.account_fingerprint,
            "",
        ]),
    }
}

/// The condition that row `s` is `(work, work_id, host, identity...)`.
const THIS_ROW_SQL: &str = "work = ?1 AND work_id = ?2 AND host = ?3 AND kind = ?4
    AND relay_origin = ?5 AND account_id = ?6 AND account_fingerprint = ?7 AND device_id = ?8";

fn insert_in(
    conn: &Connection,
    work: &Work,
    host: &str,
    [kind, origin, account, fingerprint, device]: Identity<'_>,
    confirmed: bool,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO remote_work
           (work, work_id, host, kind, relay_origin, account_id, account_fingerprint,
            device_id, confirmed, started_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT DO UPDATE SET
           confirmed = MAX(confirmed, excluded.confirmed), started_at = excluded.started_at,
           stop_requested_at = NULL",
        params![
            work.kind(),
            work.id(),
            host,
            kind,
            origin,
            account,
            fingerprint,
            device,
            confirmed,
            now()
        ],
    )?;
    Ok(())
}

/// Whether anybody who started `work` has lost access.
fn starter_lost_access_in(conn: &Connection, work: &Work) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM remote_work s
              WHERE s.work = ?1 AND s.work_id = ?2 AND {LOST_ACCESS_SQL})"
        ),
        [work.kind(), work.id()],
        |r| r.get(0),
    )
}

/// Host and identity of each of those whose routine it is.
fn routine_starters_in(conn: &Connection, id: &str) -> rusqlite::Result<Vec<[String; 6]>> {
    conn.prepare(
        "SELECT host, kind, relay_origin, account_id, account_fingerprint, device_id
           FROM remote_work WHERE work = 'routine' AND work_id = ?1",
    )?
    .query_map([id], |r| {
        Ok([
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
        ])
    })?
    .collect()
}

/// The rows of `work`, whoever's: the owner has it now.
fn forget_in(conn: &Connection, work: &Work) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM remote_work WHERE work = ?1 AND work_id = ?2",
        [work.kind(), work.id()],
    )?;
    if let Work::Chat(chat) = work {
        conn.execute(
            "DELETE FROM remote_work WHERE work = 'run' AND work_id IN
               (SELECT id FROM factory_runs WHERE chat_session_id = ?1)",
            [chat],
        )?;
    }
    Ok(())
}

/// Give `to` the rows `from` has.
fn inherit_in(conn: &Connection, from: &Work, to: &Work, confirmed: bool) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO remote_work
           (work, work_id, host, kind, relay_origin, account_id, account_fingerprint,
            device_id, confirmed, started_at)
         SELECT ?3, ?4, host, kind, relay_origin, account_id, account_fingerprint,
                device_id, ?6, ?5
           FROM remote_work WHERE work = ?1 AND work_id = ?2
         ON CONFLICT DO UPDATE SET started_at = excluded.started_at",
        params![from.kind(), from.id(), to.kind(), to.id(), now(), confirmed],
    )?;
    Ok(())
}

/// That a row is of one of those whose routine `?1` is.
const OF_ROUTINE_SQL: &str = "(kind, relay_origin, account_id, account_fingerprint, device_id) IN
    (SELECT kind, relay_origin, account_id, account_fingerprint, device_id
       FROM remote_work WHERE work = 'routine' AND work_id = ?1)";

/// Everything anybody without access started: ask for its stop, disable
/// their routines and pause their factories. Safe to repeat.
pub(in crate::db) fn remove_without_access_in(conn: &Connection) -> rusqlite::Result<Removed> {
    conn.execute(
        &format!(
            "UPDATE remote_work AS s SET stop_requested_at = ?1
             WHERE s.work <> 'routine' AND s.stop_requested_at IS NULL AND {LOST_ACCESS_SQL}"
        ),
        [now()],
    )?;
    // The scheduler's own spelling of a time, as `put_off` compares it.
    let stamp = crate::scheduling::utc_now_rfc3339();
    let routines = conn.execute(
        &format!(
            "UPDATE agent_scheduled_tasks
                SET enabled = 0, next_fire_at = NULL, disabled_reason = ?1, last_error = ?2,
                    updated_at = ?3
              WHERE enabled = 1 AND id IN
                (SELECT s.work_id FROM remote_work s WHERE s.work = 'routine' AND {LOST_ACCESS_SQL})"
        ),
        params![ROUTINE_STARTER_REMOVED, ROUTINE_STARTER_REMOVED_BODY, stamp],
    )?;
    Ok(Removed {
        factories: pause_factories_without_access_in(conn)?,
        routines,
    })
}

/// The owner replaced `account_id`'s identity with `new_fingerprint`, which
/// they compared: every other one they knew has no access any more.
pub(in crate::db) fn replace_identity_in(
    conn: &Connection,
    relay_origin: &str,
    account_id: &str,
    new_fingerprint: &str,
) -> rusqlite::Result<Removed> {
    conn.execute(
        "INSERT OR IGNORE INTO relay_replaced_identities
           (relay_origin, account_id, account_fingerprint, replaced_at)
         SELECT ?1, ?2, account_fingerprint, ?4 FROM (
             SELECT relay_origin, account_id, account_fingerprint FROM relay_person_grants
             UNION SELECT relay_origin, account_id, account_fingerprint FROM remote_work
             UNION SELECT relay_origin, account_id, account_fingerprint FROM factory_starters)
          WHERE relay_origin = ?1 AND account_id = ?2
            AND account_fingerprint IS NOT NULL AND account_fingerprint <> ?3",
        params![relay_origin, account_id, new_fingerprint, now()],
    )?;
    conn.execute(
        "DELETE FROM relay_replaced_identities
          WHERE relay_origin = ?1 AND account_id = ?2 AND account_fingerprint = ?3",
        [relay_origin, account_id, new_fingerprint],
    )?;
    remove_without_access_in(conn)
}

impl Database {
    /// Before `starter`'s prompt goes to a chat: write its row, unless they
    /// have no access any more (`false`: nothing is written).
    pub fn begin_remote_chat(
        &self,
        host: &str,
        chat_session_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<bool> {
        self.record_remote_work(
            host,
            &Work::Chat(chat_session_id.to_string()),
            starter,
            false,
        )
    }

    /// The message of [`Self::begin_remote_chat`] is about to be saved, in its
    /// turn: the row counts from now, and is back if the owner took the chat
    /// over while the message waited. A stop that is asked for stays so.
    /// `false`: their access is gone, and nothing is written.
    pub fn save_remote_chat(
        &self,
        host: &str,
        chat_session_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<bool> {
        let Some(id) = identity(starter) else {
            return Ok(true);
        };
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let at = now();
            let row = params![
                "chat",
                chat_session_id,
                host,
                id[0],
                id[1],
                id[2],
                id[3],
                id[4],
                at
            ];
            tx.execute(
                "INSERT INTO remote_work
                   (work, work_id, host, kind, relay_origin, account_id, account_fingerprint,
                    device_id, confirmed, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)
                 ON CONFLICT DO UPDATE SET started_at = excluded.started_at",
                row,
            )?;
            let lost: bool = tx.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM remote_work s
                      WHERE {THIS_ROW_SQL} AND {LOST_ACCESS_SQL})"
                ),
                &row[..8],
                |r| r.get(0),
            )?;
            if !lost {
                tx.commit()?;
            }
            Ok(!lost)
        })
    }

    /// The rows of a chat and of the factory runs in it.
    pub fn chat_rows(&self, chat_session_id: &str) -> rusqlite::Result<Rows> {
        self.rows(
            "(work = 'chat' AND work_id = ?1) OR (work = 'run' AND work_id IN
               (SELECT id FROM factory_runs WHERE chat_session_id = ?1))",
            [chat_session_id],
        )
    }

    fn rows(&self, which: &str, params: impl rusqlite::Params) -> rusqlite::Result<Rows> {
        self.conn
            .prepare(&format!(
                "SELECT rowid, started_at FROM remote_work WHERE {which}"
            ))?
            .query_map(params, |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()
            .map(Rows)
    }

    /// The machine's owner has what `rows` are about now. Work that was
    /// started since [`Self::chat_rows`] read them stays whose it is.
    pub fn take_over_rows(&self, rows: &Rows) -> rusqlite::Result<()> {
        self.delete_rows(rows, "1")
    }

    fn delete_rows(&self, rows: &Rows, only: &str) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            for (rowid, started_at) in &rows.0 {
                tx.execute(
                    &format!(
                        "DELETE FROM remote_work WHERE rowid = ?1 AND started_at = ?2 AND {only}"
                    ),
                    params![rowid, started_at],
                )?;
            }
            tx.commit()
        })
    }

    /// The prompt of [`Self::begin_remote_chat`] was delivered. `false`: its
    /// person was removed meanwhile, and the chat's stop is asked for. A
    /// chat the owner took over since has no row, and is left alone.
    pub fn confirm_remote_chat(
        &self,
        host: &str,
        chat_session_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<bool> {
        let Some(id) = identity(starter) else {
            return Ok(true);
        };
        let work = Work::Chat(chat_session_id.to_string());
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute(
                &format!("UPDATE remote_work SET confirmed = 1 WHERE {THIS_ROW_SQL}"),
                params![
                    work.kind(),
                    work.id(),
                    host,
                    id[0],
                    id[1],
                    id[2],
                    id[3],
                    id[4]
                ],
            )?;
            let lost = starter_lost_access_in(&tx, &work)?;
            if lost {
                remove_without_access_in(&tx)?;
            }
            tx.commit()?;
            Ok(!lost)
        })
    }

    /// The prompt was not delivered: drop its row, unless an earlier one of
    /// the same person was.
    pub fn abandon_remote_chat(
        &self,
        host: &str,
        chat_session_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<()> {
        let Some(id) = identity(starter) else {
            return Ok(());
        };
        retry_on_busy(|| {
            self.conn.execute(
                &format!("DELETE FROM remote_work WHERE {THIS_ROW_SQL} AND confirmed = 0"),
                params![
                    "chat",
                    chat_session_id,
                    host,
                    id[0],
                    id[1],
                    id[2],
                    id[3],
                    id[4]
                ],
            )
        })?;
        Ok(())
    }

    /// `starter` starts a factory run. `false`: they were removed meanwhile,
    /// and its stop is asked for.
    pub fn record_remote_run(
        &self,
        host: &str,
        run_id: &str,
        starter: &Starter,
    ) -> rusqlite::Result<bool> {
        self.record_remote_work(host, &Work::Run(run_id.to_string()), starter, true)
    }

    /// The next message of the chat is saved: the run that works there may
    /// have its prompt from now on.
    pub fn run_prompted(&self, chat_session_id: &str) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                "UPDATE remote_work SET confirmed = 1
                  WHERE work = 'run' AND confirmed = 0 AND work_id IN
                    (SELECT id FROM factory_runs WHERE chat_session_id = ?1
                        AND status IN ('queued', 'running', 'needs_attention'))",
                [chat_session_id],
            )
        })?;
        Ok(())
    }

    /// The run failed to start. Unless it may have had its prompt, nothing
    /// runs for whoever started it: an agent in its chat is somebody else's.
    pub fn abandon_remote_run(&self, run_id: &str) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                "DELETE FROM remote_work WHERE work = 'run' AND work_id = ?1 AND confirmed = 0",
                [run_id],
            )
        })?;
        Ok(())
    }

    fn record_remote_work(
        &self,
        host: &str,
        work: &Work,
        starter: &Starter,
        already_runs: bool,
    ) -> rusqlite::Result<bool> {
        let Some(id) = identity(starter) else {
            return Ok(true);
        };
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            insert_in(&tx, work, host, id, false)?;
            let lost = tx.query_row(
                &format!(
                    "SELECT EXISTS (SELECT 1 FROM remote_work s
                      WHERE {THIS_ROW_SQL} AND {LOST_ACCESS_SQL})"
                ),
                params![
                    work.kind(),
                    work.id(),
                    host,
                    id[0],
                    id[1],
                    id[2],
                    id[3],
                    id[4]
                ],
                |r| r.get(0),
            )?;
            if lost {
                if !already_runs {
                    return Ok(false);
                }
                remove_without_access_in(&tx)?;
            }
            tx.commit()?;
            Ok(!lost)
        })
    }

    /// The machine's owner prompted the chat: it, and the factory run it
    /// belongs to, are theirs.
    pub fn take_over_chat(&self, chat_session_id: &str) -> rusqlite::Result<()> {
        self.take_over_rows(&self.chat_rows(chat_session_id)?)
    }

    /// Create, edit or resume a routine or wake-up (`write`) for `by`, whose
    /// it is from then on. `existing` is the id of the one `write` changes. An
    /// agent leaves that to whoever has it, and gives a new one to those who
    /// prompted its chat. Refused, with nothing written, when any of them
    /// has no access.
    pub fn schedule_by(
        &self,
        host: &str,
        by: &StartedBy,
        existing: Option<&str>,
        write: impl FnOnce(&Database) -> Result<ScheduledTask, String>,
    ) -> Result<ScheduledTask, String> {
        let db = |e: rusqlite::Error| e.to_string();
        let tx = self.conn.unchecked_transaction().map_err(db)?;
        // Read first: enabling one again forgets its rows (a trigger).
        let had = existing
            .map(|id| routine_starters_in(&tx, id))
            .transpose()
            .map_err(db)?
            .unwrap_or_default();
        let task = write(self)?;
        let work = Work::Routine(task.id.clone());
        forget_in(&tx, &work).map_err(db)?;
        match by {
            StartedBy::Owner => {}
            StartedBy::Remote(starts) => {
                if let Some(id) = identity(&starts.starter) {
                    insert_in(&tx, &work, host, id, true).map_err(db)?;
                }
            }
            StartedBy::Agent { chat_session_id } => {
                for [host, id @ ..] in &had {
                    let id = id.each_ref().map(String::as_str);
                    insert_in(&tx, &work, host, id, true).map_err(db)?;
                }
                if let (None, Some(chat)) = (existing, chat_session_id) {
                    inherit_in(&tx, &Work::Chat(chat.clone()), &work, true).map_err(db)?;
                }
            }
        }
        if starter_lost_access_in(&tx, &work).map_err(db)? {
            return Err(match by {
                StartedBy::Agent { .. } => ROUTINE_NOT_THE_AGENTS_MESSAGE,
                _ => NO_ACCESS_MESSAGE,
            }
            .into());
        }
        tx.commit().map_err(db)?;
        Ok(task)
    }

    /// Before the scheduler sends a routine's prompt to a chat: the chat is
    /// now also of those whose routine it is. `false`, and nothing is
    /// written, when one of them has no access any more.
    pub fn begin_routine_chat(&self, routine_id: &str, chat: &str) -> rusqlite::Result<bool> {
        let routine = Work::Routine(routine_id.to_string());
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            if starter_lost_access_in(&tx, &routine)? {
                return Ok(false);
            }
            inherit_in(&tx, &routine, &Work::Chat(chat.to_string()), false)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// As [`Self::confirm_remote_chat`], for [`Self::begin_routine_chat`].
    pub fn confirm_routine_chat(&self, routine_id: &str, chat: &str) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            tx.execute(
                &format!(
                    "UPDATE remote_work SET confirmed = 1
                      WHERE work = 'chat' AND work_id = ?2 AND {OF_ROUTINE_SQL}"
                ),
                [routine_id, chat],
            )?;
            let lost = starter_lost_access_in(&tx, &Work::Chat(chat.to_string()))?;
            if lost {
                remove_without_access_in(&tx)?;
            }
            tx.commit()?;
            Ok(!lost)
        })
    }

    /// As [`Self::abandon_remote_chat`], for [`Self::begin_routine_chat`].
    pub fn abandon_routine_chat(&self, routine_id: &str, chat: &str) -> rusqlite::Result<()> {
        retry_on_busy(|| {
            self.conn.execute(
                &format!(
                    "DELETE FROM remote_work WHERE work = 'chat' AND work_id = ?2
                       AND confirmed = 0 AND {OF_ROUTINE_SQL}"
                ),
                [routine_id, chat],
            )
        })?;
        Ok(())
    }

    /// Whether the routine was set up by somebody who can be removed.
    pub fn routine_is_remote(&self, routine_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM remote_work WHERE work = 'routine' AND work_id = ?1)",
            [routine_id],
            |r| r.get(0),
        )
    }

    /// [`remove_without_access_in`] on its own: at start, for people whose
    /// grant went while a version ran that does not do this.
    pub fn remove_without_access(&self) -> rusqlite::Result<Removed> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let removed = remove_without_access_in(&tx)?;
            tx.commit()?;
            Ok(removed)
        })
    }

    /// `now` is what a config file holds. A session it held before and no
    /// longer does has ended, and what it started goes the way of a removed
    /// person's. Sessions this never saw in that file are left alone: they
    /// can be another file's.
    pub fn sync_paired_sessions(&self, now_held: &PairedSessions) -> rusqlite::Result<Removed> {
        let config = now_held.config.to_string_lossy();
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            for id in &now_held.session_ids {
                tx.execute(
                    "INSERT INTO paired_sessions (session_id, config) VALUES (?1, ?2)
                     ON CONFLICT DO UPDATE SET config = excluded.config, ended_at = NULL
                       WHERE config <> excluded.config OR ended_at IS NOT NULL",
                    params![id, config],
                )?;
            }
            let held = serde_json::to_string(&now_held.session_ids).unwrap_or_default();
            tx.execute(
                "UPDATE paired_sessions SET ended_at = ?2
                  WHERE config = ?1 AND ended_at IS NULL
                    AND session_id NOT IN (SELECT value FROM json_each(?3))",
                params![config, now(), held],
            )?;
            // Kept only while something still names it.
            tx.execute(
                "DELETE FROM paired_sessions WHERE ended_at < ?1
                   AND NOT EXISTS (SELECT 1 FROM remote_work w
                     WHERE w.kind = 'paired_device' AND w.device_id = paired_sessions.session_id)
                   AND NOT EXISTS (SELECT 1 FROM factory_starters f
                     WHERE f.kind = 'paired_device' AND f.device_id = paired_sessions.session_id)",
                [(chrono::Utc::now() - chrono::Duration::days(1))
                    .to_rfc3339_opts(chrono::SecondsFormat::Micros, true)],
            )?;
            let removed = remove_without_access_in(&tx)?;
            tx.commit()?;
            Ok(removed)
        })
    }

    /// Ask for the stop of `work` as far as it is `starter`'s, though they
    /// may keep their access (one of their devices was revoked).
    pub fn request_work_stop(
        &self,
        host: &str,
        work: &Work,
        starter: &Starter,
    ) -> rusqlite::Result<()> {
        let Some(id) = identity(starter) else {
            return Ok(());
        };
        retry_on_busy(|| {
            self.conn.execute(
                &format!(
                    "UPDATE remote_work SET stop_requested_at = COALESCE(stop_requested_at, ?9)
                      WHERE {THIS_ROW_SQL}"
                ),
                params![
                    work.kind(),
                    work.id(),
                    host,
                    id[0],
                    id[1],
                    id[2],
                    id[3],
                    id[4],
                    now()
                ],
            )
        })?;
        Ok(())
    }

    /// The work of `host` whose stop is asked for, oldest request first.
    pub fn requested_stops(&self, host: &str) -> rusqlite::Result<Vec<Work>> {
        let mut stmt = self.conn.prepare(
            "SELECT work, work_id FROM remote_work
              WHERE host = ?1 AND stop_requested_at IS NOT NULL
              GROUP BY work, work_id ORDER BY MIN(stop_requested_at), work DESC, work_id",
        )?;
        let rows = stmt.query_map([host], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut works = Vec::new();
        for row in rows {
            // A kind a later release added is left to it.
            match row? {
                (work, id) if work == "chat" => works.push(Work::Chat(id)),
                (work, id) if work == "run" => works.push(Work::Run(id)),
                _ => {}
            }
        }
        Ok(works)
    }

    /// Those of whose start of `work` the stop is asked for. None: not any
    /// more.
    pub fn asked_to_stop(&self, host: &str, work: &Work) -> rusqlite::Result<Rows> {
        self.rows(
            "work = ?1 AND work_id = ?2 AND host = ?3 AND stop_requested_at IS NOT NULL",
            [work.kind(), work.id(), host],
        )
    }

    /// What [`Self::asked_to_stop`] found was stopped. Whoever prompted the
    /// chat meanwhile, or was not to be stopped, keeps their row.
    pub fn remote_work_stopped(&self, asked: &Rows) -> rusqlite::Result<()> {
        self.delete_rows(asked, "stop_requested_at IS NOT NULL")
    }

    /// The sessions `config` was last seen to hold that have not ended.
    pub fn paired_sessions_of(&self, config: &std::path::Path) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare(
                "SELECT session_id FROM paired_sessions WHERE config = ?1 AND ended_at IS NULL",
            )?
            .query_map([config.to_string_lossy()], |r| r.get(0))?
            .collect()
    }

    /// Whether another run than `run_id` is at work in its chat now.
    pub fn another_run_is_in(&self, chat: &str, run_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM factory_runs
              WHERE chat_session_id = ?1 AND id <> ?2
                AND status IN ('queued', 'running', 'needs_attention'))",
            [chat, run_id],
            |r| r.get(0),
        )
    }

    /// The chat a factory run works in.
    pub fn run_chat(&self, run_id: &str) -> rusqlite::Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT chat_session_id FROM factory_runs WHERE id = ?1",
                [run_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }
}
