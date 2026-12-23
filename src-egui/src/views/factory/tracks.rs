//! The Tracks tab: runs on a time axis, one
//! row per task ("By task") or per worker slot ("By worker", with the
//! lead's row), with zoom presets, stage-change ticks and a now line.

use chrono::{DateTime, Utc};
use egui::{Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use claudette::factory::insights::TimelineKind;
use claudette::model::factory_overview::{Lane, NeedKind};
use claudette::model::{FactoryRun, RoleKind};

use crate::backend::factory::Snapshot;
use crate::factory_state::FactoryAction;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::dashboard::segmented_sm;

use super::{act, model, para};

mod extras;
mod tasks;
mod workers;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Zoom {
    H1,
    H6,
    H24,
    All,
}

const NS: &str = "factory";

/// What a click on a row asks for.
enum Open {
    Task(String),
    Session(String, Option<String>),
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    let zoom_id = Id::unique(("tracks-zoom", factory_id));
    let mut zoom: Zoom = ui.data(|d| d.get_temp(zoom_id)).unwrap_or(Zoom::H6);
    let mut by_worker = !s.factory.tracks_by_task;
    super::pane(ui, "tracks", 20.0, 12.0, |ui| {
        super::stale_error(ui, t, s, factory_id, "tracks.load_error");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
            segmented_sm(
                ui,
                t,
                &mut by_worker,
                &[
                    (true, tr(NS, "tracks.layout.worker")),
                    (false, tr(NS, "tracks.layout.task")),
                ],
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (z, key) in [
                    (Zoom::H1, "tracks.zoom.1h"),
                    (Zoom::H6, "tracks.zoom.6h"),
                    (Zoom::H24, "tracks.zoom.24h"),
                    (Zoom::All, "tracks.zoom.all"),
                ] {
                    if zoom_button(ui, t, tr(NS, key), zoom == z) {
                        zoom = z;
                    }
                }
            });
            // The legend is one item: it drops to its own line when it
            // does not fit beside the buttons.
            let id = ui.make_persistent_id("legend-w");
            let need: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
            if need > ui.available_size_before_wrap().x {
                ui.end_row();
            }
            let width = ui
                .vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(16.0, 4.0);
                        ui.spacing_mut().interact_size.y = 15.0;
                        legend(ui, t, by_worker)
                    })
                    .inner
                })
                .inner;
            ui.data_mut(|d| d.insert_temp(id, width));
        });
        ui.add_space(12.0);
        // The toolbar's rule runs the width of the pane.
        let (rule, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            rule.x_range().expand(20.0),
            rule.center().y,
            Stroke::new(1.0, t.c.divider),
        );
        ui.add_space(12.0);
        let now = Utc::now();
        let runs: Vec<&FactoryRun> = snap.runs.iter().filter(|r| start(r).is_some()).collect();
        let earliest = runs.iter().filter_map(|r| start(r)).min().unwrap_or(now);
        let from = match zoom {
            Zoom::H1 => now - chrono::Duration::hours(1),
            Zoom::H6 => now - chrono::Duration::hours(6),
            Zoom::H24 => now - chrono::Duration::hours(24),
            Zoom::All => earliest.min(now - chrono::Duration::minutes(10)),
        };
        let max = usize::try_from(snap.overview.max_workers).unwrap_or(0);
        let rows = worker_rows(&runs, max, &snap.overview.lanes);
        if snap.tasks.is_empty() {
            para(ui, tr(NS, "tracks.empty"), Type::Body, t.c.text_dim);
            return;
        }
        // Room after "now": for the up-next sketches, or just the now line.
        let to = now + (now - from) * if by_worker { 15 } else { 3 } / 100;
        let label_w = workers::label_width(ui.available_width());
        axis(ui, t, from, to, now, label_w);
        let mut open = None;
        if by_worker {
            // The lead's row, when there is one, is not a worker slot.
            let lead = usize::from(rows.iter().any(|r| {
                r.1.is_none() && r.2.first().is_some_and(|x| x.role_kind == RoleKind::Lead)
            }));
            let slots: Vec<Vec<&FactoryRun>> =
                rows.iter().skip(lead).map(|r| r.2.clone()).collect();
            let silent = extras::silent(&snap.overview.lanes);
            let next = extras::up_next(&slots, &snap.overview.up_next, now);
            let view = workers::View {
                t,
                snap: &snap,
                from,
                to,
                now,
                workspaces: s.workspaces.iter().map(|w| w.id.clone()).collect(),
                silent: silent.clone(),
            };
            for (i, row) in rows.iter().skip(lead).enumerate() {
                let sketch = next.get(i).and_then(Option::as_ref);
                open = workers::slot(ui, &view, row, &silent, sketch).or(open);
            }
            let lead_runs = if lead == 1 {
                rows[0].2.clone()
            } else {
                Vec::new()
            };
            open = workers::lead(ui, &view, &lead_runs).or(open);
            if workers::you(ui, &view) {
                act(
                    s,
                    FactoryAction::SetTab {
                        factory_id: snap.factory.id.clone(),
                        tab: crate::factory_state::FactoryTab::Overview,
                    },
                );
            }
            workers::busy(ui, &view, &slots);
        } else {
            let axis = tasks::Axis {
                from,
                to,
                now,
                label_w,
            };
            let all = tasks::rows(&snap, now);
            let mut idle = 0;
            for row in &all {
                if tasks::active(&snap, row, from, now) {
                    open = tasks::row(ui, t, &snap, row, &axis).or(open);
                } else {
                    idle += 1;
                }
            }
            if idle > 0 {
                para(
                    ui,
                    tf(NS, "tracks.idle_tasks", &[("count", &idle)]),
                    Type::Caption,
                    t.c.text_muted,
                );
            }
        }
        match open {
            Some(Open::Task(task_id)) => act(
                s,
                FactoryAction::OpenTask {
                    factory_id: snap.factory.id.clone(),
                    task_id,
                },
            ),
            Some(Open::Session(workspace_id, chat_session_id)) => act(
                s,
                FactoryAction::OpenSession {
                    workspace_id,
                    chat_session_id,
                },
            ),
            None => {}
        }
    });
    ui.data_mut(|d| d.insert_temp(zoom_id, zoom));
    s.factory.tracks_by_task = !by_worker;
}

