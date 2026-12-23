//! Why the last turn failed, with a way out where there is one.

use claudette::missing_cli::MISSING_CWD_PREFIX;
use egui::text::LayoutJob;
use egui::{Frame, Margin, RichText, Stroke, Ui};

use super::RowCx;
use super::footer::Intent;
use crate::backend::lifecycle::ScriptChoice;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{Button, radius};
use crate::views::missing_cli;
use crate::workspace_ops::WsAction;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Act {
    InstallHelp(String),
    Archive,
    Recreate,
    PickModel,
}

impl Act {
    pub fn apply(self, ui: &Ui, s: &mut AppState, ws: &str, cs: &str) {
        match self {
            Self::InstallHelp(tool) => missing_cli::open(s, &tool),
            // The directory a script would run in is gone.
            Self::Archive => s.act(Action::Workspace(WsAction::ArchiveNow {
                workspace_id: ws.into(),
                script: ScriptChoice::Skip,
                remember_auto_run: false,
                require_idle: false,
            })),
            Self::Recreate => s.recreate_worktree(ws.into()),
            Self::PickModel => crate::views::chat::model_picker::open(ui.ctx(), cs),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    MissingCli(String),
    MissingWorktree,
    ContextFull,
    Other,
}

/// Recognizes a context-window overflow in a failed turn's message.
const CONTEXT_FULL: [&str; 6] = [
    "context length",
    "tokens to keep",
    "context window",
    "exceeds the maximum",
    "input is too long",
    "prompt is too long",
];

fn read(error: &str) -> (String, Kind) {
    if let Some((text, tool)) = missing_cli::plain(error) {
        return (text, Kind::MissingCli(tool));
    }
    if let Some(text) = missing_worktree(error) {
        return (text, Kind::MissingWorktree);
    }
    let lower = error.to_lowercase();
    let kind = if CONTEXT_FULL.iter().any(|n| lower.contains(n)) {
        Kind::ContextFull
    } else {
        Kind::Other
    };
    (error.to_owned(), kind)
}

/// The core's `MISSING_CWD:<path>`, in words.
pub(crate) fn missing_worktree(error: &str) -> Option<String> {
    let at = error.find(MISSING_CWD_PREFIX)?;
    let path = &error[at + MISSING_CWD_PREFIX.len()..];
    Some(format!(
        "Workspace directory is missing: {path}. \
         The worktree was deleted or moved — recreate it, or archive this workspace."
    ))
}

/// Drop a workspace's "directory is missing" failures once it is back.
pub(crate) fn recovered(s: &mut AppState, ws: &str) {
    let Some(sessions) = s.sessions.get(ws) else {
        return;
    };
    for row in sessions {
        if s.failed_turns
            .get(&row.id)
            .is_some_and(|e| e.contains(MISSING_CWD_PREFIX))
        {
            s.failed_turns.remove(&row.id);
        }
    }
}

pub(super) fn show(ui: &mut Ui, rc: &RowCx, error: &str) {
    let t = rc.t;
    let (text, kind) = read(error);
    let set = |act| rc.intent.set(Some(Intent::Failure(act)));
    ui.add_space(12.0);
    Frame::NONE
        .fill(t.c.accent_error_bg)
        .stroke(Stroke::new(1.0, t.c.accent_error_border))
        .corner_radius(radius(8.))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let link = match &kind {
                Kind::MissingCli(tool) => {
                    Some(("missing_cli_inline_link", Act::InstallHelp(tool.clone())))
                }
                Kind::ContextFull => Some(("context_overflow_pick_model", Act::PickModel)),
                _ => None,
            };
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                let font = sans(13., Weight::Regular);
                let mut text = LayoutJob::simple(text, font.clone(), t.c.accent_error, 0.);
                text.wrap.break_anywhere = false;
                text.sections[0].format.line_height = Some(19.);
                ui.label(text);
                if let Some((key, act)) = link {
                    let label = RichText::new(format!("{} →", tr("chat", key)))
                        .font(font)
                        .line_height(Some(19.))
                        .underline()
                        .color(t.c.accent_primary);
                    if ui.link(label).clicked() {
                        set(act);
                    }
                }
            });
            if kind == Kind::MissingWorktree {
                ui.add_space(8.);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.;
                    for (key, act) in [
                        ("missing_worktree_archive", Act::Archive),
                        ("missing_worktree_recreate", Act::Recreate),
                    ] {
                        if Button::new(tr("chat", key))
                            .small()
                            .enabled(!rc.restoring)
                            .show(ui, t)
                            .clicked()
                        {
                            set(act);
                        }
                    }
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Command;
    use crate::state::tests_support::{session, workspace};

    #[test]
    fn known_failures_offer_their_way_out() {
        let (text, kind) = read("Failed to start: MISSING_CLI:claude");
        assert!(text.ends_with("is not installed."), "{text}");
        assert_eq!(kind, Kind::MissingCli("claude".into()));

        let (text, kind) = read("MISSING_CWD:/tmp/a: b");
        assert!(text.starts_with("Workspace directory is missing: /tmp/a: b."));
        assert_eq!(kind, Kind::MissingWorktree);

        assert_eq!(
            read("This model's maximum context length is 8192").1,
            Kind::ContextFull
        );
        assert_eq!(read("exit code 1"), ("exit code 1".into(), Kind::Other));
    }

    #[test]
    fn recreating_asks_once_and_clears_the_failure() {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.sessions
            .insert("w".into(), vec![session("a", "w"), session("b", "w")]);
        s.failed_turns
            .insert("a".into(), "MISSING_CWD:/tmp/x".into());
        s.failed_turns.insert("b".into(), "exit code 1".into());
        egui::__run_test_ui(|ui| {
            Act::Recreate.apply(ui, &mut s, "w", "a");
            Act::Recreate.apply(ui, &mut s, "w", "a");
        });
        assert_eq!(
            s.outbox
                .iter()
                .filter(|c| matches!(c, Command::RestoreWorkspace { .. }))
                .count(),
            1
        );
        recovered(&mut s, "w");
        assert!(!s.failed_turns.contains_key("a") && s.failed_turns.contains_key("b"));
    }
}
