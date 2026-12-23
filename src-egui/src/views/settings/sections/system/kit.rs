//! Small building blocks the System sections share, matched to the
//! icon buttons, MCP labels and badges, environment errors,
//! field groups, plugin badges and notices, and the tab buttons.
//! Generic row / select / switch controls come from `settings::widgets`.

use egui::{Color32, CursorIcon, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::radius;
use crate::views::settings::widgets::{self, galley, galley_wrapped};

/// Remove i18next `<tag>` / `</tag>` markup (`Trans` components).
pub fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        match after.find('>') {
            Some(end)
                if after[1..end]
                    .trim_start_matches('/')
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                    && end > 1 =>
            {
                rest = &after[end + 1..];
            }
            _ => {
                out.push('<');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Wrapped text block at `size` px (`line_h` px lines), full width.
pub fn text_block(ui: &mut Ui, s: &str, size: f32, weight: Weight, color: Color32, line_h: f32) {
    let w = ui.available_width();
    let g = galley_wrapped(ui, s, sans(size, weight), color, w, line_h);
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

/// Setting description (13px muted).
pub fn description(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    widgets::paragraph(ui, t, s, t.c.text_muted);
}

/// Environment error hint (11px dim).
pub fn hint(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    text_block(ui, s, 11.0, Weight::Regular, t.c.text_dim, 16.0);
}

/// The shared red error line.
pub fn error(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    widgets::error_line(ui, t, s);
}

/// [`icon_btn`] width for `label` (+ a 14px icon and 6px gap).
pub fn icon_btn_width(ui: &Ui, icon: Option<&str>, label: &str) -> f32 {
    let lw = if label.is_empty() {
        0.0
    } else {
        galley(ui, label, sans(13.0, Weight::Regular), Color32::WHITE)
            .size()
            .x
    };
    let iw = if icon.is_some() { 14.0 } else { 0.0 };
    let gap = if icon.is_some() && !label.is_empty() {
        6.0
    } else {
        0.0
    };
    (24.0 + iw + gap + lw + 2.0).ceil()
}

pub const ICON_BTN_H: f32 = 34.0;

/// Transparent, 1px `--border-subtle`, radius 6, 13px text,
/// 34px tall. Disabled draws at half opacity and only hovers (so a
/// tooltip can explain why).
pub fn icon_btn(
    ui: &mut Ui,
    t: &ThemeTokens,
    icon: Option<&str>,
    label: &str,
    enabled: bool,
) -> Response {
    let desired = icon_btn_width(ui, icon, label);
    let w = desired.min(ui.max_rect().width().max(0.));
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, ICON_BTN_H), sense);
    let alpha = if enabled { 1.0 } else { 0.5 };
    let hovered = enabled && resp.hovered();
    let p = ui.painter();
    p.rect(
        rect,
        radius(6.0),
        if hovered {
            t.c.hover_bg
        } else {
            Color32::TRANSPARENT
        },
        Stroke::new(1.0, t.c.border_subtle.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let fg = t.c.text_primary.gamma_multiply(alpha);
    let mut x = rect.left() + 12.0;
    if let Some(glyph) = icon {
        icons::paint(
            p,
            Rect::from_min_size(pos2(x, rect.center().y - 7.0), vec2(14.0, 14.0)),
            glyph,
            fg,
        );
        x += 14.0 + if label.is_empty() { 0.0 } else { 6.0 };
    }
    if !label.is_empty() {
        let font = sans(13.0, Weight::Regular);
        let g = if w < desired {
            crate::ui::primitives::truncated(ui, label, font, fg, rect.right() - x - 12.)
        } else {
            galley(ui, label, font, fg)
        };
        let y = rect.center().y - g.size().y / 2.0;
        ui.painter().galley(pos2(x, y), g, fg);
    }
    let resp = if w < desired {
        resp.on_hover_text(label)
    } else {
        resp
    };
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Width of a row of [`icon_btn`]s with 8px gaps.
pub fn buttons_width(ui: &Ui, buttons: &[(Option<&str>, &str)]) -> f32 {
    let sum: f32 = buttons.iter().map(|(i, l)| icon_btn_width(ui, *i, l)).sum();
    sum + 8.0 * buttons.len().saturating_sub(1) as f32
}

/// 20px vertical padding and a bottom divider.
pub fn field_group(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui)) {
    ui.add_space(20.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        add(ui)
    });
    ui.add_space(20.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1.0, t.c.divider));
}

/// Field label (14px / 500, 8px under).
pub fn field_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    text_block(ui, s, 14.0, Weight::Medium, t.c.text_primary, 20.0);
    ui.add_space(8.0);
}

/// 11px / 600 dim, `padding: 8px 8px 4px`.
pub fn group_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), 8.0 + 16.0 + 4.0), Sense::hover());
    let g = galley(ui, s, sans(11.0, Weight::SemiBold), t.c.text_dim);
    ui.painter().galley(
        pos2(
            rect.left() + 8.0,
            rect.top() + 8.0 + (16.0 - g.size().y) / 2.0,
        ),
        g,
        t.c.text_dim,
    );
}

