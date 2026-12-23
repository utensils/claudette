//! Loops & Schedules: the 54px
//! header, the summary strip (counts, next up, refresh, New scheduled task),
//! the toolbar (Week | Day | List, date navigation, status chips, workspace
//! filter, search, Clear finished), then the Week or Day calendar beside the
//! "Up next" agenda, or the List of loops, schedules and recent activity.
//! The create / edit modal is drawn over it.

pub mod agenda;
pub mod calendar;
pub mod fmt;
pub mod form;
pub mod list;
mod list_widgets;
pub mod modal;
pub mod model;
mod toolbar;
mod week;

use chrono::{NaiveDate, Utc};
use egui::{Frame, Margin, Response, ScrollArea, Sense, Stroke, Ui, Vec2, vec2};

use claudette::scheduling::ScheduledTask;

use crate::backend::scheduler::Snapshot;
use crate::scheduler_state::{SchedAction, ensure_calendar, tick};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::panel_header::panel_header;
use crate::ui::primitives::{label, text_font};
use crate::views::Cx;

use model::{
    Agenda, DayLane, MINUTE_MS, SchedView, StatusFilter, Summary, TaskStatus, WeekLayout,
    build_agenda, layout_day, layout_week, live_session, local_date, matches_filter,
    needs_attention, sort_soonest, summarize, task_status, view_range, week_days_for_width,
};

const NS: &str = "scheduler";

pub(crate) fn tr(key: &'static str) -> &'static str {
    crate::i18n::t(NS, key)
}

pub(crate) fn trf(key: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    crate::i18n::tf(NS, key, args)
}

/// Below this page width the page opens on List.
const LIST_FIRST_WIDTH: f32 = 760.0;
/// Below this width the agenda sits above the calendar.
const NARROW_WIDTH: f32 = 1100.0;
/// The agenda column (`grid-template-columns: 1fr 300px`, gap 16).
const AGENDA_W: f32 = 300.0;
const LAYOUT_GAP: f32 = 16.0;

const STATUS_FILTERS: [(StatusFilter, &str); 4] = [
    (StatusFilter::All, "filter_all"),
    (StatusFilter::Active, "filter_active"),
    (StatusFilter::Paused, "filter_paused"),
    (StatusFilter::Attention, "filter_attention"),
];

#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    snapshot: u64,
    calendar: u64,
    filter: u64,
    from: i64,
    to: i64,
    view: SchedView,
    minute: i64,
    running: u64,
    narrow: bool,
}

/// Everything the page draws, rebuilt only when an input changes.
#[derive(Debug)]
pub struct Derived {
    key: Key,
    pub status: Vec<TaskStatus>,
    pub visible: Vec<bool>,
    pub summary: Summary,
    pub loops: Vec<usize>,
    pub schedules: Vec<usize>,
    pub finished: usize,
    pub counts: [usize; 4],
    /// Days the week view shows at this width (3 or 7).
    pub week_days: usize,
    pub days: Vec<NaiveDate>,
    /// The calendar on hand is for the range shown.
    pub calendar_current: bool,
    pub week: WeekLayout,
    pub day: Vec<DayLane>,
    pub agenda: Agenda,
    pub attention: Vec<usize>,
    pub paused: Vec<usize>,
}

