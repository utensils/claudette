//! The by-task layout: a
//! row per task, one segment per run in its lane, with the waiting and
//! attention spans behind them and the stage and verdict markers on top.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use claudette::factory::insights::TimelineKind;
use claudette::model::{FactoryRun, FactoryTask, RoleKind, RunStatus};

use super::{NS, Open, end, model, parse, role_abbrev, start, verdict, x_of};
use crate::backend::factory::Snapshot;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, truncated};

const LANE_H: f32 = 20.0;

/// Fill, border and whether the border is dashed (`.segment_*`).
pub fn role_style(t: &ThemeTokens, k: RoleKind) -> (Color32, Color32, bool) {
    let c = &t.c;
    match k {
        RoleKind::Implement => (c.surface_overlay, c.divider, false),
        RoleKind::Review => (
            c.category_b_fg.gamma_multiply(0.12),
            c.category_b_fg.gamma_multiply(0.32),
            true,
        ),
        RoleKind::MergeReview => (
            c.category_c_fg.gamma_multiply(0.12),
            c.category_c_fg.gamma_multiply(0.32),
            true,
        ),
        RoleKind::Fix => (c.accent_warning_bg, c.accent_warning_border, false),
        RoleKind::Lead => (c.text_muted, Color32::TRANSPARENT, false),
    }
}

pub fn outline(ui: &Ui, r: Rect, color: Color32, dashed: bool, corner: f32) {
    if !dashed {
        ui.painter().rect_stroke(
            r,
            radius(corner),
            Stroke::new(1.0, color),
            StrokeKind::Inside,
        );
        return;
    }
    let r = r.shrink(0.5);
    let points = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    ui.painter().extend(egui::Shape::dashed_line(
        &points,
        Stroke::new(1.0, color),
        4.0,
        3.0,
    ));
}

/// A stretch of a task waiting on something.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub attention: bool,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub label: String,
}

pub struct TaskRow<'a> {
    pub task: &'a FactoryTask,
    /// Each run with the lane it takes among overlapping ones.
    pub runs: Vec<(&'a FactoryRun, usize)>,
    pub spans: Vec<Span>,
    pub lanes: usize,
}

fn live(r: &FactoryRun) -> bool {
    matches!(
        r.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

fn spans(snap: &Snapshot, task: &str, now: DateTime<Utc>) -> Vec<Span> {
    let timeline = &snap.insights.timeline;
    let done: HashSet<i64> = timeline
        .iter()
        .filter(|e| e.kind == TimelineKind::OwnerActionDone)
        .filter_map(|e| e.action_id)
        .collect();
    let run_of = |id: &str| snap.runs.iter().find(|r| r.id == id);
    let mut open: HashMap<&str, DateTime<Utc>> = HashMap::new();
    let mut out = Vec::new();
    for e in timeline {
        let Some(at) = parse(&e.created_at) else {
            continue;
        };
        let run = e.run_id.as_deref();
        match e.kind {
            TimelineKind::NeedsAttention
                if run
                    .and_then(run_of)
                    .is_some_and(|r| r.task_id.as_deref() == Some(task)) =>
            {
                open.entry(run.unwrap_or_default()).or_insert(at);
            }
            TimelineKind::AttentionCleared => {
                if let Some(start) = run.and_then(|r| open.remove(r)) {
                    out.push(Span {
                        attention: true,
                        start,
                        end: at,
                        label: String::new(),
                    });
                }
            }
            TimelineKind::OwnerAction
                if e.task_id.as_deref() == Some(task) && !done.contains(&e.id) =>
            {
                out.push(Span {
                    attention: false,
                    start: at,
                    end: now,
                    label: e.summary.clone(),
                });
            }
            _ => {}
        }
    }
    // Attention never cleared lasts until the run settled, or until now.
    for (id, start) in open {
        let end = run_of(id)
            .filter(|r| !live(r))
            .and_then(|r| r.finished_at.as_deref().and_then(parse))
            .unwrap_or(now);
        out.push(Span {
            attention: true,
            start,
            end: end.max(start),
            label: String::new(),
        });
    }
    out.sort_by_key(|s| s.start);
    out
}

/// One row per task, by its first run's start; tasks that never ran follow in
/// board order (`buildTrackRows`).
pub fn rows<'a>(snap: &'a Snapshot, now: DateTime<Utc>) -> Vec<TaskRow<'a>> {
    let mut out: Vec<TaskRow> = snap
        .tasks
        .iter()
        .map(|task| {
            let mut runs: Vec<&FactoryRun> = snap
                .runs
                .iter()
                .filter(|r| {
                    r.task_id.as_deref() == Some(task.id.as_str()) && r.role_kind != RoleKind::Lead
                })
                .collect();
            runs.sort_by_key(|r| (start(r), end(r, now)));
            let mut ends: Vec<DateTime<Utc>> = Vec::new();
            let runs = runs
                .into_iter()
                .map(|r| {
                    let s = start(r).unwrap_or(now);
                    let e = end(r, now).max(s);
                    let lane = ends.iter().position(|x| *x <= s).unwrap_or(ends.len());
                    if lane == ends.len() {
                        ends.push(e);
                    } else {
                        ends[lane] = e;
                    }
                    (r, lane)
                })
                .collect();
            TaskRow {
                task,
                runs,
                spans: spans(snap, &task.id, now),
                lanes: ends.len().max(1),
            }
        })
        .collect();
    out.sort_by_key(|r| {
        let first = r.runs.first().and_then(|(x, _)| start(x));
        (first.is_none(), first, r.task.sort_order)
    });
    out
}

