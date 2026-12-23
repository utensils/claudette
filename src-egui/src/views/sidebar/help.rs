//! Footer popover. Share dispatch with the native Help menu.
use crate::i18n::t;
use crate::os::{menu::MenuCmd, run_menu};
use crate::state::AppState;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::{chrome, icons};
use crate::views::Cx;
use crate::views::settings::sections::workspace::hotkeys::{Platform, binding_parts};
use egui::{Align2, Frame, Popup, Rect, RectAlign, Sense, Stroke, Ui, Vec2, pos2, vec2};

const ITEMS: [(MenuCmd, &str, &str); 5] = [
    (
        MenuCmd::Shortcuts,
        "keyboard",
        "help_menu_keyboard_shortcuts",
    ),
    (MenuCmd::Docs, "docs", "help_menu_docs"),
    (MenuCmd::WhatsNew, "file-text", "help_menu_changelog"),
    (MenuCmd::ReportIssue, "report-bug", "help_menu_issues"),
    (MenuCmd::DevTools, "tools", "help_menu_devtools"),
];

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let (button, _) =
        chrome::footer_button(ui, cx.t, "help", t("sidebar", "help_menu_trigger"), 0.0);
    let c = &cx.t.c;
    let frame = Frame::popup(ui.style())
        .inner_margin(6)
        .corner_radius(8)
        .fill(c.sidebar_bg)
        .stroke(Stroke::new(1.0, c.sidebar_border));
    Popup::menu(&button)
        .align(RectAlign::TOP_START)
        .gap(10.0)
        .frame(frame)
        .show(|ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let keys = binding_parts(
                s.os.keymap.effective_of("global.show-keyboard-shortcuts"),
                Platform::current() == Platform::Mac,
            )
            .join(" ");
            let font = Type::Body.font();
            let caps = ui
                .painter()
                .layout_no_wrap(keys, mono(13.0, Weight::Regular), c.text_dim);
            let rows = ITEMS.map(|(cmd, glyph, key)| {
                let label = t("settings", key);
                (
                    cmd,
                    glyph,
                    ui.painter()
                        .layout_no_wrap(label.into(), font.clone(), c.text_primary),
                )
            });
            let width = rows
                .iter()
                .map(|(cmd, _, label)| {
                    let suffix = if *cmd == MenuCmd::Shortcuts {
                        caps.size().x
                    } else {
                        12.0
                    };
                    46.0 + label.size().x + 12.0 + suffix
                })
                .fold(226.0, f32::max);
            ui.set_width(width);
            for (cmd, glyph, label) in rows {
                let height = if cmd == MenuCmd::Shortcuts {
                    33.0
                } else {
                    32.0
                };
                let (r, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                let p = ui.painter();
                if response.hovered() || response.has_focus() {
                    p.rect_filled(r, 6, c.hover_bg);
                }
                let y = r.center().y;
                icons::paint(
                    p,
                    Rect::from_center_size(pos2(r.left() + 18.0, y), Vec2::splat(16.0)),
                    glyph,
                    c.text_dim,
                );
                p.galley(
                    pos2(r.left() + 36.0, y - label.size().y / 2.0),
                    label,
                    c.text_primary,
                );
                if cmd == MenuCmd::Shortcuts {
                    p.galley(
                        pos2(r.right() - 10.0 - caps.size().x, y - caps.size().y / 2.0),
                        caps.clone(),
                        c.text_dim,
                    );
                } else if cmd != MenuCmd::DevTools {
                    icons::paint(
                        p,
                        Rect::from_center_size(pos2(r.right() - 16.0, y), Vec2::splat(12.0)),
                        "arrow-up-right",
                        c.text_dim,
                    );
                }
                if response.clicked() {
                    ui.close();
                    run_menu(s, cmd, cx.appearance.ui_font_size);
                }
            }
            let (r, _) = ui.allocate_exact_size(vec2(width, 40.0), Sense::hover());
            ui.painter().hline(
                r.left() + 6.0..=r.right() - 6.0,
                r.top() + 4.5,
                Stroke::new(1.0, c.divider),
            );
            ui.painter().text(
                r.min + vec2(10.0, 17.0),
                Align2::LEFT_TOP,
                format!("Claudette v{}", cx.version),
                mono(11.0, Weight::Regular),
                c.text_dim,
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn footer_matches_reference_with_and_without_provider_tracks() {
        assert_eq!(super::super::footer_inset(293.0, 24.0), 28.5);
        assert_eq!(super::super::footer_inset(293.0, 0.0), 40.5);
        for width in 150..=400 {
            let width = width as f32;
            let n = if super::super::split_footer(width) {
                3.
            } else {
                6.
            };
            for extra in [0., 24.] {
                let inset = super::super::footer_inset(width, extra);
                assert!(inset >= 4.);
                let button = 16. + 2. * super::super::footer_pad(width);
                let span = n * button + extra + (n - 1.) * super::super::footer_gap(width);
                assert_eq!(span + 2. * inset, width);
            }
        }
        for (_, icon, _) in ITEMS {
            assert!(icons::exists(icon), "{icon}");
        }
        assert!(icons::exists("arrow-up-right"));
    }
}
