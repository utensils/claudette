//! Workspaces holding a fork's code: the banner that says why scripts and
//! environment are off, and the dialog that answers a request from the CLI.

use egui::{Context, Id, Key, Modifiers, Stroke, Ui, vec2};

use crate::backend::Command;
use crate::backend::code_trust::TrustCmd;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::icons;
use crate::ui::primitives::Button;

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Under every view of the workspace, since the gate affects them all. It
/// names the commit, and the answer covers only that one: the backend refuses
/// when the workspace has moved on since.
pub fn banner(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let Some(id) = s.selected_workspace.clone().filter(|id| {
        s.workspace(id)
            .is_some_and(crate::project::is_code_untrusted)
    }) else {
        return;
    };
    // Coming back to the banner asks again: the commit may have moved, and a
    // lookup that failed would otherwise keep the button off for good.
    let frame = ui.ctx().cumulative_frame_nr();
    let seen = Id::unique("untrusted-code-seen");
    let before = ui.data(|d| d.get_temp::<(String, u64)>(seen));
    ui.data_mut(|d| d.insert_temp(seen, (id.clone(), frame)));
    if before.is_none_or(|(ws, at)| ws != id || frame > at + 1) {
        s.reviews.heads.remove(&id);
        s.reviews.allow_errors.remove(&id);
    }
    if !s.reviews.heads.contains_key(&id) && s.reviews.head_asked.as_deref() != Some(&id) {
        s.reviews.head_asked = Some(id.clone());
        s.send(Command::Trust(TrustCmd::LoadHead {
            workspace_id: id.clone(),
        }));
    }
    let head = s.reviews.heads.get(&id).cloned();
    let error = s
        .reviews
        .allow_errors
        .get(&id)
        .cloned()
        .or_else(|| head.as_ref().and_then(|h| h.clone().err()));
    let head = head.and_then(Result::ok);
    let busy = s.reviews.allowing.contains(&id);
    egui::Panel::bottom("untrusted-code")
        .frame(
            egui::Frame::NONE
                .fill(t.c.accent_warning_bg)
                .inner_margin(egui::Margin::symmetric(16, 8)),
        )
        .show_separator_line(false)
        .resizable(false)
        .show(ui, |ui| {
            let top = ui.max_rect().top() - 8.0;
            ui.painter().hline(
                ui.max_rect().x_range().expand(16.0),
                top + 0.5,
                Stroke::new(1.0, t.c.accent_warning_border),
            );
            let label = tr("chat", "untrusted_code_label");
            ui.interact(
                ui.max_rect(),
                ui.scope_id().with("region"),
                egui::Sense::hover(),
            )
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, label));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let (icon, _) = ui.allocate_exact_size(vec2(16.0, 32.0), egui::Sense::hover());
                icons::paint(
                    ui.painter(),
                    egui::Rect::from_center_size(icon.center(), egui::Vec2::splat(16.0)),
                    "warning",
                    t.c.accent_warning,
                );
                let allow = tr("chat", "untrusted_code_allow");
                let button = ui
                    .painter()
                    .layout_no_wrap(allow.into(), Type::Caption.font(), t.c.text_primary)
                    .size()
                    .x
                    + 24.0;
                let width = (ui.available_width() - button - 12.0).max(80.0);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let mut line = |text: String, font: egui::FontId, color| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(text).font(font).color(color))
                                .wrap(),
                        )
                    };
                    line(
                        tr("chat", "untrusted_code_message").into(),
                        Type::Body.font(),
                        t.c.text_primary,
                    );
                    if let Some(head) = &head {
                        line(
                            tf("chat", "untrusted_code_commit", &[("commit", &short(head))]),
                            mono(Type::Caption.size(), Weight::Regular),
                            t.c.text_muted,
                        );
                    }
                    if let Some(error) = &error {
                        let text = tf("chat", "untrusted_code_allow_failed", &[("error", error)]);
                        line(text.clone(), Type::Body.font(), t.c.status_stopped).widget_info(
                            || egui::WidgetInfo::labeled(egui::Role::Alert, true, &text),
                        );
                    }
                });
                if Button::new(allow)
                    .small()
                    .enabled(!busy && head.is_some())
                    .show(ui, t)
                    .clicked()
                    && let Some(head_sha) = head.clone()
                {
                    s.reviews.allow_errors.remove(&id);
                    s.reviews.allowing.insert(id.clone());
                    s.send(Command::Trust(TrustCmd::Allow {
                        workspace_id: id.clone(),
                        head_sha,
                    }));
                }
            });
        });
}

/// Asks before a request from the local socket (`claudette workspace
/// allow-code`) may allow a fork's code: an agent could have sent it. Its own
/// modal, so it never replaces a dialog the user is filling in.
pub fn dialog(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(request) = s.reviews.request.clone() else {
        return;
    };
    let id = Id::unique("allow-code-request");
    let (width, _) = crate::ui::modal::bounds(ctx, 420.0);
    let error = s.reviews.request_error.clone();
    let answering = s.reviews.answering.as_deref() == Some(&request.request_id);
    // Enter must not allow anything when the dialog appears while typing.
    let focus = ctx.data(|d| d.get_temp::<String>(id)) != Some(request.request_id.clone());
    let mut answer = None;
    let modal = crate::ui::modal::new(id)
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(crate::ui::modal::frame(t))
        .show(ctx, |ui| {
            ui.set_width(width - 42.0);
            ui.spacing_mut().item_spacing.y = 16.0;
            let mut text = |text: String, font: egui::FontId, color| {
                ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap());
            };
            text(
                tr("chat", "untrusted_code_request_title").into(),
                Type::TitleLg.font(),
                t.c.text_primary,
            );
            text(
                tf(
                    "chat",
                    "untrusted_code_request_message",
                    &[
                        ("name", &request.workspace_name),
                        ("commit", &short(&request.head_sha)),
                    ],
                ),
                Type::Body.font(),
                t.c.text_primary,
            );
            if let Some(error) = &error {
                text(
                    tf("chat", "untrusted_code_allow_failed", &[("error", error)]),
                    Type::Body.font(),
                    t.c.status_stopped,
                );
            }
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(8.0);
                let cancel = crate::ui::modal::button(ui, t, tr("common", "cancel"), false, true);
                if focus {
                    cancel.request_focus();
                }
                if cancel.clicked() {
                    answer = Some(false);
                }
                if error.is_none()
                    && crate::ui::modal::button(
                        ui,
                        t,
                        tr("chat", "untrusted_code_allow"),
                        false,
                        !answering,
                    )
                    .clicked()
                {
                    answer = Some(true);
                }
            });
        });
    ctx.data_mut(|d| d.insert_temp(id, request.request_id.clone()));
    if modal.should_close() || ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        answer = Some(false);
    }
    let Some(allowed) = answer else {
        return;
    };
    if error.is_some() {
        // Already answered; this only closes the failure.
        s.reviews.request = None;
        s.reviews.request_error = None;
        return;
    }
    s.reviews.answering = Some(request.request_id.clone());
    s.send(Command::Trust(TrustCmd::Answer {
        request_id: request.request_id,
        allowed,
    }));
}

#[cfg(test)]
#[path = "untrusted_tests.rs"]
mod tests;
