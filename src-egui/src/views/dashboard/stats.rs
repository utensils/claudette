//! The stats strip: six tiles in an auto-fit grid (at least 170px, gap 16;
//! two columns at or below an 800px-wide window). Each tile is a button that
//! opens its metric's detail modal.

use egui::{Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::format::{format_churn, format_cost, format_count};
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{paint_edge_highlight, radius, truncated};
use crate::views::metrics_modal::MetricKind;

use super::range_label;

const GAP: f32 = 16.0;
const PAD: f32 = 16.0;

enum Chart {
    None,
    /// Success ratio bar, 0..=1.
    Ratio(f32),
    Spark(Vec<f64>),
}

struct Tile {
    kind: MetricKind,
    caption: String,
    metric: String,
    metric_color: Color32,
    chart: Chart,
    context: Option<(String, Color32, FontId)>,
}

/// Columns for the grid: `repeat(auto-fit, minmax(170px, 1fr))`, or two
/// columns on a small window when both minimum tile widths still fit.
pub fn columns(content_w: f32, window_w: f32, tiles: usize) -> usize {
    if window_w <= 800.0 && content_w >= 2. * 170. + GAP {
        return 2.min(tiles.max(1));
    }
    (((content_w + GAP) / (170.0 + GAP)).floor() as usize).clamp(1, tiles.max(1))
}

/// Strip order.
const KINDS: [MetricKind; 6] = [
    MetricKind::Sessions,
    MetricKind::Success,
    MetricKind::Commits,
    MetricKind::Churn,
    MetricKind::Cost,
    MetricKind::Tokens,
];

fn tiles(s: &AppState, t: &ThemeTokens) -> Vec<Tile> {
    let period = range_label(s.metrics_range);
    let captions = [
        "tile_sessions",
        "tile_success",
        "tile_commits",
        "tile_churn",
        "tile_cost",
        "tile_tokens",
    ]
    .map(|key| tf("dashboard", key, &[("range", &period)]));
    let ctx_font = sans(Type::Caption.size(), Weight::Regular);
    let muted = |s: String| {
        Some((
            s,
            t.c.text_muted,
            sans(Type::Caption.size(), Weight::Regular),
        ))
    };
    let m = match (&s.metrics, s.metrics_pending) {
        (Some(m), false) => m,
        // Until the picked range answers, never show the previous range's
        // numbers under the new caption.
        _ => {
            return captions
                .into_iter()
                .zip(KINDS)
                .map(|(caption, kind)| Tile {
                    kind,
                    caption,
                    metric: "—".into(),
                    metric_color: t.c.text_dim,
                    chart: Chart::None,
                    context: None,
                })
                .collect();
        }
    };
    let success = (m.success_rate_30d.clamp(0.0, 1.0) * 100.0).round();
    let input = m.total_input_tokens_30d as f64;
    let output = m.total_output_tokens_30d as f64;
    let mut tokens_ctx = tf(
        "dashboard",
        "tile_tokens_context",
        &[
            ("input", &format_count(input)),
            ("output", &format_count(output)),
        ],
    );
    if input + output > 0.0 {
        let percent = (m.cache_hit_rate_30d * 100.0).round() as i64;
        tokens_ctx.push_str(&tf(
            "dashboard",
            "tile_tokens_cached",
            &[("percent", &percent)],
        ));
    }
    let churn = tf(
        "dashboard",
        "tile_churn_context",
        &[("deletions", &format_churn(m.deletions_7d as f64, false))],
    );
    let deletions_ctx = if m.deletions_7d > 0 {
        (
            churn,
            t.c.diff_removed_text,
            mono(Type::Caption.size(), Weight::Regular),
        )
    } else {
        (churn, t.c.text_muted, ctx_font)
    };
    let [c0, c1, c2, c3, c4, c5] = captions;
    vec![
        Tile {
            kind: MetricKind::Sessions,
            caption: c0,
            metric: format_count(m.sessions_today as f64),
            metric_color: t.c.text_primary,
            chart: Chart::None,
            context: muted(tf(
                "dashboard",
                "tile_sessions_context",
                &[("count", &m.active_sessions)],
            )),
        },
        Tile {
            kind: MetricKind::Success,
            caption: c1,
            metric: format!("{success}%"),
            metric_color: t.c.text_primary,
            chart: Chart::Ratio(success / 100.0),
            context: muted(tr("dashboard", "tile_success_context").into()),
        },
        Tile {
            kind: MetricKind::Commits,
            caption: c2,
            metric: format_count(m.commits_today as f64),
            metric_color: t.c.text_primary,
            chart: Chart::Spark(m.commits_daily_14d.iter().map(|v| *v as f64).collect()),
            context: muted(tf(
                "dashboard",
                "tile_commits_context",
                &[("count", &m.commits_daily_14d.last().copied().unwrap_or(0))],
            )),
        },
        Tile {
            kind: MetricKind::Churn,
            caption: c3,
            metric: format_churn(m.additions_7d as f64, true),
            metric_color: if m.additions_7d > 0 {
                t.c.diff_added_text
            } else {
                t.c.text_primary
            },
            chart: Chart::None,
            context: Some(deletions_ctx),
        },
        Tile {
            kind: MetricKind::Cost,
            caption: c4,
            metric: format_cost(m.cost_30d_usd),
            metric_color: t.c.text_primary,
            chart: Chart::Spark(m.cost_daily_30d.clone()),
            context: muted(tf(
                "dashboard",
                "tile_cost_context",
                &[(
                    "today",
                    &format_cost(m.cost_daily_30d.last().copied().unwrap_or(0.0)),
                )],
            )),
        },
        Tile {
            kind: MetricKind::Tokens,
            caption: c5,
            metric: format_count(input + output),
            metric_color: t.c.text_primary,
            chart: Chart::Spark(m.tokens_daily_30d.iter().map(|v| *v as f64).collect()),
            context: muted(tokens_ctx),
        },
    ]
}

fn context_galley(
    ui: &Ui,
    ctx: &(String, Color32, FontId),
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    // The context line wraps instead of truncating.
    let mut job = egui::text::LayoutJob::single_section(
        ctx.0.clone(),
        egui::TextFormat {
            font_id: ctx.2.clone(),
            color: ctx.1,
            line_height: Some(16.0),
            ..Default::default()
        },
    );
    job.wrap.max_width = width.max(1.0);
    job.wrap.break_anywhere = false;
    ui.fonts_mut(|f| f.layout_job(job))
}

fn chart_height(c: &Chart) -> f32 {
    match c {
        Chart::None => 0.0,
        // Ratio track: 6px with a 9px margin above and below.
        Chart::Ratio(_) => 24.0,
        Chart::Spark(v) if v.is_empty() => 16.0,
        Chart::Spark(_) => 24.0,
    }
}

/// Paint the strip; returns the tile clicked this frame.
pub fn show(ui: &mut Ui, s: &AppState, t: &ThemeTokens) -> Option<MetricKind> {
    // The modal layer still blocks the dashboard on the first pass
    // after dismissal. egui would discard a focus request on that pass.
    let key = egui::Id::unique("return-to-tile");
    if let Some(kind) = ui.data(|d| d.get_temp::<Option<MetricKind>>(key)).flatten() {
        if ui.memory(|mem| mem.allows_interaction(ui.layer_id())) {
            let id = ui.scope_id().with(("stat-tile", kind.as_str()));
            ui.memory_mut(|mem| mem.request_focus(id));
            ui.data_mut(|d| d.remove::<Option<MetricKind>>(key));
        } else if s.metric_modal.is_none() {
            ui.ctx().request_repaint();
        }
    }
    let mut clicked = None;
    let tiles = tiles(s, t);
    let w = ui.available_width();
    let window_w = ui.ctx().content_rect().width();
    let cols = columns(w, window_w, tiles.len());
    let tile_w = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
    let inner_w = tile_w - 2.0 * (PAD + 1.0);
    for (ri, row) in tiles.chunks(cols).enumerate() {
        if ri > 0 {
            ui.add_space(GAP);
        }
        let galleys: Vec<_> = row
            .iter()
            .map(|tile| {
                tile.context
                    .as_ref()
                    .map(|c| context_galley(ui, c, inner_w))
            })
            .collect();
        // Grid rows stretch: every tile in a row takes the tallest height.
        let row_h = row
            .iter()
            .zip(&galleys)
            .map(|(tile, g)| {
                let mut h = 16.0 + 8.0 + 32.0;
                if !matches!(tile.chart, Chart::None) {
                    h += 8.0 + chart_height(&tile.chart);
                }
                if let Some(g) = g {
                    h += 8.0 + g.size().y.max(16.0);
                }
                h + 2.0 * (PAD + 1.0)
            })
            .fold(0.0, f32::max);
        let (row_rect, _) = ui.allocate_exact_size(vec2(w, row_h), Sense::hover());
        for (i, (tile, g)) in row.iter().zip(galleys).enumerate() {
            let rect = Rect::from_min_size(
                pos2(row_rect.left() + i as f32 * (tile_w + GAP), row_rect.top()),
                vec2(tile_w, row_h),
            );
            if paint_tile(ui, t, rect, tile, g) {
                clicked = Some(tile.kind);
            }
        }
    }
    clicked
}

pub fn focus_on_return(ctx: &egui::Context, kind: MetricKind) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("return-to-tile"), Some(kind)));
    ctx.request_repaint();
}

