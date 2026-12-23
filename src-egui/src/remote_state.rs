//! Paired machines' repositories and workspaces, kept beside the local ones
//! and drawn by the same views. Ids are machine-scoped
//! (`backend::remote::ids`): `AppState::workspace` and `repo` find both,
//! while anything that lists `AppState::workspaces` stays local.
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};

use crate::backend::lifecycle::{LifecycleCmd, ScriptChoice};
use crate::backend::remote::feed::{scoped, scoped_link};
use crate::backend::remote::{RemoteCmd, WorkspaceChange, ids};
use crate::backend::review::ReviewUpdate;
use crate::backend::{Command, ToastKind};
use crate::i18n::t;
use crate::state::{AppState, View};
use crate::state_send::PendingSend;

/// A connected machine's rows (`load_initial_data`).
#[derive(Debug, Default)]
pub struct Machine {
    pub repositories: Vec<Repository>,
    pub workspaces: Vec<Workspace>,
}

/// A message whose reply never came: the host may have taken it.
#[derive(Debug)]
struct Unconfirmed {
    message_id: String,
    input: Option<PendingSend>,
}

#[derive(Debug, Default)]
pub struct Remotes {
    machines: HashMap<String, Machine>,
    /// Creates and archives in flight, by tagged repository / workspace.
    pub busy: HashSet<String>,
    /// Input of a send that was in flight when its machine went away.
    parked: HashMap<String, PendingSend>,
    unconfirmed: HashMap<String, Unconfirmed>,
}

impl Remotes {
    pub fn machine(&self, conn: &str) -> Option<&Machine> {
        self.machines.get(conn)
    }

    pub fn workspace(&self, id: &str) -> Option<&Workspace> {
        let machine = self.machines.get(ids::conn(id)?)?;
        machine.workspaces.iter().find(|w| w.id == id)
    }

    pub fn repo(&self, id: &str) -> Option<&Repository> {
        let machine = self.machines.get(ids::conn(id)?)?;
        machine.repositories.iter().find(|r| r.id == id)
    }

    pub fn active_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.machines
            .values()
            .flat_map(|m| &m.workspaces)
            .filter(|w| w.status == WorkspaceStatus::Active)
    }

    pub fn archived_workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.machines
            .values()
            .flat_map(|m| &m.workspaces)
            .filter(|w| w.status == WorkspaceStatus::Archived)
    }

    fn workspace_mut(&mut self, id: &str) -> Option<&mut Workspace> {
        let machine = self.machines.get_mut(ids::conn(id)?)?;
        machine.workspaces.iter_mut().find(|w| w.id == id)
    }

    /// Whether a second message must wait until the first is accounted for.
    pub fn send_blocked(&self, cs: &str) -> bool {
        self.unconfirmed.contains_key(cs) || self.parked.contains_key(cs)
    }
}

fn rows(v: &Value, key: &str) -> Vec<Value> {
    v[key].as_array().cloned().unwrap_or_default()
}

/// `Repository` is not deserialized anywhere: only what a paired
/// repository shows is read, and its scripts never run here.
fn repository(conn: &str, v: &Value) -> Option<Repository> {
    let text = |key: &str| v[key].as_str().map(str::to_owned);
    Some(Repository {
        id: ids::tag(conn, v["id"].as_str()?),
        path: ids::tag(conn, v["path"].as_str().unwrap_or_default()),
        name: text("name")?,
        path_slug: text("path_slug").unwrap_or_default(),
        icon: text("icon").filter(|i| !i.is_empty()),
        created_at: text("created_at").unwrap_or_default(),
        setup_script: None,
        custom_instructions: None,
        sort_order: v["sort_order"].as_i64().unwrap_or_default() as i32,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: text("base_branch"),
        default_remote: text("default_remote"),
        required_inputs: None,
        path_valid: true,
    })
}

