//! Loops & Schedules UI state (`views/scheduler/`) and the reducer for its
//! actions and backend updates (`backend::scheduler`). View, range and
//! selection are UI state: never persisted, so the page opens on this week.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use chrono::{NaiveDate, Utc};
use claudette::scheduling::ScheduledTaskRun;

use crate::backend::scheduler::{SchedCmd, SchedUpdate, Snapshot};
use crate::backend::{Command, ToastKind};
use crate::i18n::t;
use crate::state::{Action, AppState, View};
use crate::views::scheduler::form::{Form, SessionChoice, WsChoice};
use crate::views::scheduler::model::{
    ParsedCalendar, SchedView, SlotKey, StatusFilter, local_date, task_title,
};

/// Re-read a visible page this often: agents schedule from other processes.
pub const POLL: Duration = Duration::from_secs(30);

/// UI state for the scheduler page.
#[derive(Debug, Default)]
pub struct SchedulerUi {
    pub view: SchedView,
    /// The first frame after opening picks the view from the page width.
    pub view_picked: bool,
    /// First day shown; `None` until the page opens (then today).
    pub anchor: Option<NaiveDate>,
    pub selected: Option<SlotKey>,
    pub filter: StatusFilter,
    pub query: String,
    pub workspace_filter: Option<String>,
    /// Bumped whenever a filter changes, so derived layouts recompute.
    pub filter_gen: u64,

    pub snapshot: Option<Snapshot>,
    pub snapshot_gen: u64,
    pub loading: bool,
    pub load_request: u64,
    pub last_load: Option<Instant>,

    pub calendar: Option<ParsedCalendar>,
    pub calendar_gen: u64,
    /// The `[from, to)` asked for last, and whether it needs re-reading.
    pub calendar_range: (i64, i64),
    pub calendar_stale: bool,
    pub calendar_request: u64,
    pub calendar_error: Option<String>,

    /// A task with an action in flight (its buttons disable).
    pub busy: Option<String>,
    pub error: Option<String>,
    pub expanded: HashSet<String>,
    /// Expanded rows' run history (absent while loading).
    pub history: HashMap<String, Vec<ScheduledTaskRun>>,

    pub form: Option<Form>,
    /// The modal's session list per workspace: `(id, name)`.
    pub form_sessions: HashMap<String, Vec<(String, String)>>,

    /// Week / day / agenda layouts, rebuilt when an input changes.
    pub derived: Option<Box<crate::views::scheduler::Derived>>,
}

/// Scheduler navigation and edits.
#[derive(Debug, Clone)]
pub enum SchedAction {
    /// Show the page (sidebar clock, palette) and load it.
    Open,
    /// Re-read tasks and runs.
    Refresh,
    SetView(SchedView),
    /// Move the range by one page of days (−1 / +1).
    Shift(i64),
    Today,
    SetFilter(StatusFilter),
    SetWorkspaceFilter(Option<String>),
    Select(Option<SlotKey>),
    ToggleExpanded(String),
    Pause(String),
    Resume(String),
    /// Ask before deleting (the confirm modal queues `Delete`).
    AskDelete(String),
    Delete(String),
    ClearFinished,
    /// Fire a task now (`run_scheduled_routine`).
    RunNow(String),
    OpenSession {
        workspace_id: String,
        session_id: String,
    },
    NewTask,
    EditTask(String),
    CloseForm,
    FormRepo(String),
    FormWorkspace(WsChoice),
    Submit,
}

fn send(s: &mut AppState, c: SchedCmd) {
    s.send(Command::Scheduler(c));
}

fn next_request(s: &mut AppState) -> u64 {
    s.next_request += 1;
    s.next_request
}

pub fn refresh(s: &mut AppState) {
    let request = next_request(s);
    let ui = &mut s.scheduler;
    ui.loading = true;
    ui.load_request = request;
    ui.last_load = Some(Instant::now());
    send(s, SchedCmd::Load { request });
}