fn parse(ts: &str) -> Option<DateTime<Utc>> {
    // Read absolutely: equal timestamps must stay equal for slot packing.
    let ts = ts.trim();
    DateTime::parse_from_rfc3339(ts)
        .map(|d| d.with_timezone(&Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S%.f").map(|d| d.and_utc())
        })
        .ok()
}

/// A queued run is drawn from when it was created.
fn start(r: &FactoryRun) -> Option<DateTime<Utc>> {
    r.started_at
        .as_deref()
        .or(Some(&r.created_at))
        .and_then(parse)
}

fn end(r: &FactoryRun, now: DateTime<Utc>) -> DateTime<Utc> {
    r.finished_at.as_deref().and_then(parse).unwrap_or(now)
}

type Row<'a> = (String, Option<String>, Vec<&'a FactoryRun>);

/// One row per worker slot, plus the lead's. A live run in an overview lane
/// keeps that lane's slot; every other run takes the lowest slot with nothing
/// overlapping it. There are at least `max_workers` rows, idle ones included.
pub fn worker_rows<'a>(
    runs: &[&'a FactoryRun],
    max_workers: usize,
    lanes: &[Lane],
) -> Vec<Row<'a>> {
    let now = Utc::now();
    let mut sorted: Vec<&FactoryRun> = runs
        .iter()
        .copied()
        .filter(|r| r.role_kind != RoleKind::Lead)
        .collect();
    let lane_of = |r: &FactoryRun| {
        r.finished_at.is_none().then(|| {
            lanes
                .iter()
                .find(|l| l.run.as_ref().is_some_and(|x| x.run_id == r.id))
                .map(|l| l.slot.saturating_sub(1))
        })?
    };
    // Pinned runs are placed first, so others pack around them.
    sorted.sort_by_key(|r| (lane_of(r).is_none(), start(r), end(r, now)));
    let mut slots: Vec<Vec<&FactoryRun>> = vec![Vec::new(); max_workers];
    for r in sorted {
        let (s, e) = (start(r).unwrap_or(now), end(r, now));
        let free = |slot: &Vec<&FactoryRun>| {
            slot.iter()
                .all(|o| end(o, now) <= s || start(o).unwrap_or(now) >= e)
        };
        let i = lane_of(r)
            .or_else(|| slots.iter().position(free))
            .unwrap_or(slots.len());
        if i >= slots.len() {
            slots.resize_with(i + 1, Vec::new);
        }
        slots[i].push(r);
    }
    let mut out: Vec<Row> = slots
        .into_iter()
        .enumerate()
        .map(|(i, rr)| (tf(NS, "tracks.slot", &[("n", &(i + 1))]), None, rr))
        .collect();
    let lead: Vec<&FactoryRun> = runs
        .iter()
        .copied()
        .filter(|r| r.role_kind == RoleKind::Lead)
        .collect();
    if !lead.is_empty() {
        out.insert(0, (tr(NS, "tracks.lead_row").into(), None, lead));
    }
    out
}

