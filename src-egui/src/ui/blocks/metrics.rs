//! `MetricsBlock` (KPI tiles with sparklines) and `StatusBlock` (state rows).

use egui::{Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::Draw;
use super::format::{metrics_markdown, status_markdown};
use super::frame::{BlockFrame, Caption, source_line};
use super::spec::{MetricTile, MetricsSpec, StatusCanon, StatusSpec, Tone};
use crate::i18n::word;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, GlyphSize};
use crate::ui::primitives::{radius, truncated};

const SPARK_W: f32 = 56.0;
const SPARK_H: f32 = 20.0;
const GAP: f32 = 10.0;

/// Preserve room for the value, unit and sparkline even in a split preview.
pub fn columns(n: usize, width: f32) -> usize {
    let desired = if width < 480. { 2 } else { n };
    desired
        .min(n)
        .max(1)
        .min(((width + GAP) / (146. + GAP)).floor().max(1.) as usize)
}

/// Bar sparkline: `--data-base` bars, the last one `--text-muted` (never coral).
fn sparkline(ui: &Ui, t: &ThemeTokens, rect: Rect, values: &[f64]) {
    if values.is_empty() {
        return;
    }
    let lo = values.iter().copied().fold(0.0_f64, f64::min);
    let hi = values.iter().copied().fold(0.0_f64, f64::max);
    let span = if hi - lo == 0.0 { 1.0 } else { hi - lo };
    let bw = rect.width() / values.len() as f32;
    let h = SPARK_H as f64;
    let zero = h - ((0.0 - lo) / span) * h;
    for (i, v) in values.iter().enumerate() {
        let y = h - ((v - lo) / span) * h;
        let bh = (zero - y).abs().max(0.5);
        let top = y.min(zero).min(h - bh);
        let r = Rect::from_min_size(
            pos2(rect.left() + i as f32 * bw + 0.5, rect.top() + top as f32),
            vec2((bw - 1.5).max(0.5), bh as f32),
        );
        let c = if i + 1 == values.len() {
            t.c.text_muted
        } else {
            t.c.data_base
        };
        ui.painter().rect_filled(r, 0.0, c);
    }
}

fn spark_below(ui: &Ui, tile: &MetricTile, w: f32) -> bool {
    tile.series.is_some()
        && ui
            .painter()
            .layout_no_wrap(
                tile.value.clone(),
                mono(Type::Title.size(), Weight::SemiBold),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x
            + SPARK_W
            + 8.
            > w - 24.
}
fn tile_height(ui: &Ui, tile: &MetricTile, w: f32) -> f32 {
    let lh = Type::Caption.line_height();
    10.0 + lh
        + 2.0
        + 28.0
        + if tile.delta.is_some() { 2.0 + lh } else { 0.0 }
        + 10.0
        + if spark_below(ui, tile, w) {
            SPARK_H + 4.
        } else {
            0.
        }
}

fn tile(ui: &Ui, t: &ThemeTokens, rect: Rect, tile: &MetricTile) {
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.md),
        t.c.hover_bg_subtle,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let inner = rect.shrink2(vec2(12.0, 10.0));
    let lh = Type::Caption.line_height();
    let label = truncated(
        ui,
        &tile.label,
        sans(Type::Caption.size(), Weight::Medium),
        t.c.text_muted,
        inner.width(),
    );
    p.galley(
        pos2(inner.left(), inner.top() + (lh - label.size().y) / 2.0),
        label,
        t.c.text_muted,
    );
    let vy = inner.top() + lh + 2.0;
    let font = mono(Type::Title.size(), Weight::SemiBold);
    let alongside = !spark_below(ui, tile, rect.width());
    let spark_room = if alongside && tile.series.is_some() {
        SPARK_W + 8.0
    } else {
        0.0
    };
    let value = truncated(
        ui,
        &tile.value,
        font,
        t.c.text_primary,
        (inner.width() - spark_room).max(10.0),
    );
    p.galley(
        pos2(inner.left(), vy + (28.0 - value.size().y) / 2.0),
        value,
        t.c.text_primary,
    );
    if let Some(series) = &tile.series {
        let w = SPARK_W.min(inner.width());
        let origin = if alongside {
            pos2(inner.right() - w, vy + 24. - SPARK_H)
        } else {
            pos2(inner.left(), inner.bottom() - SPARK_H)
        };
        sparkline(ui, t, Rect::from_min_size(origin, vec2(w, SPARK_H)), series);
    }
    if let Some(delta) = &tile.delta {
        let color = match tile.tone {
            Tone::Better => t.c.diff_added_text,
            Tone::Worse => t.c.diff_removed_text,
            Tone::Neutral => t.c.text_muted,
        };
        let g = truncated(
            ui,
            delta,
            sans(Type::Caption.size(), Weight::Regular),
            color,
            inner.width(),
        );
        p.galley(pos2(inner.left(), vy + 28.0 + 2.0), g, color);
    }
}

