//! Telling the servers what is open and what changed, once per frame.

use std::time::{Duration, Instant};

use claudette::lsp::{self, Handle, Open, Splice as Lines};
use claudette::model::WorkspaceStatus;

use super::super::buffer::Splice;
use super::super::highlight::compose;
use super::super::{Doc, DocKey, DocStatus, key};
use crate::state::{AppState, Pane, View};

/// The app setting with the on/off switch, and the one with the user's
/// commands (JSON, by server id).
pub const ENABLED: &str = "editor_language_servers_enabled";
pub const SERVERS: &str = "editor_language_servers";

/// Larger files get no server: it would hold them twice more in memory.
const MOST_BYTES: usize = 2 * 1024 * 1024;
/// How often a server hears that its file is in use.
const TOUCH: Duration = Duration::from_secs(60);

/// What the server does not know yet.
#[derive(Default)]
pub struct Wire {
    /// The server has the text as it was before `pending`.
    known: bool,
    pending: Option<Splice>,
}

impl Wire {
    pub fn splice(&mut self, sp: Splice) {
        if self.known {
            self.pending = Some(compose(self.pending, sp));
        }
    }

    pub fn reset(&mut self) {
        self.known = false;
        self.pending = None;
    }
}

/// The setting as the servers want it. Text that does not parse counts as
/// none, so a newer version's settings cannot break this one.
pub fn config(s: &AppState) -> lsp::Config {
    lsp::Config {
        enabled: s.settings.get(ENABLED).is_none_or(|v| v != "false"),
        servers: s
            .settings
            .get(SERVERS)
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default(),
    }
}

/// Store the command, arguments and switch of one server.
pub fn setting(s: &mut AppState, id: &str, user: lsp::Override) {
    let mut all = config(s).servers;
    if user == lsp::Override::default() {
        all.remove(id);
    } else {
        all.insert(id.to_owned(), user);
    }
    // A `Value` sorts by key.
    let text = serde_json::to_value(all).unwrap_or_default().to_string();
    s.set_setting(SERVERS, text);
}

/// Whether a server should know this file.
fn wanted(d: &Doc) -> bool {
    let library = matches!(&d.status, DocStatus::Large(text) if text.library);
    (d.status == DocStatus::Ready || library)
        && d.buf.bytes() <= MOST_BYTES
        && lsp::for_path(&d.path).is_some()
}

/// The workspace on screen, if its files are here and may be worked with.
/// The others are left as they are: an agent that edits files in them must
/// not keep servers running that nobody looks at.
fn current(s: &AppState) -> Option<(String, std::path::PathBuf)> {
    let w = s.selected_local()?;
    let awake = s.view == View::Workspace && !w.sleeping && w.status == WorkspaceStatus::Active;
    let tree = w.worktree_path.as_ref().filter(|_| awake)?;
    Some((w.id.clone(), tree.into()))
}