/// Something waiting on the owner since `since`.
struct Ask {
    since: DateTime<Utc>,
    label: String,
    /// An approval asks for a decision; anything else is a task to do.
    approval: bool,
}

/// Open owner actions from the timeline, plus any need it did not include.
fn asks(snap: &Snapshot) -> Vec<Ask> {
    let timeline = &snap.insights.timeline;
    let done: Vec<i64> = timeline
        .iter()
        .filter(|e| e.kind == TimelineKind::OwnerActionDone)
        .filter_map(|e| e.action_id)
        .collect();
    let needs = &snap.overview.needs_you;
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for e in timeline {
        if e.kind != TimelineKind::OwnerAction || done.contains(&e.id) {
            continue;
        }
        let Some(since) = parse(&e.created_at) else {
            continue;
        };
        seen.push(e.id);
        let need = needs.iter().find(|n| n.event_id == Some(e.id));
        let label = need
            .map(|n| n.summary.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&e.summary);
        out.push(Ask {
            since,
            label: label.to_owned(),
            approval: need.is_some_and(|n| n.kind == NeedKind::Approval),
        });
    }
    for n in needs {
        if n.event_id.is_some_and(|id| seen.contains(&id)) {
            continue;
        }
        if let Some(since) = parse(&n.since) {
            out.push(Ask {
                since,
                label: n.summary.clone(),
                approval: n.kind == NeedKind::Approval,
            });
        }
    }
    out.sort_by_key(|a| a.since);
    out
}

/// A settled reviewer's verdict.
fn verdict(r: &FactoryRun) -> Option<&'static str> {
    match r.report.as_ref()?.get("verdict")?.as_str()? {
        "approve" => Some("\u{2713}"),
        "changes_requested" => Some("\u{2717}"),
        _ => None,
    }
}

fn role_abbrev(k: RoleKind) -> &'static str {
    let key = match k {
        RoleKind::Lead => "tracks.role_short.lead",
        RoleKind::Implement => "tracks.role_short.implement",
        RoleKind::Review => "tracks.role_short.review",
        RoleKind::MergeReview => "tracks.role_short.merge_review",
        RoleKind::Fix => "tracks.role_short.fix",
    };
    tr(NS, key)
}

