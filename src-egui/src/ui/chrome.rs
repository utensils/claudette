//! Chrome buttons shared by the sidebars and headers.

use egui::{Color32, Rect, Response, Sense, Ui, Vec2};

use crate::theme::ThemeTokens;
use crate::ui::icons;
use crate::ui::primitives::{name_control, radius};

/// `color-mix(in srgb, var(--text-primary) N%, transparent)`.
pub fn text_wash(t: &ThemeTokens, pct: f32) -> Color32 {
    let c = t.c.text_primary;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (255.0 * pct).round() as u8)
}

/// egui keeps an already visible tooltip alive while the pointer remains
/// in its rectangle, even after a keyboard shortcut opens a modal above it.
pub(crate) trait ControlHint {
    fn control_hint(self, text: impl Into<egui::WidgetText>) -> Self;
}

impl ControlHint for Response {
    fn control_hint(self, text: impl Into<egui::WidgetText>) -> Self {
        if self.ctx.memory(|m| m.is_above_modal_layer(self.layer_id)) {
            self.on_hover_text(text)
        } else {
            self
        }
    }
}

fn finish(resp: Response, tooltip: &str) -> Response {
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if tooltip.is_empty() {
        resp
    } else {
        resp.control_hint(tooltip)
    }
}

/// Panel toggle: 16px glyph, 4px padding + 1px
/// transparent border (26×26), radius 6. Pressed = `--text-primary` on a
/// 10% text wash with the glyph's panel rect filled at 20%.
pub fn paint_panel_toggle(
    ui: &Ui,
    t: &ThemeTokens,
    rect: Rect,
    glyph: &str,
    pressed: bool,
    hovered: bool,
) {
    let p = ui.painter();
    let (bg, fg) = match (pressed, hovered) {
        (true, false) => (text_wash(t, 0.10), t.c.text_primary),
        (true, true) => (text_wash(t, 0.14), t.c.text_primary),
        (false, true) => (t.c.hover_bg, t.c.text_primary),
        (false, false) => (Color32::TRANSPARENT, t.c.text_muted),
    };
    p.rect_filled(rect, radius(6.0), bg);
    let ir = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    if pressed {
        let f = Color32::from_rgba_unmultiplied(fg.r(), fg.g(), fg.b(), 51);
        icons::paint_rect_fill(p, ir, glyph, fg, f);
    } else {
        icons::paint(p, ir, glyph, fg);
    }
}

pub fn panel_toggle(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tooltip: &str,
    pressed: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        paint_panel_toggle(ui, t, rect, glyph, pressed, resp.hovered());
    }
    name_control(&resp, tooltip, pressed);
    finish(resp, tooltip)
}

/// Dashboard button / filter toggle: 14px glyph,
/// 4px padding (22×22), radius 4, `--text-dim`; hover `--hover-bg` +
/// `--text-muted`; active `--selected-bg` +
/// `--text-primary`.
pub fn header_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tooltip: &str,
    active: bool,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    name_control(&resp, tooltip, active);
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if active {
            (t.c.selected_bg, t.c.text_primary)
        } else if resp.hovered() {
            (t.c.hover_bg, t.c.text_muted)
        } else {
            (Color32::TRANSPARENT, t.c.text_dim)
        };
        ui.painter().rect_filled(rect, radius(4.0), bg);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
            glyph,
            fg,
        );
    }
    finish(resp, tooltip)
}

/// Sidebar footer button: 16px glyph, 6px × 8px padding
/// (32×28), radius 4, `--text-dim`; hover `--hover-bg` + `--text-primary`.
/// `extra_w` widens it for trailing content (the usage bars).
pub fn footer_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    glyph: &str,
    tooltip: &str,
    extra_w: f32,
) -> (Response, Rect) {
    // The row's `button_padding` narrows the buttons where space is short.
    let pad = ui.spacing().button_padding.x.min(8.);
    let size = egui::vec2(16. + 2. * pad + extra_w, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    name_control(&resp, tooltip, false);
    if ui.is_rect_visible(rect) {
        let fg = if resp.hovered() {
            ui.painter().rect_filled(rect, radius(4.0), t.c.hover_bg);
            t.c.text_primary
        } else {
            t.c.text_dim
        };
        let ir = Rect::from_min_size(
            egui::pos2(rect.left() + pad, rect.center().y - 8.0),
            Vec2::splat(16.0),
        );
        icons::paint(ui.painter(), ir, glyph, fg);
    }
    (finish(resp, tooltip), rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn painted_chrome_buttons_are_named() {
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let names = crate::ui::primitives::accessible_names(|ui| {
            panel_toggle(ui, &t, "rail", "Toggle sidebar", false);
            header_button(ui, &t, "filter", "Filter workspaces", false);
            footer_button(ui, &t, "settings", "Settings", 0.);
            crate::ui::primitives::icon_button(ui, &t, "add", "Add", true);
            crate::ui::primitives::Button::new("Save").show(ui, &t);
        });
        for want in [
            "Toggle sidebar",
            "Filter workspaces",
            "Settings",
            "Add",
            "Save",
        ] {
            assert!(names.iter().any(|n| n == want), "{want}: {names:?}");
        }
    }

    #[test]
    fn opening_a_modal_hides_a_stationary_pointer_hint() {
        let ctx = egui::Context::default();
        let mut open = false;
        for i in 0..10 {
            let input = egui::RawInput {
                time: Some(i as f64),
                events: if i == 1 {
                    vec![egui::Event::PointerMoved(egui::pos2(22.0, 22.0))]
                } else {
                    vec![]
                },
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let (_, response) = ui.allocate_exact_size(Vec2::splat(80.0), Sense::click());
                open = finish(response, "Reasoning settings").is_tooltip_open();
                if i >= 5 {
                    crate::ui::modal::new(egui::Id::unique("shortcuts"))
                        .show(ui.ctx(), |ui| ui.label("Shortcuts"));
                }
            });
            out.textures_delta.clear();
            if i == 4 {
                assert!(open, "hint should be visible before opening the dialog");
            }
        }
        assert!(!open, "a tooltip from the composer stayed over the modal");
    }
}
