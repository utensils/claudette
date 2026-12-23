//! The fixed "Review" marker in a reviewer session's composer toolbar:
//! the backend caps every send there at `review`.

use egui::{Rect, Sense, Ui, pos2, vec2};

use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;

/// Draws the pill at `x` for a reviewer session; returns the width used.
pub fn show(ui: &mut Ui, t: &ThemeTokens, x: f32, cy: f32, review: bool) -> f32 {
    if !review {
        return 0.0;
    }
    let text = crate::i18n::t("factoryRecipe", "level_chip.label");
    let font = sans(Type::Caption.size(), Weight::Medium);
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), font, t.c.text_muted);
    let w = 12.0 + 4.0 + galley.size().x + 8.0;
    let rect = Rect::from_min_size(pos2(x, cy - 14.0), vec2(w, 28.0));
    let resp = ui.interact(rect, ui.scope_id().with("review-level"), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let icon = Rect::from_min_size(pos2(x, cy - 6.0), vec2(12.0, 12.0));
    icons::paint(ui.painter(), icon, "key", t.c.text_muted);
    let at = pos2(x + 16.0, cy - galley.size().y / 2.0);
    ui.painter().galley(at, galley, t.c.text_muted);
    resp.on_hover_text(crate::i18n::t("factoryRecipe", "level_chip.tooltip"));
    w + 6.0
}
