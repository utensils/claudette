//! Relay path counter storage on `Database` (issue #1130).
//!
//! Plain rows only: the counting lives in `crate::relay::path_stats`.
//! Counts and durations only; no device, account, name or address.
//! Every write prunes to the retention cap, so the tables stay small.

use rusqlite::params;

use super::Database;
use crate::model::{
    RelayPathKind, RelayPathStats, RelayPathTotals, RelaySessionSide, RelayStatsRetention,
    RelayUpgradeTotals,
};

/// Rows untouched for this many days are deleted.
pub const RELAY_STATS_RETENTION_DAYS: u32 = 90;
/// At most this many sessions are kept, newest first.
pub const RELAY_STATS_MAX_SESSIONS: u32 = 5_000;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// Time and bytes on one path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayPathUsage {
    pub duration_ms: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
}

impl RelayPathUsage {
    pub fn is_zero(&self) -> bool {
        self.duration_ms == 0 && self.bytes_in == 0 && self.bytes_out == 0
    }
}

/// What one flush of a session's counters adds to its row: every count
/// here is new since the previous flush.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayPathDelta {
    /// The row's own random id (never the logical session id; a resume
    /// keeps it).
    pub session_id: String,
    pub side: RelaySessionSide,
    pub started_at_ms: u64,
    /// When this flush was taken.
    pub at_ms: u64,
    /// The session ended with this flush.
    pub ended: bool,
    /// The path the session is on, or was last on.
    pub last_path: RelayPathKind,
    /// Indexed by [`RelayPathKind::index`].
    pub paths: [RelayPathUsage; 3],
    pub upgrade_offers: u64,
    pub upgrade_attempts: u64,
    pub upgrade_successes: u64,
    pub upgrade_failures: u64,
    pub fallbacks: u64,
}

