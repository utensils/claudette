//! Workspace lifecycle from the sidebar: sleep / wake, rename, archive,
//! restore and delete (`claudette::ops::workspace`,
//! `claudette::ops::workspace_sleep`), with the confirm flow and the
//! reducer for backend results (`backend::lifecycle`).
//!
//! Sleep and archive are optimistic and roll
//! back on refusal,
//! rename updates on success, delete removes the row
//! once the backend commits. The guards in
//! `crate::guards` run first: delete shows a loss preflight, archive
//! confirms unsaved buffers and asks about a non-auto-run archive script.

use std::collections::{HashMap, HashSet};

use claudette::model::{AgentStatus, Workspace, WorkspaceStatus};
use claudette::ops::WorkspaceChangeKind;

use crate::backend::lifecycle::{LifecycleCmd, LifecycleUpdate, ScriptChoice};
use crate::backend::{Command, ToastKind};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState, View};

#[derive(Debug, Clone, PartialEq)]
pub enum WsAction {
    Sleep(String),
    Wake(String),
    /// Open the inline rename field on a row.
    StartRename(String),
    SubmitRename,
    CancelRename,
    /// Start an archive: confirm unsaved buffers, then ask the backend
    /// which archive script would run (`guards`).
    Archive(String),
    /// Unsaved buffers confirmed: continue with the script preflight.
    ArchiveConfirmed(String),
    /// The script question is settled: archive optimistically.
    ArchiveNow {
        workspace_id: String,
        script: ScriptChoice,
        remember_auto_run: bool,
        /// Unattended auto-archive: backend refuses if any turn started.
        require_idle: bool,
    },
    Restore(String),
    /// Open the delete confirmation.
    AskDelete(String),
    /// Confirmed: delete for good.
    Delete(String),
    MarkUnread(String),
}

/// The inline rename field in flight.
#[derive(Debug, Clone, PartialEq)]
pub struct Rename {
    pub workspace_id: String,
    pub draft: String,
    /// The field has been focused once (focus on open, not every frame).
    pub focused: bool,
}

/// A row changed optimistically, kept to roll back.
#[derive(Debug, Clone)]
struct Snapshot {
    workspace: Workspace,
    was_selected: bool,
}

/// Rename / delete dialogs in flight.
#[derive(Debug, Default)]
pub struct WsOpsUi {
    pub renaming: Option<Rename>,
    /// Optimistic sleep / archive per workspace; also the in-flight guard.
    pending: HashMap<String, Snapshot>,
    restoring: HashSet<String>,
}

impl WsOpsUi {
    pub fn restoring(&self) -> bool {
        !self.restoring.is_empty()
    }

    pub fn in_flight(&self, workspace_id: &str) -> bool {
        self.pending.contains_key(workspace_id) || self.restoring.contains(workspace_id)
    }
}

impl AppState {
    pub fn is_archived(&self, id: &str) -> bool {
        self.workspace(id)
            .is_some_and(|w| w.status == WorkspaceStatus::Archived)
    }

    pub fn request_restore(&mut self, workspace_id: String) {
        if self.is_archived(&workspace_id) {
            self.recreate_worktree(workspace_id);
        }
    }

    /// Also for an active workspace whose directory was deleted.
    pub fn recreate_worktree(&mut self, workspace_id: String) {
        if !self.ws_ops.in_flight(&workspace_id) {
            self.ws_ops.restoring.insert(workspace_id.clone());
            self.send(Command::RestoreWorkspace { workspace_id });
        }
    }

    pub fn restore_finished(&mut self, workspace_id: &str) {
        self.ws_ops.restoring.remove(workspace_id);
    }
}

fn lifecycle(s: &mut AppState, cmd: LifecycleCmd) {
    s.send(Command::Lifecycle(cmd));
}

/// `selectWorkspace(null)`: back to the dashboard.
fn deselect(s: &mut AppState, workspace_id: &str) -> bool {
    if s.selected_workspace.as_deref() != Some(workspace_id) {
        return false;
    }
    s.selected_workspace = None;
    if s.view == View::Workspace {
        s.view = View::Dashboard;
    }
    true
}

/// Close the workspace's terminals (React's `TerminalPanel` does on sleep
/// and archive). They reload from `terminal_tabs` when next shown.
fn close_terminals(s: &mut AppState, workspace_id: &str) {
    crate::workspace_cache::close_terminals(s, workspace_id);
}

