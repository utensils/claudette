//! Pure Loops & Schedules logic: task status, filters and the summary strip, the Week / Day / agenda layouts, and the calendar geometry the painters use. Times
//! are Unix milliseconds; days are local calendar dates.

use chrono::{DateTime, Local, NaiveDate, TimeZone, Timelike};
use claudette::scheduling::{PAUSED_BY_USER_REASON, ScheduledTask, ScheduledTaskKind};

use crate::backend::scheduler::TaskView;

/// Which of the page's layouts is showing (UI state, never persisted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SchedView {
    #[default]
    Week,
    Day,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Active,
    Paused,
    Attention,
}

/// Where a task stands, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Running,
    Failing,
    Disabled,
    Paused,
    Active,
    Done,
}

/// What a selected calendar item is: a band or lane (a task as a whole),
/// an upcoming fire, or a recorded run.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SlotKey {
    Band(String),
    Lane(String),
    Fire(String, i64),
    Run(String),
}

// ------------------------------------------------------------------ time

pub const MINUTE_MS: i64 = 60_000;
pub const DAY_MS: i64 = 24 * 60 * MINUTE_MS;

pub fn parse_ms(v: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(v)
        .ok()
        .map(|d| d.timestamp_millis())
}

pub fn local(ms: i64) -> DateTime<Local> {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| DateTime::<Local>::from(DateTime::UNIX_EPOCH))
}

pub fn local_date(ms: i64) -> NaiveDate {
    local(ms).date_naive()
}

/// Local midnight of `day` (the earliest, across a DST fold).
pub fn midnight_ms(day: NaiveDate) -> i64 {
    let naive = day.and_hms_opt(0, 0, 0).unwrap_or_default();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            Local
                .from_local_datetime(&(naive + chrono::Duration::hours(1)))
                .earliest()
        })
        .map(|d| d.timestamp_millis())
        .unwrap_or_default()
}

/// Local wall-clock minutes since midnight: 09:00 sits at 09:00 on a 23-
/// or 25-hour day.
pub fn minute_of_day(ms: i64) -> u32 {
    let d = local(ms);
    d.hour() * 60 + d.minute()
}

/// `days` local days from `anchor`, and the `[from, to)` range in ms.
pub fn view_range(anchor: NaiveDate, days: usize) -> (Vec<NaiveDate>, i64, i64) {
    let list: Vec<NaiveDate> = (0..days as i64)
        .map(|i| anchor + chrono::Duration::days(i))
        .collect();
    let end = anchor + chrono::Duration::days(days as i64);
    (list, midnight_ms(anchor), midnight_ms(end))
}

pub fn day_index(days: &[NaiveDate], ms: i64) -> Option<usize> {
    let d = local_date(ms);
    days.iter().position(|x| *x == d)
}

/// Days the week view shows for a page this wide (`weekDaysForWidth`).
pub fn week_days_for_width(width: f32) -> usize {
    if width > 0.0 && width < 1100.0 { 3 } else { 7 }
}

// ----------------------------------------------------------------- tasks

pub fn is_loop(task: &ScheduledTask) -> bool {
    task.kind == ScheduledTaskKind::Cron && task.recurring
}

/// What the page shows for a task: its name, else its prompt's first line.
pub fn task_title(task: &ScheduledTask) -> &str {
    match task.name.as_deref().filter(|n| !n.is_empty()) {
        Some(n) => n,
        None => task.prompt.lines().next().unwrap_or_default(),
    }
}

pub fn task_status(task: &ScheduledTask, running: bool) -> TaskStatus {
    if running {
        return TaskStatus::Running;
    }
    if !task.enabled {
        return match task.disabled_reason.as_deref() {
            Some(PAUSED_BY_USER_REASON) => TaskStatus::Paused,
            Some(_) => TaskStatus::Disabled,
            None => TaskStatus::Done,
        };
    }
    if task.failure_count > 0 && task.last_error.is_some() {
        TaskStatus::Failing
    } else {
        TaskStatus::Active
    }
}

pub fn needs_attention(status: TaskStatus) -> bool {
    matches!(status, TaskStatus::Failing | TaskStatus::Disabled)
}

/// Whether "Resume" applies: a fired wakeup can't be re-armed.
pub fn can_resume(task: &ScheduledTask) -> bool {
    if task.enabled {
        return false;
    }
    task.kind != ScheduledTaskKind::Wakeup || task.disabled_reason.is_some()
}

/// Only tasks that have never fired are editable.
pub fn can_edit(v: &TaskView) -> bool {
    v.task.last_fired_at.is_none() && !v.has_runs
}