fn running_of(s: &AppState, snap: &Snapshot) -> Vec<bool> {
    snap.tasks
        .iter()
        .map(|v| live_session(v).is_some_and(|cs| s.session_running(cs)))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn derive(
    s: &AppState,
    key: Key,
    running: &[bool],
    week_days: usize,
    days: Vec<NaiveDate>,
    narrow: bool,
) -> Derived {
    let empty = Snapshot::default();
    let snap = s.scheduler.snapshot.as_ref().unwrap_or(&empty);
    let ui = &s.scheduler;
    let tasks = &snap.tasks;
    let status: Vec<TaskStatus> = tasks
        .iter()
        .zip(running)
        .map(|(v, r)| task_status(&v.task, *r))
        .collect();
    let ws = ui.workspace_filter.as_deref();
    let visible: Vec<bool> = tasks
        .iter()
        .zip(&status)
        .map(|(v, st)| matches_filter(v, *st, ui.filter, &ui.query, ws))
        .collect();
    let mut idx: Vec<usize> = (0..tasks.len()).filter(|i| visible[*i]).collect();
    sort_soonest(tasks, &mut idx);
    let (loops, schedules): (Vec<usize>, Vec<usize>) = idx
        .into_iter()
        .partition(|i| model::is_loop(&tasks[*i].task));
    let mut counts = [0usize; 4];
    for (slot, (f, _)) in counts.iter_mut().zip(STATUS_FILTERS) {
        *slot = tasks
            .iter()
            .zip(&status)
            .filter(|(v, st)| matches_filter(v, **st, f, "", ws))
            .count();
    }
    let cal = ui
        .calendar
        .as_ref()
        .filter(|c| (c.from, c.to) == (key.from, key.to));
    let empty_cal = model::ParsedCalendar::default();
    let c = cal.unwrap_or(&empty_cal);
    let week = if key.view == SchedView::Week {
        layout_week(c, &days, tasks, &visible, &status)
    } else {
        WeekLayout::default()
    };
    let day = if key.view == SchedView::Day {
        layout_day(c, days[0], tasks, &visible)
    } else {
        Vec::new()
    };
    let limit = if narrow { 5 } else { 24 };
    Derived {
        key,
        summary: summarize(tasks, &status),
        finished: status.iter().filter(|s| **s == TaskStatus::Done).count(),
        attention: (0..tasks.len())
            .filter(|i| visible[*i] && needs_attention(status[*i]))
            .collect(),
        paused: (0..tasks.len())
            .filter(|i| visible[*i] && status[*i] == TaskStatus::Paused)
            .collect(),
        agenda: build_agenda(c, tasks, &visible, key.minute, limit),
        calendar_current: cal.is_some(),
        status,
        visible,
        loops,
        schedules,
        counts,
        week_days,
        days,
        week,
        day,
    }
}

// --------------------------------------------------------------- labels

/// Names for a task's repository, workspace, target session and backend.
pub(crate) struct Labels<'a> {
    s: &'a AppState,
    snap: &'a Snapshot,
}

impl Labels<'_> {
    pub fn workspace_name(&self, id: &str) -> String {
        match self.s.workspaces.iter().find(|w| w.id == id) {
            Some(w) if !w.branch_name.is_empty() => w.branch_name.clone(),
            Some(w) => w.name.clone(),
            None => short(id),
        }
    }

    pub fn workspace(&self, task: &ScheduledTask) -> String {
        if task.create_new_workspace {
            return self
                .s
                .repos
                .iter()
                .find(|r| r.id == task.repository_id)
                .map_or_else(|| short(&task.repository_id), |r| r.name.clone());
        }
        task.workspace_id
            .as_deref()
            .map_or_else(|| "—".to_string(), |id| self.workspace_name(id))
    }

    pub fn session(&self, id: &str) -> String {
        self.snap
            .sessions
            .get(id)
            .map(|i| i.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| short(id))
    }

    pub fn target(&self, task: &ScheduledTask) -> String {
        if task.create_new_workspace {
            return tr("target_new_workspace").into();
        }
        if task.create_new_session {
            return tr("target_new_session").into();
        }
        task.chat_session_id
            .as_deref()
            .map_or_else(|| "—".to_string(), |id| self.session(id))
    }

    pub fn backend(&self, task: &ScheduledTask) -> Option<String> {
        let id = task.backend_id.as_deref()?;
        Some(
            self.s
                .agents
                .backends
                .iter()
                .find(|b| b.id == id)
                .map_or_else(|| id.to_string(), |b| b.label.clone()),
        )
    }

    /// "Anthropic · opus", for the badge and the card.
    pub fn backend_model(&self, task: &ScheduledTask) -> Option<String> {
        // A model alone is not badged: only a pinned backend is marked.
        let backend = self.backend(task)?;
        Some(match task.model.as_deref() {
            Some(m) => format!("{backend} · {m}"),
            None => backend,
        })
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// What every sub-view reads.
pub(crate) struct Page<'a> {
    pub t: &'a ThemeTokens,
    pub snap: &'a Snapshot,
    pub d: &'a Derived,
    pub labels: Labels<'a>,
    pub now: i64,
    pub minute_now: i64,
    pub busy: Option<&'a str>,
    pub view: SchedView,
    pub selected: Option<&'a model::SlotKey>,
    pub expanded: &'a std::collections::HashSet<String>,
    pub history:
        &'a std::collections::HashMap<String, Vec<claudette::scheduling::ScheduledTaskRun>>,
}