/// MCP status dot (8px).
pub fn status_dot(ui: &Ui, center: egui::Pos2, color: Color32) {
    ui.painter().circle_filled(center, 4.0, color);
}

/// MCP badge at `left`, vertically centred on `cy`; returns its width.
pub fn mcp_badge(
    ui: &Ui,
    t: &ThemeTokens,
    left: f32,
    cy: f32,
    g: std::sync::Arc<egui::Galley>,
) -> f32 {
    let w = g.size().x + 10.;
    let r = Rect::from_min_size(pos2(left, cy - 8.0), vec2(w, 16.0));
    ui.painter().rect_filled(r, radius(3.0), t.c.selected_bg);
    ui.painter()
        .galley(pos2(left + 5.0, cy - g.size().y / 2.0), g, t.c.text_dim);
    w
}

/// 11px, `padding: 2px 8px`, 1px `--sidebar-border`.
pub fn details_btn(ui: &mut Ui, t: &ThemeTokens, s: &str) -> Response {
    let g = galley(ui, s, sans(11.0, Weight::Regular), t.c.text_primary);
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 18.0, 21.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    ui.painter().rect(
        rect,
        radius(3.0),
        if resp.hovered() {
            t.c.hover_bg
        } else {
            Color32::TRANSPARENT
        },
        Stroke::new(1.0, t.c.sidebar_border),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(rect.left() + 9.0, rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_primary,
    );
    resp
}

/// `margin: 4px 8px 8px 22px`, `padding: 10px 12px`,
/// 2px `--accent-error` left rule on `--accent-error-hover`, 8px gaps.
pub fn detail_card(ui: &mut Ui, t: &ThemeTokens, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    let full = ui.available_width();
    let width = (full - 22.0 - 8.0).max(40.0);
    let start = ui.cursor().min;
    let bg = ui.painter().add(egui::Shape::Noop);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                pos2(start.x + 22.0 + 12.0, start.y + 10.0),
                vec2(width - 24.0, f32::INFINITY),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing = vec2(8.0, 8.0);
    add(&mut child);
    let h = child.min_rect().height() + 20.0;
    let card = Rect::from_min_size(pos2(start.x + 22.0, start.y), vec2(width, h));
    ui.painter().set(
        bg,
        egui::epaint::RectShape::filled(
            card,
            egui::CornerRadius {
                nw: 0,
                sw: 0,
                ne: 4,
                se: 4,
            },
            t.c.accent_error_hover,
        ),
    );
    ui.painter().vline(
        card.left() + 1.0,
        card.y_range(),
        Stroke::new(2.0, t.c.accent_error),
    );
    ui.allocate_exact_size(vec2(full, h), Sense::hover());
    ui.add_space(8.0);
}

/// 11px uppercase pill on `--selected-bg`; returns width.
pub fn pill_badge(ui: &Ui, t: &ThemeTokens, left: f32, cy: f32, s: &str) -> f32 {
    let g = galley(
        ui,
        &s.to_uppercase(),
        sans(11.0, Weight::Regular),
        t.c.text_dim,
    );
    let w = g.size().x + 16.0 + 0.4 * s.chars().count() as f32;
    let r = Rect::from_min_size(pos2(left, cy - 9.0), vec2(w, 18.0));
    ui.painter().rect_filled(r, radius(999.0), t.c.selected_bg);
    ui.painter()
        .galley(pos2(left + 8.0, cy - g.size().y / 2.0), g, t.c.text_dim);
    w
}

/// Notice tone for [`notice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Accent-tinted info box.
    Note,
    /// A red error box.
    Error,
}

