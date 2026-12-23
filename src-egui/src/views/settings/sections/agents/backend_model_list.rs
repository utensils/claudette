//! `BackendModelList`: the endpoint card's model checklist (which models
//! reach the chat picker, plus custom ids).

use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{Button, radius};
use claudette::agent_backend::AgentBackendConfig;
use egui::{Align, Align2, Frame, Id, Sense, Stroke, Ui, pos2, vec2};

use super::backend_cards::commit;
use super::kit::{self, s_t};
use super::models_logic as logic;
use crate::i18n::tf;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::widgets;

/// `BackendModelList`: which endpoint models reach the chat picker, plus
/// custom ids.
pub(super) fn model_list(ui: &mut Ui, s: &mut AppState, cx: &Cx, id: &str) {
    let t_ = cx.t;
    let Some(card) = s.settings_ui.agents.models.cards.get_mut(id) else {
        return;
    };
    let rows = logic::model_rows(&card.draft);
    let shown = rows.iter().filter(|r| r.selected).count();
    ui.add_space(4.);
    ui.horizontal(|ui| {
        kit::text_inline_colored(ui, s_t("models_backend_models"), t_.c.text_dim);
        if !rows.is_empty() {
            let count = tf(
                "settings",
                "models_backend_list_count",
                &[("shown", &shown), ("total", &rows.len())],
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                kit::inline_status(ui, t_, &count, Some(t_.c.text_dim))
            });
        }
    });
    ui.add_space(4.);
    let mut change: Option<AgentBackendConfig> = None;
    let mut d = card.draft.clone();
    Frame::NONE
        .fill(t_.c.chat_input_bg)
        .stroke(Stroke::new(1., t_.c.divider))
        .corner_radius(radius(t_.radii.md))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !rows.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ph = tf(
                        "settings",
                        "models_backend_filter_placeholder",
                        &[("count", &rows.len())],
                    );
                    widgets::text_field(
                        ui,
                        t_,
                        Id::unique(("model-filter", id)),
                        &mut card.model_query,
                        &ph,
                        220.0_f32.min(ui.max_rect().width()),
                    );
                    if widgets::filter_chip(
                        ui,
                        t_,
                        s_t("models_backend_list_selected_only"),
                        None,
                        card.selected_only,
                    )
                    .clicked()
                    {
                        card.selected_only = !card.selected_only;
                    }
                    let filtered = logic::filter_rows(&rows, &card.model_query, card.selected_only);
                    let can_select = filtered.iter().any(|r| !r.selected);
                    let can_hide = filtered.iter().any(|r| r.selected && !r.is_default);
                    let visible: Vec<_> = filtered.into_iter().map(|r| r.id).collect();
                    if Button::ghost(s_t("models_backend_list_select_all"))
                        .small()
                        .enabled(can_select)
                        .show(ui, t_)
                        .clicked()
                    {
                        d.hidden_models = logic::set_models_selected(&d, &visible, true);
                        change = Some(d.clone());
                    }
                    if Button::ghost(s_t("models_backend_list_select_none"))
                        .small()
                        .enabled(can_hide)
                        .show(ui, t_)
                        .clicked()
                    {
                        d.hidden_models = logic::set_models_selected(&d, &visible, false);
                        change = Some(d.clone());
                    }
                });
            }
            let visible = logic::filter_rows(&rows, &card.model_query, card.selected_only);
            if !rows.is_empty() {
                ui.add_space(6.);
                super::models::divider(ui, cx);
            }
            if visible.is_empty() {
                let k = if rows.is_empty() {
                    "models_backend_list_empty"
                } else {
                    "models_backend_filter_no_match"
                };
                let g = widgets::galley_wrapped(
                    ui,
                    s_t(k),
                    sans(12., Weight::Regular),
                    t_.c.text_dim,
                    (ui.available_width() - 32.).max(1.),
                    19.,
                );
                let (r, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), g.size().y + 48.),
                    Sense::hover(),
                );
                let top = r.center() - g.size() * 0.5;
                ui.painter().galley(top, g, t_.c.text_dim);
            } else {
                egui::ScrollArea::vertical()
                    .id_salt(("model-rows", id))
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for r in &visible {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let mut toggled = false;
                                let boxed = ui.scope(|ui| {
                                    toggled =
                                        kit::checkbox(ui, t_, r.selected, &r.label, !r.is_default);
                                });
                                if r.is_default {
                                    boxed
                                        .response
                                        .on_hover_text(s_t("models_backend_list_default_hint"));
                                }
                                if toggled {
                                    d.hidden_models = logic::set_models_selected(
                                        &d,
                                        std::slice::from_ref(&r.id),
                                        !r.selected,
                                    );
                                    change = Some(d.clone());
                                }
                                if r.is_default {
                                    kit::inline_status(
                                        ui,
                                        t_,
                                        s_t("models_backend_list_default_badge"),
                                        Some(t_.c.text_dim),
                                    );
                                }
                                if r.custom {
                                    kit::inline_status(
                                        ui,
                                        t_,
                                        s_t("models_backend_list_custom_badge"),
                                        Some(t_.c.text_dim),
                                    );
                                    let tip = tf(
                                        "settings",
                                        "models_backend_list_remove",
                                        &[("id", &r.id)],
                                    );
                                    if crate::ui::primitives::icon_button(
                                        ui, t_, "close", &tip, false,
                                    )
                                    .clicked()
                                    {
                                        logic::remove_custom_model(&mut d, &r.id);
                                        change = Some(d.clone());
                                    }
                                }
                            });
                        }
                    });
            }
            super::models::divider(ui, cx);
            Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match card.add_ids.as_mut() {
                        None => {
                            let hint = s_t("models_backend_list_add_hint");
                            let w = ui.available_width();
                            let g = widgets::galley(
                                ui,
                                hint,
                                sans(11., Weight::Regular),
                                t_.c.text_dim,
                            );
                            let room = kit::icon_btn_width(
                                ui,
                                Some("add"),
                                s_t("models_backend_list_add"),
                            ) + g.size().x
                                + 8.;
                            ui.horizontal(|ui| {
                                let b = Button::ghost(s_t("models_backend_list_add"))
                                    .small()
                                    .icon("add")
                                    .show(ui, t_);
                                if b.clicked() {
                                    card.add_ids = Some(String::new());
                                }
                                if room <= w {
                                    let p = pos2(ui.max_rect().right(), b.rect.center().y);
                                    ui.painter().galley(
                                        Align2::RIGHT_CENTER.anchor_size(p, g.size()).min,
                                        g,
                                        t_.c.text_dim,
                                    );
                                } else {
                                    b.on_hover_text(hint);
                                }
                            });
                        }
                        Some(buf) => {
                            let mut done = false;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let r = widgets::text_field(
                                    ui,
                                    t_,
                                    Id::unique(("model-add", id)),
                                    buf,
                                    s_t("models_backend_list_add_placeholder"),
                                    260.0_f32.min(ui.max_rect().width()),
                                );
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if (kit::button(
                                    ui,
                                    t_,
                                    s_t("models_backend_list_add_submit"),
                                    !buf.trim().is_empty(),
                                )
                                .clicked()
                                    || enter)
                                    && !buf.trim().is_empty()
                                {
                                    logic::add_custom_models(&mut d, buf);
                                    change = Some(d.clone());
                                    buf.clear();
                                }
                                done = widgets::ghost_button(
                                    ui,
                                    t_,
                                    s_t("models_backend_list_add_done"),
                                )
                                .clicked();
                            });
                            if done {
                                card.add_ids = None;
                            }
                        }
                    }
                });
        });
    if let Some(next) = change {
        commit(s, id, |draft| *draft = next);
    }
}

// ---------------------------------------------------------------- endpoints
