//! The Week calendar: day heads, the repeating
//! lane of bands, then 24 hours of chips with the now line.

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::scheduler_state::SchedAction;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};

use super::agenda::{CardAt, fire_card};
use super::calendar::{dashed_rect, now_pill, select};
use super::model::{
    Band, Chip, FireState, GRID_PX, GUTTER_PX, HOUR_PX, SlotKey, TaskStatus, band_days, chip_rect,
    column_rect, local_date, minute_of_day, shows_past, task_title, week_card_pos,
};
use super::{Page, fmt, tr, trf};

const HEAD_H: f32 = 34.0;
const BAND_H: f32 = 20.0;
const BAND_GAP: f32 = 3.0;
const FOOT_H: f32 = 33.0;

// ------------------------------------------------------------------ week

pub(super) fn week(ui: &mut Ui, page: &Page, w: f32, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let lay = &page.d.week;
    let n = lay.days.len().max(1);
    let today = local_date(page.minute_now);
    let bands = &lay.bands;
    let lane_h = if bands.is_empty() {
        0.0
    } else {
        12.0 + bands.len() as f32 * BAND_H + (bands.len() - 1) as f32 * BAND_GAP + 1.0
    };
    let past = lay
        .days
        .first()
        .is_some_and(|d| shows_past(*d, page.minute_now));
    let foot_h = if past { FOOT_H } else { 0.0 };
    let total = 2.0 + HEAD_H + lane_h + GRID_PX + foot_h;
    // The empty grid answers the pointer only: not a Tab stop.
    let (rect, bg) = ui.allocate_exact_size(vec2(w, total), Sense::CLICK);
    if bg.clicked() && page.selected.is_some() {
        out.push(SchedAction::Select(None));
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter_at(rect.expand(1.0));
    p.rect(
        rect,
        radius(t.radii.md),
        t.c.app_bg,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(1.0);
    let cols = Rect::from_min_max(pos2(inner.left() + GUTTER_PX, inner.top()), inner.max);

    // Day heads.
    let head = Rect::from_min_size(inner.min, vec2(inner.width(), HEAD_H - 1.0));
    for (i, d) in lay.days.iter().enumerate() {
        let col = column_rect(Rect::from_x_y_ranges(cols.x_range(), head.y_range()), i, n);
        p.vline(
            col.left() - 0.5,
            col.y_range(),
            Stroke::new(1.0, t.c.divider),
        );
        let is_today = *d == today;
        let (wfont, wcolor) = if is_today {
            (
                sans(Type::Caption.size(), Weight::SemiBold),
                t.c.text_primary,
            )
        } else {
            (sans(Type::Caption.size(), Weight::Regular), t.c.text_muted)
        };
        let base = col.center().y + 5.0;
        let wd = p.layout_no_wrap(fmt::weekday(*d), wfont, wcolor);
        let x = col.left() + 10.0;
        p.galley(pos2(x, base - wd.size().y + 2.0), wd.clone(), wcolor);
        let num = p.layout_no_wrap(
            d.format("%-d").to_string(),
            mono(
                Type::Body.size(),
                if is_today {
                    Weight::SemiBold
                } else {
                    Weight::Regular
                },
            ),
            t.c.text_primary,
        );
        p.galley(
            pos2(x + wd.size().x + 6.0, base - num.size().y + 2.0),
            num,
            t.c.text_primary,
        );
        if is_today {
            let g = p.layout_no_wrap(
                tr("today_badge").to_string(),
                sans(Type::Micro.size(), Weight::Medium),
                t.c.text_muted,
            );
            let r = Rect::from_min_size(
                pos2(col.right() - 10.0 - g.size().x - 12.0, col.center().y - 8.0),
                vec2(g.size().x + 12.0, 16.0),
            );
            if r.left() > x + wd.size().x + 30.0 {
                p.rect_filled(r, radius(t.radii.xs), t.c.hover_bg);
                p.galley(
                    pos2(r.left() + 6.0, r.center().y - g.size().y / 2.0),
                    g,
                    t.c.text_muted,
                );
            }
        }
    }
    p.hline(
        inner.x_range(),
        head.bottom() + 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );

    // The repeating lane: one band per busy loop.
    let mut y = head.bottom() + 1.0;
    let mut band_rows: Vec<(usize, Rect)> = Vec::new();
    if !bands.is_empty() {
        let lane = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), lane_h - 1.0));
        p.rect_filled(lane, 0.0, t.c.hover_bg_subtle);
        let ir = Rect::from_center_size(
            pos2(lane.left() + GUTTER_PX / 2.0, lane.top() + 16.0),
            vec2(14.0, 14.0),
        );
        icons::paint(&p, ir, "repeat", t.c.text_dim);
        ui.interact(ir, ui.scope_id().with("sched-repeat-icon"), Sense::hover())
            .on_hover_text(tr("repeating_lane"));
        for (k, band) in bands.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(
                    cols.left(),
                    lane.top() + 6.0 + k as f32 * (BAND_H + BAND_GAP),
                ),
                vec2(cols.width(), BAND_H),
            );
            band_rows.push((k, r));
            paint_band(ui, &p, page, band, r, n, out);
        }
        p.hline(
            inner.x_range(),
            lane.bottom() + 0.5,
            Stroke::new(1.0, t.c.border_subtle),
        );
        y = lane.bottom() + 1.0;
    }

    // The 24-hour grid.
    let grid = Rect::from_min_size(pos2(cols.left(), y), vec2(cols.width(), GRID_PX));
    for h in (0..24).step_by(3) {
        let ly = grid.top() + h as f32 * HOUR_PX;
        let g = p.layout_no_wrap(
            format!("{h:02}"),
            mono(Type::Micro.size(), Weight::Regular),
            t.c.text_dim,
        );
        let top = if h == 0 { ly } else { ly - 7.0 };
        p.galley(pos2(inner.left() + 36.0 - g.size().x, top), g, t.c.text_dim);
    }
    for (i, d) in lay.days.iter().enumerate() {
        let col = column_rect(grid, i, n);
        if *d == today {
            p.rect_filled(col, 0.0, t.c.hover_bg_subtle);
        }
    }
    for h in 1..24 {
        let ly = grid.top() + h as f32 * HOUR_PX;
        let c = if h % 3 == 0 {
            t.c.divider.gamma_multiply(0.6)
        } else {
            t.c.hover_bg_subtle
        };
        p.hline(grid.x_range(), ly + 0.5, Stroke::new(1.0, c));
    }
    for i in 0..n {
        let col = column_rect(grid, i, n);
        p.vline(
            col.left() - 0.5,
            col.y_range(),
            Stroke::new(1.0, t.c.divider),
        );
    }
    let mut card: Option<(Pos2, usize, CardAt)> = None;
    for (i, items) in lay.items.iter().enumerate() {
        let col = column_rect(grid, i, n);
        for chip in items {
            let r = chip_rect(col, chip.minute, chip.lane, chip.lanes);
            if !ui.is_rect_visible(r) {
                continue;
            }
            let selected = page.selected == Some(&chip.key);
            paint_chip(ui, &p, page, chip, r, selected, out);
            if selected {
                let at = week_card_pos(grid, col, i, n, chip.minute);
                let result = match chip.state {
                    FireState::Ok => Some(true),
                    FireState::Failed => Some(false),
                    _ => None,
                };
                card = Some((at, chip.task, CardAt::Fire(chip.at, result)));
            }
        }
    }
    if let Some(i) = lay.days.iter().position(|d| *d == today) {
        let col = column_rect(grid, i, n);
        let ny = grid.top() + minute_of_day(page.minute_now) as f32 / 60.0 * HOUR_PX;
        p.rect_filled(
            Rect::from_min_max(
                pos2(col.left() - 1.0, ny - 1.0),
                pos2(col.right(), ny + 1.0),
            ),
            0.0,
            t.c.text_primary,
        );
        p.rect_filled(
            Rect::from_min_size(pos2(col.left() - 4.0, ny - 4.0), vec2(8.0, 8.0)),
            0.0,
            t.c.text_primary,
        );
        now_pill(
            &p,
            t,
            pos2(col.right() - 4.0, ny - 17.0),
            true,
            &fmt::time(page.minute_now),
        );
    }
    if past {
        let fy = grid.bottom();
        p.hline(
            inner.x_range(),
            fy + 0.5,
            Stroke::new(1.0, t.c.border_subtle),
        );
        p.text(
            pos2(inner.left() + 12.0, fy + 1.0 + (FOOT_H - 1.0) / 2.0),
            Align2::LEFT_CENTER,
            tr("history_note"),
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_dim,
        );
    }

    // A selected band's card opens under it, at its first day.
    if let Some(SlotKey::Band(id)) = page.selected
        && let Some((k, r)) = band_rows
            .iter()
            .find(|(k, _)| page.snap.tasks[bands[*k].task].task.id == *id)
    {
        let first = band_days(&bands[*k]).iter().position(|on| *on).unwrap_or(0);
        let x = column_rect(*r, first, n)
            .left()
            .min(r.right() - super::model::CARD_W);
        card = Some((pos2(x, r.top() + 26.0), bands[*k].task, CardAt::Loop));
    }
    if let Some((pos, task, at)) = card {
        fire_card(ui.ctx(), page, pos, task, at, out);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_band(
    ui: &mut Ui,
    p: &Painter,
    page: &Page,
    band: &Band,
    r: Rect,
    n: usize,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    let task = &page.snap.tasks[band.task].task;
    let key = SlotKey::Band(task.id.clone());
    let selected = page.selected == Some(&key);
    let covered = band_days(band);
    let (Some(first), Some(last)) = (
        covered.iter().position(|on| *on),
        covered.iter().rposition(|on| *on),
    ) else {
        return;
    };
    let resp = ui
        .interact(
            r,
            ui.scope_id().with(("sched-band", &task.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let border = if selected {
        t.c.text_muted
    } else {
        t.c.divider
    };
    let (stripe, edge) = if band.running {
        (t.c.accent_primary.gamma_multiply(0.3), t.c.accent_primary)
    } else {
        (t.c.data_track, t.c.data_base)
    };
    for (i, on) in covered.iter().enumerate() {
        if !on {
            continue;
        }
        let col = column_rect(r, i, n);
        let seg = Rect::from_min_max(
            col.min,
            pos2(
                if i == last {
                    col.right() - 3.0
                } else {
                    col.right()
                },
                col.bottom(),
            ),
        );
        if band.paused {
            dashed_rect(p, seg, border);
        } else {
            let mut x = seg.left();
            while x < seg.right() {
                p.rect_filled(
                    Rect::from_min_max(
                        pos2(x, seg.top() + 1.0),
                        pos2((x + 2.0).min(seg.right()), seg.bottom() - 1.0),
                    ),
                    0.0,
                    stripe,
                );
                x += 6.0;
            }
            p.hline(seg.x_range(), seg.top() + 0.5, Stroke::new(1.0, border));
            p.hline(seg.x_range(), seg.bottom() - 0.5, Stroke::new(1.0, border));
        }
        if i == first && !band.paused {
            p.rect_filled(
                Rect::from_min_size(seg.min, vec2(2.0, seg.height())),
                0.0,
                edge,
            );
        }
        if i == last && !band.paused {
            p.vline(seg.right() - 0.5, seg.y_range(), Stroke::new(1.0, border));
        }
    }
    // The label: glyph, name and cadence on an app-bg chip at the first day.
    let cadence = page.snap.tasks[band.task]
        .human_schedule
        .clone()
        .or_else(|| task.cron_expr.clone())
        .unwrap_or_default();
    let meta = if band.truncated {
        cadence
    } else {
        let per = band.per_day[first];
        format!("{cadence} · {}", trf("band_per_day", &[("count", &per)]))
    };
    let lx = column_rect(r, first, n).left() + 8.0;
    let max_w = (r.right() - 8.0 - lx).max(40.0);
    let name = truncated(
        ui,
        task_title(task),
        sans(Type::Micro.size(), Weight::Medium),
        t.c.text_primary,
        (max_w - 30.0).max(20.0),
    );
    let mg = truncated(
        ui,
        &meta,
        mono(Type::Micro.size(), Weight::Regular),
        t.c.text_muted,
        (max_w - 36.0 - name.size().x).max(0.0),
    );
    let lw = (6.0 + 12.0 + 6.0 + name.size().x + 6.0 + mg.size().x + 6.0).min(max_w);
    let lr = Rect::from_min_size(pos2(lx, r.top() + 2.0), vec2(lw, 16.0));
    p.rect_filled(lr, radius(t.radii.xs), t.c.app_bg);
    let gr = Rect::from_min_size(pos2(lr.left() + 6.0, lr.center().y - 6.0), vec2(12.0, 12.0));
    if band.running {
        agent_status::paint(ui, gr, t, AgentState::Running, GlyphSize::X1, true);
    } else {
        icons::paint(p, gr, "repeat", t.c.text_primary);
    }
    let nx = gr.right() + 6.0;
    p.galley(
        pos2(nx, lr.center().y - name.size().y / 2.0),
        name.clone(),
        t.c.text_primary,
    );
    p.galley(
        pos2(nx + name.size().x + 6.0, lr.center().y - mg.size().y / 2.0),
        mg,
        t.c.text_muted,
    );
    let resp = resp.on_hover_text(format!("{}, {meta}", task_title(task)));
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(p, r, t.radii.xs, t);
    }
    if resp.clicked() {
        select(out, page, key);
    }
}

fn paint_chip(
    ui: &mut Ui,
    p: &Painter,
    page: &Page,
    chip: &Chip,
    r: Rect,
    selected: bool,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    let task = &page.snap.tasks[chip.task].task;
    let resp = ui
        .interact(
            r,
            ui.scope_id().with(("sched-chip", &chip.key)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let status = page.d.status[chip.task];
    let failing = chip.state == FireState::Upcoming
        && matches!(status, TaskStatus::Failing | TaskStatus::Disabled);
    let past = matches!(chip.state, FireState::Ok | FireState::Failed);
    let hover = resp.hovered() || selected;
    let mut bg = if hover {
        t.c.surface_overlay
    } else {
        t.c.surface_raised
    };
    let mut border = t.c.divider;
    let mut left = (2.0, t.c.data_base);
    let mut name_c = t.c.text_primary;
    let mut dashed = false;
    if chip.one_shot {
        bg = if hover {
            t.c.surface_overlay
        } else {
            Color32::TRANSPARENT
        };
        border = t.c.data_base;
        left = (1.0, t.c.data_base);
    }
    if past {
        name_c = t.c.text_muted;
    }
    if chip.state == FireState::Failed {
        left.1 = t.c.status_stopped;
    }
    if chip.state == FireState::Paused {
        bg = if hover {
            t.c.surface_overlay
        } else {
            Color32::TRANSPARENT
        };
        dashed = true;
        name_c = t.c.text_dim;
    }
    if failing {
        left.1 = t.c.accent_warning;
    }
    if selected {
        border = t.c.text_muted;
        if !dashed {
            left.1 = t.c.text_muted;
        }
    }
    let alpha = if past && !selected { 0.75 } else { 1.0 };
    let rr = radius(t.radii.xs);
    p.rect_filled(r, rr, bg.gamma_multiply(alpha));
    if dashed {
        dashed_rect(p, r, t.c.divider);
    } else {
        p.rect_stroke(
            r,
            rr,
            Stroke::new(1.0, border.gamma_multiply(alpha)),
            StrokeKind::Inside,
        );
        p.rect_filled(
            Rect::from_min_size(r.min, vec2(left.0, r.height())),
            egui::CornerRadius {
                nw: rr.nw,
                sw: rr.sw,
                ne: 0,
                se: 0,
            },
            left.1.gamma_multiply(alpha),
        );
    }
    let mark = match chip.state {
        FireState::Ok => Some(("check", t.c.accent_success)),
        FireState::Failed => Some(("close", t.c.status_stopped)),
        _ => None,
    };
    let mark_w = if mark.is_some() { 16.0 } else { 0.0 };
    let name = truncated(
        ui,
        task_title(task),
        sans(Type::Micro.size(), Weight::Regular),
        name_c,
        (r.width() - 12.0 - mark_w).max(1.0),
    );
    p.galley(
        pos2(r.left() + 6.0, r.center().y - name.size().y / 2.0),
        name,
        name_c.gamma_multiply(alpha),
    );
    if let Some((g, c)) = mark {
        icons::paint(
            p,
            Rect::from_min_size(
                pos2(r.right() - 6.0 - 12.0, r.center().y - 6.0),
                vec2(12.0, 12.0),
            ),
            g,
            c.gamma_multiply(alpha),
        );
    }
    let state = match chip.state {
        FireState::Upcoming => tr("fire_upcoming"),
        FireState::Paused => tr("fire_paused"),
        FireState::Ok => tr("fire_ok"),
        FireState::Failed => tr("fire_failed"),
    };
    let resp = resp.on_hover_text(format!(
        "{} {}, {state}",
        fmt::time(chip.at),
        task_title(task)
    ));
    if resp.clicked() {
        select(out, page, chip.key.clone());
    }
}