/// `.zoomBtn`: a bordered chip, the accent marking the pressed one.
fn zoom_button(ui: &mut Ui, t: &ThemeTokens, s: &str, on: bool) -> bool {
    let weight = if on {
        Weight::SemiBold
    } else {
        Weight::Regular
    };
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), sans(12.0, weight), Color32::PLACEHOLDER);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 26.0, 28.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, s));
    let hover = resp.hovered();
    if hover {
        ui.painter()
            .rect_filled(r, radius(4.0), t.c.hover_bg_subtle);
    }
    let border = if on { t.c.accent_primary } else { t.c.divider };
    ui.painter()
        .rect_stroke(r, radius(4.0), Stroke::new(1.0, border), StrokeKind::Inside);
    let ink = if on || hover {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    ui.painter()
        .galley_with_override_text_color(r.center() - g.size() / 2.0, g, ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// What a legend entry's 10px swatch looks like.
#[derive(Clone, Copy)]
enum Swatch {
    Fill(Color32),
    Running,
    Outline(Color32, Color32),
    Dashed(Color32),
    /// Fill, border, dashed border (the by-task roles and spans).
    Boxed(Color32, Color32, bool),
    Text,
}

/// Draws the legend; returns its width on a single line.
fn legend(ui: &mut Ui, t: &ThemeTokens, by_worker: bool) -> f32 {
    let mut entries: Vec<(Swatch, String)> = Vec::new();
    if by_worker {
        let ask = t.c.badge_ask;
        for (swatch, key) in [
            (Swatch::Fill(t.c.surface_overlay), "tracks.legend_finished"),
            (Swatch::Running, "tracks.legend_running"),
            (
                Swatch::Outline(t.c.surface_raised, t.c.accent_warning),
                "tracks.legend_stalled",
            ),
            (
                Swatch::Outline(ask.gamma_multiply(0.16), ask),
                "tracks.legend_waiting",
            ),
            (Swatch::Dashed(t.c.text_faint), "tracks.legend_next"),
        ] {
            entries.push((swatch, tr(NS, key).to_string()));
        }
    } else {
        for (k, long) in [
            (RoleKind::Implement, "role_kind.implement"),
            (RoleKind::Review, "role_kind.review"),
            (RoleKind::MergeReview, "role_kind.merge_review"),
            (RoleKind::Fix, "role_kind.fix"),
        ] {
            let name = format!("{} = {}", role_abbrev(k), tr(NS, long));
            let (fill, line, dashed) = tasks::role_style(t, k);
            entries.push((Swatch::Boxed(fill, line, dashed), name));
        }
        entries.push((
            Swatch::Boxed(t.c.accent_error_bg, t.c.accent_error_border, false),
            format!("! = {}", tr(NS, "tracks.attention")),
        ));
        entries.push((
            Swatch::Boxed(t.c.accent_warning_bg, t.c.accent_warning_border, true),
            format!(
                "{} = {}",
                tr(NS, "tracks.you"),
                tr(NS, "tracks.waiting_on_you")
            ),
        ));
        entries.push((
            Swatch::Text,
            format!("│ = {}", tr(NS, "tracks.legend_stage")),
        ));
        entries.push((
            Swatch::Text,
            format!("✓ ✗ = {}", tr(NS, "tracks.legend_verdict")),
        ));
    }
    let mut width = -16.0;
    for (swatch, name) in entries {
        let g = ui
            .painter()
            .layout_no_wrap(name, sans(13.0, Weight::Regular), t.c.text_muted);
        let mark = if matches!(swatch, Swatch::Text) {
            0.0
        } else {
            14.0
        };
        width += 16.0 + mark + g.size().x;
        // One allocation per entry, so the toolbar wraps between entries.
        let (entry, _) =
            ui.allocate_exact_size(vec2(mark + g.size().x, g.size().y), Sense::hover());
        let r = Rect::from_min_size(pos2(entry.left(), entry.center().y - 5.0), vec2(10.0, 10.0));
        let p = ui.painter();
        p.galley(pos2(entry.left() + mark, entry.top()), g, t.c.text_muted);
        match swatch {
            Swatch::Fill(c) => {
                p.rect_filled(r, radius(3.0), c);
            }
            Swatch::Running => {
                p.rect_filled(r, radius(3.0), t.c.surface_raised);
                let tip = Rect::from_min_max(pos2(r.right() - 3.0, r.top()), r.max);
                p.rect_filled(tip, 0.0, t.c.accent_primary);
            }
            Swatch::Outline(fill, line) => {
                p.rect(
                    r,
                    radius(3.0),
                    fill,
                    Stroke::new(1.0, line),
                    StrokeKind::Outside,
                );
            }
            Swatch::Dashed(line) => {
                let points = [
                    r.left_top(),
                    r.right_top(),
                    r.right_bottom(),
                    r.left_bottom(),
                    r.left_top(),
                ];
                p.extend(egui::Shape::dashed_line(
                    &points,
                    Stroke::new(1.0, line),
                    3.0,
                    2.0,
                ));
            }
            Swatch::Boxed(fill, line, dashed) => {
                p.rect_filled(r, radius(3.0), fill);
                tasks::outline(ui, r, line, dashed, 3.0);
            }
            Swatch::Text => {}
        }
    }
    width
}

fn x_of(t: DateTime<Utc>, from: DateTime<Utc>, now: DateTime<Utc>, r: Rect) -> f32 {
    let span = (now - from).num_seconds().max(1) as f32;
    let off = (t - from).num_seconds() as f32;
    r.left() + (off / span).clamp(0.0, 1.0) * r.width()
}

/// Tick times inside the window, on round boundaries (`axisTicks`).
fn ticks(from: DateTime<Utc>, to: DateTime<Utc>) -> Vec<DateTime<Utc>> {
    const MINUTES: [i64; 12] = [5, 10, 15, 30, 60, 120, 180, 360, 720, 1440, 2880, 10080];
    let span = (to - from).num_seconds().max(1);
    let step = MINUTES
        .iter()
        .map(|m| m * 60)
        .find(|s| span <= s * 6)
        .unwrap_or(10080 * 60);
    let mut at = (from.timestamp() + step - 1).div_euclid(step) * step;
    let mut out = Vec::new();
    while at <= to.timestamp() {
        out.extend(DateTime::from_timestamp(at, 0));
        at += step;
    }
    out
}

fn axis(
    ui: &mut Ui,
    t: &ThemeTokens,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
    label_w: f32,
) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
    let track = Rect::from_min_max(pos2(rect.left() + label_w, rect.top()), rect.right_bottom());
    ui.painter().hline(
        track.x_range(),
        track.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let put = |at: DateTime<Utc>, s: String, font: egui::FontId, color: Color32| {
        let g = ui.painter().layout_no_wrap(s, font, color);
        let x = x_of(at, from, to, track) - g.size().x / 2.0;
        ui.painter().galley(pos2(x, rect.top()), g, color);
    };
    let long = (to - from).num_hours() > 36;
    for at in ticks(from, to) {
        let ms = at.timestamp_millis();
        let s = if long {
            crate::views::scheduler::fmt::day_time(ms)
        } else {
            crate::views::scheduler::fmt::time(ms)
        };
        put(at, s, mono(11.0, Weight::Regular), t.c.text_dim);
    }
    put(
        now,
        tr(NS, "tracks.now").to_string(),
        mono(11.0, Weight::SemiBold),
        t.c.accent_primary,
    );
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, started: Option<&str>, finished: Option<&str>) -> FactoryRun {
        serde_json::from_value(serde_json::json!({
            "id": id, "factory_id": "f", "task_id": "t", "role": "r",
            "role_kind": "implement", "status": "queued",
            "started_at": started, "finished_at": finished,
            "created_at": "2026-12-01T10:00:00Z",
        }))
        .unwrap()
    }

    #[test]
    fn queued_runs_are_drawn_and_idle_slots_are_listed() {
        let queued = run("q", None, None);
        assert!(start(&queued).is_some());
        let rows = worker_rows(&[&queued], 3, &[]);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().map(|r| r.2.len()).collect::<Vec<_>>(),
            [1, 0, 0]
        );
    }
}
