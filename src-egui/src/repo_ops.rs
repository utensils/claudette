//! Repository lifecycle from the UI: the Add repository modal (native
//! folder picker plus a typed path), Remove repository (with its
//! confirmation), the Import worktrees dialog and the required-input
//! schema save. The reducer for `backend::repo_ops` results lives here too.
//!
//! After adding, existing worktrees are offered for import. Remove uses the
//! `remove_repo_*` strings.

use std::collections::HashSet;

use claudette::model::{RepositoryInputField, WorkspaceStatus};

use crate::backend::repo_ops::{DiscoveredWorktree, RepoCmd, RepoUpdate, WorktreeImport};
use crate::backend::{Command, ToastKind};
use crate::i18n::{t, tf};
use crate::state::{Action, AppState, View};
use crate::ui::modal::Confirm;

#[derive(Debug, Clone, PartialEq)]
pub enum RepoAction {
    /// Open the Add repository modal and the native folder picker.
    OpenAdd,
    /// Open existing and Create new, without launching a picker first.
    ShowAdd,
    SaveServers,
    CloseServers,
    Relink(String),
    /// The modal's Browse button.
    Browse,
    SubmitAdd,
    CloseAdd,
    /// Open the confirmation (Settings → Repositories → Remove Repository).
    AskRemove(String),
    Remove(String),
    /// Scan a repository for importable worktrees and open the dialog.
    Discover(String),
    ToggleImport(String),
    PurgeWorktree(String),
    ImportSelected,
    CloseImport,
    SaveRequiredInputs {
        repo_id: String,
        schema: Vec<RepositoryInputField>,
    },
}

/// The Add repository modal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AddRepo {
    /// Existing repository id for a moved checkout. No picker on open.
    pub relink: Option<String>,
    pub quick: bool,
    pub create: bool,
    pub parent: String,
    pub name: String,
    pub path: String,
    pub picking: bool,
    pub submitting: bool,
    pub error: Option<String>,
    /// Focus the path field once.
    pub just_opened: bool,
}

/// One row of the import dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportRow {
    pub found: DiscoveredWorktree,
    /// The editable workspace name.
    pub name: String,
}

/// The Import worktrees dialog.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportDialog {
    pub repo_id: String,
    /// `None` while scanning.
    pub rows: Option<Vec<ImportRow>>,
    pub selected: HashSet<String>,
    pub importing: bool,
    pub confirm_path: Option<String>,
    pub purging: bool,
    pub error: Option<String>,
    /// Opened by Add repository: close silently when nothing is found.
    pub onboarding: bool,
}

impl ImportDialog {
    pub fn selected_rows(&self) -> Vec<&ImportRow> {
        self.rows
            .iter()
            .flatten()
            .filter(|r| self.selected.contains(&r.found.path))
            .collect()
    }

    /// `NAME_RE` over every selected row.
    pub fn names_valid(&self) -> bool {
        self.selected_rows()
            .iter()
            .all(|r| claudette::workspace_alloc::is_valid_workspace_name(&r.name))
    }
}

