//! One `BackendCard` per provider and the workspace
//! naming model field (`WorkspaceNamingModelField`). The endpoint model
//! checklist is `backend_model_list`; the API endpoints card and the custom
//! ACP form are `endpoint_cards`.
//!
//! Provider fields autosave after 450 ms of inactivity, keys after 650 ms.
//! Blur and Enter still commit immediately.

use std::collections::HashMap;

use claudette::agent_backend::{AgentBackendApiProtocol, AgentBackendConfig, AgentBackendKind};
use egui::{Id, Ui};

use super::kit::{self, s_t, send};
use super::models::{ModelsUi, claude_models};
use super::models_logic as logic;
use crate::backend::settings::agents::Cmd;
use crate::backend::settings::agents::auth::CliLogin;
use crate::i18n::tf;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::widgets::{self, switch};

/// A write queued while the card borrows `s` immutably.
type Deferred = Box<dyn FnOnce(&mut AppState)>;

/// Edit buffers for one card.
#[derive(Debug, Clone)]
pub struct Card {
    /// The stored config this card was built from (JSON, for change checks).
    pub(super) base_json: String,
    pub draft: AgentBackendConfig,
    pub(super) base_url: String,
    pub(super) default_model: String,
    pub(super) manual: String,
    pub(super) command: String,
    pub(super) args: String,
    pub(super) secret: String,
    pub(super) model_query: String,
    pub(super) selected_only: bool,
    pub(super) add_ids: Option<String>,
    pub status: Option<String>,
    pub error: Option<String>,
    pub saving: bool,
}

pub(super) fn json(b: &AgentBackendConfig) -> String {
    serde_json::to_string(b).unwrap_or_default()
}

impl Card {
    fn new(b: &AgentBackendConfig) -> Self {
        Self {
            base_json: json(b),
            draft: b.clone(),
            base_url: b.base_url.clone().unwrap_or_default(),
            default_model: b.default_model.clone().unwrap_or_default(),
            manual: logic::dedupe(&b.manual_models)
                .iter()
                .map(|m| m.id.clone())
                .collect::<Vec<_>>()
                .join(", "),
            command: b.command.clone().unwrap_or_default(),
            args: b.args.join(" "),
            secret: String::new(),
            model_query: String::new(),
            selected_only: false,
            add_ids: None,
            status: None,
            error: None,
            saving: false,
        }
    }
}

/// Rebuild cards whose stored config changed (React resets a card when
/// its `backend` prop changes) and drop cards that are gone.
pub fn sync_cards(
    cards: &mut HashMap<String, Card>,
    list: &[AgentBackendConfig],
    saved: Option<&str>,
) {
    cards.retain(|id, _| list.iter().any(|b| &b.id == id));
    for b in list {
        let fresh = match cards.get(&b.id) {
            Some(c) => c.base_json != json(b),
            None => true,
        };
        if fresh {
            let mut c = Card::new(b);
            // A previous save or startup detection can finish while the
            // user is typing. Carry unsent edits across the acknowledgement.
            if let Some(old) = cards.get_mut(&b.id)
                && old.draft.kind == b.kind
            {
                if old.draft.base_url == b.base_url {
                    c.secret = std::mem::take(&mut old.secret);
                }
                if old.base_url.trim() != old.draft.base_url.as_deref().unwrap_or_default() {
                    c.base_url = std::mem::take(&mut old.base_url);
                }
                if old.command.trim() != old.draft.command.as_deref().unwrap_or_default() {
                    c.command = std::mem::take(&mut old.command);
                }
                if logic::parse_acp_args(&old.args) != old.draft.args {
                    c.args = std::mem::take(&mut old.args);
                }
                if old.default_model.trim()
                    != old.draft.default_model.as_deref().unwrap_or_default()
                {
                    c.default_model = std::mem::take(&mut old.default_model);
                }
                c.model_query = std::mem::take(&mut old.model_query);
                c.selected_only = old.selected_only;
                c.add_ids = old.add_ids.take();
            }
            if saved == Some(b.id.as_str()) {
                c.status = Some(s_t("models_backend_status_saved").to_string());
            }
            cards.insert(b.id.clone(), c);
        } else if saved == Some(b.id.as_str())
            && let Some(c) = cards.get_mut(&b.id)
        {
            c.saving = false;
            c.error = None;
            c.status = Some(s_t("models_backend_status_saved").to_string());
        }
    }
}

