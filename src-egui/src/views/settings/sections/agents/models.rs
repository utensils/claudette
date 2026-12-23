//! Agents › Models and providers (`ModelSettings part="providers"`): the
//! alternative-backend / Codex / Antigravity switches, then the backends
//! panel: Claude Code sign-in + naming model, Claude accounts, every
//! provider card (`backend_cards`) and the custom ACP form.

use std::collections::HashMap;

use claudette::agent_backend::AgentBackendConfig;
use claudette::model::ClaudeAccount;
use egui::{Id, Ui};

use super::backend_cards::{self, Card};
use super::endpoint_cards;
use super::kit::{self, s_t, send};
use super::models_logic as logic;
use crate::backend::BackendGates;
use crate::backend::settings::agents::backends::{BackendList, auto_detect_disabled_key};
use crate::backend::settings::agents::{Cmd, Update};
use crate::i18n::tf;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::registry::is_key_modified;
use crate::views::settings::widgets::{self, Row, row, switch};

#[derive(Debug, Default)]
pub struct ModelsUi {
    pub requested: bool,
    pub list: Option<BackendList>,
    pub error: Option<String>,
    pub cards: HashMap<String, Card>,
    pub endpoints: endpoint_cards::EndpointsUi,
    pub acp: Option<endpoint_cards::AcpForm>,
    pub accounts_requested: bool,
    pub accounts: Vec<ClaudeAccount>,
    pub account_add: Option<String>,
    pub account_rename: Option<(String, String)>,
    /// The account whose Remove was clicked once, and when (3 s window).
    pub account_confirm: Option<(String, f64)>,
}

impl ModelsUi {
    pub fn remount(&mut self) {
        self.requested = false;
        self.accounts_requested = false;
    }

    pub fn backends<'a>(&'a self, fallback: &'a [AgentBackendConfig]) -> &'a [AgentBackendConfig] {
        self.list.as_ref().map_or(fallback, |l| &l.backends)
    }
}

pub fn ensure_loaded(s: &mut AppState) {
    if !s.settings_ui.agents.models.requested {
        s.settings_ui.agents.models.requested = true;
        send(s, Cmd::LoadBackends);
    }
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let m = &mut s.settings_ui.agents.models;
    match u {
        Update::Backends(Ok(list)) => {
            backend_cards::sync_cards(&mut m.cards, &list.backends, None);
            m.list = Some(list);
        }
        Update::Backends(Err(e)) => m.error = Some(format!("Failed to load agent backends: {e}")),
        Update::BackendSaved { id, result } => backend_cards::saved(m, &id, result),
        Update::Accounts(Ok(a)) => m.accounts = a,
        Update::Accounts(Err(e)) | Update::AccountError(e) => {
            s.toasts.push(crate::backend::ToastKind::Error, e);
        }
        _ => {}
    }
}

fn gates(s: &AppState) -> BackendGates {
    BackendGates::from_settings(|k| s.settings.get(k).cloned())
}

fn apply_plan(s: &mut AppState, plan: logic::ResetPlan) {
    for (k, v) in plan.writes {
        s.set_setting(&k, v);
    }
}