/// The tile's text, then what its painted chart shows.
fn tile_name(tile: &Tile) -> String {
    let mut parts = vec![format!("{}: {}", tile.caption, tile.metric)];
    match &tile.chart {
        Chart::None => {}
        Chart::Ratio(f) => {
            let label = format!("{}%", (f * 100.0).round());
            parts.push(tf("common", "metrics_ring_aria", &[("label", &label)]));
        }
        Chart::Spark(values) if values.is_empty() => {
            parts.push(tr("common", "metrics_no_data").into());
        }
        Chart::Spark(_) => {
            let key = match tile.kind {
                MetricKind::Commits => "metrics_commits_per_day",
                MetricKind::Cost => "metrics_daily_cost",
                MetricKind::Tokens => "metrics_daily_tokens",
                _ => "metrics_sparkline_aria",
            };
            parts.push(tr("common", key).into());
        }
    }
    if let Some((context, ..)) = &tile.context {
        parts.push(context.clone());
    }
    parts.join(", ")
}

fn paint_tile(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    tile: &Tile,
    context: Option<std::sync::Arc<egui::Galley>>,
) -> bool {
    let id = ui.scope_id().with(("stat-tile", tile.kind.as_str()));
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tile_name(tile)));
    let hovered = resp.hovered();
    let p = ui.painter().clone();
    let r = t.radii.lg;
    p.rect(
        rect,
        radius(r),
        t.c.surface_raised,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    if hovered {
        p.rect_filled(rect.shrink(1.0), radius(r - 1.0), t.c.hover_bg);
    }
    paint_edge_highlight(&p, rect, r, t.c.edge_highlight);
    let inner = rect.shrink(PAD + 1.0);
    // Caption row: caption truncates before the 14px open arrow.
    let arrow = Rect::from_min_size(
        pos2(inner.right() - 14.0, inner.top() + 1.0),
        Vec2::splat(14.0),
    );
    icons::paint(
        &p,
        arrow,
        "arrow-up-right",
        if hovered {
            t.c.text_primary
        } else {
            t.c.text_faint
        },
    );
    let cap = truncated(
        ui,
        &tile.caption,
        Type::Caption.font(),
        t.c.text_muted,
        inner.width() - 14.0 - 8.0,
    );
    p.galley(
        pos2(inner.left(), inner.top() + (16.0 - cap.size().y) / 2.0),
        cap,
        t.c.text_muted,
    );
    let mut y = inner.top() + 16.0 + 8.0;
    let metric = truncated(
        ui,
        &tile.metric,
        Type::Metric.font(),
        tile.metric_color,
        inner.width(),
    );
    p.galley(
        pos2(inner.left(), y + (32.0 - metric.size().y) / 2.0),
        metric,
        tile.metric_color,
    );
    y += 32.0;
    match &tile.chart {
        Chart::None => {}
        Chart::Ratio(f) => {
            y += 8.0;
            let track = Rect::from_min_size(pos2(inner.left(), y + 9.0), vec2(inner.width(), 6.0));
            p.rect_filled(track, radius(3.0), t.c.data_track);
            if *f > 0.0 {
                let fill =
                    Rect::from_min_size(track.min, vec2(track.width() * f.clamp(0.0, 1.0), 6.0));
                p.rect_filled(fill, radius(3.0), t.c.data_base);
            }
            y += 24.0;
        }
        Chart::Spark(values) => {
            y += 8.0;
            if values.is_empty() {
                let g = p.layout_no_wrap(
                    tr("common", "metrics_no_data").into(),
                    Type::Caption.font(),
                    t.c.text_muted,
                );
                p.galley(pos2(inner.left(), y), g, t.c.text_muted);
                y += 16.0;
            } else {
                paint_sparkline(
                    &p,
                    t,
                    Rect::from_min_size(pos2(inner.left(), y), vec2(64.0, 24.0)),
                    values,
                );
                y += 24.0;
            }
        }
    }
    if let Some(g) = context {
        y += 8.0;
        let color = tile.context.as_ref().map(|c| c.1).unwrap_or(t.c.text_muted);
        p.galley(pos2(inner.left(), y), g, color);
    }
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(&p, rect, r, t);
    }
    resp.clicked()
}