fn read(conn: &str, v: &Value) -> Machine {
    Machine {
        repositories: rows(v, "repositories")
            .iter()
            .filter_map(|r| repository(conn, r))
            .collect(),
        // One unreadable row must not hide the rest.
        workspaces: rows(v, "workspaces")
            .into_iter()
            .filter_map(|w| serde_json::from_value(w).ok())
            .map(|w| scoped(conn, w))
            .collect(),
    }
}

fn cmd(s: &mut AppState, c: RemoteCmd) {
    s.send(Command::Remote(c));
}

/// Replace this machine's rows.
pub fn merge(s: &mut AppState, conn: &str, data: &Value) {
    let machine = read(conn, data);
    s.base_branches.retain(|repo, _| !ids::on(repo, conn));
    for repo in &machine.repositories {
        let raw = ids::split(&repo.id).map_or("", |(_, raw)| raw);
        let branch = data["default_branches"][raw].as_str().unwrap_or_default();
        s.base_branches.insert(repo.id.clone(), branch.to_owned());
    }
    let gone: Vec<String> = s
        .remotes
        .machines
        .get(conn)
        .into_iter()
        .flat_map(|m| &m.workspaces)
        .filter(|w| !machine.workspaces.iter().any(|n| n.id == w.id))
        .map(|w| w.id.clone())
        .collect();
    s.remotes.machines.insert(conn.to_owned(), machine);
    s.scm.links.retain(|repo, _| !ids::on(repo, conn));
    let links = rows(data, "workspace_scm_links").into_iter();
    for link in links.filter_map(|l| serde_json::from_value(l).ok()) {
        let link = Box::new(scoped_link(conn, link));
        crate::review_state::apply_review(s, ReviewUpdate::Link(link));
    }
    for ws in gone {
        remove(s, &ws);
    }
}

/// A connection opened: show its rows, reload what is on screen and settle
/// messages the last link left open.
pub fn connected(s: &mut AppState, conn: &str, data: &Value) {
    merge(s, conn, data);
    // Calls the old link cut off answered after its rows were cleared.
    let stale = s.remotes.machines[conn].workspaces.iter();
    let stale = stale.map(|w| w.id.clone()).collect();
    clear(s, conn, stale);
    let selected = s.selected_workspace.clone().filter(|ws| ids::on(ws, conn));
    if let Some(ws) = selected {
        if s.workspace(&ws).is_some() {
            s.ensure_workspace_loaded(&ws);
        } else {
            deselect(s, &ws);
        }
    }
    verify(s, |cs| ids::on(cs, conn));
}

fn verify(s: &mut AppState, which: impl Fn(&str) -> bool) {
    let asks: Vec<RemoteCmd> = s
        .remotes
        .unconfirmed
        .iter()
        .filter(|(cs, _)| which(cs))
        .map(|(cs, u)| RemoteCmd::Verify {
            chat_session_id: cs.clone(),
            message_id: u.message_id.clone(),
        })
        .collect();
    for ask in asks {
        cmd(s, ask);
    }
}

/// The link is gone, so is everything read through it.
/// Drafts, queued messages and the selection wait for it to come back.
pub fn disconnected(s: &mut AppState, conn: &str) {
    let gone = s.remotes.machines.remove(conn).unwrap_or_default();
    let workspaces = gone.workspaces.into_iter().map(|w| w.id).collect();
    clear(s, conn, workspaces);
    s.base_branches.retain(|repo, _| !ids::on(repo, conn));
    s.remotes.busy.retain(|id| !ids::on(id, conn));
}

