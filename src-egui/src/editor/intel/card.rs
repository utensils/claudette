//! A floating card at a place in the text.

use egui::{Align2, Area, Frame, Id, Margin, Order, Rect, ScrollArea, Stroke, Ui, vec2};

use crate::theme::ThemeTokens;
use crate::ui::markdown::{self, Block, Surface};
use crate::ui::primitives::radius;

pub fn frame(t: &ThemeTokens) -> Frame {
    Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(t.radii.sm))
        .shadow(t.shadow_md.to_egui())
        .inner_margin(Margin::symmetric(10, 7))
}

/// Draw it over `at`, or under it where there is no room. Returns where.
pub fn show(ui: &Ui, t: &ThemeTokens, id: Id, at: Rect, content: impl FnOnce(&mut Ui)) -> Rect {
    let screen = ui.ctx().content_rect();
    let above = at.top() - screen.top();
    let up = above >= 150. || above > screen.bottom() - at.bottom();
    let (pivot, pos) = if up {
        (Align2::LEFT_BOTTOM, at.left_top())
    } else {
        (Align2::LEFT_TOP, at.left_bottom())
    };
    let room = if up {
        above
    } else {
        screen.bottom() - at.bottom()
    };
    Area::new(id)
        .order(Order::Foreground)
        .pivot(pivot)
        .constrain(true)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            frame(t).show(ui, |ui| {
                ui.set_max_width(520f32.min(screen.width() - 40.));
                ui.spacing_mut().item_spacing = vec2(6., 6.);
                let height = 320f32.min(room - 24.).max(60.);
                ScrollArea::vertical()
                    .min_scrolled_height(height)
                    .max_height(height)
                    .show(ui, content);
            });
        })
        .response
        .rect
}

pub fn text(ui: &mut Ui, t: &ThemeTokens, blocks: &[Block], salt: &'static str) {
    if !blocks.is_empty() {
        let style = markdown::Style::preview(t, Surface::Plan);
        markdown::render_blocks(ui, t, blocks, &style, salt);
    }
}

pub fn separator(ui: &mut Ui, t: &ThemeTokens) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), egui::Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1., t.c.divider));
}
