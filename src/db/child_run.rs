//! Storage for launcher-registered child runs. Every launcher write is scoped
//! by `(id, session_id)` and by the statuses it may leave, in a single
//! statement, so a run in another chat is indistinguishable from a missing
//! one and a final run can never be reopened. The one move out of a final
//! state is a launcher finish on a `lost` run: `lost` is only the host's
//! inference, and the launcher's own report is better evidence.

use crate::model::{ChildRun, ChildRunStatus};
use rusqlite::{OptionalExtension, Row, params};

use super::Database;

const COLUMNS: &str = "id,session_id,name,command,harness,pid,status,exit_code,summary,log_path,started_at,updated_at,finished_at,stop_requested";

fn read(row: &Row<'_>) -> rusqlite::Result<ChildRun> {
    let status: String = row.get(6)?;
    let pid: i64 = row.get(5)?;
    Ok(ChildRun {
        id: row.get(0)?,
        session_id: row.get(1)?,
        name: row.get(2)?,
        command: row.get(3)?,
        harness: row.get(4)?,
        pid: u32::try_from(pid).unwrap_or(0),
        // Unknown text can only come from a newer build sharing the DB.
        // Show it as lost rather than failing the whole list.
        status: ChildRunStatus::parse(&status).unwrap_or(ChildRunStatus::Lost),
        exit_code: row.get(7)?,
        summary: row.get(8)?,
        log_path: row.get(9)?,
        started_at: row.get(10)?,
        updated_at: row.get(11)?,
        finished_at: row.get(12)?,
        stop_requested: row.get(13)?,
    })
}

/// Insert parameters. The host assigns `id`, `observer_id` and `log_path`.
#[derive(Debug, Clone)]
pub struct NewChildRun<'a> {
    pub id: &'a str,
    pub session_id: &'a str,
    pub observer_id: &'a str,
    pub name: Option<&'a str>,
    pub command: &'a str,
    pub harness: Option<&'a str>,
    pub pid: u32,
    pub log_path: &'a str,
}

/// Outcome of a scoped write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildRunWrite {
    /// The row changed; emit it.
    Changed(ChildRun),
    /// The row exists in this scope but is not open to this write.
    Unchanged(ChildRun),
    /// No such run in this scope.
    NotFound,
}

impl Database {
    pub fn insert_child_run(&self, run: &NewChildRun<'_>) -> rusqlite::Result<ChildRun> {
        let now = now();
        self.conn.query_row(
            &format!(
                "INSERT INTO child_runs(id,session_id,observer_id,name,command,harness,pid,status,log_path,started_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'running',?8,?9,?9) RETURNING {COLUMNS}"
            ),
            params![
                run.id,
                run.session_id,
                run.observer_id,
                run.name,
                run.command,
                run.harness,
                i64::from(run.pid),
                run.log_path,
                now
            ],
            read,
        )
    }

