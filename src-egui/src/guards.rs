//! Data-loss guards: what the shell asks before it throws work away.
//!
//! - **Quit / window close** while agent turns run or editor buffers are
//!   unsaved: the close is cancelled and a confirmation lists both counts
//!   (`OsAction::Quit` asks the same way).
//! - **Editor save conflicts**: the file changed on disk since the buffer
//!   was loaded or last saved (`editor::save`); overwrite, reload or cancel.
//! - **Delete workspace**: the confirmation shows what would be lost
//!   (commits not on the base branch, uncommitted files, unsaved buffers),
//!   from a git preflight (`backend::guards`).
//! - **Archive workspace**: unsaved buffers are confirmed first; a
//!   repository archive script that is not set to auto-run gets the
//!   review / run / skip modal.

use std::collections::{HashMap, HashSet};

use crate::backend::guards::{ArchiveScript, DeletionLoss, GuardCmd, GuardUpdate};
use crate::backend::lifecycle::ScriptChoice;
use crate::backend::{Command, ToastKind};
use crate::i18n::t;
use crate::state::{Action, AppState};
use crate::ui::modal::Confirm;
use crate::workspace_ops::WsAction;

#[derive(Debug, Default)]
pub struct GuardsUi {
    /// The archive-script consent modal.
    pub archive_consent: Option<ArchiveConsent>,
    /// The editor save conflict modal.
    pub conflict: Option<SaveConflict>,
    /// The user confirmed quitting: the next close request goes through.
    pub quit_confirmed: bool,
    /// Archive preflights in flight (stale answers are dropped).
    archive_preflight: HashSet<String>,
    /// Delete preflight results per workspace.
    delete_loss: HashMap<String, LossState>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LossState {
    Checking,
    Ready(DeletionLoss),
    /// The preflight failed or does not apply (archived): only the generic
    /// warning shows.
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveConsent {
    pub workspace_id: String,
    pub script: ArchiveScript,
    /// "Always run archive scripts for this repo".
    pub always_run: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SaveConflict {
    pub workspace_id: String,
    pub path: String,
    /// The file is gone from disk (not just changed).
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum GuardAction {
    /// Write the buffer anyway.
    ConflictOverwrite,
    /// Drop the edits and load the disk version.
    ConflictReload,
    ConflictCancel,
    /// "Run & Archive".
    ArchiveRun,
    /// "Archive without running".
    ArchiveSkip,
    ArchiveCancel,
}

/// Paths of editor buffers with unsaved edits (one workspace, or all).
pub fn unsaved_paths(s: &AppState, workspace_id: Option<&str>) -> Vec<String> {
    let mut paths: Vec<String> = s
        .docs
        .values()
        .filter(|d| d.is_dirty() && workspace_id.is_none_or(|w| d.workspace_id == w))
        .map(|d| d.path.clone())
        .collect();
    paths.sort();
    paths
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The quit confirmation body, or `None` when nothing would be lost.
pub fn quit_body(running: usize, unsaved: usize) -> Option<String> {
    let mut parts = Vec::new();
    if running > 0 {
        parts.push(format!(
            "{} still running",
            plural(running, "agent is", "agents are")
        ));
    }
    if unsaved > 0 {
        parts.push(format!(
            "{} unsaved changes",
            plural(unsaved, "file has", "files have")
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "{}. Quitting stops the running agents and discards unsaved edits.",
        sentence(&parts.join(" and "))
    ))
}

fn sentence(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The confirmation `OsAction::Quit` and a window close show, if needed.
pub fn quit_confirm(s: &AppState) -> Option<Confirm> {
    let body = quit_body(
        crate::remote_state::local_turns(s),
        unsaved_paths(s, None).len(),
    )?;
    Some(Confirm {
        title: "Quit Claudette".into(),
        body,
        confirm: "Quit anyway".into(),
        danger: true,
        action: Action::Os(crate::os::OsAction::QuitConfirmed),
    })
}

/// What a window close request does.
#[derive(Debug, Clone)]
pub enum CloseDecision {
    /// Let it through: the app quits.
    Proceed,
    /// macOS: hide the window and keep running (the red button and ⌘W);
    /// the dock icon or the tray brings it back.
    Hide,
    /// Cancel and ask first (agents running or unsaved buffers).
    Ask(Box<Confirm>),
}

/// Decide a close request. `hide_on_close`: macOS, where only an explicit
/// Quit (`OsAction::Quit` / `QuitConfirmed`, which set `quit_confirmed`)
/// ends the app.
pub fn close_decision(s: &AppState, hide_on_close: bool) -> CloseDecision {
    if s.guards.quit_confirmed {
        return CloseDecision::Proceed;
    }
    // Elsewhere a tray icon keeps running agents reachable.
    if hide_on_close || s.os.tray_installed && crate::remote_state::local_turns(s) > 0 {
        return CloseDecision::Hide;
    }
    match quit_confirm(s) {
        Some(c) => CloseDecision::Ask(Box::new(c)),
        None => CloseDecision::Proceed,
    }
}

/// The window's close button / ⌘W / ⌘Q: let it through, hide the window
/// (macOS), or cancel it and ask. Returns whether the close goes ahead.
pub fn on_close_requested(ctx: &egui::Context, s: &mut AppState) -> bool {
    match close_decision(s, cfg!(target_os = "macos")) {
        CloseDecision::Proceed => true,
        CloseDecision::Hide => {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            // Wayland has no way to hide a window; minimize it instead.
            let wayland =
                cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some();
            ctx.send_viewport_cmd(if wayland {
                egui::ViewportCommand::Minimized(true)
            } else {
                egui::ViewportCommand::Visible(false)
            });
            false
        }
        CloseDecision::Ask(c) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            s.confirm = Some(*c);
            false
        }
    }
}

// --------------------------------------------------------------- delete

/// The delete confirmation body: the warning, then what would be lost.
pub fn delete_body(name: &str, loss: LossState, unsaved: usize) -> String {
    let mut body = crate::i18n::tf("modals", "delete_workspace_warning", &[("name", &name)])
        .replace("<strong>", "")
        .replace("</strong>", "");
    let mut lines = Vec::new();
    match loss {
        LossState::Checking => lines.push(format!("{}…", t("modals", "delete_workspace_checking"))),
        LossState::Ready(l) => {
            if l.commits > 0 {
                let key = if l.commits == 1 {
                    "delete_workspace_loss_commits_singular"
                } else {
                    "delete_workspace_loss_commits_plural"
                };
                lines.push(format!("• {} {}", l.commits, t("modals", key)));
            }
            if l.uncommitted_files > 0 {
                let key = if l.uncommitted_files == 1 {
                    "delete_workspace_loss_files_singular"
                } else {
                    "delete_workspace_loss_files_plural"
                };
                lines.push(format!("• {} {}", l.uncommitted_files, t("modals", key)));
            }
            if lines.is_empty() && unsaved == 0 {
                lines.push(t("modals", "delete_workspace_loss_none").to_string());
            }
        }
        LossState::Unknown => {}
    }
    if unsaved > 0 {
        lines.push(format!(
            "• {} in the editor",
            plural(unsaved, "unsaved file", "unsaved files")
        ));
    }
    if !lines.is_empty() {
        body.push_str("\n\n");
        if !matches!(loss, LossState::Checking) {
            body.push_str(t("modals", "delete_workspace_loss_label"));
            body.push_str(":\n");
        }
        body.push_str(&lines.join("\n"));
    }
    body
}

/// `AskDelete`: open the confirmation and start the preflight for an
/// active workspace.
pub fn ask_delete(s: &mut AppState, workspace_id: &str) {
    let Some(ws) = s.workspace(workspace_id).cloned() else {
        return;
    };
    let check =
        ws.status == claudette::model::WorkspaceStatus::Active && ws.worktree_path.is_some();
    let loss = if check {
        s.send(Command::Guard(GuardCmd::DeleteLoss {
            workspace_id: workspace_id.to_string(),
        }));
        LossState::Checking
    } else {
        LossState::Unknown
    };
    s.guards.delete_loss.insert(workspace_id.to_string(), loss);
    let unsaved = unsaved_paths(s, Some(workspace_id)).len();
    s.confirm = Some(Confirm {
        title: t("modals", "delete_workspace_title").to_string(),
        body: delete_body(&ws.name, loss, unsaved),
        confirm: t("modals", "delete_workspace_confirm").to_string(),
        danger: true,
        action: Action::Workspace(WsAction::Delete(workspace_id.to_string())),
    });
}

/// Refresh the open delete confirmation with the preflight's counts.
fn refresh_delete_confirm(s: &mut AppState, workspace_id: &str) {
    let loss = s
        .guards
        .delete_loss
        .get(workspace_id)
        .copied()
        .unwrap_or(LossState::Unknown);
    let unsaved = unsaved_paths(s, Some(workspace_id)).len();
    let Some(name) = s.workspace(workspace_id).map(|w| w.name.clone()) else {
        return;
    };
    if let Some(c) = s.confirm.as_mut()
        && matches!(&c.action, Action::Workspace(WsAction::Delete(id)) if id == workspace_id)
    {
        c.body = delete_body(&name, loss, unsaved);
    }
}

// -------------------------------------------------------------- archive

/// `Archive`, after the unsaved-buffer check: ask the backend which
/// archive script would run.
pub fn start_archive_preflight(s: &mut AppState, workspace_id: &str) {
    if !s.guards.archive_preflight.insert(workspace_id.to_string()) {
        return;
    }
    s.send(Command::Guard(GuardCmd::ArchiveScript {
        workspace_id: workspace_id.to_string(),
    }));
}

/// Confirm discarding unsaved buffers before an archive removes the worktree.
pub fn unsaved_archive_confirm(s: &AppState, workspace_id: &str) -> Option<Confirm> {
    let unsaved = unsaved_paths(s, Some(workspace_id));
    if unsaved.is_empty() {
        return None;
    }
    Some(Confirm {
        title: t("modals", "discard_unsaved_title").to_string(),
        body: format!(
            "Archiving removes this workspace's worktree. {} will be lost: {}. {}",
            plural(unsaved.len(), "unsaved file", "unsaved files"),
            unsaved.join(", "),
            t("modals", "discard_unsaved_irreversible")
        ),
        confirm: t("modals", "discard_unsaved_confirm").to_string(),
        danger: true,
        action: Action::Workspace(WsAction::ArchiveConfirmed(workspace_id.to_string())),
    })
}

fn archive_now(s: &mut AppState, workspace_id: String, script: ScriptChoice, remember: bool) {
    crate::workspace_ops::apply(
        s,
        WsAction::ArchiveNow {
            workspace_id,
            script,
            remember_auto_run: remember,
            require_idle: false,
        },
    );
}

pub fn apply(s: &mut AppState, a: GuardAction) {
    match a {
        GuardAction::ConflictOverwrite => {
            if let Some(c) = s.guards.conflict.take() {
                crate::editor::save_forced(s, &c.workspace_id, &c.path);
            }
        }
        GuardAction::ConflictReload => {
            if let Some(c) = s.guards.conflict.take() {
                crate::editor::revert(s, &c.workspace_id, &c.path);
            }
        }
        GuardAction::ConflictCancel => s.guards.conflict = None,
        GuardAction::ArchiveRun | GuardAction::ArchiveSkip => {
            if let Some(c) = s.guards.archive_consent.take() {
                let run = a == GuardAction::ArchiveRun;
                if run
                    && c.always_run
                    && let Some(r) = s.repos.iter_mut().find(|r| r.id == c.script.repo_id)
                {
                    r.archive_script_auto_run = true;
                }
                let choice = if run {
                    ScriptChoice::Run
                } else {
                    ScriptChoice::Skip
                };
                archive_now(s, c.workspace_id, choice, run && c.always_run);
            }
        }
        GuardAction::ArchiveCancel => s.guards.archive_consent = None,
    }
}

pub fn apply_update(s: &mut AppState, u: GuardUpdate) {
    match u {
        GuardUpdate::DeleteLoss {
            workspace_id,
            result,
        } => {
            let state = match result {
                Ok(l) => LossState::Ready(l),
                Err(e) => {
                    tracing::debug!(target: "claudette::egui", %workspace_id, error = %e, "delete preflight failed");
                    LossState::Unknown
                }
            };
            s.guards.delete_loss.insert(workspace_id.clone(), state);
            refresh_delete_confirm(s, &workspace_id);
        }
        GuardUpdate::ArchiveScript {
            workspace_id,
            result,
        } => {
            if !s.guards.archive_preflight.remove(&workspace_id) {
                return;
            }
            match result {
                Ok(Some(script)) if !script.auto_run => {
                    s.guards.archive_consent = Some(ArchiveConsent {
                        workspace_id,
                        script,
                        always_run: false,
                    });
                }
                Ok(Some(_)) => archive_now(s, workspace_id, ScriptChoice::Run, false),
                Ok(None) => archive_now(s, workspace_id, ScriptChoice::AutoRunOnly, false),
                Err(e) => {
                    s.toasts.push(
                        ToastKind::Error,
                        format!("Could not read the archive script: {e}"),
                    );
                    archive_now(s, workspace_id, ScriptChoice::AutoRunOnly, false);
                }
            }
        }
    }
}

/// Forget per-workspace guard state (the workspace is gone).
pub fn forget_workspace(s: &mut AppState, workspace_id: &str) {
    s.guards.delete_loss.remove(workspace_id);
    s.guards.archive_preflight.remove(workspace_id);
    if s.guards
        .archive_consent
        .as_ref()
        .is_some_and(|c| c.workspace_id == workspace_id)
    {
        s.guards.archive_consent = None;
    }
    if s.guards
        .conflict
        .as_ref()
        .is_some_and(|c| c.workspace_id == workspace_id)
    {
        s.guards.conflict = None;
    }
}

#[cfg(test)]
#[path = "guards_tests.rs"]
mod tests;