/// Whether the row has anything to draw from `from` on (`splitIdleRows`).
pub fn active(snap: &Snapshot, row: &TaskRow, from: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    row.runs.iter().any(|(r, _)| end(r, now) >= from)
        || row.spans.iter().any(|s| s.end >= from)
        || snap.insights.timeline.iter().any(|e| {
            e.kind == TimelineKind::StageChanged
                && e.task_id.as_deref() == Some(row.task.id.as_str())
                && parse(&e.created_at).is_some_and(|at| at >= from)
        })
}

/// The 1-based number of each fix run of a task, in start order.
fn fix_round(row: &TaskRow, id: &str) -> Option<usize> {
    row.runs
        .iter()
        .filter(|(r, _)| r.role_kind == RoleKind::Fix)
        .position(|(r, _)| r.id == id)
        .map(|i| i + 1)
}

fn describe(snap: &Snapshot, row: &TaskRow, r: &FactoryRun, now: DateTime<Utc>) -> String {
    let secs = start(r).map_or(0, |s| (end(r, now) - s).num_seconds());
    let cost = snap
        .insights
        .by_run
        .iter()
        .find(|u| u.run_id == r.id)
        .map_or(0.0, |u| u.totals.cost);
    let status = match r.status {
        RunStatus::Queued => "run_status.queued",
        RunStatus::Running => "run_status.running",
        RunStatus::NeedsAttention => "run_status.needs_attention",
        RunStatus::Completed => "run_status.completed",
        RunStatus::Failed => "run_status.failed",
        RunStatus::Stopped => "run_status.stopped",
        RunStatus::TimedOut => "run_status.timed_out",
    };
    let mut parts = vec![
        model::role_label(&r.role),
        model::agent_label(r.backend_id.as_deref(), r.model.as_deref()),
        model::duration(secs, true),
    ];
    if cost > 0.0 {
        parts.push(tf(NS, "tracks.cost", &[("cost", &model::usd(cost))]));
    }
    parts.push(tr(NS, status).to_string());
    match verdict(r) {
        Some("\u{2713}") => parts.push(tr(NS, "verdict.approve").to_string()),
        Some(_) => parts.push(tr(NS, "verdict.changes_requested").to_string()),
        None => {}
    }
    if let Some(n) = fix_round(row, &r.id) {
        parts.push(tf(NS, "tracks.fix_round", &[("count", &n)]));
    }
    parts.join(" \u{b7} ")
}

/// The hover text over a painted stage or verdict mark.
fn marker(ui: &Ui, x: f32, top: f32, key: impl std::hash::Hash + std::fmt::Debug, tip: String) {
    let area = Rect::from_center_size(pos2(x, top + 7.0), vec2(8.0, 14.0));
    ui.interact(area, ui.scope_id().with(key), Sense::hover())
        .on_hover_text(tip);
}

pub struct Axis {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub now: DateTime<Utc>,
    pub label_w: f32,
}

