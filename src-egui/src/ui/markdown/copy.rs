//! The copy button in a code block's corner: shown
//! under the pointer, and always on a folded block.
use egui::{Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::ui::icons;
use crate::ui::primitives::{paint_focus_ring, radius};

/// How long the check mark stays, in seconds.
const COPIED: f64 = 1.5;

/// `area`: the visible block. `folded`: it shows only its first lines.
pub fn button(
    ui: &Ui,
    t: &ThemeTokens,
    area: Rect,
    id: Id,
    folded: bool,
    code: impl FnOnce() -> String,
) {
    let c = &t.c;
    let over = ui.rect_contains_pointer(area);
    let now = ui.input(|i| i.time);
    let until = ui.data(|d| d.get_temp::<f64>(id));
    let copied = until.is_some_and(|end| now < end);
    let focused = ui.memory(|m| m.has_focus(id));
    if !(folded || over || copied || focused) {
        return;
    }
    let btn = Rect::from_min_size(pos2(area.right() - 32., area.top() + 6.), vec2(26., 26.));
    let r = ui.interact(btn, id, Sense::click());
    let (fill, fg, opacity) = match (r.hovered(), folded, over) {
        (true, ..) => (c.hover_bg, c.text_primary, 1.),
        _ if focused => (c.chat_input_bg, c.text_muted, 1.),
        (_, true, true) => (c.chat_input_bg, c.text_muted, 0.9),
        (_, true, false) => (c.chat_input_bg, c.text_muted, 0.75),
        _ => (c.chat_input_bg, c.text_muted, 0.7),
    };
    let (glyph, tip, fg, opacity) = if copied {
        ("check", "code_block_copied", c.accent_primary, 1.)
    } else {
        ("copy", "code_block_copy", fg, opacity)
    };
    let mut p = ui.painter().clone();
    p.multiply_opacity(opacity);
    // Hover tints are translucent: keep the code from showing through.
    p.rect_filled(btn, radius(6.), c.chat_input_bg);
    let line = Stroke::new(1., c.divider);
    p.rect(btn, radius(6.), fill, line, StrokeKind::Inside);
    let at = Rect::from_center_size(btn.center(), vec2(14., 14.));
    icons::paint(&p, at, glyph, fg);
    if focused {
        paint_focus_ring(&p, btn, 6., t);
    }
    let name = tr("chat", "code_block_copy");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let r = r
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr("chat", tip));
    if r.clicked() {
        ui.ctx().copy_text(code());
        ui.data_mut(|d| d.insert_temp(id, now + COPIED));
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(COPIED));
    }
}
