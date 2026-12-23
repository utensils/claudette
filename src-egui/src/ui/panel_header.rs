//! The shared 54px header for Dashboard and workspace views. Empty space
//! drags the window; double-click zooms, as on macOS.

use egui::{Align, Id, Layout, Rect, Sense, Stroke, Ui, UiBuilder, ViewportCommand, pos2, vec2};

use crate::theme::ThemeTokens;

/// Window-chrome geometry the header needs.
#[derive(Debug, Clone, Copy)]
pub struct Chrome {
    /// macOS overlay titlebar (traffic lights over our content).
    pub mac_overlay: bool,
    /// Whether the left sidebar is visible.
    pub left_sidebar_open: bool,
    /// `--ui-zoom` (UI font size / 13). Native traffic lights don't scale,
    /// so geometry that must clear them divides by it.
    pub zoom: f32,
}

impl Chrome {
    /// Left padding of a panel's header. On macOS with the sidebar hidden it
    /// clears the title-bar toggle plus 16px (128px). Elsewhere there are no
    /// traffic lights and the toggle always leads the header, 12px before the
    /// title.
    pub fn left_padding(&self, t: &ThemeTokens) -> f32 {
        let toggle = self.toggle_left(t) + t.layout.title_bar_toggle_size;
        match (self.mac_overlay, self.left_sidebar_open) {
            (true, true) => 20.0,
            (true, false) => toggle + 16.0,
            (false, _) => toggle + 12.0,
        }
    }

    /// X of the sidebar toggle: in the window on macOS, else in the panel.
    pub fn toggle_left(&self, t: &ThemeTokens) -> f32 {
        if self.mac_overlay {
            t.layout.title_bar_toggle_left / self.zoom.max(0.1)
        } else {
            20.0
        }
    }
}

/// Make the background of `rect` a window drag region.
pub fn drag_region(ui: &mut Ui, rect: Rect, id: Id) {
    let resp = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    if resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if resp.double_clicked() {
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
}

/// The workspace header is
/// `min-height: var(--workspace-header-h)` and grows with the two-line
/// title block to 55px, 1px taller than the 54px dashboard header.
pub const WORKSPACE_TITLE_GROWTH: f32 = 1.0;

/// Draw the header across the top of `ui` and lay out `left` / `right`.
pub fn panel_header(
    ui: &mut Ui,
    t: &ThemeTokens,
    chrome: Chrome,
    id_salt: &str,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) -> Rect {
    panel_header_sized(
        ui,
        t,
        chrome,
        id_salt,
        t.layout.workspace_header_h,
        left,
        right,
    )
}

/// [`panel_header`] at an explicit height. The title block keeps its
/// 54px-header position; the controls centre in the taller box.
pub fn panel_header_sized(
    ui: &mut Ui,
    t: &ThemeTokens,
    chrome: Chrome,
    id_salt: &str,
    h: f32,
    left: impl FnOnce(&mut Ui),
    right: impl FnOnce(&mut Ui),
) -> Rect {
    let grow = (h - t.layout.workspace_header_h).max(0.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 0.0, t.c.chat_header_bg);
    // 1px bottom border, inside the 54px (box-sizing: border-box).
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    // `box-shadow: var(--shadow-sm)`, over whatever is drawn under the header:
    // a layer above the panels, clipped to the strip below.
    let below = Rect::from_min_size(rect.left_bottom(), vec2(rect.width(), 4.0));
    ui.ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            Id::unique(("panel-header-shadow", id_salt)),
        ))
        .with_clip_rect(below.intersect(ui.clip_rect().expand2(vec2(0.0, 4.0))))
        .add(t.shadow_sm.to_egui().as_shape(rect, 0.0));
    drag_region(ui, rect, Id::unique(("panel-header-drag", id_salt)));

    let inner = Rect::from_min_max(
        pos2(rect.left() + chrome.left_padding(t), rect.top() + 10.0),
        pos2(rect.right() - 20.0, rect.bottom() - 11.0 - grow),
    );
    let mut right_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(inner.translate(vec2(0.0, grow / 2.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    right_ui.spacing_mut().item_spacing.x = 8.0;
    right(&mut right_ui);
    let used_right = right_ui.min_rect().width();
    let left_rect = Rect::from_min_max(
        inner.min,
        pos2(
            (inner.right() - used_right - 12.0).max(inner.left()),
            inner.bottom(),
        ),
    );
    let mut left_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(left_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    left_ui.set_clip_rect(left_rect.intersect(ui.clip_rect()));
    left_ui.spacing_mut().item_spacing.x = 8.0;
    left(&mut left_ui);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_light_clearance_is_128px() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let hidden = Chrome {
            mac_overlay: true,
            left_sidebar_open: false,
            zoom: 1.0,
        };
        assert_eq!(hidden.left_padding(&t), 128.0);
        let open = Chrome {
            mac_overlay: true,
            left_sidebar_open: true,
            zoom: 1.0,
        };
        assert_eq!(open.left_padding(&t), 20.0);
    }

    #[test]
    fn the_toggle_leads_the_header_without_traffic_lights() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        for left_sidebar_open in [true, false] {
            let c = Chrome {
                mac_overlay: false,
                left_sidebar_open,
                zoom: 1.0,
            };
            assert_eq!((c.toggle_left(&t), c.left_padding(&t)), (20.0, 58.0));
        }
    }
}