/// A save / delete / secret write finished.
pub fn saved(m: &mut ModelsUi, id: &str, result: Result<Vec<AgentBackendConfig>, String>) {
    match result {
        Ok(list) => {
            sync_cards(&mut m.cards, &list, Some(id));
            m.endpoints.saved(id);
            if m.acp
                .as_ref()
                .is_some_and(|f| f.pending.as_deref() == Some(id))
            {
                m.acp = None;
            }
            if let Some(l) = m.list.as_mut() {
                l.backends = list;
            }
        }
        Err(e) => {
            if m.endpoints.pending.as_deref() == Some(id) {
                m.endpoints.pending = None;
                m.endpoints.form.testing = false;
                m.endpoints.form.error = Some(e);
            } else if let Some(f) = m.acp.as_mut().filter(|f| f.pending.as_deref() == Some(id)) {
                f.pending = None;
                f.error = Some(e);
            } else if let Some(c) = m.cards.get_mut(id) {
                c.saving = false;
                c.error = Some(e);
            }
        }
    }
}

pub(super) fn commit(s: &mut AppState, id: &str, change: impl FnOnce(&mut AgentBackendConfig)) {
    let Some(card) = s.settings_ui.agents.models.cards.get_mut(id) else {
        return;
    };
    change(&mut card.draft);
    card.saving = true;
    card.status = None;
    let draft = card.draft.clone();
    send(s, Cmd::SaveBackend(Box::new(draft)));
}

fn kind_str(k: AgentBackendKind) -> String {
    serde_json::to_value(k)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn protocol_label(p: AgentBackendApiProtocol) -> &'static str {
    match p {
        AgentBackendApiProtocol::AnthropicMessages => s_t("models_backend_protocol_anthropic"),
        AgentBackendApiProtocol::OpenAiResponses => s_t("models_backend_protocol_openai"),
    }
}

/// `WorkspaceNamingModelField`: `workspace_naming_model:<backend>`;
/// empty means Auto (the key is deleted).
pub fn naming_field(ui: &mut Ui, s: &mut AppState, cx: &Cx, b: &AgentBackendConfig) {
    let t_ = cx.t;
    let key = claudette::agent::workspace_naming_model_setting_key(&b.id);
    let value = s
        .settings
        .get(&key)
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let claude = claude_models();
    let options = logic::naming_options(b, &value, &claude);
    let auto = match logic::auto_naming_model(b, &claude) {
        Some(m) => tf(
            "settings",
            "models_backend_naming_model_auto_model",
            &[("model", &m)],
        ),
        None => s_t("models_backend_naming_model_auto").to_string(),
    };
    let use_select = b.kind == AgentBackendKind::Anthropic
        || logic::is_discovery_backend(b)
        || !options.is_empty();
    let mut next: Option<String> = None;
    if use_select {
        let mut opts = vec![(String::new(), auto)];
        opts.extend(options);
        next = kit::labeled_select(
            ui,
            t_,
            Id::unique(("naming-model", &b.id)),
            s_t("models_backend_naming_model"),
            &value,
            &opts,
        );
    } else {
        let buf_id = Id::unique(("naming-model-buf", &b.id));
        let mut buf = ui
            .data_mut(|d| d.get_temp::<String>(buf_id))
            .unwrap_or_else(|| value.clone());
        if kit::labeled_input(
            ui,
            t_,
            Id::unique(("naming-model-text", &b.id)),
            s_t("models_backend_naming_model"),
            &mut buf,
            &auto,
        ) {
            next = Some(buf.clone());
            ui.data_mut(|d| d.remove::<String>(buf_id));
        } else {
            ui.data_mut(|d| d.insert_temp(buf_id, buf));
        }
    }
    if let Some(v) = next {
        let v = v.trim().to_string();
        if v.is_empty() {
            s.delete_setting(&key);
        } else if v != value {
            s.set_setting(&key, v);
        }
    }
}

