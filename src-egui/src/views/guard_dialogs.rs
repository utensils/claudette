//! Guard modals (state and reducers in `guards`):
//!
//! - **Archive script consent**: the
//!   script, where it comes from, "Always run archive scripts for this
//!   repo", then Run & Archive / Archive without running / Cancel.
//! - **Save conflict**: the file changed (or vanished) on disk since the
//!   buffer was loaded; Overwrite / Reload from disk / Cancel.

use egui::{Context, Id, Ui, vec2};

use crate::backend::guards::ScriptSource;
use crate::guards::GuardAction;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::primitives::{Button, ButtonVariant, Level, label, radius, surface_frame, text};
use crate::views::workspace_dialogs::{action, modal as card, remember, script_preview, warning};

fn modal(ctx: &Context, t: &ThemeTokens, id: &str, body: impl FnOnce(&mut Ui)) -> bool {
    crate::ui::modal::new(Id::unique(id))
        .backdrop_color(t.c.overlay_bg)
        .frame(
            surface_frame(t, Level::Overlay, 20.0)
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            ui.set_width(480.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            body(ui);
        })
        .should_close()
}

pub fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    show_archive(ctx, t, s);
    show_conflict(ctx, t, s);
}

fn show_archive(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(c) = s.guards.archive_consent.as_mut() else {
        return;
    };
    let mut act = None;
    let id = Id::unique("archive-script-consent");
    let title = tr("modals", "archive_script_title");
    // 420 would be too narrow: there is no Cancel button to fit beside the two.
    let dismissed = card(ctx, t, id, title, 444.0, |ui| {
        let source = match c.script.source {
            ScriptSource::RepoConfig => ".claudette.json",
            ScriptSource::Settings => tr("modals", "setup_script_source_repo_settings"),
        };
        warning(
            ui,
            t,
            &tf("modals", "archive_script_warning", &[("source", &source)]),
        );
        let label = tr("modals", "archive_script_label");
        script_preview(ui, t, label, &c.script.script);
        let always = tr("modals", "archive_script_always_run");
        remember(ui, t, &mut c.always_run, always);
        ui.add_space(16.0);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            if action(ui, t, tr("common", "cancel"), false, true) {
                act = Some(GuardAction::ArchiveCancel);
            }
            if action(ui, t, tr("modals", "archive_script_skip"), false, true) {
                act = Some(GuardAction::ArchiveSkip);
            }
            if action(ui, t, tr("modals", "archive_script_confirm"), true, true) {
                act = Some(GuardAction::ArchiveRun);
            }
        });
    });
    if dismissed && act.is_none() {
        act = Some(GuardAction::ArchiveCancel);
    }
    if let Some(a) = act {
        s.act(Action::Guard(a));
    }
}

/// The conflict modal's title and body.
pub fn conflict_text(path: &str, deleted: bool) -> (&'static str, String) {
    if deleted {
        (
            "File deleted on disk",
            format!(
                "{path} was deleted outside Claudette since you opened it. Saving recreates it with your edits."
            ),
        )
    } else {
        (
            "File changed on disk",
            format!(
                "{path} changed outside Claudette since you opened it. Overwrite it with your edits, or reload the version on disk and discard them?"
            ),
        )
    }
}

fn show_conflict(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(c) = s.guards.conflict.clone() else {
        return;
    };
    let mut act = None;
    let dismissed = modal(ctx, t, "save-conflict", |ui| {
        let (title, body) = conflict_text(&c.path, c.deleted);
        label(ui, text(title, Type::Title, t.c.text_primary));
        ui.add_space(10.0);
        ui.add(egui::Label::new(text(body, Type::Body, t.c.text_muted)).wrap());
        ui.add_space(18.0);
        crate::ui::modal::actions(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(tr("common", "cancel")).show(ui, t).clicked() {
                act = Some(GuardAction::ConflictCancel);
            }
            if !c.deleted && Button::new("Reload from disk").show(ui, t).clicked() {
                act = Some(GuardAction::ConflictReload);
            }
            let overwrite = if c.deleted {
                "Save anyway"
            } else {
                "Overwrite"
            };
            if Button::new(overwrite)
                .variant(ButtonVariant::Destructive)
                .show(ui, t)
                .clicked()
            {
                act = Some(GuardAction::ConflictOverwrite);
            }
        });
    });
    if dismissed && act.is_none() {
        act = Some(GuardAction::ConflictCancel);
    }
    if let Some(a) = act {
        s.act(Action::Guard(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_text_names_the_file_and_the_kind_of_change() {
        let (title, body) = conflict_text("src/a.rs", false);
        assert_eq!(title, "File changed on disk");
        assert!(body.starts_with("src/a.rs changed"));
        let (title, body) = conflict_text("src/a.rs", true);
        assert_eq!(title, "File deleted on disk");
        assert!(body.contains("recreates"));
    }
}
