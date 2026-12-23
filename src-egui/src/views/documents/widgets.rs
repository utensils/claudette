//! Small documents widgets: the 4-step `StatusChip`,
//! filter chips with mono counts, and the version badge.

use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use claudette::model::DocumentStatus;

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::radius;

use super::model::status_label;

/// The status dot: Draft a hollow ring, In review a half-filled ring,
/// Accepted a solid dot, Superseded a small solid dot (`--doc-status-*`).
pub fn paint_status_dot(
    p: &egui::Painter,
    center: egui::Pos2,
    status: DocumentStatus,
    t: &ThemeTokens,
) {
    match status {
        DocumentStatus::Draft => {
            p.circle_stroke(center, 3.25, Stroke::new(1.5, t.c.doc_status_draft));
        }
        DocumentStatus::InReview => {
            let c = t.c.doc_status_in_review;
            // Left half filled (linear-gradient 90deg, 50%).
            let pts: Vec<egui::Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / 16.0;
                    pos2(center.x + 4.0 * a.cos(), center.y - 4.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::convex_polygon(pts, c, Stroke::NONE));
            p.circle_stroke(center, 3.25, Stroke::new(1.5, c));
        }
        DocumentStatus::Accepted => {
            p.circle_filled(center, 4.0, t.c.doc_status_accepted);
        }
        DocumentStatus::Superseded => {
            p.circle_filled(center, 3.0, t.c.doc_status_superseded);
        }
    }
}

/// Width of a chip for `status` (8px pad, 8px dot, 6px gap).
pub(super) fn chip_size(
    ui: &Ui,
    status: DocumentStatus,
    caret: bool,
) -> (std::sync::Arc<egui::Galley>, egui::Vec2) {
    let g = ui.painter().layout_no_wrap(
        status_label(status).to_string(),
        sans(Type::Caption.size(), Weight::Regular),
        Color32::PLACEHOLDER,
    );
    let w = 8.0 + 8.0 + 6.0 + g.size().x + 8.0 + if caret { 14.0 } else { 0.0 };
    (g, vec2(w.round(), 20.0))
}

fn paint_chip(
    ui: &Ui,
    rect: Rect,
    galley: std::sync::Arc<egui::Galley>,
    status: DocumentStatus,
    hovered: bool,
    caret: bool,
    t: &ThemeTokens,
) {
    let p = ui.painter();
    if hovered {
        p.rect_filled(rect, radius(999.0), t.c.hover_bg);
    }
    p.rect_stroke(
        rect,
        radius(999.0),
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    paint_status_dot(p, pos2(rect.left() + 12.0, rect.center().y), status, t);
    let color = if status == DocumentStatus::Superseded {
        t.c.text_dim
    } else {
        t.c.text_muted
    };
    p.galley(
        pos2(rect.left() + 22.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    if caret {
        crate::ui::icons::paint(
            p,
            Rect::from_center_size(pos2(rect.right() - 11.0, rect.center().y), vec2(10.0, 10.0)),
            "chevron-down",
            t.c.text_dim,
        );
    }
}

/// A read-only status chip: dot and word (colour is never the only signal).
pub fn status_chip(ui: &mut Ui, t: &ThemeTokens, status: DocumentStatus) -> Response {
    let (g, size) = chip_size(ui, status, false);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_chip(ui, rect, g, status, false, false, t);
    }
    resp
}

/// A status chip that opens a menu (the pane's status switcher).
pub fn status_chip_button(ui: &mut Ui, t: &ThemeTokens, status: DocumentStatus) -> Response {
    let (g, size) = chip_size(ui, status, true);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        paint_chip(ui, rect, g, status, resp.hovered(), true, t);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A filter chip: label and mono count; the selected
/// one is a raised neutral surface, never coral.
/// An accessible name for a control that shows only its value.
pub(super) fn name(resp: &egui::Response, label: &str) {
    resp.ctx
        .accesskit_node_builder(resp.id, |node| node.set_label(label));
}

pub fn filter_chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    count: Option<u64>,
    status: Option<DocumentStatus>,
    selected: bool,
) -> Response {
    let font = sans(Type::Caption.size(), Weight::Medium);
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), font, Color32::PLACEHOLDER);
    let cg = count.map(|n| {
        ui.painter().layout_no_wrap(
            n.to_string(),
            mono(Type::Meta.size(), Weight::Regular),
            Color32::PLACEHOLDER,
        )
    });
    let dot = if status.is_some() { 14.0 } else { 0.0 };
    let w = 9.0 + dot + g.size().x + cg.as_ref().map_or(0.0, |c| c.size().x + 6.0) + 9.0;
    // Centred in a row taller than the chip.
    let row = ui.spacing().interact_size.y.max(24.0);
    let (slot, resp) = ui.allocate_exact_size(vec2(w, row), Sense::click());
    let rect = egui::Rect::from_center_size(slot.center(), vec2(w, 24.0));
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let (bg, fg) = if selected {
            (t.c.surface_raised, t.c.text_primary)
        } else if resp.hovered() {
            (t.c.hover_bg, t.c.text_primary)
        } else {
            (Color32::TRANSPARENT, t.c.text_muted)
        };
        p.rect_filled(rect, radius(999.0), bg);
        p.rect_stroke(
            rect,
            radius(999.0),
            Stroke::new(
                1.0,
                if selected {
                    t.c.border_subtle
                } else {
                    t.c.divider
                },
            ),
            StrokeKind::Inside,
        );
        if selected {
            crate::ui::primitives::paint_edge_highlight(p, rect, 13.0, t.c.edge_highlight);
        }
        let mut x = rect.left() + 10.0;
        if let Some(s) = status {
            paint_status_dot(p, pos2(x + 4.0, rect.center().y), s, t);
            x += dot;
        }
        p.galley(pos2(x, rect.center().y - g.size().y / 2.0), g.clone(), fg);
        x += g.size().x + 6.0;
        if let Some(c) = cg {
            p.galley(pos2(x, rect.center().y - c.size().y / 2.0), c, t.c.text_dim);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// `v3`: mono, faint, in a hairline pill.
pub(super) fn version_label(ui: &Ui, n: u32) -> std::sync::Arc<egui::Galley> {
    ui.painter().layout_no_wrap(
        format!("v{n}"),
        mono(Type::Meta.size(), Weight::Medium),
        Color32::PLACEHOLDER,
    )
}

pub fn version_badge(ui: &mut Ui, t: &ThemeTokens, n: u32) -> Response {
    let g = version_label(ui, n);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 10.0, 18.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_stroke(
            rect,
            radius(t.radii.sm),
            Stroke::new(1.0, t.c.border_subtle),
            StrokeKind::Inside,
        );
        p.galley(
            pos2(rect.left() + 5.0, rect.center().y - g.size().y / 2.0),
            g,
            t.c.text_dim,
        );
    }
    resp
}