fn after_gate_change(s: &mut AppState) {
    send(s, Cmd::LoadBackends);
    s.send(crate::backend::Command::LoadBackends { initial: false });
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    ensure_loaded(s);
    if !s.settings_ui.agents.models.accounts_requested {
        s.settings_ui.agents.models.accounts_requested = true;
        send(s, Cmd::LoadAccounts);
    }
    widgets::section_title(ui, t_, s_t("nav_models_providers"));
    let note = tf(
        "settings",
        "models_providers_defaults_note",
        &[("defaults", &s_t("nav_new_chat_defaults"))],
    );
    kit::section_desc(ui, t_, &note);
    kit::section_desc(ui, t_, s_t("models_providers_desc"));
    if let Some(e) = s.settings_ui.agents.models.error.clone() {
        kit::error(ui, t_, &e);
    }
    let warnings = s
        .settings_ui
        .agents
        .models
        .list
        .as_ref()
        .map(|l| l.warnings.clone())
        .unwrap_or_default();
    if !warnings.is_empty() {
        warning_banner(ui, cx, &warnings);
    }

    let g = gates(s);
    widgets::group(ui, t_, None, |ui| {
        gate_row(ui, s, cx, Gate::Alternative, g.alternative, true);
        gate_row(ui, s, cx, Gate::Codex, g.codex, false);
        gate_row(ui, s, cx, Gate::Antigravity, g.antigravity, false);
    });

    let g = gates(s);
    let fallback = s.agents.backends.clone();
    let all = s.settings_ui.agents.models.backends(&fallback).to_vec();
    let anthropic = all.iter().find(|b| b.id == "anthropic").cloned();
    let visible = logic::visible_backends(&all, g.alternative, g.codex, g.antigravity);
    if anthropic.is_none() && visible.is_empty() {
        return;
    }
    // `BackendSettingsPanel` heading row.
    ui.add_space(4.5);
    row(
        ui,
        t_,
        Row::new("", s_t("models_backends_title"))
            .desc(s_t("models_backends_desc"))
            .control(0.0, 0.0),
        |_| {},
    );
    ui.add_space(4.0);
    if let Some(a) = &anthropic {
        claude_code_auth(ui, s, cx, a);
        accounts_card(ui, s, cx);
    }
    let existing: Vec<String> = all.iter().map(|b| b.id.clone()).collect();
    for item in logic::group_cards(&visible) {
        match item {
            logic::CardItem::Endpoints(eps) => {
                endpoint_cards::endpoints_card(ui, s, cx, &eps, &existing, g.alternative)
            }
            logic::CardItem::Backend(b) => backend_cards::card(ui, s, cx, &b, None),
        }
    }
    if g.alternative {
        endpoint_cards::acp_form(ui, s, cx, &existing);
    }
}

fn warning_banner(ui: &mut Ui, cx: &Cx, warnings: &[String]) {
    let t_ = cx.t;
    crate::ui::primitives::surface(ui, t_, crate::ui::primitives::Level::Raised, 12.0, |ui| {
        ui.set_width(ui.available_width());
        kit::text(
            ui,
            crate::i18n::try_t("settings", "models_backend_warnings_title")
                .unwrap_or("Some saved backend entries weren't loaded"),
            13.0,
            crate::theme::fonts::Weight::Medium,
            t_.c.accent_warning,
        );
        for w in warnings {
            kit::text(
                ui,
                &format!("• {w}"),
                12.0,
                crate::theme::fonts::Weight::Regular,
                t_.c.text_muted,
            );
        }
        // React passes these two strings as inline defaults (no locale key).
        kit::hint(
            ui,
            t_,
            crate::i18n::try_t("settings", "models_backend_warnings_hint").unwrap_or(
                "These entries are preserved in your settings and will reactivate on a build \
                 that supports them.",
            ),
        );
    });
    ui.add_space(16.0);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Alternative,
    Codex,
    Antigravity,
}

fn gate_row(ui: &mut Ui, s: &mut AppState, cx: &Cx, gate: Gate, on: bool, first: bool) {
    let (id, key, label, desc) = match gate {
        Gate::Alternative => (
            "alternative-backends",
            "alternative_backends_enabled",
            "models_alternative_backends",
            "models_alternative_backends_desc",
        ),
        Gate::Codex => (
            "codex",
            "codex_enabled",
            "models_codex",
            "models_codex_desc",
        ),
        Gate::Antigravity => (
            "antigravity",
            "antigravity_enabled",
            "models_antigravity",
            "models_antigravity_desc",
        ),
    };
    let modified = is_key_modified(key, Some(if on { "true" } else { "false" }));
    let mut flip = false;
    let out = row(
        ui,
        cx.t,
        Row::new(id, s_t(label))
            .desc(s_t(desc))
            .modified(modified)
            .card(first),
        |ui| {
            let name = s_t(match gate {
                Gate::Alternative => "models_alternative_backends_aria",
                Gate::Codex => "models_codex_aria",
                Gate::Antigravity => "models_antigravity_aria",
            });
            flip = crate::views::settings::a11y::switch(ui, name, on, |ui| switch(ui, cx.t, on))
        },
    );
    // Reset turns an enabled gate off (`if (enabled) toggle()`).
    if flip || (out.reset && on) {
        toggle_gate(s, gate, !on);
    }
}