/// Ask for `[from, to)` unless it is already on screen or in flight.
pub fn ensure_calendar(s: &mut AppState, from: i64, to: i64) {
    let ui = &mut s.scheduler;
    if ui.calendar_range == (from, to) && !ui.calendar_stale {
        return;
    }
    ui.calendar_range = (from, to);
    ui.calendar_stale = false;
    let request = next_request(s);
    s.scheduler.calendar_request = request;
    let iso = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap_or_default()
            .to_rfc3339()
    };
    send(
        s,
        SchedCmd::Calendar {
            request,
            from: iso(from),
            to: iso(to),
        },
    );
}

/// Re-read a visible page every [`POLL`].
pub fn tick(s: &mut AppState) {
    if s.scheduler.last_load.is_none_or(|t| t.elapsed() >= POLL) && !s.scheduler.loading {
        refresh(s);
    }
}

fn task_title_of(s: &AppState, id: &str) -> String {
    s.scheduler
        .snapshot
        .as_ref()
        .and_then(|snap| snap.tasks.iter().find(|v| v.task.id == id))
        .map(|v| task_title(&v.task).to_string())
        .unwrap_or_default()
}

/// The modal's seed: the open workspace (or the first active one).
fn new_form(s: &AppState) -> Form {
    let ws = s
        .selected_workspace
        .clone()
        .filter(|id| s.active_workspaces().any(|w| &w.id == id))
        .or_else(|| s.active_workspaces().next().map(|w| w.id.clone()));
    let repo = ws
        .as_deref()
        .and_then(|id| s.workspaces.iter().find(|w| w.id == id))
        .map(|w| w.repository_id.clone())
        .or_else(|| s.repos.first().map(|r| r.id.clone()))
        .unwrap_or_default();
    let session = ws
        .as_deref()
        .and_then(|w| s.active_session_id(w))
        .map(str::to_string);
    Form::create(repo, ws, session, Utc::now())
}

fn load_form_sessions(s: &mut AppState) {
    if let Some(WsChoice::Existing(ws)) = s.scheduler.form.as_ref().map(|f| f.workspace.clone())
        && !s.scheduler.form_sessions.contains_key(&ws)
    {
        send(s, SchedCmd::Sessions { workspace_id: ws });
    }
}

/// Keep the session choice inside the workspace's sessions once they're
/// known: a stale one drops to the first session, or "new session".
fn reconcile_session(s: &mut AppState) {
    let Some(form) = s.scheduler.form.as_mut() else {
        return;
    };
    let WsChoice::Existing(ws) = &form.workspace else {
        return;
    };
    let Some(list) = s.scheduler.form_sessions.get(ws) else {
        return;
    };
    if let SessionChoice::Existing(cs) = &form.session
        && !list.iter().any(|(id, _)| id == cs)
    {
        form.session = list.first().map_or(SessionChoice::NewEachRun, |(id, _)| {
            SessionChoice::Existing(id.clone())
        });
    }
}