    pub fn count_running_child_runs(&self, session_id: &str) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM child_runs WHERE session_id=?1 AND status='running'",
            [session_id],
            |r| r.get(0),
        )
    }

    pub fn get_child_run_in_session(
        &self,
        session_id: &str,
        id: &str,
    ) -> rusqlite::Result<Option<ChildRun>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM child_runs WHERE id=?1 AND session_id=?2"),
                params![id, session_id],
                read,
            )
            .optional()
    }

    pub fn list_child_runs(&self, session_id: &str) -> rusqlite::Result<Vec<ChildRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM child_runs WHERE session_id=?1 ORDER BY started_at, rowid"
        ))?;
        stmt.query_map([session_id], read)?.collect()
    }

    /// Open runs with the app run that registered them, optionally for one
    /// chat. Input to lost-run reconciliation.
    pub fn running_child_runs(
        &self,
        session_id: Option<&str>,
    ) -> rusqlite::Result<Vec<(ChildRun, String)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS}, observer_id FROM child_runs
             WHERE status='running' AND (?1 IS NULL OR session_id=?1)"
        ))?;
        stmt.query_map([session_id], |r| Ok((read(r)?, r.get::<_, String>(14)?)))?
            .collect()
    }

    /// Runs of a workspace's chats that never reported an end, with the app run
    /// that registered them: the open ones and those marked `lost`.
    pub fn unfinished_child_runs(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Vec<(ChildRun, String)>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {COLUMNS}, observer_id FROM child_runs
             WHERE status IN ('running','lost')
               AND session_id IN (SELECT id FROM chat_sessions WHERE workspace_id=?1)"
        ))?;
        stmt.query_map([workspace_id], |r| Ok((read(r)?, r.get::<_, String>(14)?)))?
            .collect()
    }

    pub fn update_child_run_summary(
        &self,
        session_id: &str,
        id: &str,
        summary: &str,
    ) -> rusqlite::Result<ChildRunWrite> {
        let changed = self
            .conn
            .query_row(
                &format!(
                    "UPDATE child_runs SET summary=?3, updated_at=?4
                     WHERE id=?1 AND session_id=?2 AND status='running' RETURNING {COLUMNS}"
                ),
                params![id, session_id, summary, now()],
                read,
            )
            .optional()?;
        self.classify(session_id, id, changed)
    }

    /// Close an open run, or correct one the host marked `lost` while its
    /// launcher was in fact still alive. Only a run registered under
    /// `observer_id` (this app run) can be corrected: a run lost because its
    /// app run ended had a credential that died with it, so no launcher can
    /// legitimately report it now. `status` must be a launcher-final status;
    /// the caller validates that before reaching storage. Runs the launcher
    /// already finished are never changed.
    pub fn finish_child_run(
        &self,
        session_id: &str,
        id: &str,
        observer_id: &str,
        status: ChildRunStatus,
        exit_code: Option<i32>,
    ) -> rusqlite::Result<ChildRunWrite> {
        debug_assert!(status.is_launcher_final());
        let now = now();
        let changed = self
            .conn
            .query_row(
                &format!(
                    "UPDATE child_runs SET status=?3, exit_code=?4, updated_at=?5, finished_at=?5
                     WHERE id=?1 AND session_id=?2
                       AND (status='running' OR (status='lost' AND observer_id=?6))
                     RETURNING {COLUMNS}"
                ),
                params![id, session_id, status.as_str(), exit_code, now, observer_id],
                read,
            )
            .optional()?;
        self.classify(session_id, id, changed)
    }

    /// Mark an open run lost. Returns the row only when it changed.
    pub fn mark_child_run_lost(&self, id: &str) -> rusqlite::Result<Option<ChildRun>> {
        let now = now();
        self.conn
            .query_row(
                &format!(
                    "UPDATE child_runs SET status='lost', updated_at=?2, finished_at=?2
                     WHERE id=?1 AND status='running' RETURNING {COLUMNS}"
                ),
                params![id, now],
                read,
            )
            .optional()
    }

    /// User-initiated stop request from the GUI. Only an open run that has
    /// not already been asked to stop changes.
    pub fn request_child_run_stop(&self, id: &str) -> rusqlite::Result<ChildRunWrite> {
        self.request_stop(id, None)
    }

    /// [`Self::request_child_run_stop`] for a paired remote client, which
    /// names the chat it controls: a run in another chat is `NotFound`.
    pub fn request_child_run_stop_in_session(
        &self,
        session_id: &str,
        id: &str,
    ) -> rusqlite::Result<ChildRunWrite> {
        self.request_stop(id, Some(session_id))
    }

    fn request_stop(&self, id: &str, session_id: Option<&str>) -> rusqlite::Result<ChildRunWrite> {
        let changed = self
            .conn
            .query_row(
                &format!(
                    "UPDATE child_runs SET stop_requested=1, updated_at=?2
                     WHERE id=?1 AND (?3 IS NULL OR session_id=?3)
                       AND status='running' AND stop_requested=0 RETURNING {COLUMNS}"
                ),
                params![id, now(), session_id],
                read,
            )
            .optional()?;
        Ok(match changed {
            Some(row) => ChildRunWrite::Changed(row),
            None => self
                .conn
                .query_row(
                    &format!(
                        "SELECT {COLUMNS} FROM child_runs WHERE id=?1 AND (?2 IS NULL OR session_id=?2)"
                    ),
                    params![id, session_id],
                    read,
                )
                .optional()?
                .map_or(ChildRunWrite::NotFound, ChildRunWrite::Unchanged),
        })
    }

    /// Every run id, for the orphan-log sweep.
    pub fn child_run_ids(&self) -> rusqlite::Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT id FROM child_runs")?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// `<data dir>/child-runs` for this database file; `None` in memory.
    fn child_run_log_dir(&self) -> Option<std::path::PathBuf> {
        let path = self.conn.path().filter(|p| !p.is_empty())?;
        Some(crate::child_run::log_dir_for_db(std::path::Path::new(path)))
    }

    /// After a delete that may have cascaded through `child_runs`, remove
    /// the log files whose rows are now gone. Best-effort, like the other
    /// post-delete housekeeping: a failure is logged and retried by the next
    /// startup sweep, and never fails the delete.
    pub(crate) fn sweep_child_run_logs_after_delete(&self, rows_deleted: usize) {
        if rows_deleted == 0 {
            return;
        }
        if let Some(dir) = self.child_run_log_dir() {
            crate::child_run::logs::sweep_orphan_logs_best_effort(self, &dir);
        }
    }

    fn classify(
        &self,
        session_id: &str,
        id: &str,
        changed: Option<ChildRun>,
    ) -> rusqlite::Result<ChildRunWrite> {
        Ok(match changed {
            Some(row) => ChildRunWrite::Changed(row),
            None => self
                .get_child_run_in_session(session_id, id)?
                .map_or(ChildRunWrite::NotFound, ChildRunWrite::Unchanged),
        })
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::setup_db_with_workspace;

    fn insert(db: &Database, id: &str, session: &str) -> ChildRun {
        db.insert_child_run(&NewChildRun {
            id,
            session_id: session,
            observer_id: "app-run",
            name: Some("review"),
            command: "claude -p hi",
            harness: Some("claude"),
            pid: 4242,
            log_path: "/data/child-runs/x.log",
        })
        .unwrap()
    }

    #[test]
    fn child_run_rows_cascade_with_their_chat_session() {
        let db = setup_db_with_workspace();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let row = insert(&db, "r1", &session);
        assert_eq!(row.status, ChildRunStatus::Running);
        assert!(!row.stop_requested);
        assert_eq!(db.list_child_runs(&session).unwrap(), vec![row]);
        db.conn
            .execute("DELETE FROM chat_sessions WHERE id=?1", [&session])
            .unwrap();
        assert!(db.list_child_runs(&session).unwrap().is_empty());
    }

    #[test]
    fn child_run_lost_marking_never_touches_a_final_run() {
        let db = setup_db_with_workspace();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        insert(&db, "r1", &session);
        let ChildRunWrite::Changed(done) = db
            .finish_child_run(
                &session,
                "r1",
                "app-run",
                ChildRunStatus::Completed,
                Some(0),
            )
            .unwrap()
        else {
            panic!("open run must finish");
        };
        assert_eq!(db.mark_child_run_lost("r1").unwrap(), None);
        assert_eq!(db.list_child_runs(&session).unwrap(), vec![done]);
        insert(&db, "r2", &session);
        let lost = db.mark_child_run_lost("r2").unwrap().unwrap();
        assert_eq!(lost.status, ChildRunStatus::Lost);
        assert_eq!(db.mark_child_run_lost("r2").unwrap(), None);
    }

    #[test]
    fn child_run_writes_are_scoped_to_their_session() {
        let db = setup_db_with_workspace();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let other = db.create_chat_session("w1").unwrap().id;
        insert(&db, "r1", &session);
        assert_eq!(
            db.update_child_run_summary(&other, "r1", "x").unwrap(),
            ChildRunWrite::NotFound
        );
        assert_eq!(
            db.finish_child_run(&other, "r1", "app-run", ChildRunStatus::Completed, Some(0))
                .unwrap(),
            ChildRunWrite::NotFound
        );
        assert!(db.get_child_run_in_session(&other, "r1").unwrap().is_none());
        let row = db
            .get_child_run_in_session(&session, "r1")
            .unwrap()
            .unwrap();
        assert_eq!(row.status, ChildRunStatus::Running);
        assert_eq!(row.summary, None);
    }

    #[test]
    fn child_run_session_scoped_stop_request_ignores_other_chats() {
        let db = setup_db_with_workspace();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let other = db.create_chat_session("w1").unwrap().id;
        insert(&db, "r1", &session);
        assert_eq!(
            db.request_child_run_stop_in_session(&other, "r1").unwrap(),
            ChildRunWrite::NotFound
        );
        assert!(
            !db.get_child_run_in_session(&session, "r1")
                .unwrap()
                .unwrap()
                .stop_requested
        );
        let ChildRunWrite::Changed(row) = db
            .request_child_run_stop_in_session(&session, "r1")
            .unwrap()
        else {
            panic!("the owning chat may stop its run");
        };
        assert!(row.stop_requested);
        assert!(matches!(
            db.request_child_run_stop_in_session(&session, "r1")
                .unwrap(),
            ChildRunWrite::Unchanged(_)
        ));
        assert!(matches!(
            db.request_child_run_stop_in_session(&other, "r1").unwrap(),
            ChildRunWrite::NotFound
        ));
    }
}
