//! Agents › New chat defaults (`ModelSettings part="defaults"`): default
//! model (+ Claude thinking), effort / reasoning effort, then show
//! thinking, plan mode, fast mode, team agent tabs and Chrome.

use crate::views::settings::searchable;
use egui::{Id, Ui};

use super::kit::{self, s_t};
use super::models;
use super::models_logic::{self as logic, ModelCaps, Variant};
use crate::backend::BackendGates;
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::views::Cx;
use crate::views::chat::model_picker::{self, PickerModel};
use crate::views::settings::registry::{default_bool, default_of, is_key_modified};
use crate::views::settings::widgets::{self, Row, row, select, select_width, switch};

fn get(s: &AppState, key: &str) -> String {
    s.settings
        .get(key)
        .filter(|v| !v.is_empty())
        .cloned()
        .unwrap_or_else(|| default_of(key).to_string())
}

fn bool_of(s: &AppState, key: &str) -> bool {
    match s.settings.get(key) {
        // `team_agent_session_tabs_enabled` reads `val !== "false"`.
        Some(v) if key == "team_agent_session_tabs_enabled" => v != "false",
        Some(v) => v == "true",
        None => default_bool(key),
    }
}

/// The model registry the selector lists (`useModelRegistry`).
fn registry(s: &AppState) -> Vec<PickerModel> {
    let gates = BackendGates::from_settings(|k| s.settings.get(k).cloned());
    let fallback = s.agents.backends.clone();
    let backends = s.settings_ui.agents.models.backends(&fallback).to_vec();
    model_picker::registry(&backends, Some(gates))
}

/// The pinned-prompt launch picker's models: (option value, label,
/// backend id, model id), in registry order.
pub fn launch_models(s: &AppState) -> Vec<(String, String, Option<String>, String)> {
    registry(s)
        .into_iter()
        .map(|m| {
            let label = if m.backend_id.is_some() {
                format!("{} / {}", m.group, m.label)
            } else {
                m.label.clone()
            };
            let value = super::pinned_logic::model_option_value(&m.id, m.backend_id.as_deref());
            (value, label, m.backend_id, m.id)
        })
        .collect()
}

fn caps_of(s: &AppState, m: &PickerModel) -> ModelCaps {
    let fallback = s.agents.backends.clone();
    let kind = m.backend_id.as_ref().and_then(|id| {
        s.settings_ui
            .agents
            .models
            .backends(&fallback)
            .iter()
            .find(|b| &b.id == id)
            .map(|b| b.kind)
    });
    ModelCaps {
        effort: m.caps.effort,
        fast: m.caps.fast,
        variant: logic::variant_for(m.backend_id.as_deref(), kind),
    }
}

fn value_of(m: &PickerModel) -> String {
    format!(
        "{}/{}",
        m.backend_id.as_deref().unwrap_or("anthropic"),
        m.id
    )
}

fn find<'a>(reg: &'a [PickerModel], backend: &str, model: &str) -> Option<&'a PickerModel> {
    reg.iter()
        .find(|m| m.backend_id.as_deref().unwrap_or("anthropic") == backend && m.id == model)
}

/// `handleModelChange`: store the model and its backend, then keep effort
/// and fast mode valid for it.
fn set_model(s: &mut AppState, backend: &str, model: &str) {
    let reg = registry(s);
    let caps = find(&reg, backend, model).map(|m| caps_of(s, m));
    s.set_setting("default_model", model);
    s.set_setting("default_agent_backend", backend);
    let effort = get(s, "default_effort");
    let fast = bool_of(s, "default_fast_mode");
    let (next_effort, next_fast) = logic::normalize_defaults(model, caps, &effort, fast);
    if next_fast != fast {
        s.set_setting("default_fast_mode", next_fast.to_string());
    }
    if next_effort != effort {
        s.set_setting("default_effort", next_effort);
    }
}

/// The registry reset wrote `default_model` / `default_agent_backend`;
/// re-run the model change so effort and fast mode follow.
pub fn after_model_reset(s: &mut AppState) {
    set_model(
        s,
        default_of("default_agent_backend"),
        default_of("default_model"),
    );
    s.set_setting("default_thinking", default_of("default_thinking"));
}

