//! The settings sidebar: "Back to app", then the
//! grouped sections with modified counts, and the repositories under
//! "Git and branches".

use std::collections::HashMap;

use egui::{CursorIcon, Id, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use super::SettingsAction;
use super::registry::{Group, REPO_SECTION_PREFIX, sections_in_group};
use super::sections::agents::repo_icon;
use super::widgets::galley;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{radius, truncated};

/// Nav width, border included.
pub const NAV_W: f32 = 248.0;
/// 42px above the header on macOS; 12px elsewhere.
fn header_top(mac: bool) -> f32 {
    if mac { 42.0 } else { 12.0 }
}

/// One 32px nav button; returns clicked.
#[allow(clippy::too_many_arguments)]
fn item(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: &str,
    label: &str,
    active: bool,
    count: usize,
    indent: f32,
    icon: Option<&str>,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let name = if count > 0 {
        let modified = crate::i18n::tf("settings", "nav_modified_count_aria", &[("count", &count)]);
        format!("{label}, {modified}")
    } else {
        label.to_string()
    };
    super::a11y::selectable(&resp, &name, active);
    let p = ui.painter();
    let (bg, fg) = if active {
        (Some(t.c.selected_bg), t.c.text_primary)
    } else if resp.hovered() {
        (Some(t.c.hover_bg), t.c.text_primary)
    } else {
        (None, t.c.text_muted)
    };
    if let Some(bg) = bg {
        p.rect_filled(rect, radius(t.radii.md), bg);
    }
    let font = if active {
        sans(13.0, Weight::Medium)
    } else {
        sans(13.0, Weight::Regular)
    };
    let count_g = (count > 0).then(|| {
        galley(
            ui,
            &count.to_string(),
            mono(11.0, Weight::Regular),
            t.c.text_muted,
        )
    });
    let count_w = count_g.as_ref().map_or(0.0, |g| g.size().x + 8.0);
    let mut left = rect.left() + indent;
    if let Some(icon) = icon.filter(|i| !i.is_empty()) {
        // An 18px slot, then the row's 8px gap.
        let slot = Rect::from_center_size(pos2(left + 9.0, rect.center().y), vec2(14.0, 14.0));
        repo_icon::paint(p, slot, icon, fg);
        left += 26.0;
    }
    let name_w = rect.right() - 12.0 - count_w - left;
    let g = truncated(ui, label, font, fg, name_w);
    let resp = if g.elided {
        resp.on_hover_text(label)
    } else {
        resp
    };
    let y = rect.center().y - g.size().y / 2.0;
    p.galley(pos2(left, y), g, fg);
    if let Some(cg) = count_g {
        let y = rect.center().y - cg.size().y / 2.0;
        p.galley(
            pos2(rect.right() - 12.0 - cg.size().x, y),
            cg,
            t.c.text_muted,
        );
    }
    // Reveal a deep-linked section once. Repeating this on every frame
    // would fight manual scrolling away from the selection.
    if active {
        let key = ui.scope_id().with("revealed-section");
        let changed = ui.data_mut(|d| {
            if d.get_temp::<String>(key).as_deref() == Some(id) {
                return false;
            }
            d.insert_temp(key, id.to_owned());
            true
        });
        if changed {
            resp.scroll_to_me(None);
        }
    }
    resp.clicked()
}

fn caption_label(ui: &mut Ui, _t: &ThemeTokens, s: &str, color: egui::Color32, top: f32) {
    // Group labels pad 0 12px 4px, sub-labels 4px 12px 0.
    let h = 16.0;
    ui.add_space(top);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let g = truncated(ui, s, Type::Caption.font(), color, rect.width() - 24.0);
    let y = rect.center().y - g.size().y / 2.0;
    ui.painter().galley(pos2(rect.left() + 12.0, y), g, color);
}

pub fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    rect: Rect,
    mac: bool,
    counts: &HashMap<&'static str, usize>,
) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, t.c.sidebar_bg);
    p.vline(
        rect.right() - 0.5,
        rect.y_range(),
        Stroke::new(1.0, t.c.sidebar_border),
    );
    let inner = Rect::from_min_max(rect.min, pos2(rect.right() - 1.0, rect.bottom()));
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    ui.set_clip_rect(inner);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    super::a11y::group(&ui, crate::i18n::t("settings", "settings_title"));

    // Header: back link.
    ui.add_space(header_top(mac));
    let back_rect = Rect::from_min_size(
        pos2(inner.left() + 8.0, inner.top() + header_top(mac)),
        vec2(inner.width() - 16.0, 32.0),
    );
    ui.allocate_rect(back_rect, Sense::hover());
    let back = ui
        .interact(back_rect, Id::unique("settings-back"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let fg = if back.hovered() {
        ui.painter()
            .rect_filled(back_rect, radius(t.radii.md), t.c.hover_bg);
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    let icon = Rect::from_min_size(
        pos2(back_rect.left() + 12.0, back_rect.center().y - 7.0),
        vec2(14.0, 14.0),
    );
    crate::ui::icons::paint(ui.painter(), icon, "arrow-left", fg);
    let g = truncated(
        &ui,
        tr("common", "back_to_app"),
        sans(13.0, Weight::Regular),
        fg,
        back_rect.right() - icon.right() - 16.0,
    );
    let y = back_rect.center().y - g.size().y / 2.0;
    ui.painter().galley(pos2(icon.right() + 8.0, y), g, fg);
    if back.clicked() {
        s.act(Action::OpenSettings);
    }
    ui.add_space(8.0);

    let active = s.settings_ui.section.clone();
    let repos: Vec<(String, String, Option<String>)> = s
        .repos
        .iter()
        .map(|r| (r.id.clone(), r.name.clone(), r.icon.clone()))
        .collect();
    let mut open: Option<String> = None;
    ScrollArea::vertical()
        .id_salt("settings-nav")
        .auto_shrink([false, false])
        .show(&mut ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 8,
                    right: 8,
                    top: 8,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    for (gi, group) in Group::ALL.into_iter().enumerate() {
                        if gi > 0 {
                            ui.add_space(16.0);
                        }
                        caption_label(
                            ui,
                            t,
                            tr("settings", group.label_key()),
                            t.c.text_muted,
                            0.0,
                        );
                        ui.add_space(4.0 + 1.0);
                        for (si, sec) in sections_in_group(group).enumerate() {
                            if si > 0 {
                                ui.add_space(1.0);
                            }
                            let label = tr("settings", sec.label_key);
                            let count = counts.get(sec.id).copied().unwrap_or(0);
                            if item(ui, t, sec.id, label, active == sec.id, count, 12.0, None) {
                                open = Some(sec.id.to_string());
                            }
                            if sec.id == "git" && !repos.is_empty() {
                                ui.add_space(1.0);
                                caption_label(
                                    ui,
                                    t,
                                    tr("settings", "group_repositories"),
                                    t.c.text_dim,
                                    4.0,
                                );
                                for (id, name, icon) in &repos {
                                    ui.add_space(1.0);
                                    let sid = format!("{REPO_SECTION_PREFIX}{id}");
                                    let icon = icon.as_deref();
                                    if item(ui, t, &sid, name, active == sid, 0, 20.0, icon) {
                                        open = Some(sid);
                                    }
                                }
                            }
                        }
                    }
                });
        });
    if let Some(id) = open {
        s.act(Action::Settings(SettingsAction::Open(id)));
    }
}