fn toggle_gate(s: &mut AppState, gate: Gate, next: bool) {
    let b = |v: bool| if v { "true" } else { "false" };
    match gate {
        Gate::Alternative => {
            if !next {
                let plan = logic::plan_alt_disable(&s.settings);
                apply_plan(s, plan);
            }
            s.set_setting("alternative_backends_enabled", b(next));
        }
        Gate::Codex => {
            s.set_setting("codex_enabled", b(next));
            let key = auto_detect_disabled_key("codex");
            if next {
                s.delete_setting(&key);
            } else {
                s.set_setting(&key, "true");
            }
            let fallback = s.agents.backends.clone();
            let backends = s.settings_ui.agents.models.backends(&fallback).to_vec();
            let plan = logic::plan_codex_gate(next, &s.settings, &backends);
            apply_plan(s, plan);
        }
        Gate::Antigravity => {
            let key = auto_detect_disabled_key("antigravity");
            if next {
                s.set_setting("antigravity_enabled", "true");
                s.delete_setting(&key);
            } else {
                s.set_setting(&key, "true");
                s.set_setting("antigravity_enabled", "false");
                let plan = logic::plan_antigravity_disable(&s.settings);
                apply_plan(s, plan);
            }
        }
    }
    after_gate_change(s);
}

/// Claude Code's own models for the naming picker (`MODELS`).
pub fn claude_models() -> Vec<(String, String)> {
    crate::views::chat::model_picker::registry(&[], None)
        .into_iter()
        .map(|m| (m.id, m.label))
        .collect()
}

/// `ClaudeCodeAuthSetting`: the sign-in row (`claude auth status`,
/// Verify sign-in, Sign in / Re-authenticate with the browser code form).
fn claude_code_auth(ui: &mut Ui, s: &mut AppState, cx: &Cx, anthropic: &AgentBackendConfig) {
    let t_ = cx.t;
    ui.add_space(21.5);
    kit::provider_row(ui, 222., |ui, width, actions_layout| {
        ui.vertical(|ui| {
            ui.set_width(width);
            kit::label_desc(ui, t_, s_t("auth_setting_label"), s_t("auth_setting_desc"));
            super::net_ui::auth_status(ui, s, cx, None);
            ui.add_space(12.0);
            backend_cards::naming_field(ui, s, cx, anthropic);
        });
        if ui.layout().main_dir == egui::Direction::TopDown {
            ui.add_space(8.);
        }
        ui.with_layout(actions_layout, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            super::net_ui::auth_buttons(ui, s, cx, None, true);
        });
    });
    ui.add_space(16.0);
    divider(ui, cx);
}

pub fn divider(ui: &mut Ui, cx: &Cx) {
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y + 0.5,
        egui::Stroke::new(1.0, cx.t.c.divider),
    );
    ui.add_space(1.0);
}