impl Page<'_> {
    pub fn status_label(&self, i: usize) -> String {
        status_label(&self.snap.tasks[i].task, self.d.status[i])
    }
}

/// The status pill's words, with the reason for an automatic disable.
pub fn status_label(task: &ScheduledTask, status: TaskStatus) -> String {
    match status {
        TaskStatus::Running => tr("status_running").into(),
        TaskStatus::Active => tr("status_active").into(),
        TaskStatus::Paused => tr("status_paused").into(),
        TaskStatus::Failing => trf("status_failing", &[("n", &task.failure_count)]),
        TaskStatus::Done => tr("status_done").into(),
        TaskStatus::Disabled => match task.disabled_reason.as_deref() {
            Some("workspace_unavailable" | "workspace_archived") => {
                tr("status_disabled_workspace").into()
            }
            Some("terminal_dispatch_error") => tr("status_disabled_error").into(),
            _ => tr("status_disabled").into(),
        },
    }
}

// ---------------------------------------------------------- small widgets

pub(crate) fn icon(ui: &mut Ui, glyph: &str, size: f32, color: egui::Color32) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(r) {
        icons::paint(ui.painter(), r, glyph, color);
    }
    resp
}

pub(crate) fn running_glyph(ui: &mut Ui, t: &ThemeTokens) -> Response {
    agent_status::agent_status(ui, t, AgentState::Running, GlyphSize::X1)
}

