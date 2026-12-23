//! "<tool> not installed" with install instructions. The core marks a spawn that found no executable
//! with a `MISSING_CLI:<tool>` error; wherever one is about to be shown, it
//! becomes a plain sentence and opens this dialog once per tool.

use std::collections::HashSet;

use claudette::missing_cli::{MissingCli, SPAWN_ERR_PREFIX, guidance_for};
use egui::{Align, Frame, Id, Layout, Margin, RichText, ScrollArea, Stroke, Ui};

use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};

#[derive(Debug, Default)]
pub struct State {
    pub open: Option<MissingCli>,
    /// Closed once; later failures of the same tool stay quiet.
    dismissed: HashSet<String>,
}

/// The tool named by a sentinel anywhere in `message` (callers wrap it).
fn tool_in(message: &str) -> Option<&str> {
    let rest = &message[message.find(SPAWN_ERR_PREFIX)? + SPAWN_ERR_PREFIX.len()..];
    let tool = rest.split(": ").next()?.split_whitespace().next()?;
    Some(tool)
}

/// The sentence for a sentinel in `message`, and the tool it names.
pub fn plain(message: &str) -> Option<(String, String)> {
    let guidance = guidance_for(tool_in(message)?);
    let text = format!("{} is not installed.", guidance.display_name);
    Some((text, guidance.tool))
}

pub fn open(s: &mut AppState, tool: &str) {
    s.missing_cli.open = Some(guidance_for(tool));
}

fn rewrite(state: &mut State, message: &mut String) {
    let Some(tool) = tool_in(message) else {
        if let Some(text) = crate::views::chat::missing_worktree(message) {
            *message = text;
        }
        return;
    };
    let guidance = guidance_for(tool);
    *message = format!("{} is not installed.", guidance.display_name);
    if !state.dismissed.contains(&guidance.tool) {
        state.open = Some(guidance);
    }
}

/// Catch sentinels on the error surfaces before they are drawn.
pub fn sweep(s: &mut AppState) {
    let state = &mut s.missing_cli;
    s.toasts.each_message(|m| rewrite(state, m));
    if let Some(error) = s.repo_ops.add.as_mut().and_then(|a| a.error.as_mut()) {
        rewrite(state, error);
    }
}

fn close(state: &mut State) {
    if let Some(tool) = state.open.take() {
        state.dismissed.insert(tool.tool);
    }
}

pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    sweep(s);
    let Some(data) = s.missing_cli.open.as_ref() else {
        return;
    };
    let (width, height) = crate::ui::modal::bounds(ctx, 420.0);
    let modal = crate::ui::modal::new(Id::unique("missing-cli"))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(crate::ui::modal::frame(t))
        .show(ctx, |ui| {
            ui.set_width(width - 42.0);
            ui.spacing_mut().item_spacing.y = 12.0;
            body(ui, t, data, height - 130.0)
        });
    if modal.inner || modal.should_close() {
        close(&mut s.missing_cli);
    }
}

/// The dialog's content; true when Close was clicked.
fn body(ui: &mut Ui, t: &ThemeTokens, data: &MissingCli, max_height: f32) -> bool {
    let text = |s: &str, size: f32, color: egui::Color32| {
        RichText::new(s)
            .font(sans(size, Weight::Regular))
            .color(color)
    };
    ui.label(
        RichText::new(tf(
            "modals",
            "missing_cli_title",
            &[("name", &data.display_name)],
        ))
        .font(sans(16.0, Weight::SemiBold))
        .color(t.c.text_primary),
    );
    ScrollArea::vertical()
        .id_salt(("missing-cli", &data.tool))
        .max_height(max_height.max(60.0))
        .show(ui, |ui| {
            // Each block carries its own margin.
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.label(text(&data.purpose, 13.0, t.c.text_primary).line_height(Some(19.5)));
            ui.add_space(12.0);
            let platform = match data.platform.as_str() {
                "macos" => "macOS",
                "linux" => "Linux",
                "windows" => "Windows",
                other => other,
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let pre = format!("{} ", tr("modals", "missing_cli_platform_pre"));
                ui.label(text(&pre, 12.0, t.c.text_muted));
                ui.label(
                    RichText::new(platform)
                        .font(sans(12.0, Weight::SemiBold))
                        .color(t.c.text_muted),
                );
            });
            ui.add_space(12.0);
            if data.install_options.is_empty() {
                crate::views::workspace_dialogs::warning(
                    ui,
                    t,
                    tr("modals", "missing_cli_no_guidance"),
                );
            }
            for (i, option) in data.install_options.iter().enumerate() {
                if i > 0 {
                    ui.add_space(10.0);
                }
                ui.label(text(&option.label, 12.0, t.c.text_muted));
                if let Some(command) = &option.command {
                    ui.add_space(6.0);
                    command_row(ui, t, command);
                }
                if let Some(url) = &option.url {
                    ui.add_space(6.0);
                    if ui
                        .link(text(url, 12.0, t.c.text_primary).underline())
                        .clicked()
                    {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                    }
                }
            }
            if !data.install_options.is_empty() {
                ui.add_space(8.0);
            }
        });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        crate::ui::modal::primary_button(ui, t, tr("common", "close"), true).clicked()
    })
    .inner
}

/// The command in a code box with its Copy button.
fn command_row(ui: &mut Ui, t: &ThemeTokens, command: &str) {
    let id = Id::unique(("missing-cli-copied", command));
    let now = ui.input(|i| i.time);
    let copied = ui
        .data(|d| d.get_temp::<f64>(id))
        .is_some_and(|at| now - at < 2.0);
    let label = if copied {
        tr("modals", "missing_cli_copied")
    } else {
        tr("common", "copy")
    };
    let row = egui::vec2(ui.available_width(), 32.0);
    ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
        if crate::ui::modal::button(ui, t, label, false, true).clicked() {
            ui.ctx().copy_text(command.to_owned());
            ui.data_mut(|d| d.insert_temp(id, now));
        }
        let code = egui::vec2(ui.available_width(), row.y);
        ui.allocate_ui_with_layout(code, Layout::left_to_right(Align::Center), |ui| {
            Frame::NONE
                .fill(t.c.chat_input_bg)
                .stroke(Stroke::new(1.0, t.c.divider))
                .corner_radius(6.0)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::horizontal().id_salt(id).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(command)
                                    .font(mono(12.0, Weight::Regular))
                                    .color(t.c.text_primary),
                            )
                            .extend(),
                        );
                    });
                });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::ToastKind;

    #[test]
    fn a_missing_tool_opens_install_help_once() {
        let mut s = AppState::default();
        s.toasts
            .push(ToastKind::Error, "Failed to start: MISSING_CLI:git");
        sweep(&mut s);
        let open = s.missing_cli.open.as_ref().expect("dialog");
        assert_eq!(open.tool, "git");
        assert!(!open.install_options.is_empty());
        let mut shown = Vec::new();
        s.toasts.each_message(|m| shown.push(m.clone()));
        assert_eq!(shown, [format!("{} is not installed.", open.display_name)]);

        close(&mut s.missing_cli);
        s.toasts
            .push(ToastKind::Error, "MISSING_CLI:git: not found");
        sweep(&mut s);
        assert!(s.missing_cli.open.is_none(), "dismissed tools stay quiet");
        assert_eq!(tool_in("nothing to see"), None);
    }
}
