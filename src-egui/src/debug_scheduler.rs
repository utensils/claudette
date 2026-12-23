//! Loops & Schedules verbs for the opt-in debug driver (`debug_server.rs`),
//! kept apart like `debug_documents.rs`:
//!
//! - `open_scheduler {view?}`: open the page (optionally on `week`, `day` or
//!   `list`) and wait for the tasks (and, off List, the calendar) to load.
//! - `scheduler_state`: tasks, summary, the calendar layouts, selection and
//!   the modal.

use serde_json::{Value, json};

use crate::scheduler_state::SchedAction;
use crate::state::{Action, AppState, View};
use crate::views::scheduler::model::{SchedView, SlotKey, StatusFilter, task_title};

/// The verbs this module answers.
pub const VERBS: [&str; 2] = ["open_scheduler", "scheduler_state"];

/// A scheduler read the driver waits for.
#[derive(Debug, Clone)]
pub enum SchedWait {
    Loaded,
}

impl SchedWait {
    pub fn poll(&self, s: &AppState, frames: u64) -> Option<Result<Value, String>> {
        if frames < 2 {
            return None;
        }
        let ui = &s.scheduler;
        match self {
            Self::Loaded => {
                if ui.loading || ui.snapshot.is_none() {
                    return ui.error.clone().filter(|_| !ui.loading).map(Err);
                }
                let cal_ready = ui.view == SchedView::List
                    || ui.derived.as_ref().is_some_and(|d| d.calendar_current)
                    || ui.calendar_error.is_some();
                cal_ready.then(|| Ok(state_json(s)))
            }
        }
    }
}

pub enum Out {
    Reply(Value),
    Wait(SchedWait),
}

fn view_name(v: SchedView) -> &'static str {
    match v {
        SchedView::Week => "week",
        SchedView::Day => "day",
        SchedView::List => "list",
    }
}

fn key_json(k: &SlotKey) -> Value {
    match k {
        SlotKey::Band(t) => json!({"band": t}),
        SlotKey::Lane(t) => json!({"lane": t}),
        SlotKey::Fire(t, at) => json!({"fire": t, "at": at}),
        SlotKey::Run(r) => json!({"run": r}),
    }
}

pub fn state_json(s: &AppState) -> Value {
    let ui = &s.scheduler;
    let d = ui.derived.as_deref();
    let tasks: Vec<Value> = ui
        .snapshot
        .as_ref()
        .map(|snap| {
            snap.tasks
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let t = &v.task;
                    json!({
                        "id": t.id, "title": task_title(t), "kind": t.kind.as_str(),
                        "status": d.and_then(|d| d.status.get(i)).map(|s| format!("{s:?}").to_lowercase()),
                        "visible": d.and_then(|d| d.visible.get(i)).copied(),
                        "enabled": t.enabled, "cron_expr": t.cron_expr,
                        "human_schedule": v.human_schedule, "next_fire_at": t.next_fire_at,
                        "fire_at": t.fire_at, "workspace_id": t.workspace_id,
                        "repository_id": t.repository_id, "chat_session_id": t.chat_session_id,
                        "create_new_session": t.create_new_session,
                        "create_new_workspace": t.create_new_workspace,
                        "backend_id": t.backend_id, "model": t.model,
                        "has_runs": v.has_runs, "disabled_reason": t.disabled_reason,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "view_open": s.view == View::Scheduler,
        "view": view_name(ui.view),
        "anchor": ui.anchor.map(|a| a.to_string()),
        "filter": match ui.filter {
            StatusFilter::All => "all",
            StatusFilter::Active => "active",
            StatusFilter::Paused => "paused",
            StatusFilter::Attention => "attention",
        },
        "query": ui.query,
        "loading": ui.loading,
        "error": ui.error,
        "calendar_error": ui.calendar_error,
        "busy": ui.busy,
        "selected": ui.selected.as_ref().map(key_json),
        "tasks": tasks,
        "recent_runs": ui.snapshot.as_ref().map_or(0, |s| s.recent_runs.len()),
        "summary": d.map(|d| json!({
            "looping": d.summary.looping, "scheduled": d.summary.scheduled,
            "running": d.summary.running, "attention": d.summary.attention,
            "paused": d.summary.paused,
        })),
        "list": d.map(|d| json!({"loops": d.loops.len(), "schedules": d.schedules.len(), "finished": d.finished})),
        "calendar": d.map(|d| json!({
            "current": d.calendar_current,
            "days": d.days.iter().map(|x| x.to_string()).collect::<Vec<_>>(),
            "week_chips": d.week.items.iter().map(Vec::len).collect::<Vec<_>>(),
            "week_bands": d.week.bands.len(),
            "day_lanes": d.day.len(),
            "agenda_repeating": d.agenda.repeating.len(),
            "agenda_rows": d.agenda.groups.iter().map(|g| g.1.len()).sum::<usize>(),
        })),
        "form": ui.form.as_ref().map(|f| json!({
            "edit_id": f.edit_id, "kind": f.kind.as_str(), "repo_id": f.repo_id,
            "cron": f.cron, "submitting": f.submitting, "error": f.error,
        })),
    })
}

/// Handle a scheduler verb (one of [`VERBS`]).
pub fn dispatch(cmd: &str, p: &Value, s: &mut AppState) -> Result<Out, String> {
    match cmd {
        "scheduler_state" => Ok(Out::Reply(state_json(s))),
        "open_scheduler" => {
            s.act(Action::Scheduler(SchedAction::Open));
            if let Some(v) = p.get("view").and_then(Value::as_str) {
                let view = match v {
                    "week" => SchedView::Week,
                    "day" => SchedView::Day,
                    "list" => SchedView::List,
                    other => return Err(format!("unknown view {other:?}")),
                };
                s.act(Action::Scheduler(SchedAction::SetView(view)));
            }
            Ok(Out::Wait(SchedWait::Loaded))
        }
        other => Err(format!("unknown command {other:?}")),
    }
}