/// An underlined text button: muted, primary on hover.
pub(crate) fn link(ui: &mut Ui, t: &ThemeTokens, s: &str, size: f32) -> Response {
    let font = sans(size, Weight::Regular);
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), font, egui::Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
    let c = if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    ui.painter().galley(r.min, g, c);
    ui.painter().hline(
        r.x_range(),
        r.bottom() + 1.0,
        Stroke::new(1.0, c.gamma_multiply(0.8)),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ------------------------------------------------------------------ page

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    tick(s);
    let t = cx.t;
    let now = Utc::now().timestamp_millis();
    let minute_now = now - now.rem_euclid(MINUTE_MS);
    let page_w = ui.available_width();
    let body_w = (page_w - 40.0).max(240.0);
    if !s.scheduler.view_picked {
        s.scheduler.view_picked = true;
        s.scheduler.view = if page_w < LIST_FIRST_WIDTH {
            SchedView::List
        } else {
            SchedView::Week
        };
    }
    let today = local_date(minute_now);
    let anchor = *s.scheduler.anchor.get_or_insert(today);
    let view = s.scheduler.view;
    let narrow = body_w < NARROW_WIDTH;
    let week_days = week_days_for_width(body_w);
    let n = if view == SchedView::Day { 1 } else { week_days };
    let (days, from, to) = view_range(anchor, n);
    if view != SchedView::List {
        ensure_calendar(s, from, to);
    }

    // Rebuild the layouts only when an input moved.
    let running = s
        .scheduler
        .snapshot
        .as_ref()
        .map(|snap| running_of(s, snap))
        .unwrap_or_default();
    let running_hash = running
        .iter()
        .enumerate()
        .filter(|(_, r)| **r)
        .fold(0u64, |h, (i, _)| {
            h.wrapping_mul(31).wrapping_add(i as u64 + 1)
        });
    let key = Key {
        snapshot: s.scheduler.snapshot_gen,
        calendar: s.scheduler.calendar_gen,
        filter: s.scheduler.filter_gen,
        from,
        to,
        view,
        minute: minute_now,
        running: running_hash,
        narrow,
    };
    if s.scheduler.derived.as_ref().is_none_or(|d| d.key != key) {
        let d = derive(s, key, &running, week_days, days, narrow);
        s.scheduler.derived = Some(Box::new(d));
    }

    // Countdowns tick each second in the List; the calendar each minute.
    let armed = s
        .scheduler
        .snapshot
        .as_ref()
        .is_some_and(|snap| snap.tasks.iter().any(|v| v.task.enabled));
    let wait = if view == SchedView::List && armed {
        1000 - now.rem_euclid(1000)
    } else {
        MINUTE_MS - now.rem_euclid(MINUTE_MS) + 50
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(wait as u64));

    panel_header(
        ui,
        t,
        cx.chrome,
        "scheduler",
        |ui| {
            label(
                ui,
                text_font(
                    tr("title"),
                    sans(Type::BodyStrong.size(), Weight::SemiBold),
                    t.c.text_primary,
                ),
            );
        },
        |_| {},
    );

    let mut out: Vec<SchedAction> = Vec::new();
    let mut query = std::mem::take(&mut s.scheduler.query);
    let mut query_changed = false;
    {
        let s_ref: &AppState = s;
        let empty = Snapshot::default();
        let snap = s_ref.scheduler.snapshot.as_ref().unwrap_or(&empty);
        if let Some(d) = s_ref.scheduler.derived.as_deref() {
            let page = Page {
                t,
                snap,
                d,
                labels: Labels { s: s_ref, snap },
                now,
                minute_now,
                busy: s_ref.scheduler.busy.as_deref(),
                view,
                selected: s_ref.scheduler.selected.as_ref(),
                expanded: &s_ref.scheduler.expanded,
                history: &s_ref.scheduler.history,
            };
            ScrollArea::vertical()
                .id_salt("scheduler-body")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 20,
                            right: 20,
                            top: 14,
                            bottom: 32,
                        })
                        .show(ui, |ui| {
                            ui.set_width(body_w);
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            toolbar::summary(ui, &page, &mut out);
                            toolbar::toolbar(
                                ui,
                                s_ref,
                                &page,
                                anchor,
                                today,
                                &mut query,
                                &mut query_changed,
                                &mut out,
                            );
                            if let Some(e) = &s_ref.scheduler.error {
                                toolbar::error_box(ui, t, e);
                            }
                            if view != SchedView::List
                                && let Some(e) = &s_ref.scheduler.calendar_error
                            {
                                toolbar::error_box(ui, t, &trf("calendar_error", &[("error", e)]));
                            }
                            ui.add_space(16.0);
                            match view {
                                SchedView::List => list::show(ui, &page, &mut out),
                                _ if snap.tasks.is_empty() => toolbar::empty_state(ui, t),
                                _ => calendar_layout(ui, &page, body_w, narrow, &mut out),
                            }
                        });
                });
        }
    }
    s.scheduler.query = query;
    if query_changed {
        s.scheduler.filter_gen += 1;
    }

    if let Some(mut form) = s.scheduler.form.take() {
        modal::show(ui.ctx(), t, s, &mut form, &mut out);
        s.scheduler.form = Some(form);
    }
    for a in out {
        s.act(Action::Scheduler(a));
    }
}

/// The calendar beside (or, narrow, under) the agenda.
fn calendar_layout(ui: &mut Ui, page: &Page, w: f32, narrow: bool, out: &mut Vec<SchedAction>) {
    if narrow {
        ui.vertical(|ui| {
            ui.set_width(w);
            agenda::show(ui, page, w, out);
            ui.add_space(LAYOUT_GAP);
            calendar::show(ui, page, w, out);
        });
        return;
    }
    let cal_w = (w - AGENDA_W - LAYOUT_GAP).max(240.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = LAYOUT_GAP;
        ui.vertical(|ui| {
            ui.set_width(cal_w);
            calendar::show(ui, page, cal_w, out);
        });
        ui.vertical(|ui| {
            ui.set_width(AGENDA_W);
            agenda::show(ui, page, AGENDA_W, out);
        });
    });
}