/// One provider card. `in_tabs`: drawn inside the endpoints card, whose
/// tab strip replaces the title.
pub fn card(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    b: &AgentBackendConfig,
    in_tabs: Option<(&[AgentBackendConfig], bool)>,
) {
    let t_ = cx.t;
    let m = &mut s.settings_ui.agents.models;
    let card = m.cards.entry(b.id.clone()).or_insert_with(|| Card::new(b));
    let draft = card.draft.clone();
    let id = draft.id.clone();
    let curates = draft.kind == AgentBackendKind::OpenAiApi;
    let discovery = logic::is_discovery_backend(&draft);
    let codex_cli = matches!(
        draft.kind,
        AgentBackendKind::CodexSubscription | AgentBackendKind::CodexNative
    );
    let agy_cli = draft.kind == AgentBackendKind::Antigravity;
    let acp = draft.kind == AgentBackendKind::CustomAcp;
    let cli_auth = codex_cli || agy_cli || acp;
    let show_manual = matches!(
        draft.kind,
        AgentBackendKind::CustomAnthropic
            | AgentBackendKind::CustomOpenAi
            | AgentBackendKind::CustomAcp
    );
    let endpoint = curates;
    let model_options: Vec<(String, String)> = if curates {
        logic::curated_models(&draft)
    } else {
        let all: Vec<_> = draft
            .discovered_models
            .iter()
            .chain(&draft.manual_models)
            .cloned()
            .collect();
        logic::dedupe(&all)
            .into_iter()
            .map(|m| {
                let l = if m.label.is_empty() {
                    m.id.clone()
                } else {
                    m.label
                };
                (m.id, l)
            })
            .collect()
    };

    // Summary line.
    let mut line = String::new();
    let selectable = logic::protocol_is_selectable(&draft);
    let detected = if endpoint
        && !crate::backend::settings::agents::backends::is_official_openai_base(
            draft.base_url.as_deref(),
        ) {
        draft.detected_api_protocol
    } else if selectable {
        None
    } else {
        Some(AgentBackendApiProtocol::OpenAiResponses)
    };
    if !endpoint {
        line.push_str(&format!("{} · ", kind_str(draft.kind)));
    } else {
        if in_tabs.is_none() {
            line.push_str(&format!("{} · ", draft.label));
        }
        let effective = if selectable {
            draft.api_protocol.or(detected)
        } else {
            detected
        };
        if let Some(p) = effective {
            line.push_str(&format!("{} · ", protocol_label(p)));
        }
    }
    line.push_str(&format!("{} models", logic::count_models(&draft)));
    if card.saving {
        line.push_str(&format!(" · {}", s_t("models_backend_status_saving")));
    }
    if let Some(st) = &card.status {
        line.push_str(&format!(" · {st}"));
    }
    let card_error = card
        .error
        .as_deref()
        .map(|e| super::backend_errors::format(e, &card.draft));
    let net_busy = super::net_ui::card_busy(s, &id);

    let mut actions: Vec<Deferred> = Vec::new();
    ui.add_space(20.0);
    let remove = acp || logic::is_added_api_endpoint(&draft);
    let test = draft.kind != AgentBackendKind::Anthropic;
    let controls = [
        (remove, "models_acp_remove"),
        (agy_cli, "models_backend_antigravity_login"),
        (codex_cli, "models_backend_login"),
        (discovery, "models_backend_refresh"),
        (test, "models_backend_test"),
    ];
    // Switch plus space between fields and actions. Keep the usual
    // column width when labels fit, including on translated cards.
    let reserve = 68.
        + controls
            .iter()
            .filter(|(show, _)| *show)
            .map(|(_, key)| kit::icon_btn_width(ui, None, s_t(key)) + 8.)
            .sum::<f32>();
    let (_, stacked) = kit::provider_column(ui.available_width(), reserve.max(240.));
    let toggle = |ui: &mut Ui, actions: &mut Vec<Deferred>| {
        let on = draft.enabled;
        let name = s_t("models_backend_enabled");
        if crate::views::settings::a11y::switch(ui, name, on, |ui| switch(ui, t_, on)) {
            let id = id.clone();
            actions.push(Box::new(move |s| commit(s, &id, |d| d.enabled = !on)));
        }
    };
    let heading = |ui: &mut Ui, s: &mut AppState| {
        if let Some((eps, can_add)) = in_tabs {
            super::endpoint_tabs::show(ui, s, cx, eps, &draft, can_add);
        } else {
            let title = if endpoint {
                s_t("models_backend_api_endpoints")
            } else {
                draft.label.as_str()
            };
            kit::text(
                ui,
                title,
                13.0,
                crate::theme::fonts::Weight::Medium,
                t_.c.text_primary,
            );
        }
        kit::text(
            ui,
            &line,
            13.0,
            crate::theme::fonts::Weight::Regular,
            t_.c.text_muted,
        );
    };
    kit::provider_row(ui, reserve.max(240.), |ui, width, actions_layout| {
        ui.vertical(|ui| {
            ui.set_width(width);
            if stacked {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width((width - 48.).max(1.));
                        heading(ui, s);
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        toggle(ui, &mut actions)
                    });
                });
            } else {
                heading(ui, s);
            }
            if let Some(e) = &card_error {
                kit::error_box(ui, t_, e);
            }
            ui.add_space(12.0);
            form(
                ui,
                cx,
                s,
                &draft,
                endpoint,
                cli_auth,
                acp,
                show_manual,
                discovery,
                &model_options,
                &mut actions,
            );
            if curates {
                super::backend_model_list::model_list(ui, s, cx, &id);
            }
        });
        if stacked {
            ui.add_space(8.0);
        }
        let compact = stacked && reserve - 76. > width;
        ui.with_layout(actions_layout, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
            let action = |ui: &mut Ui, label, enabled| {
                if compact {
                    kit::button(ui, t_, label, enabled)
                } else {
                    kit::icon_btn(ui, t_, None, label, enabled)
                }
            };
            if remove && action(ui, s_t("models_acp_remove"), !card_saving(s, &id)).clicked() {
                let id = id.clone();
                actions.push(Box::new(move |s| send(s, Cmd::DeleteBackend(id))));
            }
            let idle = !net_busy;
            if agy_cli && action(ui, s_t("models_backend_antigravity_login"), idle).clicked() {
                actions.push(Box::new(|s| {
                    super::net_ui::cli_login(s, CliLogin::Antigravity)
                }));
            }
            if codex_cli && action(ui, s_t("models_backend_login"), idle).clicked() {
                actions.push(Box::new(|s| super::net_ui::cli_login(s, CliLogin::Codex)));
            }
            if discovery && action(ui, s_t("models_backend_refresh"), idle).clicked() {
                let id = id.clone();
                actions.push(Box::new(move |s| super::net_ui::refresh(s, &id)));
            }
            if test && action(ui, s_t("models_backend_test"), idle).clicked() {
                let id = id.clone();
                actions.push(Box::new(move |s| super::net_ui::test(s, &id)));
            }
            if !stacked {
                ui.allocate_ui_with_layout(
                    egui::vec2(36., 34.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.add_space(7.);
                        toggle(ui, &mut actions);
                    },
                );
            }
        });
    });
    ui.add_space(16.0);
    super::models::divider(ui, cx);
    for a in actions {
        a(s);
    }
}

