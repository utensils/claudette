//! Endpoint tabs. Keep the add action fixed even with many long names.
use super::{
    backend_cards::commit,
    kit::{self, s_t},
    models_logic,
};
use crate::backend::settings::agents::backends::DEFAULT_OPENAI_API_LABEL;
use crate::state::AppState;
use crate::theme::fonts::{Weight, sans};
use crate::ui::{
    primitives::{icon_button_sized, truncated},
    tab_strip::{Strip, Tabs},
};
use crate::views::Cx;
use crate::views::settings::widgets;
use claudette::agent_backend::AgentBackendConfig;
use egui::{Color32, EventFilter, Id, Key, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};

#[derive(Debug)]
pub(super) struct Rename {
    name: String,
    focus: bool,
}

const HEIGHT: f32 = 32.;
const GAP: f32 = 4.;

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    eps: &[AgentBackendConfig],
    sel: &AgentBackendConfig,
    can_add: bool,
) {
    let e = &mut s.settings_ui.agents.models.endpoints;
    let t = cx.t;
    kit::text(
        ui,
        s_t("models_backend_api_endpoints"),
        13.,
        Weight::Medium,
        t.c.text_primary,
    );
    ui.add_space(8.);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let reserve = if can_add && !e.adding { 30. } else { 0. };
    let display = models_logic::distinct_labels(eps);
    let mut ids = Vec::with_capacity(eps.len() + 1);
    let mut labels = Vec::with_capacity(eps.len() + 1);
    let mut active = None;
    for b in eps {
        if !e.adding && b.id == sel.id {
            active = Some(labels.len());
        }
        ids.push(Id::unique(("endpoint-tab", &b.id)));
        labels.push(display.get(&b.id).unwrap_or(&b.label).as_str());
    }
    if e.adding {
        active = Some(labels.len());
        ids.push(Id::unique("new-endpoint-tab"));
        labels.push(s_t("models_endpoint_new_tab"));
    }
    let max_tab = (bar.width() - reserve - 2. * crate::ui::tab_strip::EDGE - 8.).clamp(54., 220.);
    let text = labels
        .iter()
        .map(|label| {
            truncated(
                ui,
                label,
                sans(13., Weight::Regular),
                Color32::PLACEHOLDER,
                max_tab - 36.,
            )
        })
        .collect::<Vec<_>>();
    let widths = text
        .iter()
        .enumerate()
        .map(|(i, g)| {
            if active == Some(i) && e.renaming.is_some() {
                160.
            } else {
                g.size().x.ceil()
                    + if i >= eps.len() {
                        16.
                    } else if active == Some(i) {
                        36.
                    } else {
                        28.
                    }
            }
            .min(max_tab)
        })
        .collect::<Vec<_>>();
    let strip = Strip::layout(
        ui,
        t,
        bar.shrink2(vec2(4., 0.)),
        Tabs {
            scroll_id: Id::unique("endpoint-tabs"),
            ids,
            active,
            widths: &widths,
            gap: GAP,
            height: HEIGHT,
            reserve,
        },
    );
    ui.painter().hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1., t.c.divider),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(strip.viewport));
    child.shrink_clip_rect(strip.viewport);
    let mut x = strip.x;
    let mut save = None;
    let mut selected = strip.select;
    for (i, g) in text.into_iter().enumerate() {
        let rect = Rect::from_min_size(pos2(x, bar.top()), vec2(widths[i], HEIGHT));
        x += widths[i] + GAP;
        let on = active == Some(i);
        if on {
            child.painter().hline(
                rect.x_range(),
                rect.bottom() - 1.,
                Stroke::new(2., t.c.text_primary),
            );
            if let Some(edit) = &mut e.renaming {
                let mut field = child.new_child(UiBuilder::new().max_rect(rect));
                let resp = widgets::text_field(
                    &mut field,
                    t,
                    Id::unique(("endpoint-rename", &sel.id)),
                    &mut edit.name,
                    DEFAULT_OPENAI_API_LABEL,
                    rect.width(),
                );
                crate::views::settings::a11y::label(
                    ui.ctx(),
                    resp.id,
                    s_t("models_backend_rename"),
                );
                if edit.focus {
                    resp.request_focus();
                    let mut state =
                        egui::TextEdit::load_state(ui.ctx(), resp.id).unwrap_or_default();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(edit.name.chars().count()),
                        )));
                    state.store(ui.ctx(), resp.id);
                    edit.focus = false;
                } else if ui.input(|input| input.key_pressed(Key::Escape)) {
                    e.renaming = None;
                } else if resp.lost_focus() || ui.input(|input| input.key_pressed(Key::Enter)) {
                    let name = edit.name.trim();
                    let label = if name.is_empty() {
                        DEFAULT_OPENAI_API_LABEL
                    } else {
                        name
                    };
                    if label != sel.label {
                        save = Some(label.to_owned());
                    }
                    e.renaming = None;
                }
                continue;
            }
        }
        let resp = child
            .interact(rect, strip.ids[i], Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.has_focus() {
            child.memory_mut(|m| {
                m.set_focus_lock_filter(
                    resp.id,
                    EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            if !resp.hovered() {
                child.painter().rect_stroke(
                    rect.shrink(2.),
                    4.,
                    Stroke::new(1., t.c.focus_ring),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let color = if on || resp.hovered() {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let mut start = rect.left() + 8.;
        if let Some(b) = eps.get(i) {
            let center = pos2(start + 3., rect.center().y - 1.);
            if b.enabled {
                child.painter().circle_filled(center, 3., color);
            } else {
                child
                    .painter()
                    .circle_stroke(center, 2.5, Stroke::new(1., t.c.text_dim));
            }
            start += if on { 16. } else { 12. };
            let rename = s_t("models_backend_rename");
            if on {
                crate::views::settings::a11y::selectable(
                    &resp,
                    &format!("{}: {rename}", b.label),
                    true,
                );
            } else {
                crate::views::settings::a11y::selectable(&resp, labels[i], false);
            }
            if resp.clicked() {
                if on {
                    e.renaming = Some(Rename {
                        name: b.label.clone(),
                        focus: true,
                    });
                } else {
                    selected = Some(i);
                }
                resp.request_focus();
            }
        }
        if on && i < eps.len() {
            resp.on_hover_text(s_t("models_backend_rename"));
        } else if g.elided {
            resp.on_hover_text(labels[i]);
        }
        child.painter().galley(
            pos2(start, rect.center().y - 1. - g.size().y / 2.),
            g,
            color,
        );
    }
    if let Some(index) = selected
        && let Some(b) = eps.get(index)
    {
        e.selected = Some(b.id.clone());
        e.adding = false;
        e.renaming = None;
    }
    if reserve > 0. {
        let button =
            Rect::from_center_size(pos2(bar.right() - 13., bar.center().y), vec2(26., 26.));
        let mut plus = ui.new_child(UiBuilder::new().max_rect(button));
        if icon_button_sized(
            &mut plus,
            t,
            "add",
            s_t("models_endpoint_add_button"),
            false,
            16.,
            5.,
        )
        .clicked()
        {
            e.adding = true;
            e.renaming = None;
        }
    }
    if let Some(label) = save {
        commit(s, &sel.id, |d| d.label = label);
    }
    ui.add_space(8.);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{self, ThemeRegistry};

    #[test]
    fn active_endpoint_and_add_button_fit_after_resize_and_keyboard_navigation() {
        let ctx = egui::Context::default();
        let themes = ThemeRegistry::load();
        ctx.set_fonts(theme::fonts::definitions());
        let cx = Cx {
            t: &themes.get(theme::DEFAULT_LIGHT),
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: true,
                left_sidebar_open: true,
                zoom: 1.,
            },
            themes: &themes,
            appearance: &theme::Appearance::default(),
            db_path: std::path::Path::new(""),
            version: "test",
        };
        let eps = (0..8)
            .map(|i| {
                let mut b =
                    models_logic::build_api_endpoint(&format!("http://127.0.0.1:900{i}"), &[]);
                b.label = format!("Endpoint {i} – long name for testing");
                b
            })
            .collect::<Vec<_>>();
        let mut state = AppState::default();
        state.settings_ui.agents.models.endpoints.selected = Some(eps[7].id.clone());
        let mut frame = |w: f32, key: Option<Key>, sel: usize| {
            let events = key
                .into_iter()
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .collect();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 240.))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(ui, &mut state, &cx, &eps, &eps[sel], true);
                    assert!(ui.min_rect().right() <= w + 0.5);
                },
            );
            out.textures_delta.clear();
            if key.is_some() {
                return state.settings_ui.agents.models.endpoints.selected.clone();
            }
            let tab = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.job.text == eps[sel].label => {
                        Some((s.clip_rect, text.pos, text.galley.size()))
                    }
                    _ => None,
                })
                .expect("active tab");
            assert!(tab.1.x >= tab.0.left() - 0.5 && tab.1.x + tab.2.x <= tab.0.right() + 0.5);
            assert!(tab.0.right() <= w - 26.);
            state.settings_ui.agents.models.endpoints.selected.clone()
        };
        for w in [760., 256., 175., 740.] {
            frame(w, None, 7);
        }
        ctx.memory_mut(|m| m.request_focus(Id::unique(("endpoint-tab", &eps[7].id))));
        assert_eq!(frame(256., Some(Key::Home), 7), Some(eps[0].id.clone()));
        frame(256., None, 0);
    }
}