#[derive(Debug, Default)]
pub struct ServerSelection {
    pub repo_id: String,
    pub servers: Vec<claudette::mcp::McpServer>,
    pub excluded: HashSet<String>,
    pub saving: bool,
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct RepoOpsUi {
    pub servers: Option<ServerSelection>,
    pub add: Option<AddRepo>,
    pub import: Option<ImportDialog>,
    /// Repositories being removed (their rows disable the button).
    pub removing: HashSet<String>,
}

fn send(s: &mut AppState, cmd: RepoCmd) {
    s.send(Command::Repo(cmd));
}

/// `remove_repo_warning` plus "Will permanently destroy: N active, M
/// archived workspaces" when the repository has any.
pub fn remove_body(name: &str, active: usize, archived: usize) -> String {
    let mut body = tf("modals", "remove_repo_warning", &[("name", &name)])
        .replace("<strong>", "")
        .replace("</strong>", "");
    let total = active + archived;
    if total > 0 {
        let mut parts = Vec::new();
        if active > 0 {
            parts.push(tf("modals", "remove_repo_active", &[("count", &active)]));
        }
        if archived > 0 {
            parts.push(tf(
                "modals",
                "remove_repo_archived",
                &[("count", &archived)],
            ));
        }
        let noun = if total == 1 {
            t("modals", "remove_repo_workspace")
        } else {
            t("modals", "remove_repo_workspaces")
        };
        body.push_str(&format!(
            "\n\n{} {} {noun}.",
            t("modals", "remove_repo_will_destroy_pre"),
            parts.join(", ")
        ));
    }
    body
}

pub fn apply(s: &mut AppState, a: RepoAction) {
    match a {
        RepoAction::Relink(id) => {
            if s.repo(&id).is_some_and(|r| !r.path_valid) {
                s.repo_ops.add = Some(AddRepo {
                    relink: Some(id),
                    just_opened: true,
                    ..AddRepo::default()
                });
            }
        }
        RepoAction::OpenAdd | RepoAction::ShowAdd => {
            let quick = matches!(a, RepoAction::OpenAdd);
            s.repo_ops.add = Some(AddRepo {
                quick,
                just_opened: true,
                ..Default::default()
            });
            if quick {
                apply(s, RepoAction::Browse);
            }
        }
        RepoAction::SaveServers => {
            let Some(d) = &mut s.repo_ops.servers else {
                return;
            };
            if d.saving || s.repo_ops.import.is_some() {
                return;
            }
            d.saving = true;
            d.error = None;
            let repo_id = d.repo_id.clone();
            let servers = d
                .servers
                .iter()
                .filter(|x| !d.excluded.contains(&x.name))
                .cloned()
                .collect();
            send(s, RepoCmd::SaveServers { repo_id, servers });
        }
        RepoAction::CloseServers => {
            if s.repo_ops.servers.as_ref().is_some_and(|d| !d.saving) {
                s.repo_ops.servers = None;
            }
        }
        RepoAction::Browse => {
            if let Some(add) = s.repo_ops.add.as_mut()
                && !add.picking
                && !add.submitting
                && add.relink.is_none()
            {
                add.picking = true;
                send(s, RepoCmd::PickFolder);
            }
        }
        RepoAction::SubmitAdd => {
            let Some(add) = s.repo_ops.add.as_mut() else {
                return;
            };
            let path = if add.create { &add.parent } else { &add.path }
                .trim()
                .to_string();
            if path.is_empty()
                || add.submitting
                || add.picking
                || (add.create && add.name.trim().is_empty())
            {
                return;
            }
            add.submitting = true;
            add.error = None;
            let cmd = match add.relink.clone() {
                Some(repo_id) => RepoCmd::Relink { repo_id, path },
                None if add.create => RepoCmd::Initialize {
                    parent: path,
                    name: add.name.trim().to_owned(),
                },
                None => RepoCmd::Add { path },
            };
            send(s, cmd);
        }
        RepoAction::CloseAdd => {
            if s.repo_ops.add.as_ref().is_some_and(|a| !a.submitting) {
                s.repo_ops.add = None;
            }
        }
        RepoAction::AskRemove(repo_id) => {
            let Some(repo) = s.repo(&repo_id) else { return };
            let name = repo.name.clone();
            let (active, archived) = s
                .workspaces
                .iter()
                .filter(|w| w.repository_id == repo_id)
                .fold((0, 0), |(a, r), w| match w.status {
                    WorkspaceStatus::Archived => (a, r + 1),
                    _ => (a + 1, r),
                });
            s.confirm = Some(Confirm {
                title: t("modals", "remove_repo_title").to_string(),
                body: remove_body(&name, active, archived),
                confirm: t("modals", "remove_repo_confirm").to_string(),
                danger: true,
                action: Action::Repo(RepoAction::Remove(repo_id)),
            });
        }
        RepoAction::Remove(repo_id) => {
            if s.repo_ops.removing.insert(repo_id.clone()) {
                send(s, RepoCmd::Remove { repo_id });
            }
        }
        RepoAction::Discover(repo_id) => open_import(s, repo_id, false),
        RepoAction::ToggleImport(path) => {
            if let Some(d) = s.repo_ops.import.as_mut()
                && !d.selected.remove(&path)
            {
                d.selected.insert(path);
            }
        }
        RepoAction::PurgeWorktree(path) => {
            let Some(d) = s.repo_ops.import.as_mut() else {
                return;
            };
            if d.importing || d.purging || d.confirm_path.as_deref() != Some(&path) {
                return;
            }
            let Some(target) = d
                .rows
                .iter()
                .flatten()
                .find(|r| r.found.path == path)
                .map(|r| r.found.clone())
            else {
                return;
            };
            d.purging = true;
            d.error = None;
            let repo_id = d.repo_id.clone();
            send(s, RepoCmd::Purge { repo_id, target });
        }
        RepoAction::ImportSelected => {
            let Some(d) = s.repo_ops.import.as_mut() else {
                return;
            };
            if d.importing || d.purging || d.confirm_path.is_some() || !d.names_valid() {
                return;
            }
            let imports: Vec<WorktreeImport> = d
                .selected_rows()
                .into_iter()
                .map(|r| WorktreeImport {
                    path: r.found.path.clone(),
                    branch_name: r.found.branch_name.clone(),
                    name: r.name.trim().to_string(),
                })
                .collect();
            if imports.is_empty() {
                return;
            }
            d.importing = true;
            d.error = None;
            let repo_id = d.repo_id.clone();
            send(s, RepoCmd::Import { repo_id, imports });
        }
        RepoAction::CloseImport => {
            if s.repo_ops
                .import
                .as_ref()
                .is_some_and(|d| !d.importing && !d.purging)
            {
                s.repo_ops.import = None;
            }
        }
        RepoAction::SaveRequiredInputs { repo_id, schema } => {
            send(s, RepoCmd::SaveRequiredInputs { repo_id, schema });
        }
    }
}

fn open_import(s: &mut AppState, repo_id: String, onboarding: bool) {
    s.repo_ops.import = Some(ImportDialog {
        repo_id: repo_id.clone(),
        onboarding,
        ..ImportDialog::default()
    });
    send(s, RepoCmd::Discover { repo_id });
}

pub fn apply_update(s: &mut AppState, u: RepoUpdate) {
    match u {
        RepoUpdate::Ordered(Ok(order)) => crate::views::sidebar::apply_order(s, order),
        RepoUpdate::Ordered(Err(e)) => s.toasts.push(
            ToastKind::Error,
            format!("Couldn't save sidebar order: {e}"),
        ),
        RepoUpdate::Relinked { repo_id, result } => match result {
            Ok(path) => {
                if let Some(repo) = s.repos.iter_mut().find(|r| r.id == repo_id) {
                    repo.path = path;
                    repo.path_valid = true;
                }
                s.repo_ops.add = None;
            }
            Err(e) => {
                if let Some(add) = &mut s.repo_ops.add {
                    add.error = Some(e);
                    add.submitting = false;
                }
            }
        },
        RepoUpdate::Picked(result) => {
            let Some(add) = s.repo_ops.add.as_mut() else {
                return;
            };
            if add.relink.is_some() || !add.picking {
                return;
            }
            add.picking = false;
            match result {
                Ok(Some(path)) => {
                    add.error = None;
                    if add.create {
                        add.parent = path;
                    } else {
                        add.path = path;
                    }
                    if add.quick && !add.create {
                        apply(s, RepoAction::SubmitAdd);
                    }
                }
                Ok(None) => {}
                // No dialog on this system: the typed path still works.
                Err(e) => {
                    tracing::warn!(target: "claudette::egui", error = %e, "folder picker failed");
                    add.error = Some(crate::i18n::t("common", "file_picker_unavailable").into());
                }
            }
        }
        RepoUpdate::Suggested { repo_id, servers } => {
            if !servers.is_empty() && s.repo(&repo_id).is_some() {
                s.repo_ops.servers = Some(ServerSelection {
                    repo_id,
                    servers,
                    ..Default::default()
                });
            }
        }
        RepoUpdate::SavedServers { repo_id, result } => {
            let Some(d) = s.repo_ops.servers.as_mut().filter(|d| d.repo_id == repo_id) else {
                return;
            };
            match result {
                Ok(()) => s.repo_ops.servers = None,
                Err(e) => {
                    d.error = Some(e);
                    d.saving = false;
                }
            }
        }
        RepoUpdate::Added(Ok(repo)) => {
            let created = s.repo_ops.add.as_ref().is_some_and(|a| a.create);
            let repo = *repo;
            let id = repo.id.clone();
            s.repo_ops.add = None;
            let expanded = s.collapsed_repos.remove(&id);
            if !s.repos.iter().any(|r| r.id == id) {
                s.repos.push(repo.clone());
            }
            if !s.sidebar.prefs.includes(&id) {
                s.sidebar.prefs.toggle(&id, &s.repos);
                crate::views::sidebar::save(s);
            } else if expanded {
                crate::views::sidebar::save(s);
            }
            s.sidebar.reveal = Some(id.clone());
            s.toasts
                .push(ToastKind::Success, format!("Added {}", repo.name));
            // Show it: its group in the sidebar, and its settings page when
            // nothing else is open, so a fresh install has somewhere to go.
            s.left_open = true;
            if s.selected_workspace.is_none() && s.view != View::Settings {
                s.view = View::Dashboard;
            }
            if created {
                s.base_branches.insert(id, "main".into());
            } else {
                s.send(Command::ResolveBaseBranch {
                    repo_id: id.clone(),
                });
                open_import(s, id, true);
            }
        }
        RepoUpdate::Added(Err(e)) => {
            if let Some(add) = s.repo_ops.add.as_mut() {
                add.submitting = false;
                add.error = Some(e);
            } else {
                s.toasts.push(ToastKind::Error, e);
            }
        }
        RepoUpdate::Removed { repo_id, result } => {
            s.repo_ops.removing.remove(&repo_id);
            match result {
                Ok(workspace_ids) => {
                    let name = s.repo(&repo_id).map(|r| r.name.clone());
                    // The removed ids, plus any row the UI knew that the
                    // backend did not report (it is gone with the repo).
                    let mut gone: HashSet<String> = workspace_ids.into_iter().collect();
                    gone.extend(
                        s.workspaces
                            .iter()
                            .filter(|w| w.repository_id == repo_id)
                            .map(|w| w.id.clone()),
                    );
                    for ws in &gone {
                        crate::workspace_ops::remove_workspace(s, ws);
                    }
                    s.repos.retain(|r| r.id != repo_id);
                    s.pinned_prompts.remove(&repo_id);
                    s.base_branches.remove(&repo_id);
                    let collapsed = s.collapsed_repos.remove(&repo_id);
                    if s.sidebar.prefs.projects.remove(&repo_id) || collapsed {
                        crate::views::sidebar::save(s);
                    }
                    if s.sidebar.project.as_ref() == Some(&repo_id) {
                        s.sidebar.project = None;
                    }
                    if s.scm.repo.as_ref() == Some(&repo_id) {
                        s.scm.repo = None;
                        if s.view == View::ScmLists {
                            s.view = View::Dashboard;
                        }
                    }
                    s.scm.links.remove(&repo_id);
                    s.scm.lists.retain(|(id, _), _| id != &repo_id);
                    s.scm.loading.retain(|(id, _)| id != &repo_id);
                    if s.repo_ops
                        .import
                        .as_ref()
                        .is_some_and(|d| d.repo_id == repo_id)
                    {
                        s.repo_ops.import = None;
                    }
                    let section = format!(
                        "{}{repo_id}",
                        crate::views::settings::registry::REPO_SECTION_PREFIX
                    );
                    if s.settings_ui.section == section {
                        s.settings_ui.section = crate::views::settings::DEFAULT_SECTION.to_string();
                    }
                    s.toasts.push(
                        ToastKind::Success,
                        format!("Removed {}", name.unwrap_or_else(|| "repository".into())),
                    );
                }
                Err(e) => s
                    .toasts
                    .push(ToastKind::Error, format!("Couldn't remove repository: {e}")),
            }
        }
        RepoUpdate::Discovered { repo_id, result } => {
            let Some(d) = s.repo_ops.import.as_mut().filter(|d| d.repo_id == repo_id) else {
                return;
            };
            match result {
                Ok(found) if found.is_empty() && d.onboarding => s.repo_ops.import = None,
                Ok(found) => {
                    d.selected = found.iter().map(|f| f.path.clone()).collect();
                    d.rows = Some(
                        found
                            .into_iter()
                            .map(|f| ImportRow {
                                name: f.suggested_name.clone(),
                                found: f,
                            })
                            .collect(),
                    );
                }
                Err(_) if d.onboarding => s.repo_ops.import = None,
                Err(e) => {
                    d.rows = Some(Vec::new());
                    d.error = Some(e);
                }
            }
        }
        RepoUpdate::Purged {
            repo_id,
            path,
            result,
        } => {
            let Some(d) = s.repo_ops.import.as_mut().filter(|d| {
                d.repo_id == repo_id && d.confirm_path.as_deref() == Some(path.as_str())
            }) else {
                return;
            };
            d.purging = false;
            match result {
                Ok(()) => {
                    if let Some(rows) = &mut d.rows {
                        rows.retain(|r| r.found.path != path);
                    }
                    d.selected.remove(&path);
                    d.confirm_path = None;
                    d.error = None;
                }
                Err(error) => d.error = Some(error),
            }
        }
        RepoUpdate::Imported { repo_id, result } => {
            let Some(d) = s.repo_ops.import.as_mut().filter(|d| d.repo_id == repo_id) else {
                return;
            };
            match result {
                Ok(created) => {
                    s.repo_ops.import = None;
                    let n = created.len();
                    for ws in created {
                        if !s.workspaces.iter().any(|w| w.id == ws.id) {
                            s.workspaces.push(ws);
                        }
                    }
                    s.toasts.push(
                        ToastKind::Success,
                        if n == 1 {
                            "Imported 1 workspace".to_string()
                        } else {
                            format!("Imported {n} workspaces")
                        },
                    );
                }
                Err(e) => {
                    d.importing = false;
                    d.error = Some(e);
                }
            }
        }
        RepoUpdate::RequiredInputsSaved { repo_id, result } => match result {
            Ok(stored) => {
                if let Some(r) = s.repos.iter_mut().find(|r| r.id == repo_id) {
                    r.required_inputs = stored;
                }
                crate::views::settings::sections::agents::required_inputs::on_saved(
                    s, &repo_id, None,
                );
            }
            Err(e) => crate::views::settings::sections::agents::required_inputs::on_saved(
                s,
                &repo_id,
                Some(e),
            ),
        },
    }
}

#[cfg(test)]
#[path = "repo_ops_tests.rs"]
mod tests;