/// The workspace / session whose live status says the task is running: its
/// fixed target, or the one the last fire created.
pub fn live_session(v: &TaskView) -> Option<&str> {
    if v.task.create_new_workspace || v.task.create_new_session {
        return v.last_run.as_ref()?.chat_session_id.as_deref();
    }
    v.task.chat_session_id.as_deref()
}

/// Fraction from the previous fire (or creation) to the next one.
pub fn cycle_progress(task: &ScheduledTask, now: i64) -> Option<f32> {
    if !task.enabled {
        return None;
    }
    let end = parse_ms(task.next_fire_at.as_deref()?)?;
    let start = parse_ms(task.last_fired_at.as_deref().unwrap_or(&task.created_at))?;
    if end <= start {
        return None;
    }
    Some(((now - start) as f32 / (end - start) as f32).clamp(0.0, 1.0))
}

/// Compact duration until `target` ("3d 4h", "12m 5s", "0s").
pub fn format_countdown(target: Option<i64>, now: i64) -> String {
    let Some(target) = target else {
        return "—".into();
    };
    let mut delta = ((target - now) as f64 / 1000.0).round() as i64;
    if delta <= 0 {
        return "0s".into();
    }
    let d = delta / 86_400;
    delta -= d * 86_400;
    let h = delta / 3600;
    delta -= h * 3600;
    let m = delta / 60;
    let s = delta - m * 60;
    let mut parts: Vec<String> = Vec::with_capacity(3);
    if d > 0 {
        parts.push(format!("{d}d"));
    }
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if d == 0 && h == 0 && (s > 0 || parts.is_empty()) {
        parts.push(format!("{s}s"));
    }
    parts.truncate(2);
    parts.join(" ")
}

/// Compact time since `then` ("5m", "2h 10m", "3d").
pub fn format_ago(then: Option<i64>, now: i64) -> String {
    let Some(then) = then else {
        return "—".into();
    };
    let secs = (((now - then) as f64) / 1000.0).round().max(0.0) as i64;
    if secs < 60 {
        return format!("{secs}s");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    if hours < 24 {
        return if mins % 60 > 0 {
            format!("{hours}h {}m", mins % 60)
        } else {
            format!("{hours}h")
        };
    }
    format!("{}d", hours / 24)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub looping: usize,
    pub scheduled: usize,
    pub running: usize,
    pub attention: usize,
    pub paused: usize,
    /// Index of the armed task that fires soonest.
    pub next_up: Option<usize>,
}

pub fn summarize(tasks: &[TaskView], status: &[TaskStatus]) -> Summary {
    let mut out = Summary::default();
    let mut best: Option<&str> = None;
    for (i, (v, st)) in tasks.iter().zip(status).enumerate() {
        if *st == TaskStatus::Running {
            out.running += 1;
        }
        if needs_attention(*st) {
            out.attention += 1;
        }
        if *st == TaskStatus::Paused {
            out.paused += 1;
        }
        if !v.task.enabled {
            continue;
        }
        if is_loop(&v.task) {
            out.looping += 1;
        } else {
            out.scheduled += 1;
        }
        if let Some(next) = v.task.next_fire_at.as_deref()
            && best.is_none_or(|b| next < b)
        {
            best = Some(next);
            out.next_up = Some(i);
        }
    }
    out
}

pub fn matches_filter(
    v: &TaskView,
    status: TaskStatus,
    filter: StatusFilter,
    query: &str,
    workspace: Option<&str>,
) -> bool {
    if let Some(ws) = workspace
        && v.task.workspace_id.as_deref() != Some(ws)
    {
        return false;
    }
    let ok = match filter {
        StatusFilter::All => true,
        StatusFilter::Active => matches!(status, TaskStatus::Active | TaskStatus::Running),
        StatusFilter::Paused => status == TaskStatus::Paused,
        StatusFilter::Attention => needs_attention(status),
    };
    if !ok {
        return false;
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let t = &v.task;
    [
        t.name.as_deref(),
        Some(t.prompt.as_str()),
        t.reason.as_deref(),
        t.cron_expr.as_deref(),
        v.human_schedule.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| s.to_lowercase().contains(&q))
}

/// List order: soonest first, unarmed tasks last.
pub fn sort_soonest(tasks: &[TaskView], idx: &mut [usize]) {
    idx.sort_by(|a, b| {
        let x = tasks[*a].task.next_fire_at.as_deref();
        let y = tasks[*b].task.next_fire_at.as_deref();
        match (x, y) {
            (Some(x), Some(y)) => x.cmp(y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
}

#[path = "model_layout.rs"]
mod layout;
pub use layout::*;

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