/// Sparkline points in a `w × h` box with 2px padding.
pub fn sparkline_points(values: &[f64], w: f32, h: f32) -> Vec<(f32, f32)> {
    let max = values.iter().copied().fold(1.0_f64, f64::max) as f32;
    let pad = 2.0;
    let step = if values.len() > 1 {
        (w - pad * 2.0) / (values.len() - 1) as f32
    } else {
        0.0
    };
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            (
                pad + i as f32 * step,
                h - pad - (*v as f32 / max) * (h - pad * 2.0),
            )
        })
        .collect()
}

/// A `--data-base` line with the latest point as the one
/// `--data-highlight` mark (r 2.5).
fn paint_sparkline(p: &egui::Painter, t: &ThemeTokens, rect: Rect, values: &[f64]) {
    let pts: Vec<egui::Pos2> = sparkline_points(values, rect.width(), rect.height())
        .into_iter()
        .map(|(x, y)| rect.min + vec2(x, y))
        .collect();
    if pts.len() > 1 {
        p.add(egui::Shape::line(
            pts.clone(),
            Stroke::new(1.5, t.c.data_base),
        ));
    }
    if let Some(last) = pts.last() {
        p.circle_filled(*last, 2.5, t.c.data_highlight);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_like_auto_fit() {
        // 1200pt window at 15/13 zoom: 1040px wide, 716px of content.
        assert_eq!(columns(716.0, 1040.0, 6), 3);
        assert_eq!(columns(1200.0, 1500.0, 6), 6);
        assert_eq!(columns(2000.0, 2300.0, 6), 6);
        assert_eq!(columns(300.0, 1000.0, 6), 1);
        assert_eq!(columns(700.0, 800.0, 6), 2);
        assert_eq!(columns(260., 468., 6), 1);
        assert_eq!(columns(356., 624., 6), 2);
    }

    #[test]
    fn sparkline_scales_to_box() {
        let pts = sparkline_points(&[0.0, 2.0, 4.0], 64.0, 24.0);
        assert_eq!(pts[0], (2.0, 22.0));
        assert_eq!(pts[1], (32.0, 12.0));
        assert_eq!(pts[2], (62.0, 2.0));
        // All-zero series sit on the baseline (max floors at 1).
        assert_eq!(sparkline_points(&[0.0], 64.0, 24.0), vec![(2.0, 22.0)]);
    }
}
