//! The Claudette MCP scheduling tools (`ScheduleWakeup`, `CronCreate`,
//! `CronList`, `CronDelete`) and `present_conclusion`. Every schedule is bound to the calling
//! chat session; the agent never names another target. A change wakes the
//! scheduler loop and refreshes Loops & Schedules, as the CLI's routine
//! methods do (`os::ipc_routines`).

use claudette::agent_mcp::protocol::BridgeResponse;
use claudette::db::Database;
use claudette::model::AgentConclusion;
use claudette::scheduling::ScheduleTarget;
use serde_json::Value;

use super::scheduler::SchedUpdate;
use super::{Event, Worker, scheduler_runner, with_db};

/// The scheduling payloads, already destructured.
#[derive(Debug, Clone, PartialEq)]
pub enum SchedCall {
    Wakeup {
        delay_seconds: Option<i64>,
        fire_at: Option<String>,
        prompt: String,
        reason: Option<String>,
    },
    CronCreate {
        name: Option<String>,
        cron_expr: String,
        prompt: String,
        recurring: bool,
    },
    CronList,
    CronDelete {
        id: String,
    },
}

/// Run one call against `db` for `chat_session_id`. `.1`: schedules changed.
pub fn run(db: &Database, chat_session_id: &str, call: SchedCall) -> (BridgeResponse, bool) {
    let target = || ScheduleTarget::Session(chat_session_id.to_string());
    match call {
        SchedCall::Wakeup {
            delay_seconds,
            fire_at,
            prompt,
            reason,
        } => {
            let fire_at =
                match crate::os::ipc_routines::resolve_fire_at(delay_seconds, fire_at.as_deref()) {
                    Ok(t) => t,
                    Err(e) => return (BridgeResponse::err(e), false),
                };
            // The fired turn inherits the global default backend: the agent
            // does not pick one.
            match db.create_agent_wakeup(&target(), fire_at, &prompt, reason.as_deref(), None, None)
            {
                Ok(task) => (
                    BridgeResponse::data(
                        format!("Scheduled wakeup {} for {}.", task.id, fire_at.to_rfc3339()),
                        data(&task),
                    ),
                    true,
                ),
                Err(e) => (BridgeResponse::err(format!("schedule wakeup: {e}")), false),
            }
        }
        SchedCall::CronCreate {
            name,
            cron_expr,
            prompt,
            recurring,
        } => match db.create_agent_cron_task(
            &target(),
            name.as_deref(),
            &cron_expr,
            &prompt,
            recurring,
            None,
            None,
        ) {
            Ok(task) => (
                BridgeResponse::data(
                    format!(
                        "Scheduled routine {} ({}).",
                        task.name.as_deref().unwrap_or(&task.id),
                        task.cron_expr.as_deref().unwrap_or("")
                    ),
                    data(&task),
                ),
                true,
            ),
            Err(e) => (
                BridgeResponse::err(format!("create cron routine: {e}")),
                false,
            ),
        },
        SchedCall::CronList => {
            match db.list_agent_scheduled_tasks_for_chat_session(chat_session_id) {
                Ok(tasks) => {
                    let message = if tasks.is_empty() {
                        "No scheduled wakeups or routines.".to_string()
                    } else {
                        format!("{} scheduled wakeup(s)/routine(s).", tasks.len())
                    };
                    (BridgeResponse::data(message, data(&tasks)), false)
                }
                Err(e) => (BridgeResponse::err(format!("list routines: {e}")), false),
            }
        }
        SchedCall::CronDelete { id } => {
            match db.delete_agent_scheduled_task_for_chat_session(chat_session_id, &id) {
                Ok(0) => (
                    BridgeResponse::err(format!("No scheduled routine named {id:?}")),
                    false,
                ),
                Ok(n) => (
                    BridgeResponse::message(format!("Deleted {n} scheduled routine(s).")),
                    true,
                ),
                Err(e) => (BridgeResponse::err(format!("delete routine: {e}")), false),
            }
        }
    }
}

fn data<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

/// [`run`] on the worker, then wake the scheduler and refresh its view.
pub async fn dispatch(w: &Worker, chat_session_id: &str, call: SchedCall) -> BridgeResponse {
    let cs = chat_session_id.to_string();
    let out = with_db(w, move |db| Ok(run(db, &cs, call))).await;
    match out {
        Ok((resp, changed)) => {
            if changed {
                scheduler_runner::wake();
                w.emitter
                    .emit(Event::Scheduler(Box::new(SchedUpdate::Fired)));
            }
            resp
        }
        Err(e) => BridgeResponse::err(format!("open db: {e}")),
    }
}

