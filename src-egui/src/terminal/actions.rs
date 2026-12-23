//! Terminal intents and how they fold into `AppState`.
//!
//! Views and shortcuts push [`TermAction`]s (via `Action::Terminal`); the
//! app applies them after the frame with [`apply`]. Backend results for
//! `terminal_tabs` arrive through [`on_tabs_loaded`] / [`on_tab_created`].

use std::path::PathBuf;

use claudette::model::TerminalTab;

use super::launch::WorkspaceLaunch;
use super::pane_tree::{PaneId, SplitDirection};
use super::pty_session::{SpawnSpec, resolve_cwd};
use super::restore;
use crate::backend::{Command, ToastKind};
use crate::state::{AppState, Pane};

#[derive(Debug, Clone, PartialEq)]
pub enum TermAction {
    /// The terminal toggle (Cmd+J / Cmd+`): leave the terminal view for
    /// the chat, or show it.
    Toggle(String),
    /// Show the workspace's active terminal tab, else the first, else a new one.
    Show(String),
    ShowTranscript(String),
    StopTask {
        chat_session_id: String,
        task_id: String,
    },
    /// `+ Terminal` / Cmd+Shift+T: always a new tab.
    New(String),
    Select {
        workspace_id: String,
        tab_id: i64,
    },
    CloseTab {
        workspace_id: String,
        tab_id: i64,
    },
    /// Split the selected workspace's active pane.
    Split(SplitDirection),
    /// Cmd+W in a terminal: close the active pane (the tab with its last pane).
    ClosePane,
    /// Start the shell of a pane that failed to start again.
    Retry(PaneId),
    FocusPane {
        workspace_id: String,
        tab_id: i64,
        pane: PaneId,
    },
    SetFontSize(f32),
}

/// The shell environment for a pane in `ws` (the `spawn_pty` arguments).
pub(crate) fn spawn_spec(s: &AppState, ws: &str, cwd: Option<PathBuf>) -> Option<SpawnSpec> {
    // A paired workspace's shell never runs on this machine.
    if crate::backend::remote::ids::is_remote(ws) {
        return None;
    }
    let w = s.workspace(ws)?;
    let repo = s.repo(&w.repository_id);
    let worktree = w.worktree_path.clone().unwrap_or_default();
    let root_path = repo.map(|r| r.path.clone()).unwrap_or_default();
    let cwd = cwd
        .unwrap_or_else(|| resolve_cwd(w.worktree_path.as_deref(), repo.map(|r| r.path.as_str())));
    let env = claudette::env::WorkspaceEnv {
        workspace_name: w.name.clone(),
        workspace_id: w.id.clone(),
        workspace_path: claudette::path::strip_verbatim_prefix(&worktree).to_string(),
        root_path: root_path.clone(),
        // `base_branch` is remote-tracking ("origin/main"); the env var
        // carries the bare branch name.
        default_branch: repo
            .and_then(|r| r.base_branch.as_deref())
            .map(|b| super::launch::bare_branch(b).to_string())
            .unwrap_or_else(|| "main".to_string()),
        branch_name: w.branch_name.clone(),
        session_vars: Vec::new(),
    };
    Some(SpawnSpec {
        cwd,
        cols: 80,
        rows: 24,
        env: env
            .vars()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        program: None,
        workspace: Some(WorkspaceLaunch {
            db_path: claudette::path::data_dir().join("claudette.db"),
            workspace_id: w.id.clone(),
            repo_id: (!w.repository_id.is_empty()).then(|| w.repository_id.clone()),
            workspace_name: w.name.clone(),
            branch_name: w.branch_name.clone(),
            worktree,
            repo_path: root_path,
            no_base_branch: !s.repo_defaults_known && repo.is_some_and(|r| r.base_branch.is_none()),
        }),
    })
}