pub fn apply(s: &mut AppState, a: SchedAction) {
    match a {
        SchedAction::Open => {
            s.view = View::Scheduler;
            let ui = &mut s.scheduler;
            ui.view_picked = false;
            ui.anchor = Some(local_date(Utc::now().timestamp_millis()));
            ui.selected = None;
            ui.calendar_stale = true;
            refresh(s);
        }
        SchedAction::Refresh => refresh(s),
        SchedAction::SetView(v) => {
            s.scheduler.view = v;
            s.scheduler.view_picked = true;
            s.scheduler.selected = None;
        }
        SchedAction::Shift(dir) => {
            let days = s
                .scheduler
                .derived
                .as_ref()
                .map_or(7, |d| d.week_days.max(1)) as i64;
            let days = if s.scheduler.view == SchedView::Day {
                1
            } else {
                days
            };
            let ui = &mut s.scheduler;
            let today = local_date(Utc::now().timestamp_millis());
            ui.anchor = Some(ui.anchor.unwrap_or(today) + chrono::Duration::days(dir * days));
            ui.selected = None;
        }
        SchedAction::Today => {
            s.scheduler.anchor = Some(local_date(Utc::now().timestamp_millis()));
            s.scheduler.selected = None;
        }
        SchedAction::SetFilter(f) => {
            s.scheduler.filter = f;
            s.scheduler.filter_gen += 1;
        }
        SchedAction::SetWorkspaceFilter(w) => {
            s.scheduler.workspace_filter = w;
            s.scheduler.filter_gen += 1;
        }
        SchedAction::Select(k) => s.scheduler.selected = k,
        SchedAction::ToggleExpanded(id) => {
            if !s.scheduler.expanded.remove(&id) {
                s.scheduler.expanded.insert(id.clone());
                send(s, SchedCmd::Runs { task_id: id });
            }
        }
        SchedAction::Pause(id) => {
            s.scheduler.busy = Some(id.clone());
            s.scheduler.error = None;
            send(s, SchedCmd::Pause { id });
        }
        SchedAction::Resume(id) => {
            s.scheduler.busy = Some(id.clone());
            s.scheduler.error = None;
            send(s, SchedCmd::Resume { id });
        }
        SchedAction::AskDelete(id) => {
            let title = task_title_of(s, &id);
            s.confirm = Some(crate::ui::modal::Confirm {
                title: t("scheduler", "delete").to_string(),
                body: title,
                confirm: t("scheduler", "delete").to_string(),
                danger: true,
                action: Action::Scheduler(SchedAction::Delete(id)),
            });
        }
        SchedAction::Delete(id) => {
            if s.scheduler
                .selected
                .as_ref()
                .is_some_and(|k| key_task(k) == Some(id.as_str()))
            {
                s.scheduler.selected = None;
            }
            s.scheduler.busy = Some(id.clone());
            s.scheduler.error = None;
            send(s, SchedCmd::Delete { ids: vec![id] });
        }
        SchedAction::ClearFinished => {
            let ids: Vec<String> = s
                .scheduler
                .snapshot
                .as_ref()
                .map(|snap| {
                    snap.tasks
                        .iter()
                        .filter(|v| {
                            crate::views::scheduler::model::task_status(&v.task, false)
                                == crate::views::scheduler::model::TaskStatus::Done
                        })
                        .map(|v| v.task.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            if !ids.is_empty() {
                s.scheduler.error = None;
                send(s, SchedCmd::Delete { ids });
            }
        }
        SchedAction::RunNow(id) => {
            s.scheduler.busy = Some(id.clone());
            s.scheduler.error = None;
            send(s, SchedCmd::RunNow { id });
        }
        SchedAction::OpenSession {
            workspace_id,
            session_id,
        } => {
            s.scheduler.error = None;
            if !s.workspaces.iter().any(|w| w.id == workspace_id) {
                s.scheduler.error = Some(t("scheduler", "workspace_deleted").to_string());
                return;
            }
            let archived = s
                .scheduler
                .snapshot
                .as_ref()
                .and_then(|snap| snap.sessions.get(&session_id))
                .is_some_and(|i| i.archived);
            if archived {
                s.scheduler.error = Some(t("scheduler", "session_archived").to_string());
                return;
            }
            s.act(Action::JumpToPrompt {
                workspace_id,
                chat_session_id: session_id,
            });
        }
        SchedAction::NewTask => {
            s.scheduler.selected = None;
            s.scheduler.form = Some(new_form(s));
            load_form_sessions(s);
        }
        SchedAction::EditTask(id) => {
            let form = s
                .scheduler
                .snapshot
                .as_ref()
                .and_then(|snap| snap.tasks.iter().find(|v| v.task.id == id))
                .map(|v| Form::edit(v, Utc::now()));
            s.scheduler.selected = None;
            s.scheduler.form = form;
            load_form_sessions(s);
        }
        SchedAction::CloseForm => s.scheduler.form = None,
        SchedAction::FormRepo(repo) => {
            let first = s
                .active_workspaces()
                .filter(|w| w.repository_id == repo)
                .min_by_key(|w| w.sort_order)
                .map(|w| w.id.clone());
            let Some(form) = s.scheduler.form.as_mut() else {
                return;
            };
            form.repo_id = repo.clone();
            // Keep an explicit "new workspace each run" across repo switches.
            if let WsChoice::Existing(ws) = &form.workspace {
                let fits = s
                    .workspaces
                    .iter()
                    .any(|w| &w.id == ws && w.repository_id == repo);
                if !fits {
                    form.workspace = first.map_or(WsChoice::NewEachRun, WsChoice::Existing);
                }
            }
            load_form_sessions(s);
            reconcile_session(s);
        }
        SchedAction::FormWorkspace(ws) => {
            if let Some(form) = s.scheduler.form.as_mut() {
                form.workspace = ws;
            }
            load_form_sessions(s);
            reconcile_session(s);
        }
        SchedAction::Submit => {
            let Some(form) = s.scheduler.form.as_mut() else {
                return;
            };
            match form.validate() {
                Ok(submit) => {
                    form.error = None;
                    form.submitting = true;
                    let edit_id = form.edit_id.clone();
                    send(
                        s,
                        SchedCmd::Save {
                            edit_id,
                            submit: Box::new(submit),
                        },
                    );
                }
                Err(key) => {
                    form.error = Some(crate::i18n::try_t("scheduler", key).unwrap_or(key).into());
                }
            }
        }
    }
}

fn key_task(k: &SlotKey) -> Option<&str> {
    match k {
        SlotKey::Band(t) | SlotKey::Lane(t) | SlotKey::Fire(t, _) => Some(t),
        SlotKey::Run(_) => None,
    }
}

pub fn apply_update(s: &mut AppState, u: SchedUpdate) {
    let ui = &mut s.scheduler;
    match u {
        SchedUpdate::Loaded { request, result } => {
            if request != ui.load_request {
                return;
            }
            ui.loading = false;
            match result {
                Ok(snap) => {
                    ui.snapshot = Some(*snap);
                    ui.snapshot_gen += 1;
                    // Tasks changed: the calendar re-reads its range.
                    ui.calendar_stale = true;
                    // Re-read open histories (a fire may have landed).
                    let open: Vec<String> = ui.expanded.iter().cloned().collect();
                    for task_id in open {
                        send(s, SchedCmd::Runs { task_id });
                    }
                }
                // Tolerant: keep the previous lists rather than blanking.
                Err(e) => ui.error = Some(e),
            }
        }
        SchedUpdate::Calendar { request, result } => {
            if request != ui.calendar_request {
                return;
            }
            match result {
                Ok(cal) => {
                    ui.calendar = Some(ParsedCalendar::from_core(&cal));
                    ui.calendar_gen += 1;
                    ui.calendar_error = None;
                }
                // Keep the last good calendar on a transient failure.
                Err(e) => ui.calendar_error = Some(e),
            }
        }
        SchedUpdate::Runs { task_id, runs } => {
            ui.history.insert(task_id, runs);
        }
        SchedUpdate::Sessions {
            workspace_id,
            sessions,
        } => {
            ui.form_sessions.insert(workspace_id, sessions);
            reconcile_session(s);
        }
        SchedUpdate::Saved { result } => match result {
            Ok(()) => {
                ui.form = None;
                refresh(s);
            }
            Err(e) => {
                if let Some(f) = ui.form.as_mut() {
                    f.submitting = false;
                    f.error = Some(e);
                } else {
                    s.toasts.push(ToastKind::Error, e);
                }
            }
        },
        SchedUpdate::Changed { id, error } => {
            crate::views::settings::sections::agents::automation::ran(
                s,
                id.as_deref(),
                error.as_deref(),
            );
            let ui = &mut s.scheduler;
            if ui.busy == id || id.is_none() {
                ui.busy = None;
            }
            if let Some(e) = error {
                ui.error = Some(e);
            }
            refresh(s);
        }
        // Only a page that has loaded re-reads; a closed one loads on open.
        SchedUpdate::Fired => {
            crate::views::settings::sections::agents::automation::fired(s);
            let ui = &mut s.scheduler;
            if ui.snapshot.is_some() {
                refresh(s);
            }
        }
        SchedUpdate::WorkspaceAdded {
            workspace,
            default_session_id,
        } => {
            if !s.workspaces.iter().any(|w| w.id == workspace.id) {
                s.active_session
                    .insert(workspace.id.clone(), default_session_id);
                s.workspaces.push(*workspace);
            }
        }
        SchedUpdate::SessionAdded(session) => {
            // Only a list already loaded; an unloaded one reads the row.
            if let Some(list) = s.sessions.get_mut(&session.workspace_id)
                && !list.iter().any(|x| x.id == session.id)
            {
                list.push(*session);
            }
        }
    }
}

#[cfg(test)]
#[path = "scheduler_state_tests.rs"]
mod tests;
