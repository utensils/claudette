//! The by-worker layout: a row per
//! worker slot, then the lead, then you, then the busy strip. A bar's state is
//! its outline (amber stalled, pink waiting on you), never only its fill.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use claudette::model::{FactoryRun, RoleKind, RunStatus};

use super::{Ask, NS, Open, Row, asks, end, extras, model, start, x_of};
use crate::backend::factory::Snapshot;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{radius, truncated};

const BAR_H: f32 = 24.0;
const YOU_H: f32 = 18.0;
const GAP: f32 = 8.0;

/// The label column (`minmax(120px, 220px)` and the 12px gap).
pub fn label_width(width: f32) -> f32 {
    if width > 600.0 { 232.0 } else { 132.0 }
}

pub struct View<'a> {
    pub t: &'a ThemeTokens,
    pub snap: &'a Snapshot,
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub now: DateTime<Utc>,
    /// Workspaces that still exist.
    pub workspaces: HashSet<String>,
    /// Runs silent past their threshold.
    pub silent: HashSet<&'a str>,
}

/// One row: its label, then the track, which the caller fills.
fn lane(ui: &mut Ui, v: &View, label: &str, dim: bool, height: f32) -> Rect {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
    ui.painter().text(
        pos2(rect.left(), rect.top() + 12.0),
        egui::Align2::LEFT_CENTER,
        label,
        sans(12.0, Weight::Regular),
        if dim {
            v.t.c.text_dim
        } else {
            v.t.c.text_muted
        },
    );
    let track = Rect::from_min_max(pos2(rect.left() + label_width(w), rect.top()), rect.max);
    ui.painter()
        .rect_filled(track, radius(2.0), v.t.c.sidebar_bg);
    ui.add_space(GAP);
    track
}

fn now_line(ui: &Ui, v: &View, track: Rect) {
    let x = x_of(v.now, v.from, v.to, track);
    ui.painter().vline(
        x,
        track.y_range().expand(2.0),
        Stroke::new(2.0, v.t.c.text_muted),
    );
}

fn span(v: &View, track: Rect, from: DateTime<Utc>, to: DateTime<Utc>, top: f32, h: f32) -> Rect {
    let x0 = x_of(from, v.from, v.to, track);
    let x1 = x_of(to, v.from, v.to, track).max(x0 + track.width() * 0.006);
    Rect::from_min_max(pos2(x0, track.top() + top), pos2(x1, track.top() + top + h))
}

fn bar_text(ui: &Ui, bar: Rect, s: &str, color: Color32) {
    let room = bar.width() - 18.0;
    if room <= 0.0 {
        return;
    }
    let g = truncated(ui, s, sans(11.0, Weight::Regular), color, room);
    ui.painter().with_clip_rect(bar).galley(
        pos2(bar.left() + 9.0, bar.center().y - g.size().y / 2.0),
        g,
        color,
    );
}

pub fn title<'a>(snap: &'a Snapshot, run: &'a FactoryRun) -> &'a str {
    let id = run.task_id.as_deref().unwrap_or_default();
    snap.tasks
        .iter()
        .find(|t| t.id == id)
        .map_or(id, |t| t.title.as_str())
}

/// What a worker bar is doing (`BarState`).
fn state_key(run: &FactoryRun, silent: bool) -> &'static str {
    match run.status {
        RunStatus::Queued => "tracks.state.queued",
        RunStatus::NeedsAttention => "tracks.state.waiting",
        RunStatus::Running if silent => "tracks.state.stalled",
        RunStatus::Running => "tracks.state.running",
        _ => "tracks.state.finished",
    }
}

fn describe(v: &View, run: &FactoryRun) -> String {
    let secs = start(run).map_or(0, |s| (end(run, v.now) - s).num_seconds());
    let mut parts = vec![
        title(v.snap, run).to_string(),
        model::role_label(&run.role),
        model::agent_label(run.backend_id.as_deref(), run.model.as_deref()),
        model::duration(secs, true),
        tr(NS, state_key(run, v.silent.contains(run.id.as_str()))).to_string(),
    ];
    let gone = run
        .workspace_id
        .as_ref()
        .is_some_and(|w| !v.workspaces.contains(w));
    if gone {
        parts.push(tr(NS, "tracks.workspace_gone").to_string());
    }
    parts.join(" · ")
}

