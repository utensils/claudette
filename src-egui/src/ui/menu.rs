//! The right-click menu every pane shares.
//!
//! [`context`] gives a menu its surface and makes plain egui buttons and
//! separators in it look like `.item` and `.separator`. Rows with an icon,
//! or in the danger colour, use [`item`].

use egui::{Popup, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};

use super::{icons, primitives::truncated};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};

/// `min-width: 220px` less the padding and border.
const MIN_W: f32 = 210.;
const ROW_H: f32 = 32.;

/// Open `body` as `resp`'s right-click menu.
pub fn context(resp: &Response, t: &ThemeTokens, body: impl FnOnce(&mut Ui)) {
    show(Popup::context_menu(resp), t, body);
}

/// [`context`] for a response around other widgets, which take its clicks.
pub fn container(resp: &Response, t: &ThemeTokens, body: impl FnOnce(&mut Ui)) {
    let open = if resp.container_secondary_clicked() {
        Some(egui::SetOpenCommand::Bool(true))
    } else {
        let clicked = resp.container_clicked();
        clicked.then_some(egui::SetOpenCommand::Bool(false))
    };
    let popup = Popup::menu(resp).open_memory(open).at_pointer_fixed();
    show(popup, t, body);
}

/// `popup` with the shared surface, scrolling when the window is short.
pub fn show(popup: Popup<'_>, t: &ThemeTokens, body: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.sidebar_border))
        .corner_radius(8.)
        .inner_margin(4.)
        .shadow(t.shadow_lg.to_egui());
    let (ink, hover, line) = (t.c.text_primary, t.c.hover_bg, t.c.divider);
    let style = move |s: &mut egui::Style| {
        egui::containers::menu::menu_style(s);
        s.override_font_id = Some(sans(Type::Body.size(), Weight::Regular));
        s.spacing.item_spacing = Vec2::ZERO;
        s.spacing.button_padding = vec2(10., 6.);
        s.spacing.interact_size.y = ROW_H;
        s.visuals.disabled_alpha = 0.45;
        let w = &mut s.visuals.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1., line);
        for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            v.fg_stroke.color = ink;
            v.corner_radius = egui::CornerRadius::same(4);
        }
        for v in [&mut w.hovered, &mut w.active, &mut w.open] {
            v.weak_bg_fill = hover;
            v.bg_stroke = Stroke::NONE;
        }
    };
    let ctx = popup.ctx().clone();
    // Past an edge it slides back into the window rather than flipping over.
    let popup = popup.align_alternatives(&[]);
    let shown = popup.frame(frame).style(style).show(|ui| {
        let room = ui.ctx().content_rect().size() - vec2(20., 42.);
        ui.set_min_width(MIN_W.min(room.x));
        egui::ScrollArea::vertical()
            .max_height(room.y.max(60.))
            .show(ui, body);
    });
    // Escape closes the menu (egui looks without taking it), not the pane
    // behind it too.
    if shown.is_some() {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
}

/// `margin: 4px 6px` around a hairline.
pub fn separator(ui: &mut Ui) {
    // The first, unseen pass finds the widest row: a line must not decide it.
    let w = if ui.is_sizing_pass() {
        0.
    } else {
        ui.available_width()
    };
    let (r, _) = ui.allocate_exact_size(vec2(w, 9.), Sense::hover());
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter()
        .hline(r.shrink(6.).x_range(), r.center().y, line);
}

/// One row with an icon.
#[derive(Clone, Copy, Default)]
pub struct Item<'a> {
    pub label: &'a str,
    pub icon: &'a str,
    pub shortcut: Option<&'a str>,
    /// `.danger`: what it does can't be undone.
    pub danger: bool,
    /// Greyed out, with the reason when there is one.
    pub disabled: Option<&'a str>,
}

/// A 16px icon, a 10px gap and the label. True when chosen.
pub fn item(ui: &mut Ui, t: &ThemeTokens, item: Item<'_>) -> bool {
    let font = sans(Type::Body.size(), Weight::Regular);
    let fade = |c: egui::Color32| match item.disabled {
        Some(_) => c.gamma_multiply(0.45),
        None => c,
    };
    let ink = fade(if item.danger {
        t.c.status_stopped
    } else {
        t.c.text_primary
    });
    let keys = item.shortcut.map(|keys| {
        let font = sans(Type::Caption.size(), Weight::Regular);
        ui.painter()
            .layout_no_wrap(keys.to_owned(), font, t.c.text_dim)
    });
    let end = 10. + keys.as_ref().map_or(0., |k| k.size().x + 10.);
    // `max-width: 320px`; a longer label is cut.
    let text = truncated(ui, item.label, font, ink, 310. - 36. - end);
    let mut w = 36. + text.size().x + end;
    if !ui.is_sizing_pass() {
        w = w.max(ui.available_width());
    }
    let sense = match item.disabled {
        Some(_) => Sense::hover(),
        None => Sense::click(),
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW_H), sense);
    let p = ui.painter();
    if item.disabled.is_none() && (resp.hovered() || resp.has_focus()) {
        p.rect_filled(rect, 4., t.c.hover_bg);
    }
    let (left, cy) = (rect.left(), rect.center().y);
    let glyph = egui::Rect::from_center_size(pos2(left + 18., cy), Vec2::splat(16.));
    icons::paint(p, glyph, item.icon, fade(t.c.text_muted));
    let cut = text.elided;
    p.galley(pos2(left + 36., cy - text.size().y / 2.), text, ink);
    if let Some(keys) = keys {
        let at = pos2(rect.right() - 10. - keys.size().x, cy - keys.size().y / 2.);
        p.galley(at, keys, t.c.text_dim);
    }
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::MenuItem, item.disabled.is_none(), item.label)
    });
    let resp = match item.disabled {
        Some("") => resp,
        Some(reason) => resp.on_hover_text(reason),
        None => resp.on_hover_cursor(egui::CursorIcon::PointingHand),
    };
    let resp = if cut {
        resp.on_hover_text(item.label)
    } else {
        resp
    };
    item.disabled.is_none() && resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_closes_only_the_menu() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let id = egui::Id::unique("menu");
        let mut left = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            if left.is_empty() {
                Popup::open_id(&ctx, id);
            }
            let mut out = ctx.run_ui(input, |ui| {
                let popup = Popup::new(id, ui.ctx().clone(), pos2(10., 10.), ui.layer_id());
                show(popup.open_memory(None), &t, |ui| {
                    let _ = ui.button("Close");
                });
                left.push(ui.input(|i| i.key_pressed(egui::Key::Escape)));
            });
            out.textures_delta.clear();
        }
        // The second press has no menu to close.
        assert_eq!(left, [false, true]);
    }

    #[test]
    fn a_menu_is_as_wide_as_its_longest_row() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let width = |label: &str| {
            let (mut width, id) = (0., egui::Id::unique(("menu", label)));
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(pos2(0., 0.), vec2(900., 600.))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let popup = Popup::new(id, ui.ctx().clone(), pos2(10., 10.), ui.layer_id());
                    show(popup.open(true), &t, |ui| {
                        let row = Item {
                            label,
                            icon: "copy",
                            ..Default::default()
                        };
                        item(ui, &t, row);
                        separator(ui);
                        let _ = ui.button("Close");
                        width = ui.min_rect().width();
                    });
                });
                out.textures_delta.clear();
            }
            width
        };
        assert_eq!(width("Copy"), MIN_W);
        let long = width("A label longer than the smallest menu");
        assert!(long > MIN_W && long <= 310., "{long}");
        assert!(width(&"never ending ".repeat(20)) <= 310.);
    }
}