pub fn sync(ctx: &egui::Context, s: &mut AppState, to: &Handle) {
    configure(s, to);
    // Whatever is gone: closed tabs, renamed files, workspaces that are
    // asleep, archived or deleted.
    if !s.language.open.is_empty() {
        let gone = |k: &DocKey| {
            let ws = s.workspaces.iter().find(|w| w.id == k.0);
            !ws.is_some_and(|w| !w.sleeping && w.status == WorkspaceStatus::Active)
                || !s.docs.get(k).is_some_and(wanted)
        };
        let gone: Vec<DocKey> = s
            .language
            .open
            .iter()
            .filter(|k| gone(k))
            .cloned()
            .collect();
        for k in gone {
            to.close(&k.0, &k.1);
            s.language.open.remove(&k);
            if let Some(d) = s.docs.get_mut(&k) {
                d.intel.on = false;
                d.intel.wire.reset();
            }
        }
    }
    let current = current(s).filter(|_| s.language.config.enabled);
    let shown = current.as_ref().map(|c| &c.0);
    if shown != s.language.shown.as_ref() {
        to.shown(shown.map(String::as_str));
        s.language.shown = shown.cloned();
    }
    if let Some((ws, tree)) = &current {
        for (k, d) in s.docs.iter_mut().filter(|(k, _)| k.0 == *ws) {
            if !d.intel.wire.known {
                if !wanted(d) {
                    continue;
                }
                d.intel.wire = Wire {
                    known: true,
                    pending: None,
                };
                s.language.open.insert(k.clone());
                to.open(Open {
                    workspace: ws.clone(),
                    worktree: tree.clone(),
                    path: k.1.clone(),
                    text: d.text(),
                    version: d.version,
                    from: d.origin.clone(),
                });
            } else if let Some(sp) = d.intel.wire.pending.take() {
                let lines = d.buf.lines();
                let end = (sp.start + sp.new_len).min(lines.len());
                let splice = Lines {
                    start: sp.start,
                    old_len: sp.old_len,
                    lines: lines[sp.start.min(end)..end].to_vec(),
                };
                to.change(ws, &k.1, splice, d.version);
            }
        }
        recheck(s, ws, to);
        touch(ctx, s, ws, to);
    }
    // After the texts: a question is about what is on screen.
    let lang = &mut s.language;
    for (ws, path) in std::mem::take(&mut lang.saved) {
        to.saved(&ws, &path);
    }
    for (ws, paths) in std::mem::take(&mut lang.disk) {
        to.changed_on_disk(&ws, paths);
    }
    for (ws, server) in std::mem::take(&mut lang.restart) {
        to.restart(&ws, server);
    }
    for (ws, id, what) in std::mem::take(&mut lang.writes) {
        let tree = s.workspaces.iter().find(|w| w.id == ws);
        match tree.and_then(|w| w.worktree_path.as_ref()) {
            Some(tree) => to.write(&ws, tree.as_ref(), id, what),
            None => {
                let why = lsp::Why::Other("The workspace is gone".into());
                super::edits::on_written(s, &ws, id, Err(why.into()));
            }
        }
    }
    for (ws, token, applied) in std::mem::take(&mut s.language.applied) {
        to.applied(&ws, token, applied);
    }
    for (k, d) in &mut s.docs {
        for (id, ask) in std::mem::take(&mut d.intel.asks) {
            to.ask(&k.0, &k.1, id, ask);
        }
    }
}

fn configure(s: &mut AppState, to: &Handle) {
    // The settings arrive with the first load.
    if s.settings.is_empty() {
        return;
    }
    let get = |key: &str| s.settings.get(key).cloned();
    let text = (get(ENABLED), get(SERVERS));
    if s.language.config_text.as_ref() == Some(&text) {
        return;
    }
    let config = config(s);
    s.language.config_text = Some(text);
    if s.language.config == config {
        return;
    }
    // The servers stop, and the files open again with the new settings.
    to.configure(config.clone());
    s.language.config = config;
    s.language.open.clear();
    s.language.status.clear();
    for d in s.docs.values_mut() {
        d.intel.on = false;
        d.intel.wire.reset();
        d.problems.set(Vec::new());
        d.problems.checked_by_nobody();
    }
}

/// The user allowed the workspace's code, or it became untrusted.
fn recheck(s: &mut AppState, ws: &str, to: &Handle) {
    let Some(now) = s.workspace(ws).map(|w| w.code_trust) else {
        return;
    };
    if s.language.trust.insert(ws.to_owned(), now) != Some(now) {
        to.recheck(ws);
    }
}

/// Keep the server of the file on screen while someone is there.
fn touch(ctx: &egui::Context, s: &mut AppState, ws: &str, to: &Handle) {
    let Pane::File { path } = s.pane(ws) else {
        return;
    };
    let k = key(ws, path);
    if !s.language.open.contains(&k) {
        return;
    }
    let due = match &s.language.touched {
        Some((last, at)) => {
            let busy = ctx.input(|i| !i.events.is_empty());
            *last != k || busy && at.elapsed() >= TOUCH
        }
        None => true,
    };
    if due {
        to.touch(ws, path);
        s.language.touched = Some((k, Instant::now()));
    }
}
