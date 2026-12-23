//! The add-remote modal (a connection string), the pairing modal (the token of
//! a Nearby server) and the first-contact certificate (TOFU) confirmation.

use egui::{Context, Id, Key};

use super::{RemoteAction, act, dialog, error_line, small, title};
use crate::backend::remote::format_fingerprint;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::modal::{button, primary_button};
use crate::ui::primitives::{label, text};
use crate::views::workspace_dialogs;

pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let mut acts: Vec<RemoteAction> = Vec::new();
    let r = &mut s.remote;
    let dismissed = dialog(ctx, t, "remote-machines", 420. - super::FRAME, |ui| {
        title(ui, t, tr("modals", "add_remote_title"));
        small(
            ui,
            tr("modals", "add_remote_conn_label"),
            12.0,
            t.c.text_muted,
        );
        ui.add_space(4.);
        let resp = workspace_dialogs::input(
            ui,
            t,
            &mut r.conn_input,
            tr("modals", "add_remote_conn_placeholder"),
            Id::unique("remote-conn-input"),
            ui.available_width(),
        );
        if r.focus_connection && !ui.is_sizing_pass() {
            r.focus_connection = false;
            resp.request_focus();
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(6.);
        small(ui, tr("modals", "add_remote_conn_hint"), 11.0, t.c.text_dim);
        error_line(ui, t, r.error.as_deref());
        ui.add_space(14.);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if button(ui, t, tr("common", "cancel"), false, true).clicked() {
                acts.push(RemoteAction::Close);
            }
            let submit = if r.adding {
                tr("modals", "add_remote_connecting")
            } else {
                tr("modals", "add_remote_confirm")
            };
            let ready = !r.adding && !r.conn_input.trim().is_empty();
            if (primary_button(ui, t, submit, !r.adding).clicked() || enter) && ready {
                acts.push(RemoteAction::SubmitConnectionString);
            }
        });
    });
    if dismissed {
        acts.push(RemoteAction::Close);
    }
    for a in acts {
        act(s, a);
    }
}

/// A Nearby entry advertising this machine's own certificate.
pub(crate) fn is_own(own_fp: &str, prefix: &str) -> bool {
    !own_fp.is_empty() && !prefix.is_empty() && own_fp.starts_with(prefix)
}

/// The pairing token for a Nearby server.
pub fn show_pair(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    // The certificate question covers it until answered.
    if s.remote.trust.is_some() {
        return;
    }
    let Some(p) = s.remote.pair.as_mut() else {
        return;
    };
    let mut acts = Vec::new();
    let name = if p.name.is_empty() {
        p.host.clone()
    } else {
        p.name.clone()
    };
    let title = tf("modals", "pair_remote_title", &[("name", &name)]);
    let id = Id::unique("remote-pair");
    let dismissed = workspace_dialogs::modal(ctx, t, id, &title, 420.0, |ui| {
        let line = |s: &str, size, height: f32| {
            egui::RichText::new(s)
                .font(sans(size, Weight::Regular))
                .line_height(Some(height))
                .color(t.c.text_muted)
        };
        ui.spacing_mut().item_spacing.y = 0.;
        // Fields are 34pt tall, border and padding included.
        ui.spacing_mut().interact_size.y = 20.;
        label(ui, line(tr("modals", "pair_remote_token_label"), 12., 18.6));
        ui.add_space(4.);
        let resp = workspace_dialogs::input(
            ui,
            t,
            &mut p.token,
            "",
            Id::unique("remote-pair-token"),
            ui.available_width(),
        );
        if std::mem::take(&mut p.just_opened) {
            resp.request_focus();
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(4.);
        let at = format!("{}:{}", p.host, p.port);
        let hint = tf("modals", "pair_remote_hint", &[("host", &at)]);
        ui.add(egui::Label::new(line(&hint, 11., 17.05)).wrap());
        if let Some(error) = &p.error {
            ui.add_space(8.);
            error_line(ui, t, Some(error));
        }
        ui.add_space(16.);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if workspace_dialogs::action(ui, t, tr("common", "cancel"), false, true) {
                acts.push(RemoteAction::CancelPair);
            }
            let pair = if p.busy {
                tr("modals", "add_remote_connecting")
            } else {
                tr("modals", "pair_remote_confirm")
            };
            let sent = workspace_dialogs::action(ui, t, pair, true, !p.busy) || enter;
            // Pair is not dimmed for an empty token; it is ignored.
            if sent && !p.token.trim().is_empty() {
                acts.push(RemoteAction::SubmitPair);
            }
        });
    });
    if dismissed {
        acts.push(RemoteAction::CancelPair);
    }
    for a in acts {
        act(s, a);
    }
}

/// First contact (TOFU): show the certificate and only send the pairing
/// token once the user trusts it; the fingerprint is then pinned.
pub fn show_trust(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(tp) = s.remote.trust.clone() else {
        return;
    };
    let mut acts = Vec::new();
    let dismissed = dialog(ctx, t, "remote-trust", 460.0, |ui| {
        label(
            ui,
            text("Trust this machine?", Type::Title, t.c.text_primary),
        );
        ui.add_space(12.0);
        let body = format!(
            "{}:{} presented a certificate Claudette hasn't seen before. Check that the \
             fingerprint below matches the one shown on that machine (Share this machine) \
             before pairing. It will be pinned, and any later change refused.",
            tp.host, tp.port
        );
        ui.add(egui::Label::new(text(body, Type::Body, t.c.text_muted)).wrap());
        ui.add_space(12.0);
        label(
            ui,
            text("SHA-256 fingerprint", Type::Caption, t.c.text_muted),
        );
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(format_fingerprint(&tp.fingerprint, 32))
                    .font(mono(Type::Caption.size(), Weight::Regular))
                    .color(t.c.text_primary),
            )
            .wrap()
            .selectable(true),
        );
        if tp.matches_advertised {
            ui.add_space(8.0);
            label(
                ui,
                text(
                    "Matches the fingerprint this server advertised on the network.",
                    Type::Caption,
                    t.c.accent_success,
                ),
            );
        }
        ui.add_space(16.0);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8., 4.);
            if button(ui, t, tr("common", "cancel"), false, true).clicked() {
                acts.push(RemoteAction::CancelTrust);
            }
            if primary_button(ui, t, "Trust and pair", true).clicked() {
                acts.push(RemoteAction::Trust);
            }
        });
    });
    if dismissed {
        acts.push(RemoteAction::CancelTrust);
    }
    for a in acts {
        s.act(Action::Remote(a));
    }
}