fn open_run(run: &FactoryRun) -> Option<Open> {
    run.workspace_id
        .clone()
        .map(|ws| Open::Session(ws, run.chat_session_id.clone()))
}

/// A slot's runs, and the sketch of what starts there next.
pub fn slot(
    ui: &mut Ui,
    v: &View,
    row: &Row,
    silent: &HashSet<&str>,
    next: Option<&extras::Sketch>,
) -> Option<Open> {
    let t = v.t;
    let track = lane(ui, v, &row.0, false, BAR_H + 4.0);
    let mut open = None;
    for r in &row.2 {
        let Some(st) = start(r) else { continue };
        let en = end(r, v.now);
        if en < v.from {
            continue;
        }
        let bar = span(v, track, st, en, 2.0, BAR_H);
        let live = matches!(
            r.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
        );
        let outline = if r.status == RunStatus::NeedsAttention {
            Some(t.c.badge_ask)
        } else if live && silent.contains(r.id.as_str()) {
            Some(t.c.accent_warning)
        } else {
            None
        };
        let (mut fill, mut ink) = if live {
            (t.c.surface_raised, t.c.text_primary)
        } else {
            (t.c.surface_overlay, t.c.text_dim)
        };
        if r.started_at.is_none() {
            fill = fill.gamma_multiply(0.6);
            ink = ink.gamma_multiply(0.6);
        }
        ui.painter().rect_filled(bar, radius(4.0), fill);
        if let Some(c) = outline {
            ui.painter()
                .rect_stroke(bar, radius(4.0), Stroke::new(1.0, c), StrokeKind::Inside);
        }
        let task = title(v.snap, r);
        let suffix = match r.role_kind {
            RoleKind::Review | RoleKind::MergeReview => Some("tracks.bar_suffix.review"),
            RoleKind::Fix => Some("tracks.bar_suffix.fix"),
            _ => None,
        };
        let name = suffix.map_or_else(
            || task.to_string(),
            |k| {
                tf(
                    NS,
                    "tracks.bar_title",
                    &[("task", &task), ("suffix", &tr(NS, k))],
                )
            },
        );
        bar_text(ui, bar, &name, ink);
        if live {
            let tip = Rect::from_min_max(pos2(bar.right() - 4.0, bar.top()), bar.max);
            ui.painter().rect_filled(tip, 0.0, t.c.accent_primary);
        }
        let resp = ui
            .interact(bar, ui.scope_id().with(("run", &r.id)), Sense::click())
            .on_hover_text(describe(v, r));
        if resp.clicked() {
            open = open_run(r);
        }
    }
    if let Some(n) = next {
        let ghost = span(v, track, v.now, n.end, 2.0, BAR_H);
        let points = [
            ghost.left_top(),
            ghost.right_top(),
            ghost.right_bottom(),
            ghost.left_bottom(),
            ghost.left_top(),
        ];
        ui.painter().extend(egui::Shape::dashed_line(
            &points,
            Stroke::new(1.0, t.c.text_faint),
            4.0,
            3.0,
        ));
        let text = tf(NS, "tracks.next_bar", &[("task", &n.title)]);
        bar_text(ui, ghost, &text, t.c.text_dim);
        ui.interact(ghost, ui.scope_id().with(("next", n.title)), Sense::hover())
            .on_hover_text(tf(NS, "tracks.next_aria", &[("task", &n.title)]));
    }
    now_line(ui, v, track);
    open
}

