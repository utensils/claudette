//! The stacked daily bars and the share list:
//! neutral data swatches, never the accent.

use egui::{Color32, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{lerp_color, radius, truncated};

use super::model::{Day, DetailView, ShareList, chart_max};

const PLOT_H: f32 = 180.0;
const BAR_GAP: f32 = 0.2;
const ZERO_MARK: f32 = 1.5;

/// `.series0` … `.series4`: `color-mix(in srgb, A p%, B)` is `A·p + B·(1−p)`.
pub fn swatch(t: &ThemeTokens, i: usize) -> Color32 {
    let mix = |a: Color32, p: f32, b: Color32| lerp_color(a, b, 1.0 - p);
    match i % 5 {
        0 => t.c.data_base,
        1 => mix(t.c.data_base, 0.55, t.c.text_primary),
        2 => mix(t.c.data_base, 0.60, t.c.data_track),
        3 => t.c.text_faint,
        _ => mix(t.c.data_base, 0.30, t.c.data_track),
    }
}

fn day_total(d: &Day) -> f64 {
    d.values.iter().filter(|v| v.is_finite() && **v > 0.0).sum()
}

fn dashed_hline(p: &egui::Painter, x: egui::Rangef, y: f32, color: Color32) {
    let stroke = Stroke::new(1.0, color);
    let (mut a, end) = (x.min, x.max);
    while a < end {
        let b = (a + 4.0).min(end);
        p.hline(a..=b, y, stroke);
        a += 7.0;
    }
}

/// Draw the chart; returns a clicked day's date.
pub fn stacked_bars(
    ui: &mut Ui,
    t: &ThemeTokens,
    v: &DetailView,
    selected: Option<&str>,
    title: &str,
) -> Option<String> {
    let mut clicked = None;
    let w = ui.available_width();
    let (plot, _) = ui.allocate_exact_size(vec2(w, PLOT_H), Sense::hover());
    let p = ui.painter().clone();
    let max = chart_max(&v.days, v.average.as_ref().map(|a| a.0), v.chart_min_max);
    let n = v.days.len().max(1) as f32;
    let step = plot.width() / n;
    for (i, day) in v.days.iter().enumerate() {
        let x0 = plot.left() + i as f32 * step;
        let bar_x = x0 + step * BAR_GAP / 2.0;
        let bar_w = (step * (1.0 - BAR_GAP)).max(1.0);
        let dim = selected.is_some_and(|s| s != day.date);
        let mut base = plot.bottom();
        for (si, val) in day.values.iter().enumerate() {
            if !val.is_finite() || *val <= 0.0 {
                continue;
            }
            let h = (*val / max) as f32 * PLOT_H;
            let mut c = swatch(t, si);
            if dim {
                c = c.gamma_multiply(0.35);
            }
            p.rect_filled(
                Rect::from_min_max(pos2(bar_x, base - h), pos2(bar_x + bar_w, base)),
                0.0,
                c,
            );
            base -= h;
        }
        if day.recorded && day_total(day) == 0.0 {
            p.rect_filled(
                Rect::from_min_max(
                    pos2(bar_x, plot.bottom() - ZERO_MARK),
                    pos2(bar_x + bar_w, plot.bottom()),
                ),
                0.0,
                t.c.text_muted,
            );
        }
        let hit = Rect::from_min_max(pos2(x0, plot.top()), pos2(x0 + step, plot.bottom()));
        let resp = ui
            .interact(
                hit,
                ui.scope_id().with(("metric-day", &day.date)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| {
            let total = v.format.format(day_total(day));
            let name = format!("{title}, {}: {total}", day.date);
            egui::WidgetInfo::selected(egui::Role::Button, true, selected == Some(&day.date), name)
        });
        if resp.gained_focus() {
            resp.scroll_to_me(None);
        }
        if resp.hovered() || resp.has_focus() {
            p.rect_filled(hit, 0.0, t.c.text_primary.gamma_multiply(0.08));
        }
        if resp.has_focus() {
            p.rect_stroke(
                hit,
                0.,
                Stroke::new(2., t.c.focus_ring),
                egui::StrokeKind::Inside,
            );
        }
        if resp.hovered() || resp.has_focus() {
            let value = format!("{}: {}", day.date, v.format.format(day_total(day)));
            if resp.has_focus() {
                resp.show_tooltip_text(value);
            } else {
                resp.clone().on_hover_text(value);
            }
        }
        if resp.clicked() {
            clicked = Some(day.date.clone());
        }
    }
    // Baseline: `border-bottom: 1px solid var(--data-track)`.
    p.hline(
        plot.x_range(),
        plot.bottom() - 0.5,
        Stroke::new(1.0, t.c.data_track),
    );
    if let Some((avg, label)) = &v.average
        && avg.is_finite()
        && *avg >= 0.0
    {
        let y = plot.bottom() - (*avg / max) as f32 * PLOT_H;
        dashed_hline(&p, plot.x_range(), y, t.c.text_muted);
        let font = sans(Type::Micro.size(), Weight::Medium);
        let g = p.layout_no_wrap(label.clone(), font, t.c.text_muted);
        let r = Rect::from_min_size(
            pos2(plot.right() - g.size().x - 8.0, y - g.size().y),
            vec2(g.size().x + 8.0, g.size().y),
        );
        p.rect_filled(r, 0.0, t.c.app_bg);
        p.galley(pos2(r.left() + 4.0, r.top()), g, t.c.text_muted);
    }

    // Axis: first, middle and last day, spread like `space-between`.
    ui.add_space(8.0);
    if !v.days.is_empty() {
        let last = v.days.len() - 1;
        let mut ticks = vec![0, last / 2, last];
        ticks.dedup();
        let (axis, _) = ui.allocate_exact_size(vec2(w, Type::Micro.line_height()), Sense::hover());
        let font = mono(Type::Micro.size(), Weight::Regular);
        let count = ticks.len();
        for (k, i) in ticks.into_iter().enumerate() {
            let g = p.layout_no_wrap(v.days[i].date.clone(), font.clone(), t.c.text_muted);
            let x = if count == 1 || k == 0 {
                axis.left()
            } else if k == count - 1 {
                axis.right() - g.size().x
            } else {
                axis.center().x - g.size().x / 2.0
            };
            p.galley(pos2(x, axis.top()), g, t.c.text_muted);
        }
        ui.add_space(8.0);
    }
    legend(ui, t, v);
    clicked
}

/// Wrapping items, gap 8 × 16; swatch, label, mono total.
fn legend(ui: &mut Ui, t: &ThemeTokens, v: &DetailView) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
        for (i, s) in v.series.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                ui.painter().rect_filled(
                    Rect::from_center_size(r.center(), Vec2::splat(8.0)),
                    radius(2.0),
                    swatch(t, i),
                );
                ui.label(
                    egui::RichText::new(&s.label)
                        .font(sans(Type::Caption.size(), Weight::Medium))
                        .color(t.c.text_muted),
                );
                if let Some(total) = v.legend.get(i) {
                    ui.label(
                        egui::RichText::new(total)
                            .font(mono(Type::Caption.size(), Weight::Regular))
                            .color(t.c.text_primary),
                    );
                }
            });
        }
    });
}

