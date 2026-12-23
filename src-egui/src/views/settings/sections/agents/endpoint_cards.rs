//! The API endpoints card with its tabs (`ApiEndpointsCard` /
//! `EndpointTabs` / `ApiEndpointAddForm`) and the custom ACP form
//! (`AcpBackendAddForm`).

use claudette::agent_backend::AgentBackendConfig;
use egui::{Id, Ui};

use super::backend_cards::card;
use super::kit::{self, s_t, send};
use super::models_logic as logic;
use crate::backend::settings::agents::Cmd;
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::widgets;

#[derive(Debug, Default)]
pub struct EndpointsUi {
    pub selected: Option<String>,
    pub adding: bool,
    pub form: EndpointForm,
    /// The id an add is waiting on.
    pub pending: Option<String>,
    pub(super) renaming: Option<super::endpoint_tabs::Rename>,
}

#[derive(Debug, Default)]
pub struct EndpointForm {
    pub base_url: String,
    pub secret: String,
    pub error: Option<String>,
    /// The key is being tested, so the save alone does not end the add.
    pub(super) testing: bool,
    /// The stored endpoint a retry updates rather than adding a second.
    created: Option<String>,
}

impl EndpointsUi {
    /// The add is over; show the endpoint it made, if any.
    fn finish(&mut self, created: Option<String>) {
        *self = EndpointsUi {
            selected: created.or_else(|| self.selected.take()),
            ..Default::default()
        };
    }

    /// The add's save landed.
    pub(super) fn saved(&mut self, id: &str) {
        if self.pending.as_deref() == Some(id) && !self.form.testing {
            self.finish(Some(id.to_string()));
        }
    }

    /// The test of a just-added endpoint finished (`Err` keeps the form).
    pub(super) fn tested(&mut self, id: &str, result: Result<(), &str>) {
        if self.pending.as_deref() != Some(id) || !self.form.testing {
            return;
        }
        match result {
            Ok(()) => self.finish(Some(id.to_string())),
            Err(error) => {
                self.pending = None;
                self.form.testing = false;
                self.form.created = Some(id.to_string());
                self.form.error = Some(crate::i18n::tf(
                    "settings",
                    "models_endpoint_add_test_failed",
                    &[("error", &error)],
                ));
            }
        }
    }
}

/// `ApiEndpointsCard`: a tab per endpoint, the selected one's card below.
pub fn endpoints_card(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    eps: &[AgentBackendConfig],
    existing: &[String],
    can_add: bool,
) {
    let e = &s.settings_ui.agents.models.endpoints;
    let Some(sel) = e
        .selected
        .as_ref()
        .and_then(|id| eps.iter().find(|b| &b.id == id))
        .or_else(|| eps.iter().find(|b| b.enabled))
        .or_else(|| eps.first())
        .cloned()
    else {
        return;
    };
    if e.adding {
        ui.add_space(20.);
        super::endpoint_tabs::show(ui, s, cx, eps, &sel, can_add);
        add_endpoint_form(ui, s, cx, existing);
    } else {
        card(ui, s, cx, &sel, Some((eps, can_add)));
    }
}

/// `ApiEndpointAddForm`: Base URL + key. With a key, the endpoint is
/// tested right after it is saved; a failed test keeps the form open.
fn add_endpoint_form(ui: &mut Ui, s: &mut AppState, cx: &Cx, existing: &[String]) {
    let t_ = cx.t;
    let e = &mut s.settings_ui.agents.models.endpoints;
    let busy = e.pending.is_some();
    ui.add_space(8.0);
    kit::text(
        ui,
        s_t("models_endpoint_add_desc"),
        13.0,
        crate::theme::fonts::Weight::Regular,
        t_.c.text_muted,
    );
    if let Some(err) = &e.form.error {
        kit::error_box(ui, t_, err);
    }
    ui.add_space(12.0);
    let mut submit = false;
    kit::pairs(ui, 2, |ui, i| {
        if i == 0 {
            submit |= kit::labeled_input(
                ui,
                t_,
                Id::unique("endpoint-add-url"),
                s_t("models_backend_base_url"),
                &mut e.form.base_url,
                "https://example.com/v1",
            ) && ui.input(|i| i.key_pressed(egui::Key::Enter));
        } else {
            kit::small_label(ui, t_, s_t("models_backend_secret"));
            let w = ui.available_width();
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(w, widgets::INPUT_H), egui::Sense::hover());
            ui.put(
                rect,
                egui::TextEdit::singleline(&mut e.form.secret)
                    .id(Id::unique("endpoint-add-secret"))
                    .password(true)
                    .hint_text(s_t("models_backend_secret")),
            );
        }
    });
    let mut cancel = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        submit |= kit::button(ui, t_, s_t("models_endpoint_add_submit"), !busy).clicked();
        let label = s_t(if e.form.created.is_some() {
            "models_endpoint_add_close"
        } else {
            "models_endpoint_add_cancel"
        });
        cancel = kit::button(ui, t_, label, !busy).clicked();
    });
    ui.add_space(16.0);
    super::models::divider(ui, cx);
    if cancel {
        e.finish(e.form.created.clone());
        return;
    }
    if submit && !busy {
        let url = logic::normalize_endpoint_url(&e.form.base_url);
        if url.is_empty() {
            e.form.error = Some(s_t("models_endpoint_add_required").to_string());
            return;
        }
        e.form.error = None;
        let mut next = logic::build_api_endpoint(&url, existing);
        if let Some(id) = &e.form.created {
            next.auth_ref = Some(format!("agent-backend:{id}"));
            next.id = id.clone();
        }
        e.pending = Some(next.id.clone());
        let key = e.form.secret.trim().to_string();
        e.form.testing = !key.is_empty();
        send(s, Cmd::SaveBackend(Box::new(next.clone())));
        if !key.is_empty() {
            // Saves the key with the card, then `test_agent_backend`.
            super::net_ui::test_new(s, next, key);
        }
    }
}