/// Drop a deleted workspace and everything keyed by it
/// (`workspace_cache::evict`).
pub fn remove_workspace(s: &mut AppState, workspace_id: &str) {
    deselect(s, workspace_id);
    s.workspaces.retain(|w| w.id != workspace_id);
    s.restore_finished(workspace_id);
    s.ws_ops.pending.remove(workspace_id);
    if s.ws_ops
        .renaming
        .as_ref()
        .is_some_and(|r| r.workspace_id == workspace_id)
    {
        s.ws_ops.renaming = None;
    }
    crate::workspace_cache::evict(s, workspace_id);
    crate::guards::forget_workspace(s, workspace_id);
}

/// The archived shape React writes optimistically.
fn mark_archived(s: &mut AppState, workspace_id: &str) {
    if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
        w.status = WorkspaceStatus::Archived;
        w.worktree_path = None;
        w.agent_status = AgentStatus::Stopped;
    }
    s.pr.remove(workspace_id);
    s.file_lists.remove(workspace_id);
    s.changes.remove(workspace_id);
    close_terminals(s, workspace_id);
}

fn rollback(s: &mut AppState, workspace_id: &str) {
    let Some(snap) = s.ws_ops.pending.remove(workspace_id) else {
        return;
    };
    if let Some(slot) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
        *slot = snap.workspace;
    }
    // Only reselect if the user hasn't gone elsewhere meanwhile.
    if snap.was_selected && s.selected_workspace.is_none() {
        s.select_workspace(workspace_id);
    }
}

/// An active, settled workspace (not mid sleep / archive).
fn can_archive(s: &AppState, workspace_id: &str) -> bool {
    !s.ws_ops.in_flight(workspace_id)
        && s.workspace(workspace_id)
            .is_some_and(|w| w.status == WorkspaceStatus::Active)
}

fn is_factory_lead(s: &AppState, workspace_id: &str) -> bool {
    s.factory
        .member(workspace_id)
        .is_some_and(|m| m.lead_workspace_id == workspace_id)
}

/// Opening a workspace wakes it.
pub fn wake_on_select(s: &mut AppState, workspace_id: &str) {
    if s.workspace(workspace_id).is_some_and(|w| w.sleeping) {
        apply(s, WsAction::Wake(workspace_id.to_string()));
    }
}

pub fn apply(s: &mut AppState, a: WsAction) {
    match a {
        WsAction::Sleep(id) => {
            if s.ws_ops.in_flight(&id) {
                return;
            }
            let Some(ws) = s.workspace(&id).cloned() else {
                return;
            };
            if ws.sleeping || ws.status != WorkspaceStatus::Active {
                return;
            }
            let was_selected = deselect(s, &id);
            s.ws_ops.pending.insert(
                id.clone(),
                Snapshot {
                    workspace: ws,
                    was_selected,
                },
            );
            if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == id) {
                w.sleeping = true;
                w.agent_status = AgentStatus::Idle;
            }
            close_terminals(s, &id);
            lifecycle(s, LifecycleCmd::Sleep { workspace_id: id });
        }
        WsAction::Wake(id) => {
            if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == id) {
                w.sleeping = false;
            }
            lifecycle(s, LifecycleCmd::Wake { workspace_id: id });
        }
        WsAction::StartRename(id) => {
            if is_factory_lead(s, &id) {
                return;
            }
            let Some(ws) = s.workspace(&id) else { return };
            s.ws_ops.renaming = Some(Rename {
                workspace_id: id,
                draft: ws.name.clone(),
                focused: false,
            });
        }
        WsAction::SubmitRename => {
            let Some(r) = s.ws_ops.renaming.take() else {
                return;
            };
            let name = r.draft.trim().to_string();
            let current = s.workspace(&r.workspace_id).map(|w| w.name.clone());
            if name.is_empty() || current.as_deref() == Some(name.as_str()) {
                return;
            }
            lifecycle(
                s,
                LifecycleCmd::Rename {
                    workspace_id: r.workspace_id,
                    name,
                },
            );
        }
        WsAction::CancelRename => s.ws_ops.renaming = None,
        WsAction::Archive(id) if crate::backend::remote::ids::is_remote(&id) => {
            crate::remote_state::archive(s, &id);
        }
        WsAction::Archive(id) => {
            if !can_archive(s, &id) {
                return;
            }
            match crate::guards::unsaved_archive_confirm(s, &id) {
                Some(c) => s.confirm = Some(c),
                None => crate::guards::start_archive_preflight(s, &id),
            }
        }
        WsAction::ArchiveConfirmed(id) => {
            if can_archive(s, &id) {
                crate::guards::start_archive_preflight(s, &id);
            }
        }
        WsAction::ArchiveNow {
            workspace_id: id,
            script,
            remember_auto_run,
            require_idle,
        } => {
            if !can_archive(s, &id) {
                return;
            }
            let Some(ws) = s.workspace(&id).cloned() else {
                return;
            };
            let was_selected = deselect(s, &id);
            s.ws_ops.pending.insert(
                id.clone(),
                Snapshot {
                    workspace: ws,
                    was_selected,
                },
            );
            mark_archived(s, &id);
            lifecycle(
                s,
                LifecycleCmd::Archive {
                    workspace_id: id,
                    script,
                    remember_auto_run,
                    require_idle,
                },
            );
        }
        WsAction::Restore(id) => s.act(Action::RestoreWorkspace(id)),
        WsAction::AskDelete(id) => {
            if !s.ws_ops.in_flight(&id) {
                crate::guards::ask_delete(s, &id);
            }
        }
        WsAction::Delete(id) => {
            close_terminals(s, &id);
            lifecycle(s, LifecycleCmd::Delete { workspace_id: id });
        }
        WsAction::MarkUnread(id) => {
            s.unseen_done.insert(id);
            s.toasts
                .push(ToastKind::Info, t("sidebar", "context_marked_as_unread"));
        }
    }
}