/// Drop what was read from these workspaces, keeping what the user typed.
fn clear(s: &mut AppState, conn: &str, workspaces: Vec<String>) {
    for (cs, live) in &mut s.live {
        if ids::on(cs, conn)
            && let Some(input) = live.pending_send.take()
        {
            s.remotes.parked.insert(cs.clone(), *input);
        }
    }
    let composers: Vec<_> = s.composers.extract_if(|cs, _| ids::on(cs, conn)).collect();
    for ws in workspaces {
        let refs: Vec<_> = s
            .documents
            .refs
            .extract_if(|cs, _| ids::on(cs, conn))
            .collect();
        // The tab strip outlives a dropped link.
        let files = s.file_tabs.remove(&ws);
        let tabs = s.tabs.remove(&ws);
        // So do the selected chat, the open pane and the unread marker.
        let chat = s.active_session.remove(&ws);
        let pane = s.panes.remove(&ws);
        let unseen = s.unseen_done.remove(&ws);
        crate::workspace_cache::evict(s, &ws);
        s.file_tabs.extend(files.map(|f| (ws.clone(), f)));
        s.tabs.extend(tabs.map(|t| (ws.clone(), t)));
        s.active_session.extend(chat.map(|c| (ws.clone(), c)));
        s.panes.extend(pane.map(|p| (ws.clone(), p)));
        if unseen {
            s.unseen_done.insert(ws.clone());
        }
        s.documents.refs.extend(refs);
    }
    s.live.retain(|cs, _| !ids::on(cs, conn));
    s.composers.extend(composers);
}

/// The machine was removed: nothing of it is kept.
pub fn forget(s: &mut AppState, conn: &str) {
    disconnected(s, conn);
    s.composers.retain(|cs, _| !ids::on(cs, conn));
    s.file_tabs.retain(|ws, _| !ids::on(ws, conn));
    s.tabs.retain(|ws, _| !ids::on(ws, conn));
    s.active_session.retain(|ws, _| !ids::on(ws, conn));
    s.panes.retain(|ws, _| !ids::on(ws, conn));
    s.unseen_done.retain(|ws| !ids::on(ws, conn));
    s.documents.refs.retain(|cs, _| !ids::on(cs, conn));
    s.remotes.parked.retain(|cs, _| !ids::on(cs, conn));
    s.remotes.unconfirmed.retain(|cs, _| !ids::on(cs, conn));
    if let Some(ws) = s.selected_workspace.clone().filter(|ws| ids::on(ws, conn)) {
        deselect(s, &ws);
    }
}

/// Events were lost: everything read from this machine may be stale.
pub fn resync(s: &mut AppState, conn: &str) {
    cmd(s, RemoteCmd::Reload(conn.to_owned()));
    let loaded: Vec<String> = s
        .sessions
        .keys()
        .filter(|ws| ids::on(ws, conn))
        .cloned()
        .collect();
    for (cs, t) in &mut s.transcripts {
        if ids::on(cs, conn) {
            t.loaded = false;
            t.loading = false;
        }
    }
    for workspace_id in loaded {
        // The list's arrival reloads the open chat.
        s.send(Command::LoadSessions { workspace_id });
    }
}

fn deselect(s: &mut AppState, ws: &str) {
    if s.selected_workspace.as_deref() == Some(ws) {
        s.selected_workspace = None;
        if s.view == View::Workspace {
            s.view = View::Dashboard;
        }
    }
}

fn remove(s: &mut AppState, ws: &str) {
    deselect(s, ws);
    if let Some(m) = ids::conn(ws).and_then(|conn| s.remotes.machines.get_mut(conn)) {
        m.workspaces.retain(|w| w.id != ws);
    }
    crate::workspace_cache::evict(s, ws);
}