pub fn metrics(ui: &mut Ui, t: &ThemeTokens, spec: &MetricsSpec, d: &Draw) {
    let copy = || metrics_markdown(spec);
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(
            spec.caption
                .clone()
                .unwrap_or_else(|| word!("chat", "rich_block_caption_metrics").into()),
        ),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let w = ui.available_width();
            let cols = if spec.items.iter().any(|tile| tile.series.is_some()) && w < 348. {
                1
            } else {
                columns(spec.items.len(), w)
            };
            let tile_w = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
            for (ri, row) in spec.items.chunks(cols).enumerate() {
                if ri > 0 {
                    ui.add_space(GAP);
                }
                let h = row
                    .iter()
                    .map(|tile| tile_height(ui, tile, tile_w))
                    .fold(0.0, f32::max);
                let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                for (i, m) in row.iter().enumerate() {
                    let x = rect.left() + i as f32 * (tile_w + GAP);
                    tile(
                        ui,
                        t,
                        Rect::from_min_size(pos2(x, rect.top()), vec2(tile_w, h)),
                        m,
                    );
                }
            }
        },
        Some(&mut |ui: &mut Ui| source_line(ui, t, spec.source.as_deref(), spec.as_of.as_deref())),
    );
}

pub fn status(ui: &mut Ui, t: &ThemeTokens, spec: &StatusSpec, d: &Draw) {
    let copy = || status_markdown(spec);
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(
            spec.caption
                .clone()
                .unwrap_or_else(|| word!("chat", "rich_block_caption_status").into()),
        ),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let w = ui.available_width();
            for (i, item) in spec.items.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                if i > 0 {
                    ui.painter().hline(
                        rect.x_range(),
                        rect.top() + 0.5,
                        Stroke::new(1.0, t.c.border_subtle),
                    );
                }
                let canon = StatusCanon::of(&item.state);
                let glyph = canon.map_or(agent_status::AgentState::Idle, StatusCanon::glyph);
                let label = canon.map_or_else(|| item.state.clone(), |c| c.label().to_string());
                let side = GlyphSize::X1.side();
                let gr = Rect::from_min_size(
                    pos2(rect.left(), rect.center().y - side / 2.0),
                    vec2(side, side),
                );
                agent_status::paint(ui, gr, t, glyph, GlyphSize::X1, true);
                let mut meta_w = 0.0;
                if let Some(meta) = &item.meta {
                    let g = truncated(
                        ui,
                        meta,
                        mono(Type::Caption.size(), Weight::Regular),
                        t.c.text_muted,
                        w * 0.4,
                    );
                    meta_w = g.size().x + 10.0;
                    ui.painter().galley(
                        pos2(
                            rect.right() - g.size().x,
                            rect.center().y - g.size().y / 2.0,
                        ),
                        g,
                        t.c.text_muted,
                    );
                }
                let x = gr.right() + 10.0;
                let g = truncated(
                    ui,
                    &item.name,
                    mono(Type::Code.size(), Weight::Regular),
                    t.c.text_primary,
                    (rect.right() - meta_w - x).max(10.0),
                );
                ui.painter().galley(
                    pos2(x, rect.center().y - g.size().y / 2.0),
                    g,
                    t.c.text_primary,
                );
                if resp.hovered() {
                    resp.on_hover_text(label);
                }
            }
        },
        None,
    );
}