pub fn apply_update(s: &mut AppState, u: LifecycleUpdate) {
    match u {
        // The hooks' backstop: reconcile a row the op removed or archived
        // even when this window didn't start the op.
        LifecycleUpdate::Changed { workspace_id, kind } => match kind {
            WorkspaceChangeKind::Deleted => remove_workspace(s, &workspace_id),
            WorkspaceChangeKind::Archived => {
                deselect(s, &workspace_id);
                mark_archived(s, &workspace_id);
                // The archive script may have added a system message after
                // this chat was last read. Keep drafts and local notes intact.
                for session in s.sessions.get(&workspace_id).into_iter().flatten() {
                    if let Some(t) = s.transcripts.get_mut(&session.id) {
                        t.loaded = false;
                    }
                }
            }
            _ => {}
        },
        LifecycleUpdate::Slept {
            workspace_id,
            result,
        } => match result {
            Ok(()) => {
                s.ws_ops.pending.remove(&workspace_id);
            }
            Err(e) => {
                rollback(s, &workspace_id);
                s.toasts.push(
                    ToastKind::Error,
                    tf("sidebar", "sleep_workspace_failed", &[("error", &e)]),
                );
            }
        },
        LifecycleUpdate::Woke {
            workspace_id,
            result,
        } => {
            if let Err(e) = result {
                if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    w.sleeping = true;
                }
                s.toasts.push(
                    ToastKind::Error,
                    tf("sidebar", "wake_workspace_failed", &[("error", &e)]),
                );
            }
        }
        LifecycleUpdate::Renamed {
            workspace_id,
            result,
        } => match result {
            Ok(name) => {
                if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                    w.name = name;
                }
            }
            Err(e) => s.toasts.push(
                ToastKind::Error,
                tf("sidebar", "rename_workspace_failed", &[("error", &e)]),
            ),
        },
        LifecycleUpdate::AutoRenamed {
            workspace_id,
            name,
            branch,
        } => {
            if let Some(w) = s.workspaces.iter_mut().find(|w| w.id == workspace_id) {
                w.name = name;
                w.branch_name = branch;
            }
            s.refresh_changes(&workspace_id);
        }
        LifecycleUpdate::Archived {
            workspace_id,
            result,
        } => match result {
            Ok(deleted) => {
                s.ws_ops.pending.remove(&workspace_id);
                crate::scm_state::on_archived(s, &workspace_id, deleted);
                if deleted {
                    remove_workspace(s, &workspace_id);
                } else {
                    // The worktree is gone: its editor buffers can't be saved.
                    s.docs.retain(|(ws, _), _| *ws != workspace_id);
                }
            }
            Err(e) => {
                rollback(s, &workspace_id);
                s.scm.auto_archiving.remove(&workspace_id);
                s.toasts.push(
                    ToastKind::Error,
                    tf("sidebar", "archive_workspace_failed", &[("error", &e)]),
                );
            }
        },
        LifecycleUpdate::Deleted {
            workspace_id,
            result,
        } => match result {
            Ok(()) => remove_workspace(s, &workspace_id),
            Err(e) => s.toasts.push(
                ToastKind::Error,
                tf("modals", "delete_workspace_failed", &[("error", &e)]),
            ),
        },
    }
}

#[cfg(test)]
#[path = "workspace_ops_tests.rs"]
mod tests;