/// Build the row `present_conclusion` stores. `message_id`: the in-flight
/// turn's user message (the rollback anchor), if any.
pub fn conclusion(
    workspace_id: &str,
    chat_session_id: &str,
    message_id: Option<String>,
    title: Option<String>,
    summary: String,
    artifacts: Option<Vec<String>>,
) -> AgentConclusion {
    AgentConclusion {
        id: uuid::Uuid::new_v4().to_string(),
        chat_session_id: chat_session_id.to_string(),
        workspace_id: workspace_id.to_string(),
        message_id,
        title,
        summary,
        artifacts: artifacts.unwrap_or_default(),
        created_at: chrono::Utc::now().to_rfc3339(),
    }
}

/// `present_conclusion`: persist once, then update the local and paired transcripts.
pub async fn present_conclusion(
    w: &Worker,
    workspace_id: &str,
    chat_session_id: &str,
    title: Option<String>,
    summary: String,
    artifacts: Option<Vec<String>>,
) -> BridgeResponse {
    let anchor = w
        .runtime
        .turn_anchor
        .lock()
        .ok()
        .and_then(|m| m.get(chat_session_id).cloned());
    let row = conclusion(
        workspace_id,
        chat_session_id,
        anchor,
        title,
        summary,
        artifacts,
    );
    let stored = row.clone();
    match with_db(w, move |db| {
        db.insert_agent_conclusion(&stored)
            .map_err(|e| e.to_string())
    })
    .await
    {
        Ok(()) => {
            super::remote::forward::conclusion_created(&row);
            w.emitter.emit(Event::AgentConclusion(Box::new(row)));
            BridgeResponse::message("Conclusion recorded and shown to the user.")
        }
        Err(e) => BridgeResponse::err(format!("persist conclusion: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Database, String) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        db.insert_repository(&crate::os::fixtures::repository("r1", "repo", 0))
            .unwrap();
        db.insert_workspace(&crate::os::fixtures::workspace("w1", "r1", "ws"))
            .unwrap();
        let cs = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        (dir, db, cs)
    }

    fn ok(r: &BridgeResponse) -> bool {
        r.ok && r.error.is_none()
    }

    #[test]
    fn wakeup_cron_list_delete_round_trip_in_the_calling_session() {
        let (_d, db, cs) = db();
        let (r, changed) = run(
            &db,
            &cs,
            SchedCall::Wakeup {
                delay_seconds: Some(60),
                fire_at: None,
                prompt: "check CI".into(),
                reason: Some("ci".into()),
            },
        );
        assert!(ok(&r) && changed, "{r:?}");
        let (r, changed) = run(
            &db,
            &cs,
            SchedCall::CronCreate {
                name: Some("nightly".into()),
                cron_expr: "0 3 * * *".into(),
                prompt: "triage".into(),
                recurring: true,
            },
        );
        assert!(ok(&r) && changed, "{r:?}");
        let (r, changed) = run(&db, &cs, SchedCall::CronList);
        assert!(ok(&r) && !changed);
        let rows = r.data.unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 2);
        assert!(
            rows.as_array()
                .unwrap()
                .iter()
                .all(|t| t["chat_session_id"] == cs)
        );

        // Another session sees none of them and cannot delete them.
        let (r, _) = run(&db, "other-session", SchedCall::CronList);
        assert_eq!(r.data.unwrap().as_array().unwrap().len(), 0);
        let (r, changed) = run(
            &db,
            "other-session",
            SchedCall::CronDelete {
                id: "nightly".into(),
            },
        );
        assert!(!r.ok && !changed);

        let (r, changed) = run(
            &db,
            &cs,
            SchedCall::CronDelete {
                id: "nightly".into(),
            },
        );
        assert!(ok(&r) && changed, "{r:?}");
        let (r, _) = run(&db, &cs, SchedCall::CronList);
        assert_eq!(r.data.unwrap().as_array().unwrap().len(), 1);
    }

    #[test]
    fn bad_wakeups_are_refused_without_a_change() {
        let (_d, db, cs) = db();
        for (delay, at) in [
            (Some(0), None),
            (Some(-5), None),
            (None, Some("tomorrow".to_string())),
            (None, None),
            (Some(i64::MAX), None),
        ] {
            let (r, changed) = run(
                &db,
                &cs,
                SchedCall::Wakeup {
                    delay_seconds: delay,
                    fire_at: at,
                    prompt: "x".into(),
                    reason: None,
                },
            );
            assert!(!r.ok && !changed, "{delay:?}: {r:?}");
        }
    }

    #[test]
    fn conclusions_persist() {
        let (_d, db, cs) = db();
        let row = conclusion(
            "w1",
            &cs,
            None,
            Some("Done".into()),
            "All green".into(),
            Some(vec!["/tmp/r.md".into()]),
        );
        db.insert_agent_conclusion(&row).unwrap();
        let back = db.list_agent_conclusions_for_session(&cs).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].summary, "All green");
        assert_eq!(back[0].artifacts, vec!["/tmp/r.md".to_string()]);
    }
}