/// A titled list of labelled bars; `.item` is a
/// `minmax(0,180px) 1fr auto` grid, gap 12.
pub fn share_list(ui: &mut Ui, t: &ThemeTokens, list: &ShareList) {
    section_rule(ui, t);
    ui.label(
        egui::RichText::new(list.title)
            .font(Type::BodyStrong.font())
            .color(t.c.text_primary),
    );
    ui.add_space(8.0);
    let w = ui.available_width();
    let label_font = sans(Type::Caption.size(), Weight::Medium);
    let value_font = mono(Type::Caption.size(), Weight::Regular);
    let value_w = list
        .items
        .iter()
        .map(|i| {
            ui.painter()
                .layout_no_wrap(i.value.clone(), value_font.clone(), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let label_w = list
        .items
        .iter()
        .map(|i| {
            ui.painter()
                .layout_no_wrap(i.label.clone(), label_font.clone(), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max)
        .min(180.0);
    for (k, item) in list.items.iter().enumerate() {
        if k > 0 {
            ui.add_space(8.0);
        }
        let (row, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
        let p = ui.painter();
        let g = truncated(
            ui,
            &item.label,
            label_font.clone(),
            t.c.text_primary,
            label_w,
        );
        p.galley(
            pos2(row.left(), row.center().y - g.size().y / 2.0),
            g,
            t.c.text_primary,
        );
        let vg = p.layout_no_wrap(item.value.clone(), value_font.clone(), t.c.text_muted);
        p.galley(
            pos2(
                row.right() - vg.size().x,
                row.center().y - vg.size().y / 2.0,
            ),
            vg,
            t.c.text_muted,
        );
        let track = Rect::from_min_max(
            pos2(row.left() + label_w + 12.0, row.center().y - 3.0),
            pos2(row.right() - value_w - 12.0, row.center().y + 3.0),
        );
        if track.width() > 0.0 {
            p.rect_filled(track, radius(3.0), t.c.data_track);
            let share = if item.share.is_finite() {
                item.share.clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            if share > 0.0 {
                p.rect_filled(
                    Rect::from_min_size(track.min, vec2(track.width() * share, 6.0)),
                    radius(3.0),
                    t.c.data_base,
                );
            }
        }
    }
}

/// `border-top: 1px solid var(--border-subtle); padding-top: 12px`.
pub fn section_rule(ui: &mut Ui, t: &ThemeTokens) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        r.x_range(),
        r.center().y,
        Stroke::new(1.0, t.c.border_subtle),
    );
    ui.add_space(12.0);
}
