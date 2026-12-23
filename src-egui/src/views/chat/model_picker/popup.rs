//! Searchable, independently expandable provider sections in the model picker.
use std::collections::HashSet;

use super::{PickerModel, format_context};
use crate::i18n::t as tr;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::{
    icons,
    primitives::{text_font, truncated},
};
use egui::{Align2, Frame, Id, Popup, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};

#[derive(Default, Clone)]
struct State {
    query: String,
    expanded: HashSet<String>,
}

struct Section<'a> {
    name: &'a str,
    primary: Vec<&'a PickerModel>,
    older: Vec<&'a PickerModel>,
}

fn selected(m: &PickerModel, current: Option<&PickerModel>) -> bool {
    current.is_some_and(|c| c.id == m.id && c.backend_id == m.backend_id)
}

/// Only search among offered models. Keep the selection visible even
/// when a query excludes it, unless the launch flag hides it outright.
fn sections<'a>(
    models: &'a [PickerModel],
    current: Option<&PickerModel>,
    query: &str,
    limited: bool,
) -> Vec<Section<'a>> {
    let mut result: Vec<Section<'a>> = Vec::new();
    let matches = |m: &PickerModel| {
        query.is_empty()
            || [&m.id, &m.label, &m.group]
                .into_iter()
                .any(|part| part.to_lowercase().contains(query))
    };
    let mut pinned = None;
    for m in models {
        if limited && m.context_tokens >= crate::claude_models::LONG {
            continue;
        }
        if !matches(m) {
            if selected(m, current) {
                pinned = Some(m);
            }
            continue;
        }
        if result.last().is_none_or(|s| s.name != m.group) {
            result.push(Section {
                name: &m.group,
                primary: Vec::new(),
                older: Vec::new(),
            });
        }
        result.last_mut().unwrap().add(m);
    }
    if let Some(m) = pinned {
        let mut s = if let Some(index) = result.iter().position(|s| s.name == m.group) {
            result.remove(index)
        } else {
            Section {
                name: &m.group,
                primary: Vec::new(),
                older: Vec::new(),
            }
        };
        if m.legacy {
            s.older.insert(0, m)
        } else {
            s.primary.insert(0, m)
        }
        result.insert(0, s);
    }
    result
}

impl<'a> Section<'a> {
    fn add(&mut self, m: &'a PickerModel) {
        if m.legacy {
            self.older.push(m)
        } else {
            self.primary.push(m)
        }
    }
}

fn list_id(cs: &str) -> Id {
    Id::unique(("composer-model-list", cs))
}

/// Open the chat's model list from elsewhere on screen.
pub(crate) fn open(ctx: &egui::Context, cs: &str) {
    ctx.data_mut(|d| d.insert_temp(list_id(cs).with("asked"), true));
    ctx.request_repaint();
}

pub(crate) fn show(
    cs: &str,
    resp: &Response,
    t: &ThemeTokens,
    models: &[PickerModel],
    current: Option<&PickerModel>,
) -> Option<PickerModel> {
    let ctx = &resp.ctx;
    let id = list_id(cs);
    let fresh = !Popup::is_id_open(ctx, id);
    // The click that asked would count as one outside the list.
    let asked = ctx.data(|d| d.get_temp::<bool>(id.with("asked"))).is_some();
    if asked && !ctx.input(|i| i.pointer.any_click()) {
        ctx.data_mut(|d| d.remove_temp::<bool>(id.with("asked")));
        Popup::open_id(ctx, id);
    } else if fresh && !resp.clicked() {
        return None;
    }
    let mut state = ctx
        .data_mut(|d| d.remove_temp::<State>(id))
        .unwrap_or_default();
    if fresh {
        state = State::default();
        if let Some(m) = current.filter(|m| m.legacy && m.available()) {
            state.expanded.insert(m.group.clone());
        }
    }
    let screen = ctx.content_rect();
    let width = (screen.width() - 24.).clamp(100., 440.);
    let max_h = (screen.height() * 0.7)
        .min(560.)
        .min(resp.rect.top() - screen.top() - 12.)
        .max(80.);
    let frame = Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.sidebar_border))
        .corner_radius(10)
        .shadow(t.shadow_lg.to_egui());
    let mut picked = None;
    // A labelled chip and its compact icon have different widget ids.
    // The menu and search field belong to the chat across both layouts.
    let left = resp
        .rect
        .left()
        .min(screen.right() - width - 12.)
        .max(screen.left() + 12.);
    let anchor = resp.rect.translate(vec2(left - resp.rect.left(), 0.));
    Popup::from_toggle_button_response(resp)
        .id(id)
        .anchor(anchor)
        .align(egui::RectAlign::TOP_START)
        .align_alternatives(&[])
        .gap(6.)
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .frame(frame)
        .show(|ui| {
            ui.set_width(width - 2.);
            // The area remembers the previous contents. A short search
            // must not become the maximum height on the next frame.
            ui.set_max_height(max_h - 2.);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (h, changed) = search(ui, t, id, &mut state.query, fresh);
            let query = state.query.trim().to_lowercase();
            let groups = sections(models, current, &query, *crate::claude_models::DISABLE_1M);
            let available = (max_h - h - 2.).max(34.);
            let mut scroll = egui::ScrollArea::vertical()
                .id_salt(id.with("choices"))
                .max_height(available)
                .min_scrolled_height(0.)
                .auto_shrink([false, true]);
            if fresh || changed {
                scroll = scroll.vertical_scroll_offset(0.);
            }

            scroll.show(ui, |ui| {
                Frame::NONE.inner_margin(6.).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if groups.is_empty() {
                        empty(ui, t);
                    }
                    for (i, s) in groups.into_iter().enumerate() {
                        heading(ui, t, s.name, i == 0);
                        for m in s.primary {
                            if row(ui, t, m, selected(m, current), fresh) {
                                picked = Some(m.clone());
                            }
                        }
                        if !s.older.is_empty() {
                            if query.is_empty()
                                && more(ui, t, state.expanded.contains(s.name))
                                && !state.expanded.remove(s.name)
                            {
                                state.expanded.insert(s.name.to_string());
                            }
                            if !query.is_empty() || state.expanded.contains(s.name) {
                                for m in s.older {
                                    if row(ui, t, m, selected(m, current), fresh) {
                                        picked = Some(m.clone());
                                    }
                                }
                            }
                        }
                        ui.add_space(4.);
                    }
                });
            });
            if picked.is_some() {
                ui.close();
            }
        });
    if Popup::is_id_open(ctx, id) {
        ctx.data_mut(|d| d.insert_temp(id, state));
    }
    picked
}