pub(super) fn card_saving(s: &AppState, id: &str) -> bool {
    s.settings_ui
        .agents
        .models
        .cards
        .get(id)
        .is_some_and(|c| c.saving)
}

#[allow(clippy::too_many_arguments)]
fn form(
    ui: &mut Ui,
    cx: &Cx,
    s: &mut AppState,
    draft: &AgentBackendConfig,
    endpoint: bool,
    cli_auth: bool,
    acp: bool,
    show_manual: bool,
    discovery: bool,
    options: &[(String, String)],
    actions: &mut Vec<Deferred>,
) {
    let t_ = cx.t;
    let id = draft.id.clone();
    #[derive(Clone, Copy)]
    enum F {
        BaseUrl,
        Command,
        Args,
        Protocol,
        DefaultModel,
        Naming,
        Secret,
        Catalog,
        Manual,
    }
    let mut fields = Vec::new();
    if !cli_auth {
        fields.push(F::BaseUrl);
    }
    if acp {
        fields.extend([F::Command, F::Args]);
    }
    if endpoint {
        fields.extend([F::Secret, F::Protocol]);
    }
    fields.extend([F::DefaultModel, F::Naming]);
    let mut extra = Vec::new();
    if !endpoint {
        if discovery {
            extra.push(F::Catalog);
        }
        if show_manual {
            extra.push(F::Manual);
        }
        if !cli_auth {
            extra.push(F::Secret);
        }
    }
    // The source has two independent grids. The discovered models and
    // optional credential always start a fresh row after the naming model.
    for group in [&fields, &extra] {
        kit::pairs(ui, group.len(), |ui, i| {
            let card = s
                .settings_ui
                .agents
                .models
                .cards
                .get_mut(&id)
                .expect("card");
            match group[i] {
                F::Naming => naming_field(ui, s, cx, draft),
                F::Secret => secret_field(ui, s, cx, &id, draft),
                F::Catalog => {
                    kit::small_label(ui, t_, s_t("models_backend_discovered_models"));
                    let names: Vec<_> = logic::dedupe(&draft.discovered_models)
                        .into_iter()
                        .map(|m| if m.label.is_empty() { m.id } else { m.label })
                        .collect();
                    kit::chips(ui, t_, &names, s_t("models_backend_no_discovered_models"));
                }
                F::Manual => {
                    let ctx = draft.context_window_default;
                    if kit::provider_input(
                        ui,
                        t_,
                        Id::unique(("manual-models", &id)),
                        s_t("models_backend_manual_models"),
                        &mut card.manual,
                        s_t("models_backend_manual_models_placeholder"),
                    ) {
                        let models = logic::manual_models_from_text(&card.manual, ctx);
                        let id = id.clone();
                        actions.push(Box::new(move |s| {
                            commit(s, &id, |d| d.manual_models = models)
                        }));
                    }
                }
                F::BaseUrl => {
                    let hint = if endpoint {
                        logic::OPENAI_API_BASE_URL
                    } else {
                        s_t("models_backend_base_url")
                    };
                    if kit::provider_input(
                        ui,
                        t_,
                        Id::unique(("base-url", &id)),
                        s_t("models_backend_base_url"),
                        &mut card.base_url,
                        hint,
                    ) {
                        let v = card.base_url.trim().to_string();
                        let id = id.clone();
                        actions.push(Box::new(move |s| {
                            commit(s, &id, |d| d.base_url = (!v.is_empty()).then_some(v))
                        }));
                    }
                }
                F::Command => {
                    if kit::provider_input(
                        ui,
                        t_,
                        Id::unique(("acp-cmd", &id)),
                        s_t("models_acp_command_label"),
                        &mut card.command,
                        s_t("models_acp_command_placeholder"),
                    ) {
                        let v = card.command.trim().to_string();
                        let id = id.clone();
                        actions.push(Box::new(move |s| {
                            commit(s, &id, |d| d.command = (!v.is_empty()).then_some(v))
                        }));
                    }
                }
                F::Args => {
                    if kit::provider_input(
                        ui,
                        t_,
                        Id::unique(("acp-args", &id)),
                        s_t("models_acp_args_label"),
                        &mut card.args,
                        s_t("models_acp_args_placeholder"),
                    ) {
                        let v = logic::parse_acp_args(&card.args);
                        let id = id.clone();
                        actions.push(Box::new(move |s| commit(s, &id, |d| d.args = v)));
                    }
                }
                F::Protocol => {
                    let choice = logic::protocol_is_selectable(draft);
                    let detected =
                        if !crate::backend::settings::agents::backends::is_official_openai_base(
                            draft.base_url.as_deref(),
                        ) {
                            draft.detected_api_protocol
                        } else if choice {
                            None
                        } else {
                            Some(AgentBackendApiProtocol::OpenAiResponses)
                        };
                    let auto = match detected {
                        Some(p) => tf(
                            "settings",
                            "models_backend_protocol_auto_detected",
                            &[("protocol", &protocol_label(p))],
                        ),
                        None => s_t("models_backend_protocol_auto").to_string(),
                    };
                    kit::small_label(ui, t_, s_t("models_backend_protocol"));
                    let w = ui.available_width();
                    if choice {
                        let opts = vec![
                            (String::new(), auto),
                            (
                                "anthropic_messages".to_string(),
                                protocol_label(AgentBackendApiProtocol::AnthropicMessages)
                                    .to_string(),
                            ),
                            (
                                "openai_responses".to_string(),
                                protocol_label(AgentBackendApiProtocol::OpenAiResponses)
                                    .to_string(),
                            ),
                        ];
                        let current = match draft.api_protocol {
                            Some(AgentBackendApiProtocol::AnthropicMessages) => {
                                "anthropic_messages"
                            }
                            Some(AgentBackendApiProtocol::OpenAiResponses) => "openai_responses",
                            None => "",
                        };
                        if let Some(v) = kit::select_owned(
                            ui,
                            t_,
                            Id::unique(("protocol", &id)),
                            current,
                            &opts,
                            w,
                        ) {
                            let p = match v.as_str() {
                                "anthropic_messages" => {
                                    Some(AgentBackendApiProtocol::AnthropicMessages)
                                }
                                "openai_responses" => {
                                    Some(AgentBackendApiProtocol::OpenAiResponses)
                                }
                                _ => None,
                            };
                            let id = id.clone();
                            actions.push(Box::new(move |s| commit(s, &id, |d| d.api_protocol = p)));
                        }
                    } else {
                        kit::select_static(
                            ui,
                            t_,
                            &auto,
                            w,
                            Some(s_t("models_backend_protocol_openai_only")),
                        );
                    }
                }
                F::DefaultModel => {
                    if discovery || !options.is_empty() {
                        let mut opts = vec![(
                            String::new(),
                            s_t("models_backend_default_auto").to_string(),
                        )];
                        opts.extend(options.iter().cloned());
                        let current = draft
                            .default_model
                            .clone()
                            .filter(|d| options.iter().any(|(o, _)| o == d))
                            .unwrap_or_default();
                        if let Some(v) = kit::labeled_select(
                            ui,
                            t_,
                            Id::unique(("default-model", &id)),
                            s_t("models_backend_default_model"),
                            &current,
                            &opts,
                        ) {
                            let id = id.clone();
                            actions.push(Box::new(move |s| {
                                commit(s, &id, |d| d.default_model = (!v.is_empty()).then_some(v))
                            }));
                        }
                    } else if kit::provider_input(
                        ui,
                        t_,
                        Id::unique(("default-model-text", &id)),
                        s_t("models_backend_default_model"),
                        &mut card.default_model,
                        s_t("models_backend_default_model"),
                    ) {
                        let v = card.default_model.trim().to_string();
                        let id = id.clone();
                        actions.push(Box::new(move |s| {
                            commit(s, &id, |d| d.default_model = (!v.is_empty()).then_some(v))
                        }));
                    }
                }
            }
        });
    }
}