fn to_sql(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

fn from_sql(v: Option<i64>) -> u64 {
    v.and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
}

impl Database {
    /// Add each delta to its session's row, then prune to the retention
    /// cap as of `now_ms`. One transaction.
    pub fn relay_path_record(
        &self,
        deltas: &[RelayPathDelta],
        now_ms: u64,
    ) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        for d in deltas {
            tx.execute(
                "INSERT INTO relay_path_sessions
                    (session_id, side, started_at_ms, updated_at_ms, ended_at_ms, last_path,
                     upgrade_offers, upgrade_attempts, upgrade_successes, upgrade_failures,
                     fallbacks)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT (side, session_id) DO UPDATE SET
                    updated_at_ms     = excluded.updated_at_ms,
                    ended_at_ms       = COALESCE(excluded.ended_at_ms, ended_at_ms),
                    last_path         = excluded.last_path,
                    upgrade_offers    = upgrade_offers + excluded.upgrade_offers,
                    upgrade_attempts  = upgrade_attempts + excluded.upgrade_attempts,
                    upgrade_successes = upgrade_successes + excluded.upgrade_successes,
                    upgrade_failures  = upgrade_failures + excluded.upgrade_failures,
                    fallbacks         = fallbacks + excluded.fallbacks",
                params![
                    d.session_id,
                    d.side.as_str(),
                    to_sql(d.started_at_ms),
                    to_sql(d.at_ms),
                    d.ended.then(|| to_sql(d.at_ms)),
                    d.last_path.as_str(),
                    to_sql(d.upgrade_offers),
                    to_sql(d.upgrade_attempts),
                    to_sql(d.upgrade_successes),
                    to_sql(d.upgrade_failures),
                    to_sql(d.fallbacks),
                ],
            )?;
            let row: i64 = tx.query_row(
                "SELECT id FROM relay_path_sessions WHERE side = ?1 AND session_id = ?2",
                params![d.side.as_str(), d.session_id],
                |r| r.get(0),
            )?;
            for kind in RelayPathKind::ALL {
                let u = d.paths[kind.index()];
                if u.is_zero() {
                    continue;
                }
                tx.execute(
                    "INSERT INTO relay_path_usage (session_row, path, duration_ms, bytes_in, bytes_out)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (session_row, path) DO UPDATE SET
                        duration_ms = duration_ms + excluded.duration_ms,
                        bytes_in    = bytes_in + excluded.bytes_in,
                        bytes_out   = bytes_out + excluded.bytes_out",
                    params![
                        row,
                        kind.as_str(),
                        to_sql(u.duration_ms),
                        to_sql(u.bytes_in),
                        to_sql(u.bytes_out),
                    ],
                )?;
            }
        }
        prune(&tx, now_ms)?;
        tx.commit()
    }

    /// Delete what is past the retention cap as of `now_ms`.
    pub fn relay_path_prune(&self, now_ms: u64) -> Result<(), rusqlite::Error> {
        let tx = self.conn.unchecked_transaction()?;
        prune(&tx, now_ms)?;
        tx.commit()
    }

    /// Totals over every kept session.
    pub fn relay_path_stats(&self) -> Result<RelayPathStats, rusqlite::Error> {
        let (sessions, host, guest, since, offers, attempts, successes, failures, fallbacks) =
            self.conn.query_row(
                "SELECT COUNT(*),
                        SUM(side = 'host'),
                        SUM(side = 'guest'),
                        MIN(started_at_ms),
                        SUM(upgrade_offers),
                        SUM(upgrade_attempts),
                        SUM(upgrade_successes),
                        SUM(upgrade_failures),
                        SUM(fallbacks)
                 FROM relay_path_sessions",
                [],
                |r| {
                    Ok((
                        from_sql(r.get(0)?),
                        from_sql(r.get(1)?),
                        from_sql(r.get(2)?),
                        r.get::<_, Option<i64>>(3)?,
                        from_sql(r.get(4)?),
                        from_sql(r.get(5)?),
                        from_sql(r.get(6)?),
                        from_sql(r.get(7)?),
                        from_sql(r.get(8)?),
                    ))
                },
            )?;
        let mut paths: Vec<RelayPathTotals> = RelayPathKind::ALL
            .iter()
            .map(|&path| RelayPathTotals {
                path,
                sessions: 0,
                duration_ms: 0,
                bytes_in: 0,
                bytes_out: 0,
            })
            .collect();
        let mut stmt = self.conn.prepare(
            "SELECT path, COUNT(*), SUM(duration_ms), SUM(bytes_in), SUM(bytes_out)
             FROM relay_path_usage GROUP BY path",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                from_sql(r.get(1)?),
                from_sql(r.get(2)?),
                from_sql(r.get(3)?),
                from_sql(r.get(4)?),
            ))
        })?;
        for row in rows {
            let (path, n, duration, bytes_in, bytes_out) = row?;
            // A kind a later release added is not shown by this one.
            if let Some(kind) = RelayPathKind::parse(&path) {
                let t = &mut paths[kind.index()];
                t.sessions = n;
                t.duration_ms = duration;
                t.bytes_in = bytes_in;
                t.bytes_out = bytes_out;
            }
        }
        Ok(RelayPathStats {
            retention: RelayStatsRetention {
                days: RELAY_STATS_RETENTION_DAYS,
                max_sessions: RELAY_STATS_MAX_SESSIONS,
            },
            since_ms: since.and_then(|v| u64::try_from(v).ok()),
            sessions,
            host_sessions: host,
            guest_sessions: guest,
            paths,
            upgrades: RelayUpgradeTotals {
                offers,
                attempts,
                succeeded: successes,
                failed: failures,
                fallbacks,
            },
        })
    }

    /// The `last_path` and `ended_at_ms` of one session row, for tests.
    #[cfg(test)]
    pub(crate) fn relay_path_session_row(
        &self,
        side: RelaySessionSide,
        session_id: &str,
    ) -> Result<Option<(String, Option<i64>)>, rusqlite::Error> {
        use rusqlite::OptionalExtension;
        self.conn
            .query_row(
                "SELECT last_path, ended_at_ms FROM relay_path_sessions
                 WHERE side = ?1 AND session_id = ?2",
                params![side.as_str(), session_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }
}

fn prune(conn: &rusqlite::Connection, now_ms: u64) -> Result<(), rusqlite::Error> {
    let cutoff = now_ms.saturating_sub(u64::from(RELAY_STATS_RETENTION_DAYS) * DAY_MS);
    conn.execute(
        "DELETE FROM relay_path_sessions WHERE updated_at_ms < ?1",
        params![to_sql(cutoff)],
    )?;
    conn.execute(
        "DELETE FROM relay_path_sessions WHERE id NOT IN (
             SELECT id FROM relay_path_sessions
             ORDER BY updated_at_ms DESC, id DESC LIMIT ?1)",
        params![i64::from(RELAY_STATS_MAX_SESSIONS)],
    )?;
    // The foreign key cascades; this also covers a connection that has
    // foreign keys off.
    conn.execute(
        "DELETE FROM relay_path_usage
         WHERE session_row NOT IN (SELECT id FROM relay_path_sessions)",
        [],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::migrations::MIGRATIONS;

    const MIGRATION: &str = "20261210023114_relay_path_stats";

    fn delta(session: &str, side: RelaySessionSide, at_ms: u64) -> RelayPathDelta {
        RelayPathDelta {
            session_id: session.into(),
            side,
            started_at_ms: at_ms,
            at_ms,
            ended: false,
            last_path: RelayPathKind::Pipe,
            paths: [RelayPathUsage::default(); 3],
            upgrade_offers: 0,
            upgrade_attempts: 0,
            upgrade_successes: 0,
            upgrade_failures: 0,
            fallbacks: 0,
        }
    }

    fn columns(db: &Database, table: &str) -> Vec<String> {
        let mut stmt = db
            .conn()
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_fresh_database_has_the_tables_and_no_rows() {
        let db = Database::open_in_memory().unwrap();
        let stats = db.relay_path_stats().unwrap();
        assert_eq!(stats.sessions, 0);
        assert_eq!(stats.since_ms, None);
        let kinds: Vec<RelayPathKind> = stats.paths.iter().map(|p| p.path).collect();
        assert_eq!(kinds, RelayPathKind::ALL.to_vec());
        assert!(stats.paths.iter().all(|p| p.sessions == 0));
    }

    /// An upgraded database (every migration before this one, with data)
    /// gains the tables and keeps its rows.
    #[test]
    fn an_upgraded_database_gains_the_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        Database::configure_connection(&mut conn, true).unwrap();
        let db = Database { conn };
        let pos = MIGRATIONS
            .iter()
            .position(|m| m.id == MIGRATION)
            .expect("relay path stats migration registered");
        assert_eq!(pos, MIGRATIONS.len() - 1, "a later migration exists");
        db.migrate_with(&MIGRATIONS[..pos]).unwrap();
        db.conn()
            .execute(
                "INSERT INTO app_settings (key, value) VALUES ('relay_enabled', 'true')",
                [],
            )
            .unwrap();
        assert!(columns(&db, "relay_path_sessions").is_empty());

        db.migrate_with(MIGRATIONS).unwrap();
        assert!(!columns(&db, "relay_path_sessions").is_empty());
        assert_eq!(
            db.get_app_setting("relay_enabled").unwrap().as_deref(),
            Some("true")
        );
        db.relay_path_record(&[delta("s", RelaySessionSide::Host, 1)], 1)
            .unwrap();
        assert_eq!(db.relay_path_stats().unwrap().sessions, 1);
    }

    /// Privacy (#1130): the stored columns are counts, durations, the
    /// random session id and path kinds. Nothing names a device, account
    /// or address.
    #[test]
    fn nothing_stored_names_a_peer() {
        let db = Database::open_in_memory().unwrap();
        let mut all = columns(&db, "relay_path_sessions");
        all.extend(columns(&db, "relay_path_usage"));
        let expected = [
            "id",
            "session_id",
            "side",
            "started_at_ms",
            "updated_at_ms",
            "ended_at_ms",
            "last_path",
            "upgrade_offers",
            "upgrade_attempts",
            "upgrade_successes",
            "upgrade_failures",
            "fallbacks",
            "session_row",
            "path",
            "duration_ms",
            "bytes_in",
            "bytes_out",
        ];
        assert_eq!(all, expected);
    }

    #[test]
    fn deltas_add_up_per_session_and_path() {
        let db = Database::open_in_memory().unwrap();
        let mut a = delta("a", RelaySessionSide::Host, 1_000);
        a.paths[0] = RelayPathUsage {
            duration_ms: 500,
            bytes_in: 10,
            bytes_out: 20,
        };
        a.upgrade_offers = 1;
        a.upgrade_attempts = 1;
        db.relay_path_record(&[a.clone()], 1_000).unwrap();
        // The same session again: a cutover to direct, then it ends.
        let mut b = delta("a", RelaySessionSide::Host, 2_000);
        b.started_at_ms = 1_000;
        b.paths[0].bytes_in = 5;
        b.paths[1] = RelayPathUsage {
            duration_ms: 1_000,
            bytes_in: 100,
            bytes_out: 200,
        };
        b.upgrade_successes = 1;
        b.last_path = RelayPathKind::Direct;
        b.ended = true;
        // Another session, as guest, with the same id: its own row.
        let mut c = delta("a", RelaySessionSide::Guest, 2_000);
        c.paths[0].duration_ms = 7;
        db.relay_path_record(&[b, c], 2_000).unwrap();

        let s = db.relay_path_stats().unwrap();
        assert_eq!(s.sessions, 2);
        assert_eq!((s.host_sessions, s.guest_sessions), (1, 1));
        assert_eq!(s.since_ms, Some(1_000));
        let pipe = &s.paths[RelayPathKind::Pipe.index()];
        assert_eq!(
            (
                pipe.sessions,
                pipe.duration_ms,
                pipe.bytes_in,
                pipe.bytes_out
            ),
            (2, 507, 15, 20)
        );
        let direct = &s.paths[RelayPathKind::Direct.index()];
        assert_eq!(
            (direct.sessions, direct.duration_ms, direct.bytes_in),
            (1, 1_000, 100)
        );
        let iroh = &s.paths[RelayPathKind::Iroh.index()];
        assert_eq!((iroh.sessions, iroh.duration_ms), (0, 0));
        assert_eq!(
            s.upgrades,
            RelayUpgradeTotals {
                offers: 1,
                attempts: 1,
                succeeded: 1,
                failed: 0,
                fallbacks: 0,
            }
        );
        assert_eq!(
            db.relay_path_session_row(RelaySessionSide::Host, "a")
                .unwrap(),
            Some(("direct".to_string(), Some(2_000)))
        );
    }

    #[test]
    fn retention_drops_old_sessions_and_their_usage() {
        let db = Database::open_in_memory().unwrap();
        let day = DAY_MS;
        let now = 200 * day;
        let mut old = delta("old", RelaySessionSide::Host, now - 91 * day);
        old.paths[0].bytes_in = 1;
        let mut kept = delta("kept", RelaySessionSide::Host, now - 89 * day);
        kept.paths[0].bytes_in = 2;
        db.relay_path_record(&[old, kept], now - 89 * day).unwrap();
        assert_eq!(db.relay_path_stats().unwrap().sessions, 2);

        db.relay_path_prune(now).unwrap();
        let s = db.relay_path_stats().unwrap();
        assert_eq!(s.sessions, 1);
        assert_eq!(s.paths[0].bytes_in, 2);
        let orphans: i64 = db
            .conn()
            .query_row("SELECT COUNT(*) FROM relay_path_usage", [], |r| r.get(0))
            .unwrap();
        assert_eq!(orphans, 1);
    }

    #[test]
    fn retention_keeps_the_newest_sessions_up_to_the_cap() {
        let db = Database::open_in_memory().unwrap();
        let cap = RELAY_STATS_MAX_SESSIONS as u64;
        let deltas: Vec<RelayPathDelta> = (0..cap + 3)
            .map(|i| {
                let mut d = delta(&format!("s{i}"), RelaySessionSide::Guest, 1_000 + i);
                d.paths[0].bytes_out = 1;
                d
            })
            .collect();
        db.relay_path_record(&deltas, 1_000 + cap + 3).unwrap();
        let s = db.relay_path_stats().unwrap();
        assert_eq!(s.sessions, cap);
        assert_eq!(s.paths[0].bytes_out, cap);
        // The three oldest went.
        for i in 0..3 {
            assert!(
                db.relay_path_session_row(RelaySessionSide::Guest, &format!("s{i}"))
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            db.relay_path_session_row(RelaySessionSide::Guest, "s3")
                .unwrap()
                .is_some()
        );
    }
}
