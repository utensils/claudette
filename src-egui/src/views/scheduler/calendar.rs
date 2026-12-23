//! The Day calendar and the helpers it shares with
//! the Week one (`week.rs`), each painted on one rect. Positions come from
//! `model` (`chip_rect`, `track_x`, `column_rect`); only chips, bands and
//! lane heads get an interaction, and off-screen chips are skipped.

use egui::{
    Align2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use crate::scheduler_state::SchedAction;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};

use super::agenda::{CardAt, fire_card};
use super::model::{
    LANE_HEAD_W, SchedView, SlotKey, TICK_THRESHOLD, TRACK_MARGIN, TaskStatus, is_loop, local_date,
    minute_of_day, task_title, track_x,
};
use super::{Page, fmt, tr, trf};

const AXIS_H: f32 = 28.0;
const ROW_H: f32 = 44.0;
const DAY_EMPTY_H: f32 = 66.0;

pub fn show(ui: &mut Ui, page: &Page, w: f32, out: &mut Vec<SchedAction>) {
    match page.view {
        SchedView::Week => super::week::week(ui, page, w, out),
        SchedView::Day => day(ui, page, w, out),
        SchedView::List => {}
    }
}

pub(super) fn select(out: &mut Vec<SchedAction>, page: &Page, key: SlotKey) {
    let again = page.selected == Some(&key);
    out.push(SchedAction::Select((!again).then_some(key)));
}

pub(super) fn dashed_rect(p: &Painter, r: Rect, color: Color32) {
    let s = Stroke::new(1.0, color);
    let r = r.shrink(0.5);
    let pts = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    p.extend(Shape::dashed_line(&pts, s, 3.0, 2.0));
}

/// The black "now" pill.
pub(super) fn now_pill(p: &Painter, t: &ThemeTokens, anchor: Pos2, align_right: bool, s: &str) {
    let g = p.layout_no_wrap(
        s.to_string(),
        mono(Type::Micro.size(), Weight::Regular),
        t.c.app_bg,
    );
    let size = vec2(g.size().x + 8.0, 15.0);
    let min = if align_right {
        pos2(anchor.x - size.x, anchor.y)
    } else {
        anchor
    };
    let r = Rect::from_min_size(min, size);
    p.rect_filled(r, radius(t.radii.xs), t.c.text_primary);
    p.galley(
        pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0),
        g,
        t.c.app_bg,
    );
}

// ------------------------------------------------------------------- day

/// The 240px desktop caption must leave enough track for distinct
/// event markers. Thin the labels only, keeping every event in place.
fn lane_header(width: f32) -> f32 {
    (width * 0.43).clamp(100., LANE_HEAD_W)
}

fn tick_step(track: f32, label: f32) -> usize {
    [3, 6, 12]
        .into_iter()
        .find(|step| track * *step as f32 / 24. >= label + 7.)
        .unwrap_or(24)
}

