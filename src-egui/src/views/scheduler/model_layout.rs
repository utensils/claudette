//! Calendar layouts: the parsed calendar payload, the
//! Week grid (chips with overlap lanes, bands for busy loops), the Day lanes,
//! the "Up next" agenda, and the painters' geometry. Re-exported by `model`.

use std::collections::HashSet;

use chrono::NaiveDate;
use claudette::scheduling::ScheduledTask;
use claudette::scheduling_calendar::ScheduleCalendar;
use egui::{Rect, pos2, vec2};

use crate::backend::scheduler::TaskView;

use super::{
    MINUTE_MS, SchedView, SlotKey, TaskStatus, day_index, is_loop, local_date, midnight_ms,
    minute_of_day, parse_ms,
};

// -------------------------------------------------------------- calendar

/// A calendar payload with its instants parsed once, at load.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedCalendar {
    pub from: i64,
    pub to: i64,
    pub projections: Vec<Projection>,
    pub runs: Vec<CalRun>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Projection {
    pub task_id: String,
    pub fires: Vec<i64>,
    pub truncated: bool,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CalRun {
    pub id: String,
    pub task_id: String,
    pub at: i64,
    pub ok: bool,
}

impl ParsedCalendar {
    pub fn from_core(c: &ScheduleCalendar) -> Self {
        Self {
            from: parse_ms(&c.from).unwrap_or_default(),
            to: parse_ms(&c.to).unwrap_or_default(),
            projections: c
                .projections
                .iter()
                .map(|p| Projection {
                    task_id: p.task_id.clone(),
                    fires: p.fires.iter().filter_map(|f| parse_ms(f)).collect(),
                    truncated: p.truncated,
                    paused: p.paused,
                })
                .collect(),
            runs: c
                .runs
                .iter()
                .filter_map(|r| {
                    Some(CalRun {
                        id: r.id.clone(),
                        task_id: r.task_id.clone(),
                        at: parse_ms(&r.fired_at)?,
                        ok: r.error.is_none(),
                    })
                })
                .collect(),
        }
    }
}

/// A loop that fires more often than this is drawn as a band, not chips.
pub const REPEATING_GAP_MS: i64 = 2 * 60 * MINUTE_MS;
/// Minutes a chip covers on the week grid (18px at 22px an hour).
pub const CHIP_MINUTES: u32 = 50;

/// Whether the median gap between fires is under two hours.
pub fn is_repeating(task: &ScheduledTask, fires: &[i64]) -> bool {
    if !is_loop(task) || fires.len() < 3 {
        return false;
    }
    let mut gaps: Vec<i64> = fires.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    gaps[gaps.len() / 2] < REPEATING_GAP_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FireState {
    Upcoming,
    Paused,
    Ok,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chip {
    pub key: SlotKey,
    pub task: usize,
    pub at: i64,
    pub minute: u32,
    pub state: FireState,
    pub one_shot: bool,
    pub lane: usize,
    pub lanes: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    pub task: usize,
    pub per_day: Vec<u32>,
    pub running: bool,
    pub paused: bool,
    pub truncated: bool,
}

/// Which days a band covers. A truncated projection still fires after its
/// last returned fire, so the band runs to the end of the range.
pub fn band_days(band: &Band) -> Vec<bool> {
    let first = band.per_day.iter().position(|c| *c > 0);
    band.per_day
        .iter()
        .enumerate()
        .map(|(i, c)| *c > 0 || (band.truncated && first.is_some_and(|f| i > f)))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeekLayout {
    pub days: Vec<NaiveDate>,
    /// Chips per day, time order, with overlap lanes.
    pub items: Vec<Vec<Chip>>,
    pub bands: Vec<Band>,
}

/// Lay chips that overlap in time side by side. `items` must be sorted.
pub fn place_day(items: &mut [Chip], span: u32) {
    let mut cluster_start = 0;
    let mut cluster_end: i64 = i64::MIN;
    let mut lane_ends: Vec<u32> = Vec::new();
    let flush = |items: &mut [Chip], from: usize, to: usize| {
        let lanes = items[from..to]
            .iter()
            .map(|c| c.lane + 1)
            .max()
            .unwrap_or(1);
        for c in &mut items[from..to] {
            c.lanes = lanes;
        }
    };
    for i in 0..items.len() {
        let start = items[i].minute;
        if i64::from(start) >= cluster_end {
            flush(items, cluster_start, i);
            cluster_start = i;
            lane_ends.clear();
        }
        let lane = match lane_ends.iter().position(|end| *end <= start) {
            Some(l) => l,
            None => {
                lane_ends.push(0);
                lane_ends.len() - 1
            }
        };
        lane_ends[lane] = start + span;
        items[i].lane = lane;
        items[i].lanes = 1;
        cluster_end = cluster_end.max(i64::from(start + span));
    }
    let n = items.len();
    flush(items, cluster_start, n);
}

/// The week grid: chips per day (past runs with their result, future fires
/// projected) and a band per repeating loop. `visible[i]` says whether task
/// `i` passes the filters; `status[i]` is its status.
pub fn layout_week(
    cal: &ParsedCalendar,
    days: &[NaiveDate],
    tasks: &[TaskView],
    visible: &[bool],
    status: &[TaskStatus],
) -> WeekLayout {
    let mut per_day: Vec<Vec<Chip>> = vec![Vec::new(); days.len()];
    let mut bands = Vec::new();
    let index = |id: &str| tasks.iter().position(|v| v.task.id == id);
    let mut seen: HashSet<usize> = HashSet::new();
    let mut order: Vec<usize> = Vec::new();
    for id in cal
        .projections
        .iter()
        .map(|p| p.task_id.as_str())
        .chain(cal.runs.iter().map(|r| r.task_id.as_str()))
    {
        if let Some(i) = index(id)
            && visible[i]
            && seen.insert(i)
        {
            order.push(i);
        }
    }
    for i in order {
        let task = &tasks[i].task;
        let proj = cal.projections.iter().find(|p| p.task_id == task.id);
        let past: Vec<&CalRun> = cal.runs.iter().filter(|r| r.task_id == task.id).collect();
        let mut all: Vec<i64> = past.iter().map(|r| r.at).collect();
        all.extend(proj.map(|p| p.fires.as_slice()).unwrap_or_default());
        all.sort_unstable();
        if is_repeating(task, &all) {
            let mut counts = vec![0u32; days.len()];
            for ms in &all {
                if let Some(d) = day_index(days, *ms) {
                    counts[d] += 1;
                }
            }
            bands.push(Band {
                task: i,
                per_day: counts,
                running: status[i] == TaskStatus::Running,
                paused: proj.is_some_and(|p| p.paused),
                truncated: proj.is_some_and(|p| p.truncated),
            });
            continue;
        }
        let one_shot = !is_loop(task);
        for ms in proj.map(|p| p.fires.as_slice()).unwrap_or_default() {
            if let Some(d) = day_index(days, *ms) {
                per_day[d].push(Chip {
                    key: SlotKey::Fire(task.id.clone(), *ms),
                    task: i,
                    at: *ms,
                    minute: minute_of_day(*ms),
                    state: if proj.is_some_and(|p| p.paused) {
                        FireState::Paused
                    } else {
                        FireState::Upcoming
                    },
                    one_shot,
                    lane: 0,
                    lanes: 1,
                });
            }
        }
        for r in past {
            if let Some(d) = day_index(days, r.at) {
                per_day[d].push(Chip {
                    key: SlotKey::Run(r.id.clone()),
                    task: i,
                    at: r.at,
                    minute: minute_of_day(r.at),
                    state: if r.ok {
                        FireState::Ok
                    } else {
                        FireState::Failed
                    },
                    one_shot,
                    lane: 0,
                    lanes: 1,
                });
            }
        }
    }
    // Stable: running bands first, otherwise first-seen order.
    bands.sort_by_key(|b| !b.running);
    for list in &mut per_day {
        list.sort_by_key(|c| c.at);
        place_day(list, CHIP_MINUTES);
    }
    WeekLayout {
        days: days.to_vec(),
        items: per_day,
        bands,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayLane {
    pub task: usize,
    /// Upcoming (or paused) fires that day.
    pub fires: Vec<i64>,
    /// Past runs that day: `(at, ok)`.
    pub runs: Vec<(i64, bool)>,
    pub paused: bool,
    pub truncated: bool,
}

/// One lane per visible task with anything on `day`, soonest first.
pub fn layout_day(
    cal: &ParsedCalendar,
    day: NaiveDate,
    tasks: &[TaskView],
    visible: &[bool],
) -> Vec<DayLane> {
    let start = midnight_ms(day);
    let end = midnight_ms(day + chrono::Duration::days(1));
    let mut lanes: Vec<DayLane> = Vec::new();
    let lane = |task: usize, lanes: &mut Vec<DayLane>| -> usize {
        match lanes.iter().position(|l| l.task == task) {
            Some(i) => i,
            None => {
                lanes.push(DayLane {
                    task,
                    fires: Vec::new(),
                    runs: Vec::new(),
                    paused: false,
                    truncated: false,
                });
                lanes.len() - 1
            }
        }
    };
    let index = |id: &str| tasks.iter().position(|v| v.task.id == id);
    for p in &cal.projections {
        let Some(i) = index(&p.task_id).filter(|i| visible[*i]) else {
            continue;
        };
        for ms in p.fires.iter().filter(|ms| **ms >= start && **ms < end) {
            let l = lane(i, &mut lanes);
            lanes[l].fires.push(*ms);
            lanes[l].paused = p.paused;
            lanes[l].truncated = p.truncated;
        }
    }
    for r in &cal.runs {
        let Some(i) = index(&r.task_id).filter(|i| visible[*i]) else {
            continue;
        };
        if r.at >= start && r.at < end {
            let l = lane(i, &mut lanes);
            lanes[l].runs.push((r.at, r.ok));
        }
    }
    let first = |l: &DayLane| {
        l.fires
            .iter()
            .copied()
            .chain(l.runs.iter().map(|r| r.0))
            .min()
            .unwrap_or(i64::MAX)
    };
    lanes.sort_by_key(first);
    lanes
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgendaRow {
    pub task: usize,
    pub at: i64,
    /// For a repeating loop: how many more times it fires that day.
    pub more: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Agenda {
    pub repeating: Vec<AgendaRow>,
    pub groups: Vec<(NaiveDate, Vec<AgendaRow>)>,
}

/// "Up next": fires after `now` grouped by local day; a repeating loop shows
/// once, at the top. Capped at `limit` rows.
pub fn build_agenda(
    cal: &ParsedCalendar,
    tasks: &[TaskView],
    visible: &[bool],
    now: i64,
    limit: usize,
) -> Agenda {
    let mut out = Agenda::default();
    let mut rows = Vec::new();
    for p in &cal.projections {
        let Some(i) = tasks.iter().position(|v| v.task.id == p.task_id) else {
            continue;
        };
        if !visible[i] || p.paused {
            continue;
        }
        let fires: Vec<i64> = p.fires.iter().copied().filter(|ms| *ms >= now).collect();
        let Some(first) = fires.first().copied() else {
            continue;
        };
        if is_repeating(&tasks[i].task, &p.fires) {
            let day = local_date(first);
            let more = fires.iter().filter(|ms| local_date(**ms) == day).count() - 1;
            out.repeating.push(AgendaRow {
                task: i,
                at: first,
                more,
            });
            continue;
        }
        rows.extend(fires.into_iter().map(|at| AgendaRow {
            task: i,
            at,
            more: 0,
        }));
    }
    out.repeating.sort_by_key(|r| r.at);
    rows.sort_by_key(|r| r.at);
    rows.truncate(limit);
    for row in rows {
        let day = local_date(row.at);
        match out.groups.last_mut() {
            Some((d, list)) if *d == day => list.push(row),
            _ => out.groups.push((day, vec![row])),
        }
    }
    out
}

/// The selection key an agenda row maps to in the current view.
pub fn agenda_key(view: SchedView, task_id: &str, at: i64, repeating: bool) -> SlotKey {
    match view {
        SchedView::Day => SlotKey::Lane(task_id.to_string()),
        _ if repeating => SlotKey::Band(task_id.to_string()),
        _ => SlotKey::Fire(task_id.to_string(), at),
    }
}

// -------------------------------------------------------------- geometry

/// Pixels per hour on the week grid (`--hour`).
pub const HOUR_PX: f32 = 22.0;
pub const GRID_PX: f32 = HOUR_PX * 24.0;
/// The hour-label gutter (`--gutter`).
pub const GUTTER_PX: f32 = 44.0;
pub const CHIP_H: f32 = 18.0;
pub const CARD_W: f32 = 320.0;
/// Rough card height, to keep it inside the grid near the bottom.
pub const CARD_PX: f32 = 260.0;
/// Day view: the lane head and the track's side margins.
pub const LANE_HEAD_W: f32 = 240.0;
pub const TRACK_MARGIN: f32 = 20.0;
/// Above this many marks a lane draws thin ticks instead of squares.
pub const TICK_THRESHOLD: usize = 24;

/// A chip's rect inside a day column whose top-left is `col.min`.
pub fn chip_rect(col: Rect, minute: u32, lane: usize, lanes: usize) -> Rect {
    let w = col.width() / lanes.max(1) as f32;
    let top = col.top() + minute as f32 / 60.0 * HOUR_PX - 1.0;
    Rect::from_min_size(
        pos2(col.left() + lane as f32 * w + 3.0, top),
        vec2((w - 6.0).max(1.0), CHIP_H),
    )
}

/// Where a chip's card opens: beside its column, toward the side with room
/// (left of the last two columns), and kept inside the grid.
pub fn week_card_pos(
    grid: Rect,
    col: Rect,
    col_index: usize,
    cols: usize,
    minute: u32,
) -> egui::Pos2 {
    let top = (minute as f32 / 60.0 * HOUR_PX - 6.0).clamp(0.0, GRID_PX - CARD_PX);
    let x = if col_index + 2 >= cols {
        col.left() - 6.0 - CARD_W
    } else {
        col.right() + 6.0
    };
    pos2(x, grid.top() + top)
}

/// X of `minute` on a day-view track.
pub fn track_x(track: Rect, minute: u32) -> f32 {
    track.left() + minute as f32 / (24.0 * 60.0) * track.width()
}

/// The week grid's column rects for `n` days across `grid`.
pub fn column_rect(grid: Rect, i: usize, n: usize) -> Rect {
    let w = grid.width() / n.max(1) as f32;
    Rect::from_min_size(
        pos2(grid.left() + i as f32 * w, grid.top()),
        vec2(w, grid.height()),
    )
}

/// Date helpers for the toolbar: whether `anchor` is before today.
pub fn shows_past(anchor: NaiveDate, now: i64) -> bool {
    anchor < local_date(now)
}
