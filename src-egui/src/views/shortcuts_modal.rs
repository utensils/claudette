//! The Keyboard Shortcuts modal (in the shared wide, body-scrolling
//! modal): a search field, then every catalogue action grouped by
//! category with its live keycaps, so a rebind in Settings shows here at
//! once. Opened by ⌘/ (`global.show-keyboard-shortcuts`), Help ›
//! Keyboard Shortcuts… and the command palette.

use egui::{
    Align, Align2, Color32, Frame, Id, Key, Layout, Margin, Rect, Sense, Stroke, StrokeKind,
    TextEdit, Ui, pos2, vec2,
};

use crate::i18n::t;
use crate::os::OsAction;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::radius;
use crate::views::settings::sections::workspace::hotkeys::{
    self, HotkeyAction, Platform, binding_parts, search_label,
};

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

/// One visible row: action, keycaps (`None`: disabled).
pub struct Row {
    pub action: &'static HotkeyAction,
    pub caps: Option<Vec<String>>,
}

/// Filtered rows by category, in catalogue order (`groupedActions`).
pub fn rows(s: &AppState, search: &str) -> Vec<(&'static str, Vec<Row>)> {
    let mac = Platform::current() == Platform::Mac;
    let km = &s.os.keymap;
    let mut out: Vec<(&'static str, Vec<Row>)> = Vec::new();
    for (category, actions) in crate::keymap::grouped(|_| true) {
        let mut list = Vec::new();
        for a in actions {
            let binding = km.effective_of(a.id);
            let parts = binding_parts(binding, mac);
            if !hotkeys::matches_query(
                st(a.description),
                st(a.category),
                &search_label(&parts),
                search,
            ) {
                continue;
            }
            list.push(Row {
                action: a,
                caps: binding.map(|_| parts),
            });
        }
        if !list.is_empty() {
            out.push((category, list));
        }
    }
    out
}

const CAP_H: f32 = 24.0;

fn cap_width(ui: &Ui, s: &str) -> f32 {
    let g = ui
        .painter()
        .layout_no_wrap(s.to_string(), mono(12.0, Weight::Regular), Color32::WHITE);
    // `min-width: 24px; padding: 0 6px` + 1px borders.
    (g.size().x + 12.0 + 2.0).max(24.0).ceil()
}

/// `.keycap`.
fn keycap(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(cap_width(ui, s), CAP_H), Sense::hover());
    let p = ui.painter();
    p.rect(
        rect,
        radius(4.0),
        t.c.selected_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    // `box-shadow: inset 0 -1px 0 var(--hover-bg)`.
    p.hline(
        rect.x_range().shrink(1.0),
        rect.bottom() - 1.5,
        Stroke::new(1.0, t.c.hover_bg),
    );
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        s,
        mono(12.0, Weight::Regular),
        t.c.text_primary,
    );
}

fn search_field(ui: &mut Ui, t: &ThemeTokens, buf: &mut String, focus: bool, width: f32) -> bool {
    let id = Id::unique("shortcuts-modal-search");
    // `padding: 8px 10px` around 13px text: 34px tall.
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        Color32::TRANSPARENT,
        Stroke::new(
            1.0,
            if focused {
                t.c.text_primary
            } else {
                t.c.divider
            },
        ),
        StrokeKind::Inside,
    );
    // WebKit's type="search" reserves a cancel control once the field has text.
    let has_text = !buf.is_empty();
    let trailing = if has_text { 32.0 } else { 11.0 };
    let inner = Rect::from_min_max(
        pos2(rect.left() + 11.0, rect.top() + 1.0),
        pos2(rect.right() - trailing, rect.bottom() - 1.0),
    );
    let r = ui.put(
        inner,
        TextEdit::singleline(buf)
            .id(id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .align(Align2::LEFT_CENTER)
            .font(sans(13.0, Weight::Regular))
            .text_color(t.c.text_primary)
            .hint_text(
                egui::RichText::new(st("keyboard_search_placeholder"))
                    .font(sans(13.0, Weight::Regular))
                    .color(t.c.text_dim),
            ),
    );
    let mut changed = r.changed();
    if has_text {
        let center = rect.right_center() - vec2(17.0, 0.0);
        let label = crate::i18n::t("chat", "model_picker_clear_search");
        let clear = ui
            .interact(
                Rect::from_center_size(center, vec2(26.0, 30.0)),
                id.with("clear"),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label);
        clear.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
        let ink = if clear.hovered() || clear.has_focus() {
            t.c.text_primary
        } else {
            t.c.text_dim
        };
        ui.painter().circle_filled(center, 6.5, ink);
        for x in [-2.6, 2.6] {
            let d = vec2(x, 2.6);
            ui.painter()
                .line_segment([center - d, center + d], Stroke::new(1.5, t.c.app_bg));
        }
        if clear.clicked() {
            buf.clear();
            r.request_focus();
            changed = true;
        }
    }
    if focus {
        r.request_focus();
    }
    changed
}

