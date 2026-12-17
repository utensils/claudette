//! Reads for the auto-sleep sweep (`crate::ops::auto_sleep`).
//!
//! [`Database::auto_sleep_gate`] is the one query the sweep runs on a tick
//! when there is nothing to do; the rest run only past that gate.

use std::collections::{HashMap, HashSet};

use rusqlite::params_from_iter;

use super::Database;
use crate::sleep_settings::AUTO_SLEEP_ENABLED_KEY;

/// Whether the sweep has anything to consider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoSleepGate {
    /// The stored auto-sleep setting reads `"true"`.
    pub auto_sleep_enabled: bool,
    /// Some active, awake workspace is awake only for a scheduled run.
    pub any_run_woken: bool,
}

impl AutoSleepGate {
    pub fn has_work(self) -> bool {
        self.auto_sleep_enabled || self.any_run_woken
    }
}

impl Database {
    /// One query: the auto-sleep switch and whether any workspace is awake
    /// for a run. Parses the switch as `SleepSettings` does (only `"true"`
    /// turns it on).
    pub fn auto_sleep_gate(&self) -> Result<AutoSleepGate, rusqlite::Error> {
        self.conn.query_row(
            "SELECT
                 (SELECT TRIM(value) FROM app_settings WHERE key = ?1) = 'true',
                 EXISTS(SELECT 1 FROM workspaces
                        WHERE woken_for_run_at IS NOT NULL
                          AND sleeping = 0 AND status = 'active')",
            [AUTO_SLEEP_ENABLED_KEY],
            |r| {
                Ok(AutoSleepGate {
                    auto_sleep_enabled: r.get::<_, Option<bool>>(0)?.unwrap_or(false),
                    any_run_woken: r.get(1)?,
                })
            },
        )
    }

    /// Workspaces an enabled schedule will fire in: tasks with a next fire
    /// that target this existing workspace. Paused tasks and tasks that
    /// create a new workspace don't count.
    pub fn workspaces_waiting_on_schedule(&self) -> Result<HashSet<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT workspace_id FROM agent_scheduled_tasks
             WHERE enabled = 1 AND next_fire_at IS NOT NULL
               AND create_new_workspace = 0 AND workspace_id IS NOT NULL",
        )?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// Workspaces with a launcher-registered child run still running.
    pub fn workspaces_with_running_child_runs(&self) -> Result<HashSet<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT cs.workspace_id FROM child_runs cr
             JOIN chat_sessions cs ON cs.id = cr.session_id
             WHERE cr.status = 'running'",
        )?;
        stmt.query_map([], |r| r.get(0))?.collect()
    }

    /// The workspace of each given chat session id that exists.
    pub fn chat_session_workspaces<'a>(
        &self,
        chat_session_ids: impl IntoIterator<Item = &'a str>,
    ) -> Result<HashMap<String, String>, rusqlite::Error> {
        let ids: Vec<&str> = chat_session_ids.into_iter().collect();
        let mut out = HashMap::new();
        // Stay well under SQLite's bound-parameter limit.
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let mut stmt = self.conn.prepare(&format!(
                "SELECT id, workspace_id FROM chat_sessions WHERE id IN ({placeholders})"
            ))?;
            let rows = stmt.query_map(params_from_iter(chunk.iter()), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, ws) = row?;
                out.insert(id, ws);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};
    use crate::model::SleepReason;

    fn db() -> Database {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        for id in ["w1", "w2"] {
            db.insert_workspace(&make_workspace(id, "r1", id)).unwrap();
        }
        db
    }

    #[test]
    fn gate_is_closed_by_default_and_opens_on_setting_or_run_wake() {
        let db = db();
        let gate = db.auto_sleep_gate().unwrap();
        assert!(!gate.has_work());

        db.set_app_setting(AUTO_SLEEP_ENABLED_KEY, "yes").unwrap();
        assert!(!db.auto_sleep_gate().unwrap().auto_sleep_enabled);
        db.set_app_setting(AUTO_SLEEP_ENABLED_KEY, "true").unwrap();
        assert!(db.auto_sleep_gate().unwrap().auto_sleep_enabled);
        db.set_app_setting(AUTO_SLEEP_ENABLED_KEY, "false").unwrap();

        db.sleep_workspace("w1", SleepReason::User).unwrap();
        assert!(!db.auto_sleep_gate().unwrap().has_work());
        db.wake_workspace_for_run("w1", "2026-12-17T10:00:00Z")
            .unwrap();
        let gate = db.auto_sleep_gate().unwrap();
        assert!(gate.any_run_woken && gate.has_work());
        db.return_workspace_to_sleep("w1").unwrap();
        assert!(!db.auto_sleep_gate().unwrap().has_work());
    }

    #[test]
    fn waiting_on_schedule_counts_only_enabled_fires_on_existing_workspaces() {
        let db = db();
        let insert = |id: &str, ws: Option<&str>, new_ws: i32, enabled: i32, next: Option<&str>| {
            db.conn()
                .execute(
                    "INSERT INTO agent_scheduled_tasks
                       (id, workspace_id, repository_id, create_new_workspace, kind, prompt,
                        enabled, next_fire_at)
                     VALUES (?1, ?2, 'r1', ?3, 'cron', 'p', ?4, ?5)",
                    rusqlite::params![id, ws, new_ws, enabled, next],
                )
                .unwrap();
        };
        insert("t1", Some("w1"), 0, 1, Some("2026-12-18T00:00:00Z"));
        insert("t2", Some("w2"), 0, 0, Some("2026-12-18T00:00:00Z")); // paused
        insert("t3", None, 1, 1, Some("2026-12-18T00:00:00Z")); // new workspace
        insert("t4", Some("w2"), 0, 1, None); // nothing to fire
        assert_eq!(
            db.workspaces_waiting_on_schedule().unwrap(),
            HashSet::from(["w1".to_string()])
        );
    }

    #[test]
    fn maps_sessions_and_running_child_runs_to_workspaces() {
        let db = db();
        let s1 = db.create_chat_session("w1").unwrap();
        let s2 = db.create_chat_session("w2").unwrap();
        let map = db
            .chat_session_workspaces([s1.id.as_str(), s2.id.as_str(), "missing"])
            .unwrap();
        assert_eq!(map.get(&s1.id).map(String::as_str), Some("w1"));
        assert_eq!(map.get(&s2.id).map(String::as_str), Some("w2"));
        assert_eq!(map.len(), 2);

        assert!(db.workspaces_with_running_child_runs().unwrap().is_empty());
        db.insert_child_run(&crate::db::NewChildRun {
            id: "c1",
            session_id: &s2.id,
            observer_id: "o",
            name: None,
            command: "x",
            harness: None,
            pid: 1,
            log_path: "/tmp/l",
        })
        .unwrap();
        assert_eq!(
            db.workspaces_with_running_child_runs().unwrap(),
            HashSet::from(["w2".to_string()])
        );
    }
}