/// `file://host/path` (OSC 7) → a local directory.
pub fn osc7_dir(pwd: &str) -> Option<PathBuf> {
    let rest = pwd.strip_prefix("file://")?;
    let path = &rest[rest.find('/')?..];
    let decoded = percent_decode(path);
    let p = PathBuf::from(decoded);
    p.is_dir().then_some(p)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(b[i + 1]), hex_nibble(b[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn show_terminal_pane(s: &mut AppState, ws: &str) {
    s.panes.insert(ws.to_string(), Pane::Terminal);
}

pub fn apply(s: &mut AppState, action: TermAction) {
    match action {
        TermAction::Toggle(ws) => {
            if matches!(s.pane(&ws), Pane::Terminal) {
                s.panes.insert(ws, Pane::Chat);
            } else {
                apply(s, TermAction::Show(ws));
            }
        }
        TermAction::Show(ws) => {
            let target = s
                .terminals
                .active_tab_id(&ws)
                .or_else(|| s.terminals.workspace_tabs(&ws).first().map(|t| t.tab.id));
            match target {
                Some(tab_id) => apply(
                    s,
                    TermAction::Select {
                        workspace_id: ws,
                        tab_id,
                    },
                ),
                None => apply(s, TermAction::New(ws)),
            }
        }
        TermAction::StopTask {
            chat_session_id,
            task_id,
        } => s.send(Command::StopBackgroundTask {
            chat_session_id,
            task_id,
        }),
        TermAction::ShowTranscript(ws) => {
            // A paired agent's task output stays on its machine.
            if !restore::enabled(s) || crate::backend::remote::ids::is_remote(&ws) {
                return;
            }
            if let Some(tab_id) = s
                .terminals
                .workspace_tabs(&ws)
                .iter()
                .find(|t| t.tab.kind == claudette::model::TerminalTabKind::AgentTask)
                .map(|t| t.tab.id)
            {
                apply(
                    s,
                    TermAction::Select {
                        workspace_id: ws,
                        tab_id,
                    },
                );
            } else if let Some(cs) = s.active_session_id(&ws).map(str::to_owned)
                && s.terminals.creating.insert(ws.clone())
            {
                s.send(Command::OpenTranscript {
                    workspace_id: ws,
                    chat_session_id: cs,
                });
            }
        }
        TermAction::New(ws) => {
            if crate::backend::remote::ids::is_remote(&ws) {
                return super::remote::open(s, &ws);
            }
            if s.environment.defer_terminal(&ws) {
                return;
            }
            if s.workspace(&ws).is_none_or(|w| w.worktree_path.is_none()) {
                s.toasts.push(
                    ToastKind::Info,
                    "Restore this workspace to open a terminal.",
                );
                return;
            }
            if s.terminals.creating.insert(ws.clone()) {
                s.send(Command::CreateTerminalTab { workspace_id: ws });
            }
        }
        TermAction::Select {
            workspace_id,
            tab_id,
        } => {
            if let Some(pane) = s
                .terminals
                .tab(&workspace_id, tab_id)
                .map(|t| t.active_pane)
            {
                let pane = if s.terminals.panes.contains_key(&pane) {
                    pane
                } else {
                    match activate(s, &workspace_id, tab_id) {
                        Ok(id) => id,
                        Err(e) => {
                            s.toasts.push(ToastKind::Error, e);
                            return;
                        }
                    }
                };
                s.terminals.active_tab.insert(workspace_id.clone(), tab_id);
                s.terminals.focus_request = Some(pane);
                show_terminal_pane(s, &workspace_id);
            }
        }
        TermAction::CloseTab {
            workspace_id,
            tab_id,
        } => close_tab(s, &workspace_id, tab_id),
        TermAction::Split(direction) => split(s, direction),
        TermAction::Retry(pane) => retry(s, pane),
        TermAction::ClosePane => {
            let Some(ws) = s.selected_workspace.clone() else {
                return;
            };
            let Some(pane) = s.terminals.active_pane_id(&ws) else {
                return;
            };
            if let Some((ws, tab)) = s.terminals.close_pane(pane) {
                close_tab(s, &ws, tab);
            }
        }
        TermAction::FocusPane {
            workspace_id,
            tab_id,
            pane,
        } => {
            if let Some(t) = s.terminals.tab_mut(&workspace_id, tab_id)
                && t.tree.contains_leaf(pane)
            {
                t.active_pane = pane;
            }
        }
        TermAction::SetFontSize(size) => {
            let size = super::clamp_font_size(size.round());
            if Some(size) != s.terminals.font_size {
                s.terminals.font_size = Some(size);
                s.set_setting("terminal_font_size", format!("{size}"));
            }
        }
    }
}

fn activate(s: &mut AppState, ws: &str, tab_id: i64) -> Result<PaneId, String> {
    let ctx = s.terminals.ctx.clone().ok_or("Terminal is not ready")?;
    let tab = s.terminals.tab(ws, tab_id).ok_or("Tab was closed")?;
    let (mut tree, mut active) = (tab.tree.clone(), tab.active_pane);
    let transcript = tab.tab.kind == claudette::model::TerminalTabKind::AgentTask;
    if !transcript && s.workspace(ws).is_none_or(|w| w.worktree_path.is_none()) {
        return Err("Restore this workspace to open a terminal.".into());
    }
    // A restored split starts a shell in each of its panes.
    for reserved in tree.leaf_ids() {
        if s.terminals.panes.contains_key(&reserved) {
            continue;
        }
        let pane = if transcript {
            s.terminals.open_transcript(&ctx, ws, tab_id)?
        } else {
            let spec = spawn_spec(s, ws, None).ok_or("Workspace was closed")?;
            s.terminals.spawn_pane(&ctx, ws, tab_id, spec)?
        };
        tree.replace_leaf(reserved, pane);
        if active == reserved {
            active = pane;
        }
    }
    if let Some(tab) = s.terminals.tab_mut(ws, tab_id) {
        tab.tree = tree;
        tab.active_pane = active;
    }
    Ok(active)
}

fn close_tab(s: &mut AppState, ws: &str, tab_id: i64) {
    let Some(tab) = s.terminals.tab(ws, tab_id) else {
        return;
    };
    let shell = tab.tab.kind == claudette::model::TerminalTabKind::Pty;
    let active = s.terminals.active_tab_id(ws) == Some(tab_id);
    let remaining = s.terminals.remove_tab(ws, tab_id);
    if shell && super::remote::stored(tab_id) {
        s.send(Command::DeleteTerminalTab {
            workspace_id: ws.into(),
            tab_id,
        });
    }
    crate::workspace_tabs::forget(
        s,
        ws,
        &crate::workspace_tabs::Tab::Terminal {
            terminal_tab_id: tab_id,
        },
    );
    restore::save(s, ws);
    if active
        && matches!(s.pane(ws), Pane::Terminal)
        && (remaining.is_none()
            || s.terminals
                .active_pane_id(ws)
                .is_none_or(|p| !s.terminals.panes.contains_key(&p)))
    {
        s.panes.insert(ws.to_string(), Pane::Chat);
    }
}

fn retry(s: &mut AppState, pane: PaneId) {
    let Some(ws) = s.terminals.panes.get(&pane).map(|p| p.workspace_id.clone()) else {
        return;
    };
    let Some(spec) = spawn_spec(s, &ws, None) else {
        return;
    };
    let Some(ctx) = s.terminals.ctx.clone() else {
        return;
    };
    if let Err(e) = s.terminals.respawn(&ctx, pane, spec) {
        s.toasts.push(ToastKind::Error, e);
    }
}

fn split(s: &mut AppState, direction: SplitDirection) {
    let Some(ws) = s.selected_workspace.clone() else {
        return;
    };
    let Some(tab_id) = s.terminals.active_tab_id(&ws) else {
        return;
    };
    let Some(active) = s.terminals.active_pane_id(&ws) else {
        return;
    };
    if s.terminals
        .panes
        .get(&active)
        .is_some_and(|p| p.read_only())
    {
        return;
    }
    if s.terminals
        .tab(&ws, tab_id)
        .is_some_and(|tab| tab.tree.count_leaves() >= 6)
    {
        s.toasts
            .push(ToastKind::Info, "A terminal tab supports up to six panes.");
        return;
    }
    if crate::backend::remote::ids::is_remote(&ws) {
        return super::remote::split(s, &ws, tab_id, active, direction);
    }
    // New panes start where the active one is (OSC 7), like Ghostty.
    let cwd = s
        .terminals
        .panes
        .get(&active)
        .and_then(|p| osc7_dir(&p.engine.pwd()));
    let Some(spec) = spawn_spec(s, &ws, cwd) else {
        return;
    };
    let Some(ctx) = s.terminals.ctx.clone() else {
        return;
    };
    match s.terminals.spawn_pane(&ctx, &ws, tab_id, spec) {
        Ok(pane) => {
            let split_id = s.terminals.next_id();
            if let Some(t) = s.terminals.tab_mut(&ws, tab_id)
                && t.tree.split(active, direction, pane, split_id)
            {
                t.active_pane = pane;
                s.terminals.focus_request = Some(pane);
            } else {
                s.terminals.panes.remove(&pane);
            }
        }
        Err(e) => s.toasts.push(ToastKind::Error, e),
    }
}

/// `terminal_tabs` rows for a workspace arrived.
pub fn on_tabs_loaded(s: &mut AppState, ws: String, result: Result<Vec<TerminalTab>, String>) {
    match result {
        Ok(tabs) => {
            restore::hydrate(s, &ws, &tabs);
            if let Some(tab) = tabs
                .iter()
                .find(|tab| tab.kind == claudette::model::TerminalTabKind::AgentTask)
            {
                let latest = s
                    .terminals
                    .transcripts
                    .entry(ws.clone())
                    .or_insert_with(|| tab.clone())
                    .clone();
                on_transcript(s, latest, false);
            }
            s.terminals.set_db_tabs(&ws, tabs);
        }
        Err(e) => tracing::warn!(target: "claudette::terminal", "load terminal tabs: {e}"),
    }
}

/// An output/status update never moves focus or reopens a dismissed tab.
/// A new workspace's setup run reveals a lazy tab without spawning a PTY.
pub fn on_transcript(s: &mut AppState, tab: TerminalTab, setup: bool) {
    let ws = tab.workspace_id.clone();
    s.terminals.transcripts.insert(ws.clone(), tab.clone());
    if let Some(t) = s.terminals.tab_mut(&ws, tab.id) {
        t.tab = tab;
    } else if setup && restore::enabled(s) {
        let pane = s.terminals.next_id();
        s.terminals.tabs.entry(ws.clone()).or_default().insert(
            0,
            super::TabState {
                tab,
                tree: super::pane_tree::PaneNode::leaf(pane),
                active_pane: pane,
            },
        );
        restore::save(s, &ws);
    }
}

pub fn confirm_stop(s: &mut AppState, job: &crate::backend::background_tasks::Job) {
    use crate::i18n::{t, tf};
    let Some(task_id) = job.task.clone() else {
        return;
    };
    s.confirm = Some(crate::ui::modal::Confirm {
        title: t("common", "terminal_stop_task_title").to_owned(),
        body: tf(
            "common",
            "terminal_stop_task_confirm",
            &[("label", &job.command)],
        ),
        confirm: t("common", "terminal_stop").to_owned(),
        danger: true,
        action: crate::state::Action::Terminal(TermAction::StopTask {
            chat_session_id: job.chat_session_id.clone(),
            task_id,
        }),
    });
}

/// A new `terminal_tabs` row was inserted: start its shell and show it.
pub fn on_tab_created(s: &mut AppState, ws: String, result: Result<TerminalTab, String>) {
    let shell =
        !matches!(&result, Ok(tab) if tab.kind == claudette::model::TerminalTabKind::AgentTask);
    tab_created(s, &ws, result);
    if shell {
        super::run::flush(s, &ws);
    }
}

fn tab_created(s: &mut AppState, ws: &str, result: Result<TerminalTab, String>) {
    s.terminals.creating.remove(ws);
    let tab = match result {
        Ok(tab) => tab,
        Err(e) => {
            s.toasts.push(
                ToastKind::Error,
                crate::i18n::tf("common", "terminal_open_failed", &[("error", &e)]),
            );
            return;
        }
    };
    if tab.kind == claudette::model::TerminalTabKind::AgentTask {
        let Some(ctx) = s.terminals.ctx.clone() else {
            return;
        };
        if !restore::enabled(s) {
            return;
        }
        match s.terminals.open_transcript(&ctx, ws, tab.id) {
            Ok(pane) => {
                s.terminals.reveal(tab, pane);
                restore::save(s, ws);
                show_terminal_pane(s, ws);
            }
            Err(e) => s.toasts.push(ToastKind::Error, e),
        }
        return;
    }
    let (Some(spec), Some(ctx)) = (spawn_spec(s, ws, None), s.terminals.ctx.clone()) else {
        s.send(Command::DeleteTerminalTab {
            workspace_id: ws.into(),
            tab_id: tab.id,
        });
        return;
    };
    match s.terminals.spawn_pane(&ctx, ws, tab.id, spec) {
        Ok(pane) => {
            s.terminals.reveal(tab, pane);
            restore::save(s, ws);
            show_terminal_pane(s, ws);
        }
        Err(e) => {
            s.toasts.push(
                ToastKind::Error,
                crate::i18n::tf("common", "terminal_open_failed", &[("error", &e)]),
            );
            s.send(Command::DeleteTerminalTab {
                workspace_id: ws.into(),
                tab_id: tab.id,
            });
        }
    }
}

/// Per-frame upkeep: drain PTYs, close exited shells, hydrate the font
/// size. Returns whether more output is waiting (request another frame).
pub fn pump(s: &mut AppState) -> bool {
    if s.terminals.font_size.is_none() && s.hydrated {
        s.terminals.font_size = Some(
            s.settings
                .get("terminal_font_size")
                .and_then(|v| v.parse::<f32>().ok())
                .map(super::clamp_font_size)
                .unwrap_or(super::FONT_SIZE_DEFAULT),
        );
    }
    if !restore::enabled(s) {
        let hidden: Vec<_> = s
            .terminals
            .tabs
            .iter()
            .flat_map(|(ws, tabs)| {
                tabs.iter()
                    .filter(|t| t.tab.kind == claudette::model::TerminalTabKind::AgentTask)
                    .map(|t| (ws.clone(), t.tab.id))
            })
            .collect();
        for (ws, id) in hidden {
            close_tab(s, &ws, id);
        }
    }
    let out = s.terminals.pump();
    if out.input_rejected {
        s.toasts.push(
            ToastKind::Error,
            "Remote terminal input queue full. Check the prompt and retry with a smaller paste.",
        );
    }
    for (ws, tab_id) in out.closed_tabs {
        restore::save(s, &ws);
        if super::remote::stored(tab_id) {
            s.send(Command::DeleteTerminalTab {
                workspace_id: ws.clone(),
                tab_id,
            });
        }
        if s.terminals
            .active_pane_id(&ws)
            .is_none_or(|id| !s.terminals.panes.contains_key(&id))
            && matches!(s.pane(&ws), Pane::Terminal)
        {
            s.panes.insert(ws, Pane::Chat);
        }
    }
    out.more_pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_paths_decode() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().to_string_lossy().replace(' ', "%20");
        assert_eq!(
            osc7_dir(&format!("file://host{p}")).as_deref(),
            Some(tmp.path())
        );
        assert_eq!(osc7_dir("file://host/definitely/missing"), None);
        assert_eq!(osc7_dir("/tmp"), None);
        assert_eq!(percent_decode("a%20b%2"), "a b%2");
    }

    #[test]
    fn a_base_branch_is_looked_up_only_while_git_is_still_asked() {
        use crate::state::tests_support::{repository, workspace};
        let mut s = AppState::default();
        let mut repo = repository("r");
        repo.base_branch = None;
        s.repos.push(repo);
        let mut ws = workspace("w");
        ws.repository_id = "r".into();
        s.workspaces.push(ws);
        let asks = |s: &AppState| {
            let spec = spawn_spec(s, "w", None).unwrap();
            spec.workspace.unwrap().no_base_branch
        };
        assert!(asks(&s));
        // Git knows none either: a repository without a remote.
        s.apply_event(crate::backend::Event::RepoDefaults(Vec::new()));
        assert!(!asks(&s));
    }

    #[test]
    fn setup_reveals_lazily_but_status_updates_never_steal_focus_or_reopen() {
        let mut s = AppState::default();
        let mut tab = super::super::tests::tab(7, "ws");
        tab.kind = claudette::model::TerminalTabKind::AgentTask;
        on_transcript(&mut s, tab.clone(), false);
        assert!(s.terminals.workspace_tabs("ws").is_empty());
        on_transcript(&mut s, tab.clone(), true);
        assert_eq!(s.terminals.workspace_tabs("ws").len(), 1);
        assert!(s.terminals.panes.is_empty());
        assert!(s.terminals.active_tab_id("ws").is_none());
        assert!(s.terminals.focus_request.is_none());
        assert!(matches!(s.pane("ws"), Pane::Chat));
        tab.task_status = Some("running".into());
        on_transcript(&mut s, tab.clone(), false);
        assert_eq!(
            s.terminals.workspace_tabs("ws")[0]
                .tab
                .task_status
                .as_deref(),
            Some("running")
        );
        close_tab(&mut s, "ws", 7);
        on_transcript(&mut s, tab.clone(), false);
        assert!(s.terminals.workspace_tabs("ws").is_empty());
        s.settings
            .insert("claudette_terminal_enabled".into(), "false".into());
        on_transcript(&mut s, tab, true);
        assert!(s.terminals.workspace_tabs("ws").is_empty());
    }

    #[test]
    fn closing_a_transcript_only_conceals_it() {
        let mut s = AppState::default();
        let mut tab = super::super::tests::tab(7, "ws");
        tab.kind = claudette::model::TerminalTabKind::AgentTask;
        s.terminals.reveal(tab, 1);
        close_tab(&mut s, "ws", 7);
        assert!(s.terminals.workspace_tabs("ws").is_empty());
        assert!(
            !s.outbox
                .iter()
                .any(|c| matches!(c, Command::DeleteTerminalTab { .. }))
        );
    }

    #[test]
    fn new_terminal_requests_one_row_per_workspace() {
        let mut s = AppState::default();
        s.workspaces.push(claudette::model::Workspace {
            id: "w".into(),
            repository_id: "r".into(),
            name: "w".into(),
            branch_name: "main".into(),
            worktree_path: Some("/tmp".into()),
            status: claudette::model::WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        });
        apply(&mut s, TermAction::Toggle("w".into()));
        apply(&mut s, TermAction::New("w".into()));
        let creates = s
            .outbox
            .iter()
            .filter(|c| matches!(c, Command::CreateTerminalTab { .. }))
            .count();
        assert_eq!(creates, 1, "a double open creates one tab");
        // A failed insert clears the in-flight flag and toasts.
        on_tab_created(&mut s, "w".into(), Err("db".into()));
        assert!(s.terminals.creating.is_empty());
        assert!(!s.toasts.is_empty());
    }

    #[test]
    fn percent_decode_handles_multibyte_after_percent() {
        assert_eq!(percent_decode("/tmp/%20dir"), "/tmp/ dir");
        assert_eq!(percent_decode("/tmp/%日本語"), "/tmp/%日本語");
        assert_eq!(percent_decode("/tmp/%e"), "/tmp/%e");
    }
}