pub fn change(s: &mut AppState, change: WorkspaceChange) {
    match change {
        WorkspaceChange::Row { workspace, select } => {
            let id = workspace.id.clone();
            let Some(machine) = ids::conn(&id).and_then(|conn| s.remotes.machines.get_mut(conn))
            else {
                return;
            };
            match machine.workspaces.iter_mut().find(|w| w.id == id) {
                Some(row) => *row = *workspace,
                None => machine.workspaces.push(*workspace),
            }
            if s.is_archived(&id) {
                archived(s, &id);
            } else if select {
                s.select_workspace(&id);
            } else if s.selected_workspace.as_deref() == Some(&id) {
                s.ensure_workspace_loaded(&id);
            }
        }
        WorkspaceChange::Renamed {
            workspace_id,
            name,
            branch,
        } => {
            if let Some(w) = s.remotes.workspace_mut(&workspace_id) {
                if !name.is_empty() {
                    w.name = name;
                }
                if let Some(branch) = branch {
                    w.branch_name = branch;
                }
            }
        }
        WorkspaceChange::Archived(ws) => archived(s, &ws),
        WorkspaceChange::Deleted(ws) => remove(s, &ws),
        WorkspaceChange::Idle(ws) => {
            if let Some(w) = s.remotes.workspace_mut(&ws)
                && matches!(
                    w.agent_status,
                    AgentStatus::Running | AgentStatus::Compacting
                )
            {
                w.agent_status = AgentStatus::Idle;
            }
        }
    }
}

fn archived(s: &mut AppState, ws: &str) {
    s.remotes.busy.remove(ws);
    if let Some(w) = s.remotes.workspace_mut(ws) {
        w.status = WorkspaceStatus::Archived;
        w.worktree_path = None;
        w.agent_status = AgentStatus::Stopped;
    }
    deselect(s, ws);
    s.file_lists.remove(ws);
    s.changes.remove(ws);
    crate::workspace_cache::close_terminals(s, ws);
}

/// The sidebar's `+`: the host picks nothing, a generated name is sent.
pub fn create_workspace(s: &mut AppState, repo_id: &str) {
    if s.remotes.busy.insert(repo_id.to_owned()) {
        s.send(Command::CreateWorkspace {
            repo_id: repo_id.to_owned(),
            name: String::new(),
            input_values: None,
        });
    }
}

/// Archive a paired workspace without asking: the
/// archive script and its confirmation belong to the machine that runs it.
pub fn archive(s: &mut AppState, ws: &str) {
    if s.workspace(ws).is_some() && !s.is_archived(ws) && s.remotes.busy.insert(ws.to_owned()) {
        s.send(Command::Lifecycle(LifecycleCmd::Archive {
            workspace_id: ws.to_owned(),
            script: ScriptChoice::AutoRunOnly,
            remember_auto_run: false,
            require_idle: false,
        }));
    }
}

/// Reload a chat list that is already on screen or in memory.
pub fn chats_changed(s: &mut AppState, workspace_id: String) {
    crate::prefetch::forget(s, &workspace_id);
    if s.sessions.contains_key(&workspace_id) {
        s.send(Command::LoadSessions { workspace_id });
    }
}

pub fn agents_changed(s: &mut AppState, chat_session_id: String) {
    if s.transcripts
        .get(&chat_session_id)
        .is_some_and(|t| t.loaded)
    {
        s.send(Command::LoadSubagents { chat_session_id });
    }
}

/// The switches are what the turn runs with; a
/// missing model or effort means a default over there, so keep ours.
pub fn turn_settings(s: &mut AppState, t: crate::backend::remote::TurnSettings) {
    let o = &mut s.composer(&t.chat_session_id).options;
    if let Some(model) = t.model {
        o.model = Some(model);
        o.backend_id = t.backend_id.filter(|id| id != "anthropic");
    }
    if let Some(effort) = t.effort {
        o.effort = Some(effort);
    }
    o.fast = t.fast_mode;
    o.thinking = t.thinking_enabled;
    o.plan_mode = t.plan_mode;
    o.chrome = t.chrome_enabled;
}

