//! A lightweight `egui::Painter` minimap (`editor_minimap_enabled`): each
//! line is a 2pt row of syntax-coloured bars (one bar per token run,
//! whitespace skipped), a translucent slider marks the viewport, and a
//! click or drag scrolls the editor there. Only rows that fit are painted.

use egui::{Rect, Sense, Ui, pos2};

use super::view::{line_spans, line_top, scroll_metrics};
use super::{Doc, Reveal};
use crate::theme::ThemeTokens;
use crate::ui::syntax::{Flavor, style};

/// Minimap column width (proportional, at 120 columns).
pub const WIDTH: f32 = 84.0;
const ROW_H: f32 = 2.0;
const CHAR_W: f32 = 0.7;

/// The first minimap row shown, so the slider stays in view on files
/// taller than the minimap (the minimap scrolls proportionally).
pub fn first_row(lines: usize, rows_fit: usize, scroll_frac: f32) -> usize {
    if lines <= rows_fit {
        0
    } else {
        ((lines - rows_fit) as f32 * scroll_frac.clamp(0.0, 1.0)).round() as usize
    }
}

pub fn show(ui: &mut Ui, t: &ThemeTokens, doc: &mut Doc, rect: Rect, _lh: f32) {
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, t.c.app_bg);
    let n = doc.buf.line_count();
    let (total, scroll_y, vp_h) = scroll_metrics(doc);
    let max_scroll = (total - vp_h).max(1.0);
    let frac = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let rows_fit = (rect.height() / ROW_H).floor() as usize;
    let first = first_row(n, rows_fit, frac);
    let lang = doc.lang;
    if let Some(h) = doc.hl.as_mut() {
        h.reach(doc.buf.lines(), first + rows_fit);
    }
    for (k, i) in (first..n.min(first + rows_fit)).enumerate() {
        let y = rect.top() + k as f32 * ROW_H;
        let line = doc.buf.line(i);
        let mut col = 0usize;
        for s in line_spans(doc, i).iter() {
            let seg = line.get(s.start..s.end).unwrap_or("");
            let mut run_start = None;
            for ch in seg.chars() {
                let w = if ch == '\t' { 4 } else { 1 };
                if ch.is_whitespace() {
                    if let Some(c0) = run_start.take() {
                        bar(
                            &p,
                            rect,
                            y,
                            c0,
                            col,
                            style(s.kind, lang, Flavor::Editor, t).color,
                        );
                    }
                } else if run_start.is_none() {
                    run_start = Some(col);
                }
                col += w;
            }
            if let Some(c0) = run_start {
                bar(
                    &p,
                    rect,
                    y,
                    c0,
                    col,
                    style(s.kind, lang, Flavor::Editor, t).color,
                );
            }
        }
    }
    // Viewport slider.
    let line_y = |l: usize| rect.top() + (l as f32 - first as f32) * ROW_H;
    // Map content y to a line index using line tops (wrap-aware).
    let top_idx = line_index_at(doc, scroll_y);
    let bot_idx = line_index_at(doc, scroll_y + vp_h).max(top_idx + 1);
    let slider = Rect::from_min_max(
        pos2(rect.left(), line_y(top_idx).max(rect.top())),
        pos2(rect.right(), line_y(bot_idx).min(rect.bottom())),
    );
    let resp = ui.interact(
        rect,
        ui.scope_id().with(("minimap", &doc.path)),
        Sense::click_and_drag(),
    );
    let hot = resp.hovered() || resp.dragged();
    p.rect_filled(
        slider,
        0.0,
        t.c.text_dim.gamma_multiply(if resp.dragged() {
            0.31
        } else if hot {
            0.25
        } else {
            0.19
        }),
    );
    if let Some(pp) = resp.interact_pointer_pos()
        && (resp.clicked() || resp.dragged() || resp.is_pointer_button_down_on())
    {
        let line = first + ((pp.y - rect.top()) / ROW_H).max(0.0) as usize;
        let line = line.min(n.saturating_sub(1));
        let y = line_top(doc, line) - vp_h / 2.0;
        doc.reveal = Some(Reveal::Offset(y.clamp(0.0, max_scroll)));
    }
}

fn line_index_at(doc: &Doc, y: f32) -> usize {
    let n = doc.buf.line_count();
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if line_top(doc, mid) <= y {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo.saturating_sub(1)
}

fn bar(p: &egui::Painter, rect: Rect, y: f32, c0: usize, c1: usize, color: egui::Color32) {
    let x0 = rect.left() + 4.0 + c0 as f32 * CHAR_W;
    if x0 >= rect.right() {
        return;
    }
    let x1 = (rect.left() + 4.0 + c1 as f32 * CHAR_W).min(rect.right() - 2.0);
    p.rect_filled(
        Rect::from_min_max(pos2(x0, y), pos2(x1.max(x0 + 0.5), y + ROW_H * 0.75)),
        0.0,
        color.gamma_multiply(0.75),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimap_scrolls_proportionally() {
        assert_eq!(first_row(100, 300, 0.5), 0);
        assert_eq!(first_row(1300, 300, 0.0), 0);
        assert_eq!(first_row(1300, 300, 1.0), 1000);
        assert_eq!(first_row(1300, 300, 0.5), 500);
    }
}
