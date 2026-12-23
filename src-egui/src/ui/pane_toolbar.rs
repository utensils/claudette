//! The controls on the right of a file or diff pane's path row:
//! `shared/IconButton` and `shared/SegmentedControl`.
use super::icons;
use crate::theme::ThemeTokens;
use egui::{Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, vec2};

/// `.actions` gap.
pub const GAP: f32 = 8.0;
/// A 14pt icon in 8pt side insets and a 1pt border.
const BUTTON: Vec2 = vec2(32.0, 24.0);
/// Two of them in one border, with a rule between.
pub const PAIR: Vec2 = vec2(63.0, 24.0);
const ICON: Vec2 = vec2(14.0, 14.0);

pub struct Segment<'a> {
    pub glyph: &'a str,
    pub label: &'a str,
    pub tip: String,
}

impl<'a> Segment<'a> {
    pub fn new(glyph: &'a str, label: &'a str) -> Self {
        Self {
            glyph,
            label,
            tip: label.into(),
        }
    }
}

pub fn button(ui: &mut Ui, t: &ThemeTokens, glyph: &str, label: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(BUTTON, Sense::click());
    let hot = resp.hovered() || resp.has_focus();
    let p = ui.painter();
    if hot {
        p.rect_filled(r, 6.0, t.c.hover_bg_subtle);
    }
    p.rect_stroke(r, 6.0, Stroke::new(1.0, t.c.divider), StrokeKind::Inside);
    let fg = if hot {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    icons::paint(p, Rect::from_center_size(r.center(), ICON), glyph, fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Two choices in `rect` (`PAIR` big). Returns the one clicked.
pub fn pair(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    id: Id,
    active: usize,
    segments: [Segment<'_>; 2],
) -> Option<usize> {
    let mut clicked = None;
    let (left, right) = rect.shrink(1.0).split_left_right_at_fraction(0.5);
    for (i, (r, seg)) in [left, right].into_iter().zip(segments).enumerate() {
        let resp = ui.interact(r, id.with(i), Sense::click());
        let on = i == active;
        let p = ui.painter();
        let (w, e) = if i == 0 { (5, 0) } else { (0, 5) };
        let corners = egui::CornerRadius {
            nw: w,
            sw: w,
            ne: e,
            se: e,
        };
        let fg = if on {
            p.rect_filled(r, corners, t.c.accent_primary.gamma_multiply(0.15));
            t.c.accent_primary
        } else if resp.hovered() || resp.has_focus() {
            p.rect_filled(r, corners, t.c.hover_bg_subtle);
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        icons::paint(p, Rect::from_center_size(r.center(), ICON), seg.glyph, fg);
        if resp.clicked() {
            clicked = Some(i);
        }
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, seg.label));
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(seg.tip);
    }
    let line = Stroke::new(1.0, t.c.divider);
    let p = ui.painter();
    p.rect_stroke(rect, 6.0, line, StrokeKind::Inside);
    p.vline(rect.center().x, rect.y_range(), line);
    clicked
}
