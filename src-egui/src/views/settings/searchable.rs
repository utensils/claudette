//! A select whose menu starts with a filter box and
//! is walked with the arrow keys, for long model lists.

use egui::{
    Frame, Id, Key, Modifiers, PopupCloseBehavior, Sense, Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};

use super::widgets;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};

const ROW: f32 = 28.0;

#[derive(Debug, Clone, Default)]
struct Menu {
    query: String,
    active: usize,
}

/// The rows for `query`: matches on value and label, with the current choice
/// kept on top when the filter would hide it.
fn visible(options: &[(String, String)], current: &str, query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    let mut out: Vec<usize> = (0..options.len())
        .filter(|&i| {
            let (value, label) = &options[i];
            q.is_empty() || format!("{value} {label}").to_lowercase().contains(&q)
        })
        .collect();
    if let Some(selected) = options.iter().position(|(v, _)| v == current)
        && !out.contains(&selected)
    {
        out.insert(0, selected);
    }
    out
}

/// `options` are `(value, label)`; an empty value is the "Auto" row, which is
/// not counted as a model. Returns the picked value.
/// `.trigger`: 30px, 12px padding, a dim 14px chevron at the right.
fn trigger(ui: &mut Ui, t: &ThemeTokens, id: Id, label: &str, width: f32) -> (egui::Response, f32) {
    let width = width.min(ui.available_width()).max(1.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, TRIGGER_H), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    widgets::input_frame(ui, t, rect, open || resp.hovered());
    let g = crate::ui::primitives::truncated(
        ui,
        label,
        crate::theme::fonts::sans(13.0, crate::theme::fonts::Weight::Regular),
        t.c.text_primary,
        width - 48.0,
    );
    let y = rect.center().y - g.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(rect.left() + 13.0, y), g, t.c.text_primary);
    let glyph = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 20.0, rect.center().y),
        vec2(14.0, 14.0),
    );
    crate::ui::icons::paint(ui.painter(), glyph, "chevron-down", t.c.text_dim);
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    (resp, width)
}

pub const TRIGGER_H: f32 = 30.0;

pub fn select(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    current: &str,
    options: &[(String, String)],
    width: f32,
) -> Option<String> {
    let label = options
        .iter()
        .find(|(v, _)| v == current)
        .or_else(|| options.iter().find(|(v, _)| v.is_empty()))
        .map_or(current, |(_, l)| l.as_str());
    let (resp, width) = trigger(ui, t, id, label, width);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    if !open && resp.has_focus() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown))
    {
        egui::Popup::open_id(ui.ctx(), id);
    }
    let state = id.with("menu");
    if !open {
        ui.data_mut(|d| d.remove::<Menu>(state));
    }
    let mut picked = None;
    egui::Popup::menu(&resp)
        .id(id)
        .width(width)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            Frame::NONE
                .fill(t.c.sidebar_bg)
                .stroke(Stroke::new(1.0, t.c.sidebar_border))
                .corner_radius(radius(8.0))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(|ui| {
            let mut menu = ui.data(|d| d.get_temp::<Menu>(state)).unwrap_or_default();
            picked = contents(ui, t, id, current, options, &mut menu);
            if picked.is_some() {
                ui.close();
            }
            ui.data_mut(|d| d.insert_temp(state, menu));
        });
    picked
}