/// The API key field always uses masked input and secure storage.
pub(super) fn secret_field(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    id: &str,
    draft: &AgentBackendConfig,
) {
    let t_ = cx.t;
    let Some(card) = s.settings_ui.agents.models.cards.get_mut(id) else {
        return;
    };
    kit::small_label(ui, t_, s_t("models_backend_secret"));
    let hint = if draft.has_secret {
        s_t("models_backend_secret_saved")
    } else {
        s_t("models_backend_secret")
    };
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, widgets::INPUT_H), egui::Sense::hover());
    let r = ui.put(
        rect,
        egui::TextEdit::singleline(&mut card.secret)
            .id(Id::unique(("backend-secret", id)))
            .password(true)
            .hint_text(hint)
            .font(crate::theme::fonts::sans(
                13.0,
                crate::theme::fonts::Weight::Regular,
            )),
    );
    if kit::save_due(ui, &r, 0.650) && !card.secret.is_empty() {
        let value = std::mem::take(&mut card.secret);
        card.saving = true;
        send(
            s,
            Cmd::SaveBackendSecret {
                backend_id: id.to_string(),
                value,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_refresh_keeps_pending_text_only_for_the_same_endpoint() {
        let mut b = AgentBackendConfig::builtin_openai_api();
        let mut cards = HashMap::new();
        sync_cards(&mut cards, std::slice::from_ref(&b), None);
        let card = cards.get_mut(&b.id).unwrap();
        card.secret = "test value".into();
        card.base_url = "http://localhost:1234".into();
        b.has_secret = true;
        sync_cards(&mut cards, std::slice::from_ref(&b), Some(&b.id));
        assert_eq!(cards[&b.id].secret, "test value");
        assert_eq!(cards[&b.id].base_url, "http://localhost:1234");
        b.base_url = Some("http://localhost:3210".into());
        sync_cards(&mut cards, std::slice::from_ref(&b), None);
        assert!(cards[&b.id].secret.is_empty());
    }
}