fn day(ui: &mut Ui, page: &Page, w: f32, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let lanes = &page.d.day;
    let Some(day0) = page.d.days.first().copied() else {
        return;
    };
    let is_today = day0 == local_date(page.minute_now);
    let body_h = if lanes.is_empty() {
        DAY_EMPTY_H
    } else {
        lanes.len() as f32 * ROW_H
    };
    let total = 2.0 + AXIS_H + 1.0 + body_h;
    // The empty grid answers the pointer only: not a Tab stop.
    let (rect, bg) = ui.allocate_exact_size(vec2(w, total), Sense::CLICK);
    if bg.clicked() && page.selected.is_some() {
        out.push(SchedAction::Select(None));
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter_at(rect.expand(1.0));
    p.rect_stroke(
        rect,
        radius(t.radii.md),
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(1.0);
    let head_x = inner.left() + lane_header(inner.width());
    let track_of = |top: f32, h: f32| {
        Rect::from_min_max(
            pos2(head_x + TRACK_MARGIN, top),
            pos2(inner.right() - TRACK_MARGIN, top + h),
        )
    };

    // Axis.
    let axis = Rect::from_min_size(inner.min, vec2(inner.width(), AXIS_H));
    p.vline(
        head_x - 0.5,
        axis.y_range(),
        Stroke::new(1.0, t.c.border_subtle),
    );
    let at = track_of(axis.top(), AXIS_H);
    let clock_font = mono(Type::Micro.size(), Weight::Regular);
    let tick_w = p
        .layout_no_wrap("00:00".into(), clock_font.clone(), t.c.text_dim)
        .size()
        .x;
    let step = tick_step(at.width(), tick_w);
    let now = is_today.then(|| {
        let x = track_x(at, minute_of_day(page.minute_now));
        let label = fmt::time(page.minute_now);
        let width = p
            .layout_no_wrap(label.clone(), clock_font.clone(), t.c.text_primary)
            .size()
            .x
            + 8.;
        let left = if x + width + 6. <= inner.right() {
            x + 6.
        } else {
            x - width - 6.
        };
        (x, left, width, label)
    });
    for h in (0..24).step_by(step) {
        let x = track_x(at, h * 60);
        let gx = if h == 0 && at.width() * step as f32 / 24. > tick_w * 1.5 + 7. {
            x
        } else {
            x - tick_w / 2.
        };
        if let Some((x, left, width, _)) = &now
            && gx + tick_w + 3. > left.min(*x)
            && gx < (left + width).max(*x) + 3.
        {
            continue;
        }
        let g = p.layout_no_wrap(format!("{h:02}:00"), clock_font.clone(), t.c.text_dim);
        p.galley(pos2(gx, axis.top() + 7.), g, t.c.text_dim);
    }
    p.hline(
        inner.x_range(),
        axis.bottom() + 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );
    let rows_top = axis.bottom() + 1.0;
    let rows = Rect::from_min_size(pos2(inner.left(), rows_top), vec2(inner.width(), body_h));

    let mut card: Option<(Pos2, usize, CardAt)> = None;
    if lanes.is_empty() {
        p.text(
            pos2(rows.left() + 16.0, rows.center().y),
            Align2::LEFT_CENTER,
            tr("day_empty"),
            sans(Type::Body.size(), Weight::Regular),
            t.c.text_muted,
        );
    }
    for (k, lane) in lanes.iter().enumerate() {
        let row = Rect::from_min_size(
            pos2(rows.left(), rows_top + k as f32 * ROW_H),
            vec2(rows.width(), ROW_H),
        );
        if !ui.is_rect_visible(row) {
            continue;
        }
        let v = &page.snap.tasks[lane.task];
        let task = &v.task;
        let key = SlotKey::Lane(task.id.clone());
        let selected = page.selected == Some(&key);
        let head = Rect::from_min_max(row.min, pos2(head_x, row.bottom()));
        let resp = ui
            .interact(
                head,
                ui.scope_id().with(("sched-lane", &task.id)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if selected {
            p.rect_filled(head, 0.0, t.c.hover_bg);
        } else if resp.hovered() {
            p.rect_filled(head, 0.0, t.c.hover_bg_subtle);
        }
        p.vline(
            head_x - 0.5,
            row.y_range(),
            Stroke::new(1.0, t.c.border_subtle),
        );
        let status = page.d.status[lane.task];
        let gr = Rect::from_min_size(
            pos2(head.left() + 16.0, head.center().y - 7.0),
            vec2(14.0, 14.0),
        );
        if status == TaskStatus::Running {
            agent_status::paint(
                ui,
                gr.translate(vec2(1.5, 1.5)),
                t,
                AgentState::Running,
                GlyphSize::X1,
                true,
            );
        } else {
            let g = if is_loop(task) { "repeat" } else { "schedule" };
            icons::paint(&p, gr, g, t.c.text_primary);
        }
        let cadence = v
            .human_schedule
            .clone()
            .or_else(|| task.cron_expr.clone())
            .unwrap_or_default();
        let sub = if lane.paused {
            trf("lane_paused", &[("schedule", &cadence)])
        } else if is_loop(task) {
            cadence
        } else {
            tr("mode_one_shot").to_string()
        };
        let failing = matches!(status, TaskStatus::Failing | TaskStatus::Disabled);
        let tw = head.right() - gr.right() - 10.0 - 16.0;
        let name = truncated(
            ui,
            task_title(task),
            sans(Type::Body.size(), Weight::Medium),
            t.c.text_primary,
            tw,
        );
        let subg = truncated(
            ui,
            &sub,
            sans(Type::Caption.size(), Weight::Regular),
            if failing {
                t.c.accent_warning
            } else {
                t.c.text_muted
            },
            tw,
        );
        let tx = gr.right() + 10.0;
        let block = name.size().y + 16.0;
        let ty = head.center().y - block / 2.0;
        p.galley(pos2(tx, ty), name.clone(), t.c.text_primary);
        p.galley(pos2(tx, ty + name.size().y), subg, t.c.text_muted);
        if resp.clicked() {
            select(out, page, key);
        }

        // Marks.
        let track = track_of(row.top(), ROW_H);
        let dense = lane.fires.len() + lane.runs.len() > TICK_THRESHOLD;
        let one_shot = !is_loop(task);
        for &(ms, ok) in &lane.runs {
            let x = track_x(track, minute_of_day(ms));
            if dense {
                let c = if ok {
                    t.c.data_track
                } else {
                    t.c.status_stopped
                };
                p.rect_filled(
                    Rect::from_min_size(pos2(x - 1.0, row.top() + 14.0), vec2(2.0, 16.0)),
                    0.0,
                    c,
                );
            } else {
                let m = Rect::from_min_size(pos2(x - 6.0, row.top() + 15.0), vec2(12.0, 12.0));
                let c = if ok {
                    t.c.accent_success
                } else {
                    t.c.status_stopped
                };
                if one_shot && ok {
                    p.rect_filled(m, 0.0, t.c.app_bg);
                    p.rect_stroke(m, 0.0, Stroke::new(2.0, c), StrokeKind::Inside);
                } else {
                    p.rect_filled(m, 0.0, c);
                }
            }
        }
        for &ms in &lane.fires {
            let x = track_x(track, minute_of_day(ms));
            if dense {
                p.rect_filled(
                    Rect::from_min_size(pos2(x - 1.0, row.top() + 14.0), vec2(2.0, 16.0)),
                    0.0,
                    t.c.data_base,
                );
            } else {
                let m = Rect::from_min_size(pos2(x - 6.0, row.top() + 15.0), vec2(12.0, 12.0));
                if lane.paused {
                    dashed_rect(&p, m, t.c.text_dim);
                } else if one_shot {
                    p.rect_filled(m, 0.0, t.c.app_bg);
                    p.rect_stroke(m, 0.0, Stroke::new(2.0, t.c.data_base), StrokeKind::Inside);
                } else {
                    p.rect_filled(m, 0.0, t.c.data_base);
                }
            }
        }
        // Hover a mark for its time.
        let tresp = ui.interact(
            track,
            ui.scope_id().with(("sched-track", &task.id)),
            Sense::hover(),
        );
        if let Some(pos) = tresp.hover_pos() {
            let near = lane
                .runs
                .iter()
                .map(|(ms, ok)| {
                    (
                        *ms,
                        if *ok {
                            tr("fire_ok")
                        } else {
                            tr("fire_failed")
                        },
                    )
                })
                .chain(lane.fires.iter().map(|ms| {
                    (
                        *ms,
                        if lane.paused {
                            tr("fire_paused")
                        } else {
                            tr("fire_upcoming")
                        },
                    )
                }))
                .map(|(ms, st)| ((track_x(track, minute_of_day(ms)) - pos.x).abs(), ms, st))
                .filter(|(d, ..)| *d <= 7.0)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((_, ms, st)) = near {
                tresp.on_hover_text(format!("{} {}, {st}", fmt::time(ms), task_title(task)));
            }
        }
        if k + 1 < lanes.len() {
            p.hline(
                row.x_range(),
                row.bottom() - 0.5,
                Stroke::new(1.0, t.c.divider),
            );
        }
        if selected {
            let next = lane.fires.iter().copied().find(|ms| *ms >= page.minute_now);
            let x = inner.right() - 12.0 - super::model::CARD_W;
            card = Some((pos2(x, row.top() + 40.0), lane.task, CardAt::Day(next)));
        }
    }

    // Overlay: 3-hour lines and the now line.
    let ot = track_of(rows.top(), rows.height());
    for h in (3..24).step_by(3) {
        let x = track_x(ot, h * 60);
        p.vline(
            x + 0.5,
            rows.y_range(),
            Stroke::new(1.0, t.c.divider.gamma_multiply(0.6)),
        );
    }
    if let Some((x, left, _, label)) = now {
        let top = rows.top() - AXIS_H;
        p.rect_filled(
            Rect::from_min_max(pos2(x - 1.0, top), pos2(x + 1.0, rows.bottom())),
            0.0,
            t.c.text_primary,
        );
        now_pill(&p, t, pos2(left, top + 6.0), false, &label);
    }
    if let Some((pos, task, at)) = card {
        fire_card(ui.ctx(), page, pos, task, at, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_axis_keeps_legible_labels_as_the_window_shrinks() {
        for w in 240..=1280 {
            let width = w as f32;
            let track = width - lane_header(width) - TRACK_MARGIN * 2.;
            assert!(track >= 95.);
            for label in [30., 34., 38.] {
                let step = tick_step(track, label);
                assert_eq!(24 % step, 0);
                assert!(track * step as f32 / 24. >= label + 7.);
            }
        }
        assert_eq!(lane_header(900.), LANE_HEAD_W);
        assert_eq!(tick_step(620., 34.), 3);
    }
}