// WebKit resolves vw/vh against the window before applying the UI zoom.
// Keep a margin when high zoom would otherwise push the card off-screen.
fn card_size(screen: egui::Vec2, zoom: f32) -> egui::Vec2 {
    // The overlay title bar and its traffic lights stay at OS scale as
    // text grows. Leave at least 37pt above and 16pt beside the card.
    let available = (screen - vec2(32.0, 74.0) / zoom).max(egui::Vec2::ZERO);
    vec2(
        640.0_f32.min(screen.x * 0.92 * zoom),
        screen.y * 0.80 * zoom,
    )
    .min(available)
}

/// Overlay pass: draw the modal when open.
pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(mut m) = s.os.shortcuts.take() else {
        return;
    };
    let screen = ctx.content_rect();
    // `.cardWide { width: 640px; max-width: 92vw }`, `max-height: 80vh`.
    let size = card_size(screen.size(), ctx.zoom_factor());
    let width = size.x - 2.0; // 1px border
    let max_h = size.y - 2.0;
    let focus = std::mem::replace(&mut m.focus, false);
    let modal = crate::ui::modal::new(Id::unique("keyboard-shortcuts-modal"))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            Frame::NONE
                .fill(t.c.app_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            // A modal Area otherwise starts at egui's 400pt default height
            // and the scroll area never grows beyond that first layout.
            ui.set_width(width);
            ui.set_max_height(max_h);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            // `.header { padding: 16px 20px 0 }`, `.title`: fs-lg semibold.
            Frame::NONE
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(st("shortcuts_modal_title"))
                            .font(sans(16.0, Weight::SemiBold))
                            .line_height(Some(16.0 * 1.55))
                            .color(t.c.text_primary),
                    );
                });
            let changed = Frame::NONE
                .inner_margin(Margin {
                    left: 20,
                    right: 20,
                    top: 14,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    search_field(ui, t, &mut m.search, focus, width - 40.0)
                })
                .inner;
            ui.add_space(12.0);
            let groups = rows(s, &m.search);
            let mut scroll = egui::ScrollArea::vertical().id_salt("keyboard-shortcuts-body");
            if changed || focus {
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll
                .max_height(ui.available_height().max(1.0))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 20,
                            right: 20,
                            top: 0,
                            bottom: 20,
                        })
                        .show(ui, |ui| {
                            ui.set_width(width - 40.0);
                            body(ui, t, &groups);
                        });
                });
        });
    let esc = ctx.input(|i| i.key_pressed(Key::Escape));
    if modal.should_close() || esc {
        s.act(Action::Os(OsAction::CloseShortcuts));
        return;
    }
    s.os.shortcuts = Some(m);
}