pub fn row(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot, row: &TaskRow, a: &Axis) -> Option<Open> {
    let w = ui.available_width();
    let track_h = row.lanes as f32 * LANE_H;
    let (rect, _) = ui.allocate_exact_size(vec2(w, track_h.max(35.0)), Sense::hover());
    ui.add_space(8.0);
    let label_room = a.label_w - 12.0;
    let g = truncated(
        ui,
        &row.task.title,
        sans(12.0, Weight::Regular),
        t.c.text_primary,
        label_room,
    );
    ui.painter()
        .galley(rect.min + vec2(0.0, 2.0), g, t.c.text_primary);
    ui.painter().text(
        pos2(rect.left(), rect.top() + 26.0),
        Align2::LEFT_CENTER,
        model::stage_label(row.task.stage),
        sans(11.0, Weight::Regular),
        t.c.text_muted,
    );
    let title_area = Rect::from_min_size(rect.min, vec2(label_room, 35.0));
    let title = ui.interact(
        title_area,
        ui.scope_id().with(("task", &row.task.id)),
        Sense::click(),
    );
    let mut open = title
        .on_hover_text(&row.task.title)
        .clicked()
        .then(|| Open::Task(row.task.id.clone()));

    let track = Rect::from_min_size(
        pos2(rect.left() + a.label_w, rect.top()),
        vec2(rect.width() - a.label_w, track_h),
    );
    ui.painter()
        .rect_filled(track, radius(3.0), t.c.hover_bg_subtle);
    let x = |at| x_of(at, a.from, a.to, track);
    let clipped = ui.painter().with_clip_rect(track.expand(2.0));
    for (i, s) in row.spans.iter().enumerate() {
        if s.end < a.from {
            continue;
        }
        let x0 = x(s.start);
        let x1 = x(s.end).max(x0 + 2.0);
        let area = Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom()));
        let (fill, line, ink, mark, name) = if s.attention {
            (
                t.c.accent_error_bg,
                t.c.accent_error_border,
                t.c.accent_error,
                "!",
                "tracks.attention",
            )
        } else {
            (
                t.c.accent_warning_bg,
                t.c.accent_warning_border,
                t.c.accent_warning,
                tr(NS, "tracks.you"),
                "tracks.waiting_on_you",
            )
        };
        ui.painter().rect_filled(area, radius(3.0), fill);
        outline(ui, area, line, !s.attention, 3.0);
        clipped.text(
            pos2(area.right() - 2.0, area.top() + 8.0),
            Align2::RIGHT_CENTER,
            mark,
            sans(11.0, Weight::SemiBold),
            ink,
        );
        let tip = if s.label.is_empty() {
            tr(NS, name).to_string()
        } else {
            format!("{}: {}", tr(NS, name), s.label)
        };
        ui.interact(
            area,
            ui.scope_id().with(("span", &row.task.id, i)),
            Sense::hover(),
        )
        .on_hover_text(tip);
    }
    for (r, lane) in &row.runs {
        let Some(st) = start(r) else { continue };
        let en = end(r, a.now);
        if en < a.from {
            continue;
        }
        let x0 = x(st);
        let x1 = x(en).max(x0 + track.width() * 0.006);
        let bar = Rect::from_min_size(
            pos2(x0, track.top() + *lane as f32 * LANE_H + 1.0),
            vec2(x1 - x0, 18.0),
        );
        let (mut fill, mut line, dashed) = role_style(t, r.role_kind);
        let mut ink = t.c.text_primary;
        if r.started_at.is_none() {
            fill = fill.gamma_multiply(0.6);
            line = line.gamma_multiply(0.6);
            ink = ink.gamma_multiply(0.6);
        }
        ui.painter().rect_filled(bar, radius(3.0), fill);
        outline(ui, bar, line, dashed, 3.0);
        if live(r) {
            let tip = Rect::from_min_max(pos2(bar.right() - 3.0, bar.top()), bar.max);
            ui.painter().rect_filled(tip, 0.0, t.c.accent_primary);
        }
        let mut name = format!(
            "{} \u{b7} {}",
            role_abbrev(r.role_kind),
            model::agent_label(r.backend_id.as_deref(), r.model.as_deref())
        );
        if let Some(n) = fix_round(row, &r.id) {
            name = format!(
                "{} \u{b7} {name}",
                tf(NS, "tracks.fix_round", &[("count", &n)])
            );
        }
        let room = bar.width() - 10.0;
        if room > 4.0 {
            let g = truncated(ui, &name, mono(11.0, Weight::Regular), ink, room);
            ui.painter().with_clip_rect(bar).galley(
                pos2(bar.left() + 5.0, bar.center().y - g.size().y / 2.0),
                g,
                ink,
            );
        }
        let resp = ui
            .interact(bar, ui.scope_id().with(("seg", &r.id)), Sense::click())
            .on_hover_text(describe(snap, row, r, a.now));
        if resp.clicked() {
            open = r
                .workspace_id
                .clone()
                .map(|ws| Open::Session(ws, r.chat_session_id.clone()));
        }
    }
    // Stage changes, then verdicts, over the bars.
    for e in &snap.insights.timeline {
        if e.kind == TimelineKind::StageChanged
            && e.task_id.as_deref() == Some(row.task.id.as_str())
            && let Some(at) = parse(&e.created_at)
            && at >= a.from
        {
            if let Some(to) = e.to {
                let stage = crate::views::factory::model::stage_label(to);
                let tip = tf(NS, "tracks.marker_stage", &[("stage", &stage)]);
                marker(ui, x(at), track.top(), ("stage", e.id), tip);
            }
            clipped.text(
                pos2(x(at), track.top()),
                Align2::CENTER_TOP,
                "\u{2502}",
                sans(11.0, Weight::Regular),
                t.c.text_dim,
            );
        }
    }
    for (r, _) in &row.runs {
        if let Some(mark) = verdict(r)
            && r.status == RunStatus::Completed
            && end(r, a.now) >= a.from
        {
            let key = if mark == "\u{2713}" {
                "verdict.approve"
            } else {
                "verdict.changes_requested"
            };
            let tip = tf(NS, "tracks.marker_verdict", &[("verdict", &tr(NS, key))]);
            let at = x(end(r, a.now));
            marker(ui, at, track.top(), ("verdict", &r.id), tip);
            clipped.text(
                pos2(at, track.top() + 2.0),
                Align2::CENTER_TOP,
                mark,
                sans(11.0, Weight::Bold),
                t.c.text_primary,
            );
        }
    }
    ui.painter().vline(
        x(a.now),
        track.y_range().expand(2.0),
        Stroke::new(2.0, t.c.accent_primary),
    );
    open
}
