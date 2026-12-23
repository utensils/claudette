//! The repository icon and its picker: the stored value is a
//! Lucide icon name from the picker's curated list, saved to
//! `repositories.icon`, and drawn from
//! `ui::lucide`. Any other stored value renders as the
//! text itself, or the generic repository glyph for a Lucide-looking name
//! that is not bundled.

use egui::{Color32, Painter, Rect, Sense, Ui, vec2};

use crate::i18n::t;
use crate::theme::fonts::{Weight, sans};
use crate::ui::lucide;

/// A value that looks like a Lucide name (`kebab-case` ASCII).
fn looks_like_lucide(icon: &str) -> bool {
    let k = icon.trim();
    !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The picker grid: the curated names matching `query` (substring).
pub fn filter(query: &str) -> Vec<&'static str> {
    let q = query.trim().to_lowercase();
    lucide::icons()
        .map(|(n, _)| n)
        .filter(|n| q.is_empty() || n.contains(&q))
        .collect()
}

/// Draw `icon` into `rect`.
pub fn paint(painter: &Painter, rect: Rect, icon: &str, color: Color32) {
    if let Some((_, data)) = lucide::find(icon) {
        lucide::paint(painter, rect, data, color);
    } else if looks_like_lucide(icon) {
        crate::ui::icons::paint(painter, rect, "repository", color);
    } else {
        let text: String = icon.trim().chars().take(2).collect();
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            text,
            sans(rect.height() * 0.8, Weight::Regular),
            color,
        );
    }
}

/// Content width of the popover.
const WIDTH: f32 = 261.0;

/// One icon button in its grid column.
fn tile(
    ui: &mut Ui,
    t_: &crate::theme::ThemeTokens,
    name: &str,
    column: f32,
    selected: bool,
) -> Option<String> {
    let (slot, _) = ui.allocate_exact_size(vec2(column, 32.0), Sense::hover());
    let r = Rect::from_min_size(slot.min, vec2(32.0, 32.0));
    let resp = ui.interact(r, ui.scope_id().with(name), Sense::click());
    if !ui.is_rect_visible(r) {
        return None;
    }
    if selected {
        ui.painter().rect(
            r,
            4.0,
            t_.c.selected_bg,
            egui::Stroke::new(1.0, t_.c.text_dim),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_filled(r, 4.0, t_.c.hover_bg);
    }
    paint(
        ui.painter(),
        Rect::from_center_size(r.center(), vec2(16.0, 16.0)),
        name,
        if selected || resp.hovered() {
            t_.c.text_primary
        } else {
            t_.c.text_muted
        },
    );
    resp.on_hover_text(name).clicked().then(|| name.to_owned())
}

/// Preview + Clear, search, then the grid. Returns the new
/// value (`Some("")` clears) when one is picked.
pub fn picker(ui: &mut Ui, cx: &crate::views::Cx, current: &str) -> Option<String> {
    let t_ = cx.t;
    let search_id = egui::Id::unique("repo-icon-search");
    let mut search = ui
        .data_mut(|d| d.get_temp::<String>(search_id))
        .unwrap_or_default();
    let mut out = None;
    // The popover's content.
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        ui.painter().rect(
            r,
            6.0,
            t_.c.selected_bg,
            egui::Stroke::new(1.0, t_.c.divider),
            egui::StrokeKind::Inside,
        );
        if !current.is_empty() {
            paint(
                ui.painter(),
                Rect::from_center_size(r.center(), vec2(18.0, 18.0)),
                current,
                t_.c.text_primary,
            );
        }
        let label = if current.is_empty() {
            t("modals", "icon_picker_none")
        } else {
            current
        };
        ui.label(
            egui::RichText::new(label)
                .font(sans(12.0, Weight::Regular))
                .color(t_.c.text_dim),
        );
        if !current.is_empty()
            && crate::views::settings::widgets::ghost_button(
                ui,
                t_,
                t("modals", "icon_picker_clear"),
            )
            .clicked()
        {
            out = Some(String::new());
        }
    });
    crate::views::settings::widgets::text_field(
        ui,
        t_,
        egui::Id::unique("repo-icon-search-field"),
        &mut search,
        t("modals", "icon_picker_search_placeholder"),
        WIDTH,
    );
    let names = filter(&search);
    egui::Frame::NONE
        .fill(t_.c.chat_input_bg)
        .stroke(egui::Stroke::new(1.0, t_.c.divider))
        .corner_radius(6)
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            ui.set_width(WIDTH - 10.0);
            if names.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new(t("modals", "icon_picker_empty"))
                            .font(sans(12.0, Weight::Regular))
                            .color(t_.c.text_dim),
                    );
                    ui.add_space(12.0);
                });
                return;
            }
            egui::ScrollArea::vertical()
                .max_height(170.0)
                .min_scrolled_height(170.0)
                .id_salt("repo-icon-grid")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
                    // As many 32px columns as fit, sharing the width.
                    let avail = ui.available_width();
                    let columns = ((avail + 2.0) / 34.0).floor().max(1.0);
                    let cell = (avail - 2.0 * (columns - 1.0)) / columns;
                    for row in names.chunks(columns as usize) {
                        ui.horizontal(|ui| {
                            for &name in row {
                                if let Some(pick) = tile(ui, t_, name, cell, name == current) {
                                    out = Some(pick);
                                }
                            }
                        });
                    }
                });
        });
    ui.data_mut(|d| d.insert_temp(search_id, search));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curated_name_has_a_drawing_and_is_unique() {
        let picker: Vec<&str> = include_str!("../../../../../assets/icons/curated.txt")
            .lines()
            .collect();
        let mut seen = std::collections::HashSet::new();
        for name in filter("") {
            assert!(picker.contains(&name), "{name} is not curated");
            assert!(lucide::find(name).is_some(), "{name}");
            assert!(seen.insert(name), "duplicate {name}");
        }
    }

    #[test]
    fn lookup_and_search() {
        assert!(lucide::find("git-branch").is_some());
        assert!(lucide::find(" Folder ").is_some());
        assert!(lucide::find("not-an-icon").is_none());
        assert!(looks_like_lucide("not-an-icon"));
        assert!(!looks_like_lucide("🚀"));
        let git = filter("git-pull");
        assert_eq!(
            git,
            [
                "git-pull-request",
                "git-pull-request-closed",
                "git-pull-request-draft"
            ]
        );
        assert_eq!(filter("").len(), lucide::icons().count());
        assert!(filter("zzz").is_empty());
    }
}