fn body(ui: &mut Ui, t: &ThemeTokens, groups: &[(&'static str, Vec<Row>)]) {
    if groups.is_empty() {
        // `.empty { padding: 24px 0; text-align: center }`.
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(st("keyboard_no_results"))
                    .font(sans(13.0, Weight::Regular))
                    .color(t.c.text_dim),
            );
        });
        ui.add_space(24.0);
        return;
    }
    let last = groups.len() - 1;
    for (gi, (category, rows)) in groups.iter().enumerate() {
        // `.group { padding: 8px 0 12px; border-bottom: 1px var(--divider) }`.
        ui.add_space(8.0);
        // `.groupLabel`: 11px 600 uppercase, 0.04em tracking, text-dim.
        ui.label(
            egui::RichText::new(st(category).to_uppercase())
                .font(sans(11.0, Weight::SemiBold))
                .extra_letter_spacing(11.0 * 0.04)
                .line_height(Some(17.0))
                .color(t.c.text_dim),
        );
        ui.add_space(6.0);
        for row in rows {
            // `.row { padding: 6px 0; justify-content: space-between }`.
            let w = ui.available_width();
            let binding_width = match &row.caps {
                Some(parts) => {
                    parts.iter().map(|p| cap_width(ui, p)).sum::<f32>()
                        + parts.len().saturating_sub(1) as f32 * 4.0
                }
                None => {
                    ui.painter()
                        .layout_no_wrap(
                            st("keyboard_disabled_binding").into(),
                            sans(12.0, Weight::Regular),
                            t.c.text_dim,
                        )
                        .size()
                        .x
                }
            };
            let label = ui.painter().layout(
                st(row.action.description).into(),
                sans(13.0, Weight::Regular),
                t.c.text_primary,
                (w - binding_width - 12.0).max(1.0),
            );
            let height = CAP_H.max(label.size().y);
            let (rect, _) = ui.allocate_exact_size(vec2(w, height + 12.0), Sense::hover());
            ui.painter().galley(
                rect.left_center() - vec2(0.0, label.size().y * 0.5),
                label,
                t.c.text_primary,
            );
            let mut keys = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect.shrink2(vec2(0.0, 6.0)))
                    .layout(Layout::right_to_left(Align::Center)),
            );
            keys.spacing_mut().item_spacing.x = 4.0;
            match &row.caps {
                None => {
                    keys.label(
                        egui::RichText::new(st("keyboard_disabled_binding"))
                            .font(sans(12.0, Weight::Regular))
                            .italics()
                            .color(t.c.text_dim),
                    );
                }
                Some(parts) => {
                    for p in parts.iter().rev() {
                        keycap(&mut keys, t, p);
                    }
                }
            }
        }
        ui.add_space(12.0);
        if gi != last {
            let y = ui.cursor().top();
            let x = ui.max_rect().x_range();
            ui.painter()
                .hline(x, y + 0.5, Stroke::new(1.0, t.c.divider));
            ui.add_space(1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_card_matches_zoomed_webkit_and_stays_on_screen() {
        let zoom = 15.0 / 13.0;
        let viewport = vec2(1708.0, 990.0) / zoom;
        let size = card_size(viewport, zoom);
        assert_eq!(size.x, 640.0);
        assert!((size.y - 792.0).abs() < 0.01);
        let narrow = vec2(400.0, 360.0);
        let size = card_size(narrow, 2.0);
        assert!(size.x < narrow.x && size.y < narrow.y);
    }

    #[test]
    fn short_windows_keep_native_traffic_lights_clear() {
        for scale in [15. / 13., 20. / 13.] {
            let screen = vec2(720., 480.) / scale;
            let size = card_size(screen, scale);
            let gap = (screen - size) * scale * 0.5;
            assert!(gap.x >= 14.0, "side gap {}", gap.x);
            assert!(gap.y >= 36.0, "titlebar clearance {}", gap.y);
        }
    }

    #[test]
    fn rows_reflect_live_remaps_and_disabled_bindings() {
        let mut s = AppState::default();
        s.settings.insert(
            "keybinding:global.toggle-sidebar".into(),
            "mod+shift+l".into(),
        );
        s.settings
            .insert("keybinding:global.open-settings".into(), "disabled".into());
        s.os.refresh_keymap(&s.settings);
        let groups = rows(&s, "");
        let find = |id: &str| {
            groups
                .iter()
                .flat_map(|(_, r)| r.iter())
                .find(|r| r.action.id == id)
                .map(|r| r.caps.clone())
        };
        let mac = Platform::current() == Platform::Mac;
        assert_eq!(
            find("global.toggle-sidebar"),
            Some(Some(binding_parts(Some("mod+shift+l"), mac)))
        );
        assert_eq!(find("global.open-settings"), Some(None));
        let total: usize = groups.iter().map(|(_, r)| r.len()).sum();
        assert_eq!(total, hotkeys::ACTIONS.len());
    }

    #[test]
    fn search_filters_by_description_and_keycap() {
        let mut s = AppState::default();
        s.os.refresh_keymap(&s.settings);
        let groups = rows(&s, "toggle sidebar");
        assert!(
            groups
                .iter()
                .flat_map(|(_, r)| r.iter())
                .any(|r| r.action.id == "global.toggle-sidebar")
        );
        assert!(rows(&s, "zzzz-no-such-shortcut").is_empty());
    }
}
