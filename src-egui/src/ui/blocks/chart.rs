//! `ChartBlock`: bar and line charts painted directly. Series are told apart
//! by shade and dash, never hue; the one `--data-highlight` mark is the only
//! accent, on series 0.

use egui::{Align2, Color32, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use super::Draw;
use super::format::{chart_csv, format_number, with_unit};
use super::frame::{BlockFrame, Caption, paragraph, source_line};
use super::geometry::{AXIS_CHAR_PX, nice_scale, slot_at, visible_label_indices};
use super::spec::{ChartSpec, ChartType};
use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::radius;

pub const HEIGHT: f32 = 180.0;
const PAD_TOP: f32 = 18.0;
const PAD_BOTTOM: f32 = 22.0;
const PAD_RIGHT: f32 = 8.0;

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Plot geometry for a width.
pub struct Geo {
    pub min: f64,
    pub max: f64,
    pub ticks: Vec<f64>,
    pub tick_text: Vec<String>,
    pub pad_left: f32,
    pub plot_w: f32,
    pub slot_w: f32,
    pub labels: Vec<usize>,
    n: usize,
    ty: ChartType,
}

impl Geo {
    pub fn new(spec: &ChartSpec, width: f32) -> Self {
        let first = spec.series.first().and_then(|s| s.unit.as_deref());
        let axis_unit = spec
            .series
            .iter()
            .all(|s| s.unit.as_deref() == first)
            .then_some(first)
            .flatten();
        let all: Vec<f64> = spec
            .series
            .iter()
            .flat_map(|s| s.values.iter().copied())
            .collect();
        let scale = nice_scale(&all, 3);
        let tick_text: Vec<String> = scale
            .ticks
            .iter()
            .map(|v| with_unit(&format_number(*v), axis_unit))
            .collect();
        let pad_left =
            tick_text.iter().map(|s| js_len(s)).max().unwrap_or(1) as f32 * AXIS_CHAR_PX + 10.0;
        let plot_w = (width - pad_left - PAD_RIGHT).max(40.0);
        let n = spec.x.len().max(1);
        Self {
            min: scale.min,
            max: scale.max,
            ticks: scale.ticks,
            tick_text,
            pad_left,
            plot_w,
            slot_w: plot_w / n as f32,
            labels: visible_label_indices(&spec.x, plot_w),
            n,
            ty: spec.ty,
        }
    }

    /// y of value `v`, from the plot's top edge.
    pub fn y(&self, v: f64) -> f32 {
        let plot_h = HEIGHT - PAD_TOP - PAD_BOTTOM;
        let span = (self.max - self.min).max(f64::MIN_POSITIVE);
        PAD_TOP + plot_h - (((v - self.min) / span) as f32) * plot_h
    }

    /// x centre of slot `i`, from the plot's left edge.
    pub fn x(&self, i: usize) -> f32 {
        if self.ty == ChartType::Bar || self.n == 1 {
            self.pad_left + self.slot_w * (i as f32 + 0.5)
        } else {
            self.pad_left + i as f32 * self.plot_w / (self.n - 1) as f32
        }
    }
}

fn bar_fill(t: &ThemeTokens, si: usize) -> (Color32, Option<Stroke>) {
    match si {
        0 => (t.c.data_base, None),
        1 => (t.c.text_faint, None),
        _ => (Color32::TRANSPARENT, Some(Stroke::new(1.0, t.c.data_base))),
    }
}

fn line_stroke(t: &ThemeTokens, si: usize) -> (Stroke, Option<(f32, f32)>) {
    match si {
        0 => (Stroke::new(1.5, t.c.data_base), None),
        1 => (Stroke::new(1.5, t.c.text_faint), Some((4.0, 3.0))),
        _ => (Stroke::new(1.5, t.c.data_base), Some((1.0, 3.0))),
    }
}

/// The plot's accessible name (`ariaLabel` in `ChartBlock.tsx`).
fn summary(spec: &ChartSpec) -> String {
    let series = spec
        .series
        .iter()
        .map(|s| s.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let template = match spec.ty {
        ChartType::Bar => word!("chat", "rich_block_chart_aria_bar"),
        ChartType::Line => word!("chat", "rich_block_chart_aria_line"),
    };
    let mut out = interpolate(
        template,
        &[
            ("series", &series),
            ("count", &spec.x.len()),
            ("first", &spec.x.first().map_or("", String::as_str)),
            ("last", &spec.x.last().map_or("", String::as_str)),
        ],
    );
    if let Some((i, _)) = &spec.highlight
        && let Some(x) = spec.x.get(*i)
        && let Some(s) = spec.series.first()
        && let Some(v) = s.values.get(*i)
    {
        let value = with_unit(&format_number(*v), s.unit.as_deref());
        let marked = interpolate(
            word!("chat", "rich_block_chart_aria_highlight"),
            &[("x", x), ("value", &value)],
        );
        out = format!("{out}. {marked}");
    }
    out
}

fn plot(ui: &mut Ui, t: &ThemeTokens, spec: &ChartSpec, d: &Draw) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, HEIGHT), Sense::hover());
    let name = summary(spec);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
    if !ui.is_rect_visible(rect) {
        return;
    }
    let geo = Geo::new(spec, w);
    let n = spec.x.len();
    let o = rect.min;
    let active = resp.hover_pos().and_then(|p| {
        let off = p.x - o.x - geo.pad_left;
        (0.0..=geo.plot_w)
            .contains(&off)
            .then(|| slot_at(off, geo.plot_w, n, spec.ty))
    });
    let p = ui.painter();
    let axis = mono(Type::Micro.size(), Weight::Regular);
    for (v, label) in geo.ticks.iter().zip(&geo.tick_text) {
        let y = o.y + geo.y(*v);
        p.hline(
            (o.x + geo.pad_left)..=(rect.right() - PAD_RIGHT),
            y,
            Stroke::new(1.0, t.c.data_track),
        );
        p.text(
            pos2(o.x + geo.pad_left - 6.0, y),
            Align2::RIGHT_CENTER,
            label,
            axis.clone(),
            t.c.text_faint,
        );
    }
    if let Some(a) = active {
        match spec.ty {
            ChartType::Bar => {
                p.rect_filled(
                    Rect::from_min_size(
                        pos2(o.x + geo.x(a) - geo.slot_w / 2.0, o.y + PAD_TOP),
                        vec2(geo.slot_w, HEIGHT - PAD_TOP - PAD_BOTTOM),
                    ),
                    0.0,
                    t.c.hover_bg,
                );
            }
            ChartType::Line => {
                p.vline(
                    o.x + geo.x(a),
                    (o.y + PAD_TOP)..=(o.y + HEIGHT - PAD_BOTTOM),
                    Stroke::new(1.0, t.c.text_faint),
                );
            }
        }
    }
    let zero_y = o.y + geo.y(geo.min.max(0.0_f64.min(geo.max)));
    let hl = spec.highlight.as_ref();
    let k = spec.series.len().max(1);
    let group_w = geo.slot_w * 0.64;
    let bar_w = group_w / k as f32;
    match spec.ty {
        ChartType::Bar => {
            for (si, s) in spec.series.iter().enumerate() {
                for (i, v) in s.values.iter().enumerate() {
                    let x = o.x + geo.x(i) - group_w / 2.0 + si as f32 * bar_w;
                    let yv = o.y + geo.y(*v);
                    let r = Rect::from_min_size(
                        pos2(x, yv.min(zero_y)),
                        vec2(
                            (bar_w - if k > 1 { 1.0 } else { 0.0 }).max(1.0),
                            (zero_y - yv).abs().max(0.5),
                        ),
                    );
                    if hl.is_some_and(|h| h.0 == i) && si == 0 {
                        p.rect_filled(r, 0.0, t.c.data_highlight);
                    } else {
                        let (fill, stroke) = bar_fill(t, si);
                        match stroke {
                            Some(st) => {
                                p.rect_stroke(r, 0.0, st, StrokeKind::Inside);
                            }
                            None => {
                                p.rect_filled(r, 0.0, fill);
                            }
                        }
                    }
                }
            }
        }
        ChartType::Line if n == 1 => {
            for s in &spec.series {
                let c = pos2(o.x + geo.x(0), o.y + geo.y(s.values[0]));
                p.rect_filled(
                    Rect::from_center_size(c, vec2(4.0, 4.0)),
                    0.0,
                    t.c.data_base,
                );
            }
        }
        ChartType::Line => {
            for (si, s) in spec.series.iter().enumerate() {
                let pts: Vec<egui::Pos2> = s
                    .values
                    .iter()
                    .enumerate()
                    .map(|(i, v)| pos2(o.x + geo.x(i), o.y + geo.y(*v)))
                    .collect();
                let (stroke, dash) = line_stroke(t, si);
                match dash {
                    None => {
                        p.add(Shape::line(pts, stroke));
                    }
                    Some((dl, gl)) => {
                        p.extend(Shape::dashed_line(&pts, stroke, dl, gl));
                    }
                }
            }
        }
    }
    if let Some((hi, label)) = hl {
        let hx = if spec.ty == ChartType::Bar && k > 1 {
            o.x + geo.x(*hi) - group_w / 2.0 + bar_w / 2.0
        } else {
            o.x + geo.x(*hi)
        };
        let hv = spec.series[0].values.get(*hi).copied().unwrap_or(0.0);
        let hy = o.y + geo.y(hv);
        if spec.ty == ChartType::Line {
            p.rect_filled(
                Rect::from_center_size(pos2(hx, hy), vec2(6.0, 6.0)),
                0.0,
                t.c.data_highlight,
            );
        }
        if let Some(label) = label {
            let right_half = hx > o.x + geo.pad_left + geo.plot_w / 2.0;
            let ly = if hv < 0.0 {
                (hy + 12.0).min(o.y + HEIGHT - PAD_BOTTOM - 2.0)
            } else {
                (hy - 6.0).max(o.y + 11.0)
            };
            p.text(
                pos2(if right_half { hx - 6.0 } else { hx + 6.0 }, ly),
                if right_half {
                    Align2::RIGHT_BOTTOM
                } else {
                    Align2::LEFT_BOTTOM
                },
                label,
                mono(Type::Micro.size(), Weight::Medium),
                t.c.text_primary,
            );
        }
    }
    for &i in &geo.labels {
        let label = &spec.x[i];
        let half = js_len(label) as f32 * AXIS_CHAR_PX / 2.0;
        let cx = o.x + geo.x(i);
        let align = if n <= 1 {
            Align2::CENTER_BOTTOM
        } else if i == n - 1 && (spec.ty == ChartType::Line || cx + half > rect.right() - 2.0) {
            Align2::RIGHT_BOTTOM
        } else if i == 0 && (spec.ty == ChartType::Line || cx - half < o.x + geo.pad_left - 2.0) {
            Align2::LEFT_BOTTOM
        } else {
            Align2::CENTER_BOTTOM
        };
        p.text(
            pos2(cx, o.y + HEIGHT - 3.0),
            align,
            label,
            axis.clone(),
            t.c.text_faint,
        );
    }
    if let Some(a) = active {
        tooltip(ui, t, spec, &geo, rect, a);
    }
    let _ = d;
}