pub fn lead(ui: &mut Ui, v: &View, runs: &[&FactoryRun]) -> Option<Open> {
    let track = lane(ui, v, tr(NS, "tracks.lead_row"), false, BAR_H + 4.0);
    let mut open = None;
    for r in runs {
        let Some(st) = start(r) else { continue };
        let en = end(r, v.now);
        if en < v.from {
            continue;
        }
        let bar = span(v, track, st, en, 2.0, BAR_H);
        ui.painter()
            .rect_filled(bar, radius(4.0), v.t.c.surface_overlay);
        let secs = (en - st).num_seconds();
        let label = tf(
            NS,
            "tracks.lead_bar_aria",
            &[("duration", &model::duration(secs, true))],
        );
        let resp = ui
            .interact(bar, ui.scope_id().with(("lead", &r.id)), Sense::click())
            .on_hover_text(label);
        if resp.clicked() {
            open = open_run(r);
        }
    }
    now_line(ui, v, track);
    open
}

/// Greedy packing of the asks into the fewest stacked rows.
fn pack(asks: &[Ask], now: DateTime<Utc>) -> (Vec<usize>, usize) {
    let mut ends: Vec<DateTime<Utc>> = Vec::new();
    let rows = asks
        .iter()
        .map(|a| match ends.iter().position(|e| *e <= a.since) {
            Some(i) => {
                ends[i] = now;
                i
            }
            None => {
                ends.push(now);
                ends.len() - 1
            }
        })
        .collect();
    (rows, ends.len().max(1))
}

/// What waits on you, from when it was asked until now. A click opens the
/// Overview, where it can be answered.
pub fn you(ui: &mut Ui, v: &View) -> bool {
    let t = v.t;
    let asks = asks(v.snap);
    let (rows, count) = pack(&asks, v.now);
    let height = count as f32 * (YOU_H + 2.0) + 4.0;
    let track = lane(ui, v, tr(NS, "tracks.you_row"), false, height);
    let mut clicked = false;
    for (i, (ask, row)) in asks.iter().zip(rows).enumerate() {
        let top = 2.0 + row as f32 * (YOU_H + 2.0);
        let bar = span(v, track, ask.since.max(v.from), v.now, top, YOU_H);
        let alpha = if ask.approval { 0.16 } else { 0.10 };
        ui.painter()
            .rect_filled(bar, radius(4.0), t.c.badge_ask.gamma_multiply(alpha));
        let stroke = Stroke::new(1.0, t.c.badge_ask);
        if ask.approval {
            ui.painter()
                .rect_stroke(bar, radius(4.0), stroke, StrokeKind::Inside);
        } else {
            let inner = bar.shrink(0.5);
            let points = [
                inner.left_top(),
                inner.right_top(),
                inner.right_bottom(),
                inner.left_bottom(),
                inner.left_top(),
            ];
            ui.painter()
                .extend(egui::Shape::dashed_line(&points, stroke, 4.0, 3.0));
        }
        let waited = model::duration((v.now - ask.since).num_seconds(), true);
        let text = tf(
            NS,
            "tracks.you_bar",
            &[("label", &ask.label), ("duration", &waited)],
        );
        bar_text(ui, bar, &text, t.c.badge_ask);
        let resp = ui
            .interact(bar, ui.scope_id().with(("you", i)), Sense::click())
            .on_hover_text(tf(
                NS,
                "tracks.you_bar_aria",
                &[("label", &ask.label), ("duration", &waited)],
            ));
        clicked |= resp.clicked();
    }
    now_line(ui, v, track);
    clicked
}

pub fn busy(ui: &mut Ui, v: &View, slots: &[Vec<&FactoryRun>]) {
    let track = lane(ui, v, tr(NS, "tracks.busy_slots"), true, 28.0);
    extras::busy_strip(ui, v.t, slots, track, v.from, v.to, v.now);
}

#[cfg(test)]
mod state_tests {
    use super::*;

    #[test]
    fn a_silent_running_bar_reads_stalled() {
        let mut run: FactoryRun = serde_json::from_value(serde_json::json!({
            "id": "r", "factory_id": "f", "role_kind": "implement", "role": "implement",
            "status": "running", "created_at": "2026-01-01T00:00:00Z",
        }))
        .unwrap();
        assert_eq!(state_key(&run, true), "tracks.state.stalled");
        assert_eq!(state_key(&run, false), "tracks.state.running");
        run.status = RunStatus::Completed;
        assert_eq!(state_key(&run, true), "tracks.state.finished");
    }
}