// --------------------------------------------------------------------- ACP

#[derive(Debug, Default)]
pub struct AcpForm {
    pub label: String,
    pub command: String,
    pub args: String,
    pub error: Option<String>,
    pub pending: Option<String>,
}

/// `AcpBackendAddForm`.
pub fn acp_form(ui: &mut Ui, s: &mut AppState, cx: &Cx, existing: &[String]) {
    let t_ = cx.t;
    ui.add_space(16.0);
    let open = s.settings_ui.agents.models.acp.is_some();
    kit::provider_row(ui, 160., |ui, width, actions_layout| {
        ui.vertical(|ui| {
            ui.set_width(width);
            kit::label_desc(
                ui,
                t_,
                s_t("models_acp_add_title"),
                s_t("models_acp_add_desc"),
            );
        });
        if !open {
            if ui.layout().main_dir == egui::Direction::TopDown {
                ui.add_space(8.);
            }
            ui.with_layout(actions_layout, |ui| {
                if kit::icon_btn(ui, t_, None, s_t("models_acp_add_button"), true).clicked() {
                    s.settings_ui.agents.models.acp = Some(AcpForm::default());
                }
            });
        }
    });
    let Some(f) = s.settings_ui.agents.models.acp.as_mut() else {
        ui.add_space(16.0);
        super::models::divider(ui, cx);
        return;
    };
    if let Some(e) = &f.error {
        kit::error_box(ui, t_, e);
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (label, command, args) in logic::ACP_PRESETS {
            if kit::button(ui, t_, label, true).clicked() {
                f.label = label.to_string();
                f.command = command.to_string();
                f.args = args.to_string();
                f.error = None;
            }
        }
    });
    ui.add_space(12.0);
    kit::pairs(ui, 3, |ui, i| {
        let (fid, label, buf, ph) = match i {
            0 => (
                "acp-name",
                "models_acp_name_label",
                &mut f.label,
                "models_acp_name_placeholder",
            ),
            1 => (
                "acp-command",
                "models_acp_command_label",
                &mut f.command,
                "models_acp_command_placeholder",
            ),
            _ => (
                "acp-args",
                "models_acp_args_label",
                &mut f.args,
                "models_acp_args_placeholder",
            ),
        };
        kit::labeled_input(ui, t_, Id::unique(fid), s_t(label), buf, s_t(ph));
    });
    let busy = f.pending.is_some();
    let mut submit = false;
    let mut cancel = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        submit = kit::button(ui, t_, s_t("models_acp_add_submit"), !busy).clicked();
        cancel = kit::button(ui, t_, s_t("models_acp_add_cancel"), !busy).clicked();
    });
    ui.add_space(16.0);
    super::models::divider(ui, cx);
    if cancel {
        s.settings_ui.agents.models.acp = None;
    } else if submit {
        if f.label.trim().is_empty() || f.command.trim().is_empty() {
            f.error = Some(s_t("models_acp_add_required").to_string());
            return;
        }
        f.error = None;
        let next = logic::build_custom_acp(
            &f.label,
            &f.command,
            logic::parse_acp_args(&f.args),
            existing,
        );
        f.pending = Some(next.id.clone());
        send(s, Cmd::SaveBackend(Box::new(next)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adding() -> EndpointsUi {
        let mut e = EndpointsUi {
            adding: true,
            pending: Some("x".into()),
            ..Default::default()
        };
        e.form.testing = true;
        e
    }

    #[test]
    fn a_failed_test_keeps_the_add_form() {
        let mut e = adding();
        e.saved("x");
        assert!(e.adding, "the test is still running");
        e.tested("x", Err("401"));
        assert!(e.adding && e.pending.is_none());
        assert_eq!(e.form.created.as_deref(), Some("x"));
        assert!(e.form.error.as_deref().is_some_and(|m| m.contains("401")));
        e.pending = Some("x".into());
        e.form.testing = true;
        e.tested("x", Ok(()));
        assert!(!e.adding);
        assert_eq!(e.selected.as_deref(), Some("x"));
    }
}