fn tooltip(ui: &Ui, t: &ThemeTokens, spec: &ChartSpec, geo: &Geo, rect: Rect, a: usize) {
    let lh = 18.0;
    let cap = Type::Caption.size();
    let rows: Vec<(String, String)> = spec
        .series
        .iter()
        .map(|s| {
            (
                with_unit(
                    &format_number(s.values.get(a).copied().unwrap_or(0.0)),
                    s.unit.as_deref(),
                ),
                s.name.clone(),
            )
        })
        .collect();
    let p = ui.painter();
    let vf = mono(cap, Weight::Regular);
    let nf = sans(cap, Weight::Regular);
    let mut w: f32 = p
        .layout_no_wrap(spec.x[a].clone(), vf.clone(), t.c.text_muted)
        .size()
        .x;
    for (v, name) in &rows {
        let vw = p
            .layout_no_wrap(v.clone(), vf.clone(), t.c.text_primary)
            .size()
            .x;
        let nw = p
            .layout_no_wrap(name.clone(), nf.clone(), t.c.text_muted)
            .size()
            .x;
        w = w.max(vw + 8.0 + nw);
    }
    let box_w = (w + 20.0).max(96.0);
    let box_h = lh * (rows.len() + 1) as f32 + 16.0;
    let half = (rect.width() / 2.0).min(box_w / 2.0);
    let cx = (rect.left() + geo.x(a)).clamp(rect.left() + half, rect.right() - half);
    let r = Rect::from_min_size(pos2(cx - box_w / 2.0, rect.top() + 8.0), vec2(box_w, box_h));
    p.add(t.shadow_md.to_egui().as_shape(r, radius(t.radii.md)));
    p.rect(
        r,
        radius(t.radii.md),
        t.c.surface_overlay,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let mut y = r.top() + 8.0 + lh / 2.0;
    p.text(
        pos2(r.left() + 10.0, y),
        Align2::LEFT_CENTER,
        &spec.x[a],
        vf.clone(),
        t.c.text_muted,
    );
    for (v, name) in rows {
        y += lh;
        let vr = p.text(
            pos2(r.left() + 10.0, y),
            Align2::LEFT_CENTER,
            v,
            vf.clone(),
            t.c.text_primary,
        );
        p.text(
            pos2(vr.right() + 8.0, y),
            Align2::LEFT_CENTER,
            name,
            nf.clone(),
            t.c.text_muted,
        );
    }
}

fn legend(ui: &mut Ui, t: &ThemeTokens, spec: &ChartSpec) {
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
        let font = sans(Type::Caption.size(), Weight::Regular);
        let item = |ui: &mut Ui, name: &str, paint: &dyn Fn(&egui::Painter, Rect)| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let sw = if spec.ty == ChartType::Line {
                    14.0
                } else {
                    10.0
                };
                let (r, _) =
                    ui.allocate_exact_size(vec2(sw, Type::Caption.line_height()), Sense::hover());
                paint(ui.painter(), r);
                crate::ui::primitives::label(
                    ui,
                    crate::ui::primitives::text_font(name, font.clone(), t.c.text_muted),
                );
            });
        };
        for (si, s) in spec.series.iter().enumerate() {
            item(ui, &s.name, &|p, r| {
                let c = r.center();
                if spec.ty == ChartType::Line {
                    let (stroke, dash) = line_stroke(t, si);
                    let pts = [pos2(r.left(), c.y), pos2(r.right(), c.y)];
                    let stroke = Stroke::new(2.0, stroke.color);
                    match dash {
                        None => {
                            p.line_segment(pts, stroke);
                        }
                        Some((dl, gl)) => p.extend(Shape::dashed_line(&pts, stroke, dl, gl)),
                    }
                } else {
                    let sq = Rect::from_center_size(c, vec2(10.0, 10.0));
                    let (fill, stroke) = bar_fill(t, si);
                    match stroke {
                        Some(st) => {
                            p.rect_stroke(sq, 0.0, st, StrokeKind::Inside);
                        }
                        None => {
                            p.rect_filled(sq, 0.0, fill);
                        }
                    }
                }
            });
        }
        if let Some((i, label)) = &spec.highlight {
            let name = label.clone().unwrap_or_else(|| spec.x[*i].clone());
            item(ui, &name, &|p, r| {
                p.rect_filled(
                    Rect::from_center_size(r.center(), vec2(10.0, 10.0)),
                    0.0,
                    t.c.data_highlight,
                );
            });
        }
    });
}

pub fn chart(ui: &mut Ui, t: &ThemeTokens, spec: &ChartSpec, d: &Draw) {
    let caption = spec.caption.clone().unwrap_or_else(|| {
        spec.series
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    });
    let copy = || chart_csv(spec);
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(caption),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            if let Some(title) = &spec.title {
                paragraph(
                    ui,
                    title,
                    sans(Type::Title.size(), Weight::SemiBold),
                    t.c.text_primary,
                );
                ui.add_space(8.0);
            }
            plot(ui, t, spec, d);
            legend(ui, t, spec);
        },
        Some(&mut |ui: &mut Ui| source_line(ui, t, spec.source.as_deref(), spec.as_of.as_deref())),
    );
}
