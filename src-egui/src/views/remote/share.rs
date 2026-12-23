//! Share this machine: start / stop the in-process host,
//! the connection string and its QR code, live client count, paired
//! devices, and Reset pairing.

use std::time::{Duration, Instant};

use egui::{Align, Context, Layout, Sense, vec2};

use super::{RemoteAction, act, error_line, modal, qr, title};
use crate::backend::remote::format_fingerprint;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::modal::button;
use crate::ui::primitives::{label, text};

/// How often the open dialog refreshes the client count.
const POLL: Duration = Duration::from_secs(2);
/// The QR code's side in points.
const QR_SIDE: f32 = 220.0;

fn details_height(ctx: &Context) -> f32 {
    // Keep the 32pt actions and 12pt gap outside the scrolling details.
    (ctx.content_rect().height() * 0.8 - super::FRAME - 44.).max(86.)
}

pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    poll(ctx, s);
    let mut acts: Vec<Action> = Vec::new();
    let r = &mut s.remote;
    let host = r.host.clone();
    let busy = r.host_busy;
    // Rebuild the QR matrix only when the connection string changes.
    if let Some(cs) = host.connection_string.as_deref()
        && r.qr.as_ref().is_none_or(|(k, _)| k != cs)
    {
        r.qr = qr::Matrix::encode(cs).map(|m| (cs.to_string(), m));
    }
    let matrix = r.qr.as_ref().map(|(_, m)| m);
    let error = r.host_error.clone();
    let dismissed = modal(ctx, t, "remote-share", 420. - super::FRAME, |ui| {
        let height = details_height(ctx);
        ui.set_max_height(height + 44.);
        egui::ScrollArea::vertical()
            .id_salt(("sharing-details", host.running))
            .max_height(height)
            .min_scrolled_height(86.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                title(ui, t, tr("modals", "share_title"));
                if !host.running {
                    ui.add(
                egui::Label::new(text(
                    "Let your other devices (another Claudette, or the iOS app) work in this \
                     machine's workspaces over an encrypted connection on your network.",
                    Type::Body,
                    t.c.text_muted,
                ))
                .wrap(),
            );
                } else {
                    running_body(ui, t, &host, matrix, &mut acts);
                }
                error_line(ui, t, error.as_deref());
            });
        ui.add_space(20.0);
        crate::ui::modal::actions(ui, |ui| {
            use crate::ui::modal::{button, primary_button};
            ui.spacing_mut().item_spacing.y = 6.;
            ui.spacing_mut().item_spacing.x = 8.0;
            if host.running {
                if button(ui, t, tr("modals", "share_reset"), false, !busy).clicked() {
                    acts.push(Action::Remote(RemoteAction::ConfirmReset));
                }
                if button(ui, t, tr("modals", "share_stop"), false, !busy).clicked() {
                    acts.push(Action::Remote(RemoteAction::StopSharing));
                }
            } else {
                let start = if busy { "Starting…" } else { "Start sharing" };
                if primary_button(ui, t, start, !busy).clicked() {
                    acts.push(Action::Remote(RemoteAction::StartSharing));
                }
            }
            let done = tr("modals", "share_done");
            let dismiss = if host.running {
                primary_button(ui, t, done, true)
            } else {
                button(ui, t, done, false, true)
            };
            if dismiss.clicked() {
                acts.push(Action::Remote(RemoteAction::Close));
            }
        });
    });
    if dismissed {
        acts.push(Action::Remote(RemoteAction::Close));
    }
    for a in acts {
        s.act(a);
    }
}

fn running_body(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    host: &crate::backend::remote::HostStatus,
    matrix: Option<&qr::Matrix>,
    acts: &mut Vec<Action>,
) {
    let cs = host.connection_string.clone().unwrap_or_default();
    label(
        ui,
        text(
            tr("modals", "share_conn_label"),
            Type::Caption,
            t.c.text_muted,
        ),
    );
    ui.add_space(6.0);
    // `.inputRow`: a single-line read-only field beside Copy.
    let row = vec2(ui.available_width(), 32.0);
    ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let copy = tr("common", "copy");
        let font = sans(13.0, Weight::Regular);
        let painter = ui.painter();
        let copy_width = painter
            .layout_no_wrap(copy.into(), font, t.c.text_primary)
            .size()
            .x
            + 34.0;
        let mut shown = cs.as_str();
        ui.add(
            egui::TextEdit::singleline(&mut shown)
                .font(sans(13.0, Weight::Regular))
                .text_color(t.c.text_primary)
                .background_color(t.c.chat_input_bg)
                .margin(egui::Margin::symmetric(12, 8))
                // Less the field's own margin.
                .desired_width(ui.available_width() - copy_width - 8.0 - 24.0),
        );
        if button(ui, t, copy, false, true).clicked() {
            acts.push(Action::Copy(cs.clone()));
        }
    });
    ui.add_space(6.0);
    ui.add(
        egui::Label::new(text(
            tr("modals", "share_conn_hint"),
            Type::Caption,
            t.c.text_dim,
        ))
        .wrap(),
    );
    if let Some(m) = matrix {
        ui.add_space(10.0);
        label(
            ui,
            text(
                tr("modals", "share_qr_label"),
                Type::Caption,
                t.c.text_muted,
            ),
        );
        ui.add_space(6.0);
        egui::Frame::NONE
            .fill(t.c.chat_input_bg)
            .stroke(egui::Stroke::new(1., t.c.divider))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    // Leave the whole quiet zone in view even at large text sizes.
                    let side = QR_SIDE
                        .min(ui.available_width())
                        .min((details_height(ui.ctx()) - 40.).max(72.));
                    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                    if ui.is_rect_visible(rect) {
                        m.paint(ui.painter(), rect, ui.ctx().pixels_per_point());
                    }
                    resp.on_hover_text(tr("modals", "share_qr_alt"));
                });
            });
        ui.add_space(6.);
        ui.add(
            egui::Label::new(text(
                tr("modals", "share_qr_hint"),
                Type::Caption,
                t.c.text_dim,
            ))
            .wrap(),
        );
    }
    ui.add_space(14.0);
    let clients = match host.connected_clients {
        1 => "1 device connected".to_string(),
        n => format!("{n} devices connected"),
    };
    let fp = host
        .cert_fingerprint
        .as_deref()
        .map(|f| format!("  ·  certificate {}", format_fingerprint(f, 8)))
        .unwrap_or_default();
    ui.add(
        egui::Label::new(text(
            format!("{clients}{fp}"),
            Type::Caption,
            t.c.text_muted,
        ))
        .wrap(),
    );
    ui.add_space(12.0);
    ui.add(
        egui::Label::new(text(
            tr("modals", "share_reset_hint"),
            Type::Caption,
            t.c.text_dim,
        ))
        .wrap(),
    );
    if !host.paired_devices.is_empty() {
        ui.add_space(8.0);
        label(ui, text("Paired devices", Type::Caption, t.c.text_muted));
        ui.add_space(4.0);
        for d in &host.paired_devices {
            ui.add(
                egui::Label::new(text(
                    format!("{} — last seen {}", d.name, d.last_seen),
                    Type::Caption,
                    t.c.text_dim,
                ))
                .wrap(),
            );
        }
    }
}

/// While open, refresh the status (client count) every [`POLL`].
fn poll(ctx: &Context, s: &mut AppState) {
    let due = s.remote.host_polled.is_none_or(|at| at.elapsed() >= POLL);
    if due {
        s.remote.host_polled = Some(Instant::now());
        if s.remote.host.running {
            act(s, RemoteAction::RefreshHost);
        }
    }
    ctx.request_repaint_after(POLL);
}