fn toggle_row(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    r: (&str, &'static str, &str, String),
    first: bool,
    disabled: bool,
) {
    let (id, key, label, desc) = r;
    let on = bool_of(s, key);
    let shown = on && !disabled;
    let mut flip = false;
    let out = row(
        ui,
        cx.t,
        Row::new(id, label)
            .desc(&desc)
            .modified(is_key_modified(
                key,
                Some(if on { "true" } else { "false" }),
            ))
            .card(first),
        |ui| {
            if disabled {
                ui.add_enabled_ui(false, |ui| switch(ui, cx.t, shown));
            } else {
                flip = switch(ui, cx.t, on);
            }
        },
    );
    if flip {
        s.set_setting(key, (!on).to_string());
    }
    if out.reset {
        s.set_setting(key, default_of(key));
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    models::ensure_loaded(s);
    widgets::section_title(ui, t_, s_t("new_chat_defaults_title"));
    kit::section_desc(ui, t_, s_t("new_chat_defaults_desc"));

    let reg = registry(s);
    let default_backend = {
        let b = get(s, "default_agent_backend");
        match b.as_str() {
            "codex-subscription" | "experimental-codex" => "codex".to_string(),
            _ => b,
        }
    };
    let default_model = get(s, "default_model");
    let selected = find(&reg, &default_backend, &default_model).cloned();
    let caps = selected.as_ref().map(|m| caps_of(s, m));
    let variant = caps.map_or(Variant::Claude, |c| c.variant);
    let thinking = bool_of(s, "default_thinking");

    widgets::group(ui, t_, Some(s_t("new_chat_defaults_section_agent")), |ui| {
        // Default model (+ the Claude thinking select).
        let options: Vec<(String, String)> = reg
            .iter()
            .map(|m| {
                let label = if m.backend_id.is_some() {
                    format!("{} / {}", m.group, m.label)
                } else {
                    m.label.clone()
                };
                (value_of(m), label)
            })
            .collect();
        // `SearchableSelect` in a 260px wrapper, and the intrinsic width of the
        // thinking `<select>` beside it.
        let w: f32 = 260.0;
        let think_opts = [
            ("false", s_t("models_thinking_off")),
            ("true", s_t("models_thinking_on")),
        ];
        let tw: f32 = 130.0;
        let claude = variant == Variant::Claude;
        let inner = (ui.available_width() - 32.0).max(1.0);
        let tw = tw.min(inner * 0.50);
        let w = w.min(if claude {
            (inner - 8.0 - tw).max(1.0)
        } else {
            inner
        });
        let ctrl_w = if claude { w + 8.0 + tw } else { w };
        let current = format!("{default_backend}/{default_model}");
        let mut picked = None;
        let mut think = None;
        let modified = is_key_modified("default_model", Some(&default_model))
            || is_key_modified("default_agent_backend", Some(&default_backend))
            || is_key_modified("default_thinking", Some(&thinking.to_string()));
        let out = row(
            ui,
            t_,
            Row::new("default-model", s_t("models_default_model"))
                .desc(s_t("models_default_model_desc"))
                .modified(modified)
                .control(ctrl_w, searchable::TRIGGER_H)
                .card(true),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                picked = searchable::select(
                    ui,
                    t_,
                    Id::unique("default-model-select"),
                    &current,
                    &options,
                    w,
                );
                if claude {
                    think = select(
                        ui,
                        t_,
                        Id::unique("default-thinking-select"),
                        if thinking { "true" } else { "false" },
                        &think_opts,
                        tw,
                    );
                }
            },
        );
        if let Some(v) = picked
            && let Some(m) = reg.iter().find(|m| value_of(m) == v)
        {
            let backend = m.backend_id.clone().unwrap_or_else(|| "anthropic".into());
            set_model(s, &backend, &m.id.clone());
        }
        if let Some(v) = think {
            s.set_setting("default_thinking", v);
        }
        if out.reset {
            after_model_reset(s);
        }

        // Effort / reasoning effort.
        let model = get(s, "default_model");
        let supports = caps.map_or_else(|| logic::is_effort_supported(&model), |c| c.effort);
        let levels = logic::reasoning_levels(&model, variant);
        let effort = get(s, "default_effort");
        let selected_level = logic::normalize_level(&effort, &model, variant);
        let opts: Vec<(&str, &str)> = levels
            .iter()
            .map(|l| (*l, t("chat", logic::level_label_key(l))))
            .collect();
        let lw = select_width(ui, &opts.iter().map(|(_, l)| *l).collect::<Vec<_>>());
        let codex = variant == Variant::Codex;
        let label = if codex {
            s_t("models_default_codex_reasoning_effort")
        } else {
            s_t("models_default_effort")
        };
        let mut desc = if codex {
            s_t("models_default_codex_reasoning_effort_desc").to_string()
        } else {
            s_t("models_default_effort_desc").to_string()
        };
        if !supports {
            desc.push_str(s_t("models_effort_not_supported"));
        }
        let mut pick = None;
        let out = row(
            ui,
            t_,
            Row::new("default-effort", label)
                .desc(&desc)
                .modified(is_key_modified("default_effort", Some(&effort)))
                .control(lw, widgets::INPUT_H)
                .card(false),
            |ui| {
                ui.add_enabled_ui(supports, |ui| {
                    pick = select(
                        ui,
                        t_,
                        Id::unique("default-effort-select"),
                        &selected_level,
                        &opts,
                        lw,
                    );
                });
            },
        );
        if let Some(v) = pick {
            s.set_setting("default_effort", v);
        }
        if out.reset {
            s.set_setting("default_effort", default_of("default_effort"));
        }
    });

    let model = get(s, "default_model");
    let fast_ok = caps.map_or_else(|| logic::is_fast_supported(&model), |c| c.fast);
    let codex = variant == Variant::Codex;
    widgets::group(
        ui,
        t_,
        Some(s_t("new_chat_defaults_section_behaviour")),
        |ui| {
            let (l, d) = if codex {
                (
                    "models_show_codex_reasoning",
                    "models_show_codex_reasoning_desc",
                )
            } else {
                ("models_show_thinking", "models_show_thinking_desc")
            };
            toggle_row(
                ui,
                s,
                cx,
                (
                    "default-show-thinking",
                    "default_show_thinking",
                    s_t(l),
                    s_t(d).into(),
                ),
                true,
                false,
            );
            toggle_row(
                ui,
                s,
                cx,
                (
                    "default-plan-mode",
                    "default_plan_mode",
                    s_t("models_default_plan_mode"),
                    s_t("models_default_plan_mode_desc").into(),
                ),
                false,
                false,
            );
            let mut fast_desc = s_t("models_default_fast_mode_desc").to_string();
            if !fast_ok {
                fast_desc.push_str(s_t("models_fast_not_supported"));
            }
            toggle_row(
                ui,
                s,
                cx,
                (
                    "default-fast-mode",
                    "default_fast_mode",
                    s_t("models_default_fast_mode"),
                    fast_desc,
                ),
                false,
                !fast_ok,
            );
            toggle_row(
                ui,
                s,
                cx,
                (
                    "team-agent-session-tabs",
                    "team_agent_session_tabs_enabled",
                    s_t("models_team_agent_session_tabs"),
                    s_t("models_team_agent_session_tabs_desc").into(),
                ),
                false,
                false,
            );
            toggle_row(
                ui,
                s,
                cx,
                (
                    "default-chrome",
                    "default_chrome",
                    s_t("models_chrome"),
                    s_t("models_chrome_desc").into(),
                ),
                false,
                false,
            );
        },
    );

    let note = tf(
        "settings",
        "new_chat_defaults_moved_note",
        &[
            ("providers", &s_t("nav_models_providers")),
            ("pinned", &s_t("nav_pinned_prompts_sentence")),
        ],
    );
    kit::section_desc(ui, t_, &note);
}