/// `ClaudeAccountsSetting`: add / rename / remove, plus a sign-in row per
/// account (`claude auth` in the account's own config dir).
fn accounts_card(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let now = ui.input(|i| i.time);
    let m = &mut s.settings_ui.agents.models;
    if m.account_confirm
        .as_ref()
        .is_some_and(|(_, at)| now - at > 3.0)
    {
        m.account_confirm = None;
    }
    let accounts = m.accounts.clone();
    let mut cmds = Vec::new();
    ui.add_space(16.0);
    kit::provider_row(ui, 140., |ui, width, actions_layout| {
        ui.vertical(|ui| {
            ui.set_width(width);
            kit::label_desc(
                ui,
                t_,
                s_t("claude_accounts_label"),
                s_t("claude_accounts_desc"),
            );
            let m = &mut s.settings_ui.agents.models;
            if accounts.is_empty() && m.account_add.is_none() {
                ui.add_space(4.0);
                kit::inline_status(ui, t_, s_t("claude_accounts_empty"), None);
            }
            for a in &accounts {
                ui.add_space(12.0);
                account_row(ui, s, cx, a, now, &mut cmds);
            }
            let m = &mut s.settings_ui.agents.models;
            if let Some(label) = m.account_add.as_mut() {
                ui.add_space(12.0);
                let mut submit = false;
                let mut cancel = false;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let id = Id::unique("claude-account-new");
                    let r = widgets::text_field(
                        ui,
                        t_,
                        id,
                        label,
                        s_t("claude_accounts_name_placeholder"),
                        widgets::INPUT_MIN_W,
                    );
                    if label.chars().count() > 80 {
                        *label = label.chars().take(80).collect();
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ok = !label.trim().is_empty();
                    submit = (kit::button(ui, t_, s_t("claude_accounts_create"), ok).clicked()
                        || enter)
                        && ok;
                    cancel = widgets::ghost_button(ui, t_, s_t("claude_accounts_cancel")).clicked();
                });
                if submit {
                    cmds.push(Cmd::CreateAccount(label.trim().to_string()));
                    m.account_add = None;
                } else if cancel {
                    m.account_add = None;
                }
            }
        });
        if ui.layout().main_dir == egui::Direction::TopDown {
            ui.add_space(8.);
        }
        ui.with_layout(actions_layout, |ui| {
            let m = &mut s.settings_ui.agents.models;
            let add = s_t("claude_accounts_add");
            if m.account_add.is_none()
                && crate::ui::primitives::Button::new(add)
                    .small()
                    .icon("add")
                    .show(ui, t_)
                    .clicked()
            {
                m.account_add = Some(String::new());
            }
        });
    });
    ui.add_space(16.0);
    divider(ui, cx);
    for c in cmds {
        send(s, c);
    }
}

fn account_row(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    a: &ClaudeAccount,
    now: f64,
    cmds: &mut Vec<Cmd>,
) {
    let t_ = cx.t;
    let m = &mut s.settings_ui.agents.models;
    let renaming = m.account_rename.as_ref().is_some_and(|(id, _)| *id == a.id);
    if renaming {
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some((_, buf)) = m.account_rename.as_mut() {
                let r = widgets::text_field(
                    ui,
                    t_,
                    Id::unique(("claude-account-rename", &a.id)),
                    buf,
                    "",
                    widgets::INPUT_MIN_W,
                );
                save = kit::button(ui, t_, s_t("claude_accounts_save"), true).clicked()
                    || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            }
        });
        if save && let Some((id, label)) = m.account_rename.take() {
            let next = label.trim().to_string();
            if !next.is_empty() && next != a.label {
                cmds.push(Cmd::RenameAccount { id, label: next });
            }
        }
    } else {
        kit::text(
            ui,
            &a.label,
            13.0,
            crate::theme::fonts::Weight::Medium,
            t_.c.text_primary,
        );
    }
    super::net_ui::auth_status(ui, s, cx, Some(&a.id));
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        super::net_ui::auth_buttons(ui, s, cx, Some(&a.id), false);
        let m = &mut s.settings_ui.agents.models;
        if !renaming && widgets::ghost_button(ui, t_, s_t("claude_accounts_rename")).clicked() {
            m.account_rename = Some((a.id.clone(), a.label.clone()));
        }
        let confirming = m
            .account_confirm
            .as_ref()
            .is_some_and(|(id, _)| *id == a.id);
        let clicked = if confirming {
            kit::danger_button(ui, t_, s_t("claude_accounts_remove"), true).clicked()
        } else {
            widgets::ghost_button(ui, t_, s_t("claude_accounts_remove")).clicked()
        };
        if clicked {
            if confirming {
                m.account_confirm = None;
                cmds.push(Cmd::DeleteAccount(a.id.clone()));
            } else {
                m.account_confirm = Some((a.id.clone(), now));
            }
        }
    });
    let m = &mut s.settings_ui.agents.models;
    if m.account_confirm
        .as_ref()
        .is_some_and(|(id, _)| *id == a.id)
    {
        let msg = tf(
            "settings",
            "claude_accounts_remove_confirm",
            &[("name", &a.label)],
        );
        kit::inline_status(ui, t_, &msg, None);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }
}