fn search(ui: &mut Ui, t: &ThemeTokens, id: Id, query: &mut String, fresh: bool) -> (f32, bool) {
    let clear = !query.is_empty();
    let h = if clear { 39. } else { 37. };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let c = &t.c;
    let cy = r.center().y - 0.5;
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 19., cy), Vec2::splat(14.)),
        "search",
        c.text_dim,
    );
    let field = Rect::from_min_max(
        pos2(r.left() + 34., cy - 9.),
        pos2(r.right() - if clear { 38. } else { 12. }, cy + 9.),
    );
    let edit = ui.place(
        field,
        egui::TextEdit::singleline(query)
            .id(id.with("search"))
            .margin(egui::Margin::ZERO)
            .frame(Frame::NONE)
            .align(egui::Align2::LEFT_CENTER)
            .font(sans(13., Weight::Regular))
            .text_color(c.text_primary)
            .hint_text(text_font(
                tr("chat", "model_picker_search_placeholder"),
                sans(13., Weight::Regular),
                c.text_dim,
            )),
    );
    let mut changed = edit.changed();
    if fresh {
        edit.request_focus();
    }
    if clear {
        let area = Rect::from_center_size(pos2(r.right() - 21., cy), Vec2::splat(18.));
        let b = ui
            .interact(area, id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tr("chat", "model_picker_clear_search"));
        if b.hovered() {
            ui.painter().rect_filled(area, 4., c.hover_bg);
        }
        icons::paint(
            ui.painter(),
            area.shrink(2.),
            "close",
            if b.hovered() {
                c.text_primary
            } else {
                c.text_dim
            },
        );
        if b.clicked() {
            query.clear();
            changed = true;
            edit.request_focus();
        }
    }
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1., c.divider));
    (h, changed)
}

fn heading(ui: &mut Ui, t: &ThemeTokens, name: &str, first: bool) {
    if first {
        ui.add_space(2.);
    } else {
        ui.add_space(6.);
        ui.painter().hline(
            ui.available_rect_before_wrap().x_range(),
            ui.cursor().top() + 0.5,
            Stroke::new(1., t.c.divider),
        );
        ui.add_space(9.);
    }
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
    let label = text_font(
        name.to_uppercase(),
        sans(10., Weight::Bold),
        t.c.accent_primary,
    )
    .extra_letter_spacing(0.8);
    let g = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (r.width() - 20.).max(1.),
        egui::TextStyle::Body,
    );
    ui.painter().galley(
        pos2(r.left() + 10., r.center().y - 1. - g.size().y / 2.),
        g,
        t.c.accent_primary,
    );
}