/// A paired chat moving to another harness has to be
/// told there, or the machine resumes a transcript it cannot read.
pub fn model_changed(s: &mut AppState, cs: &str, previous: (Option<String>, Option<String>)) {
    if !crate::backend::remote::ids::is_remote(cs) {
        return;
    }
    let (Some(_), before) = previous else {
        return;
    };
    let harness = |backend: Option<&str>| match backend {
        None | Some("anthropic") => {
            Some(claudette::agent_backend::AgentBackendRuntimeHarness::ClaudeCode)
        }
        Some(id) => s
            .agents
            .backends
            .iter()
            .find(|b| b.id == id)
            .map(|b| b.effective_harness()),
    };
    let after = s
        .composers
        .get(cs)
        .and_then(|c| c.options.backend_id.as_deref());
    let Some(next) = harness(after) else {
        return;
    };
    // A provider that has gone may well have run on another harness.
    if harness(before.as_deref()) != Some(next) {
        s.send(Command::MigrateRemoteChat {
            chat_session_id: cs.to_string(),
        });
    }
}

pub fn history_failed(s: &mut AppState, cs: &str) {
    if let Some(t) = s.transcripts.get_mut(cs) {
        // A later visit tries again.
        t.loading = false;
    }
}

/// The link closed before the reply. Keep the message until the host's
/// history says whether it arrived; it is never sent again on its own.
pub fn unconfirmed(s: &mut AppState, cs: String, message_id: String) {
    let input = s
        .live
        .remove(&cs)
        .and_then(|l| l.pending_send)
        .map(|input| *input)
        .or_else(|| s.remotes.parked.remove(&cs));
    s.remotes
        .unconfirmed
        .insert(cs.clone(), Unconfirmed { message_id, input });
    if ids::conn(&cs).is_some_and(|conn| s.remote.active.contains(conn)) {
        verify(s, |id| id == cs);
    }
}

pub fn delivered(s: &mut AppState, cs: &str, message_id: &str, accepted: bool) {
    if s.remotes
        .unconfirmed
        .get(cs)
        .is_none_or(|u| u.message_id != message_id)
    {
        return;
    }
    let Some(sent) = s.remotes.unconfirmed.remove(cs) else {
        return;
    };
    if accepted {
        // The transcript may have loaded before the host stored it.
        if let Some(t) = s.transcripts.get_mut(cs)
            && t.loaded
            && !t.messages.iter().any(|m| m.id == message_id)
        {
            t.loaded = false;
            s.ensure_transcript(cs);
        }
        return;
    }
    if let Some(input) = sent.input {
        input.restore(s, cs);
        // Sending again is the user's decision.
        s.composer(cs).queue.paused = true;
    }
    s.toasts.push(
        ToastKind::Error,
        "Delivery unconfirmed. Check the conversation before sending again.",
    );
}

/// A reply that arrived after its connection's rows were cleared.
pub fn settled(s: &mut AppState, cs: &str, failed: bool) {
    if let Some(input) = s.remotes.parked.remove(cs)
        && failed
    {
        input.restore(s, cs);
        s.composer(cs).queue.paused = true;
    }
}

/// Whether a send for `cs` must wait; asks the host again if so.
pub fn holds_send(s: &mut AppState, cs: &str) -> bool {
    if !ids::is_remote(cs) || !s.remotes.send_blocked(cs) {
        return false;
    }
    verify(s, |id| id == cs);
    s.toasts.push(
        ToastKind::Info,
        "Checking whether your last message arrived on the paired machine.",
    );
    true
}

/// Turns this machine runs. A paired machine's keep going without us, so
/// Quit, the tray and the updater do not count them.
pub fn local_turns(s: &AppState) -> usize {
    s.live.keys().filter(|cs| !ids::is_remote(cs)).count()
}

/// The machine's name, for a row that is not local.
pub fn machine_name<'a>(s: &'a AppState, id: &str) -> Option<&'a str> {
    let conn = ids::conn(id)?;
    s.remote
        .saved
        .iter()
        .find(|c| c.id == conn)
        .map(|c| c.name.as_str())
}

/// `…` text for a control a paired workspace does not have.
pub fn refuse(s: &mut AppState, key: &'static str) {
    s.toasts.push(ToastKind::Info, t("chat", key));
}

#[cfg(test)]
#[path = "remote_state_tests.rs"]
mod tests;