fn contents(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    current: &str,
    options: &[(String, String)],
    menu: &mut Menu,
) -> Option<String> {
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let font = sans(13.0, Weight::Regular);
    let total = options.iter().filter(|(v, _)| !v.is_empty()).count();
    let (down, up, enter) = ui.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter),
        )
    });
    let (header, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    icons::paint(
        ui.painter(),
        egui::Rect::from_min_size(
            pos2(header.left() + 12.0, header.center().y - 7.0),
            Vec2::splat(14.0),
        ),
        "search",
        t.c.text_dim,
    );
    let field = egui::Rect::from_min_max(
        pos2(header.left() + 34.0, header.top() + 9.0),
        pos2(header.right() - 12.0, header.bottom() - 9.0),
    );
    let search = ui.put(
        field,
        TextEdit::singleline(&mut menu.query)
            .id(id.with("search"))
            .frame(Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(field.width())
            .font(font.clone())
            .text_color(t.c.text_primary)
            .hint_text(
                egui::RichText::new(tf(
                    "settings",
                    "models_backend_filter_placeholder",
                    &[("count", &total)],
                ))
                .font(font.clone())
                .color(t.c.text_dim),
            ),
    );
    search.request_focus();
    if search.changed() {
        menu.active = 0;
    }
    ui.advance_cursor_after_rect(header);
    ui.painter().hline(
        header.x_range(),
        header.bottom(),
        Stroke::new(1.0, t.c.divider),
    );
    let rows = visible(options, current, &menu.query);
    if down {
        menu.active += 1;
    }
    if up {
        menu.active = menu.active.saturating_sub(1);
    }
    menu.active = menu.active.min(rows.len().saturating_sub(1));
    let mut picked = None;
    if enter {
        picked = rows.get(menu.active).map(|&i| options[i].0.clone());
    }
    let moved = ui.input(|i| i.pointer.delta() != Vec2::ZERO);
    let note = |ui: &mut Ui, s: String| {
        ui.add_space(6.0);
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(s).size(12.0).color(t.c.text_dim));
        });
        ui.add_space(6.0);
    };
    egui::ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .max_height(240.0)
        .show(ui, |ui| {
            if rows.is_empty() {
                note(
                    ui,
                    tr("settings", "models_backend_filter_no_match").to_owned(),
                );
            }
            for (n, &i) in rows.iter().enumerate() {
                let (value, label) = &options[i];
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                if resp.hovered() && moved {
                    menu.active = n;
                }
                if n == menu.active {
                    ui.painter()
                        .rect_filled(r, radius(t.radii.sm), t.c.hover_bg);
                    if down || up {
                        ui.scroll_to_rect(r, None);
                    }
                }
                let g = truncated(ui, label, font.clone(), t.c.text_primary, r.width() - 40.0);
                ui.painter().galley(
                    pos2(r.left() + 12.0, r.center().y - g.size().y / 2.0),
                    g,
                    t.c.text_primary,
                );
                if value == current {
                    icons::paint(
                        ui.painter(),
                        egui::Rect::from_min_size(
                            pos2(r.right() - 24.0, r.center().y - 7.0),
                            Vec2::splat(14.0),
                        ),
                        "check",
                        t.c.accent_primary,
                    );
                }
                if resp.clicked() {
                    picked = Some(value.clone());
                }
            }
        });
    if !menu.query.trim().is_empty() {
        let shown = rows.iter().filter(|&&i| !options[i].0.is_empty()).count();
        note(
            ui,
            tf(
                "settings",
                "models_backend_filter_status",
                &[("shown", &shown), ("total", &total)],
            ),
        );
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Vec<(String, String)> {
        [("", "Auto"), ("a/opus", "Opus"), ("a/haiku", "Haiku")]
            .map(|(v, l)| (v.to_owned(), l.to_owned()))
            .into()
    }

    #[test]
    fn filtering_keeps_the_current_choice_visible() {
        let o = options();
        assert_eq!(visible(&o, "a/opus", ""), [0, 1, 2]);
        assert_eq!(visible(&o, "a/opus", "HAI"), [1, 2]);
        assert_eq!(visible(&o, "", "a/"), [0, 1, 2]);
        assert!(visible(&o, "gone", "zzz").is_empty());
    }

    #[test]
    fn arrows_and_enter_pick_from_the_filtered_list() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get("dark");
        let mut menu = Menu::default();
        let mut run = |events: Vec<egui::Event>| {
            let mut picked = None;
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                picked = contents(ui, &t, Id::unique("t"), "a/opus", &options(), &mut menu);
            });
            out.textures_delta.clear();
            picked
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        assert_eq!(run(Vec::new()), None);
        assert_eq!(run(vec![egui::Event::Text("haiku".into())]), None);
        assert_eq!(run(vec![key(Key::ArrowDown)]), None);
        assert_eq!(run(vec![key(Key::Enter)]).as_deref(), Some("a/haiku"));
    }
}