/// A 10px-radius notice box, 12×14 padding.
pub fn notice(ui: &mut Ui, t: &ThemeTokens, tone: Tone, s: &str) {
    let w = ui.available_width();
    let (fill, border, fg) = match tone {
        Tone::Note => (
            t.c.accent_bg.gamma_multiply(0.44),
            crate::ui::primitives::lerp_color(t.c.divider, t.c.accent_primary, 0.22),
            t.c.text_dim,
        ),
        Tone::Error => (
            t.c.status_stopped.gamma_multiply(0.14),
            t.c.divider,
            t.c.text_primary,
        ),
    };
    let g = galley_wrapped(ui, s, sans(13.0, Weight::Regular), fg, w - 28.0, 19.5);
    let (rect, _) = ui.allocate_exact_size(vec2(w, g.size().y + 24.0), Sense::hover());
    ui.painter().rect(
        rect,
        radius(10.0),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(pos2(rect.left() + 14.0, rect.top() + 12.0), g, fg);
}

/// A plugin or Community tab button;
/// active ones sit on `--accent-bg` in `--accent-primary`.
pub fn tab(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    active: bool,
    enabled: bool,
    compact: bool,
) -> Response {
    let (font, pad_x, h) = if compact {
        (sans(12.0, Weight::Regular), 10.0, 28.0)
    } else {
        (sans(13.0, Weight::Regular), 12.0, ICON_BTN_H)
    };
    let g = galley(ui, label, font.clone(), Color32::WHITE);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(g.size().x + 2.0 * pad_x + 2.0, h), sense);
    let hovered = enabled && resp.hovered();
    let alpha = if enabled { 1.0 } else { 0.5 };
    let (bg, fg) = if active {
        (t.c.accent_bg, t.c.accent_primary)
    } else if hovered {
        (t.c.hover_bg, t.c.text_primary)
    } else if compact {
        (Color32::TRANSPARENT, t.c.text_muted)
    } else {
        (Color32::TRANSPARENT, t.c.text_primary)
    };
    let stroke = if compact {
        Stroke::NONE
    } else {
        Stroke::new(1.0, t.c.border_subtle.gamma_multiply(alpha))
    };
    ui.painter()
        .rect(rect, radius(6.0), bg, stroke, StrokeKind::Inside);
    let g = galley(ui, label, font, fg.gamma_multiply(alpha));
    ui.painter().galley(
        pos2(
            rect.left() + pad_x + 1.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        fg.gamma_multiply(alpha),
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A select that can be disabled (the shared one always interacts).
pub fn select_enabled<'v>(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: egui::Id,
    current: &str,
    options: &[(&'v str, &str)],
    width: f32,
    enabled: bool,
) -> Option<&'v str> {
    ui.add_enabled_ui(enabled, |ui| {
        widgets::select(ui, t, id, current, options, width)
    })
    .inner
    .filter(|_| enabled)
}

#[cfg(test)]
mod tests {
    use super::strip_tags;

    #[test]
    fn strips_trans_markup_only() {
        assert_eq!(
            strip_tags("from <repo>utensils/x</repo>. a < b"),
            "from utensils/x. a < b"
        );
        assert_eq!(strip_tags("<strong>main</strong> branch"), "main branch");
        assert_eq!(strip_tags("x <code>{{hash}}…</code>"), "x {{hash}}…");
        assert_eq!(strip_tags("1 <2"), "1 <2");
    }
}