fn more(ui: &mut Ui, t: &ThemeTokens, expanded: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6., t.c.hover_bg);
    }
    let color = if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_dim
    };
    ui.painter().text(
        r.left_center() + vec2(22., 0.),
        Align2::LEFT_CENTER,
        tr("chat", "more_models"),
        sans(12., Weight::Regular),
        color,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.right_center() - vec2(17., 0.), Vec2::splat(14.)),
        if expanded {
            "chevron-down"
        } else {
            "chevron-right"
        },
        t.c.text_dim,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn row(ui: &mut Ui, t: &ThemeTokens, m: &PickerModel, selected: bool, fresh: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    if selected && fresh {
        resp.scroll_to_me_animation(None, egui::style::ScrollAnimation::none());
    }
    if !ui.is_rect_visible(r) {
        return false;
    }
    let c = &t.c;
    if selected || resp.hovered() {
        let bg = if !selected {
            c.hover_bg
        } else if resp.hovered() {
            c.accent_bg_strong
        } else {
            c.selected_bg
        };
        ui.painter().rect_filled(r, 6., bg);
    }
    let color = if selected {
        c.accent_primary
    } else {
        c.text_primary
    };
    let p = ui.painter();
    p.circle_filled(r.left_center() + vec2(13., 0.), 3., c.accent_primary);
    let mut end = r.right() - 10.;
    let cy = r.center().y;
    if selected {
        icons::paint(
            p,
            Rect::from_center_size(pos2(end - 6., cy), Vec2::splat(12.)),
            "check",
            color,
        );
        end -= 24.;
    }
    let cost = m.extra_usage();
    let over_cost = cost
        && resp.hovered()
        && ui
            .ctx()
            .pointer_hover_pos()
            .is_some_and(|pos| pos.x >= end - 18. && pos.x <= end + 3.);
    if cost {
        icons::paint(
            p,
            Rect::from_center_size(pos2(end - 7., cy - 1.), Vec2::splat(14.)),
            "cost",
            c.text_dim,
        );
        end -= 22.;
    }
    if m.legacy && m.backend_id.is_some() {
        let badge = truncated(
            ui,
            &m.group,
            sans(11., Weight::Regular),
            c.text_dim,
            r.width() * 0.35,
        );
        end -= badge.size().x;
        p.galley(pos2(end, cy - badge.size().y / 2.), badge, c.text_dim);
        end -= 8.;
    }
    let label = truncated(
        ui,
        &m.label,
        sans(13., Weight::Regular),
        color,
        end - r.left() - 24.,
    );
    p.galley(pos2(r.left() + 24., cy - label.size().y / 2.), label, color);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if over_cost {
        resp.on_hover_text(tr("chat", "mcp_extra_usage_tip"))
            .clicked()
    } else {
        resp.on_hover_ui(|ui| {
            ui.label(format!("{} · {}", m.id, format_context(m.context_tokens)));
        })
        .clicked()
    }
}

fn empty(ui: &mut Ui, t: &ThemeTokens) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 94.), Sense::hover());
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.center() - vec2(0., 12.), Vec2::splat(16.)),
        "search-none",
        t.c.text_dim,
    );
    ui.painter().text(
        r.center() + vec2(0., 11.),
        Align2::CENTER_CENTER,
        tr("chat", "model_picker_no_results"),
        sans(12., Weight::Regular),
        t.c.text_dim,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clearing_search_and_expanding_can_grow_a_previously_small_popup() {
        let ctx = egui::Context::default();
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let models = super::super::claude_models();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(900., 900.));
        let render = |query: &str, expand: bool| {
            let mut bounds = Rect::NOTHING;
            for _ in 0..3 {
                let mut frame = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        let r = Rect::from_min_size(pos2(50., 850.), vec2(100., 28.));
                        let button = ui.interact(r, Id::unique("test-model"), Sense::click());
                        let id = list_id("cs");
                        Popup::open_id(&ctx, id);
                        let mut state = State {
                            query: query.to_owned(),
                            ..Default::default()
                        };
                        if expand {
                            state.expanded.insert("Claude Code".into());
                        }
                        ctx.data_mut(|d| d.insert_temp(id, state));
                        show("cs", &button, &t, &models, models.first());
                        bounds = ctx.memory(|m| m.area_rect(id)).unwrap();
                    },
                );
                frame.textures_delta.clear();
            }
            bounds
        };
        if *crate::claude_models::DISABLE_1M {
            assert_eq!(render("4.6", false).size(), vec2(440., 153.));
            return;
        }
        let short = render("no such model", false);
        assert_eq!(render("4.6", false).size(), vec2(440., 255.));
        let cleared = render("", false);
        let expanded = render("", true);
        assert_eq!(
            cleared.size(),
            vec2(440., 253.),
            "{short:?} {cleared:?} {expanded:?}"
        );
        assert_eq!(expanded.size(), vec2(440., 560.));
        assert_eq!(expanded.bottom(), 844.);
        assert!(short.height() < cleared.height());
        assert_eq!(render("", false).size(), cleared.size());
    }

    #[test]
    fn search_matches_hidden_rows_but_never_exposes_disabled_context() {
        let models = super::super::claude_models();
        let rows = sections(&models, models.first(), "4.6", false);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].primary[0].id, "opus");
        assert_eq!(rows[0].older.len(), 4);
        let filtered = sections(&models, models.first(), "4.6", true);
        assert!(filtered[0].primary.is_empty());
        assert_eq!(filtered[0].older.len(), 2);
        assert!(sections(&models, models.first(), "no match", true).is_empty());
        let keep = sections(&models, models.last(), "nothing", false);
        assert_eq!(keep[0].older[0].id, "claude-haiku-3-5");
        assert_eq!(
            sections(&models, None, "claude code", false)[0]
                .primary
                .len(),
            4
        );
    }
}
