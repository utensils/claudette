//! Row widgets for the List view: the status
//! colours and pill, the hairline icon button and the accent link.

use egui::{Color32, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::radius;

use super::model::TaskStatus;

const META: f32 = 11.0;

/// The left accent and pill colours per status: `(edge, fg, border, bg)`.
pub(super) fn status_colors(
    t: &ThemeTokens,
    st: TaskStatus,
) -> (Color32, Color32, Color32, Color32) {
    let c = &t.c;
    match st {
        TaskStatus::Running => (
            c.status_running,
            c.status_running,
            c.status_running,
            Color32::TRANSPARENT,
        ),
        TaskStatus::Active => (
            c.accent_success,
            c.accent_success,
            c.accent_success_border,
            c.accent_success_bg,
        ),
        TaskStatus::Failing | TaskStatus::Disabled => (
            c.accent_warning,
            c.accent_warning,
            c.accent_warning_border,
            c.accent_warning_bg,
        ),
        TaskStatus::Paused | TaskStatus::Done => {
            (c.divider, c.text_dim, c.divider, Color32::TRANSPARENT)
        }
    }
}

/// Dot (or the running glyph) and the status words.
pub(super) fn pill(ui: &mut Ui, t: &ThemeTokens, st: TaskStatus, words: &str, tip: Option<&str>) {
    let (_, fg, border, bg) = status_colors(t, st);
    let g = ui.painter().layout_no_wrap(
        words.to_string(),
        sans(Type::Micro.size(), Weight::Medium),
        fg,
    );
    let dot_w = if st == TaskStatus::Running { 11.0 } else { 6.0 };
    let size = vec2(8.0 + dot_w + 5.0 + g.size().x + 8.0, 18.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect(
        r,
        radius(999.0),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    if st == TaskStatus::Running {
        let gr = Rect::from_min_size(pos2(r.left() + 8.0, r.center().y - 5.5), vec2(11.0, 11.0));
        crate::ui::agent_status::paint(
            ui,
            gr,
            t,
            crate::ui::agent_status::AgentState::Running,
            crate::ui::agent_status::GlyphSize::X1,
            true,
        );
    } else {
        p.circle_filled(pos2(r.left() + 11.0, r.center().y), 3.0, fg);
    }
    p.galley(
        pos2(
            r.left() + 8.0 + dot_w + 5.0,
            r.center().y - g.size().y / 2.0,
        ),
        g,
        fg,
    );
    if let Some(tip) = tip {
        resp.on_hover_text(tip);
    }
}

/// A 14px glyph in a hairline 26×22 button.
pub(super) fn icon_btn(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tip: &str,
    danger: bool,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 22.0), sense);
    let hovered = enabled && resp.hovered();
    let p = ui.painter();
    let bg = match (hovered, danger) {
        (true, true) => t.c.accent_error_hover,
        (true, false) => t.c.hover_bg,
        _ => Color32::TRANSPARENT,
    };
    let alpha = if enabled { 1.0 } else { 0.5 };
    p.rect(
        r,
        radius(6.0),
        bg,
        Stroke::new(1.0, t.c.divider.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let fg = if danger {
        t.c.status_stopped
    } else {
        t.c.text_primary
    };
    icons::paint(
        p,
        Rect::from_center_size(r.center(), vec2(14.0, 14.0)),
        glyph,
        fg.gamma_multiply(alpha),
    );
    let resp = resp.on_hover_text(tip);
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Accent text that underlines on hover.
pub(super) fn link_btn(ui: &mut Ui, t: &ThemeTokens, s: &str, glyph: Option<&str>) -> Response {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(META, Weight::Regular),
        t.c.accent_primary,
    );
    let iw = if glyph.is_some() { 14.0 } else { 0.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(iw + g.size().x, g.size().y), Sense::click());
    let p = ui.painter();
    if let Some(gl) = glyph {
        icons::paint(
            p,
            Rect::from_min_size(pos2(r.left(), r.center().y - 6.0), vec2(12.0, 12.0)),
            gl,
            t.c.accent_primary,
        );
    }
    let text_x = r.left() + iw;
    if resp.hovered() {
        p.hline(
            text_x..=r.right(),
            r.bottom(),
            Stroke::new(1.0, t.c.accent_primary),
        );
    }
    p.galley(pos2(text_x, r.top()), g, t.c.accent_primary);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
