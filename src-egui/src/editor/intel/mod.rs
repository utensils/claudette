//! What language servers add to the editor: completion, problems, hover,
//! signatures, navigation, renames, fixes and formatting.
//!
//! `claudette::lsp` runs the servers. [`sync`] tells it once per frame what
//! changed, [`on_update`] takes what comes back. A [`Doc`] only queues
//! questions ([`Intel::ask`]), so nothing here waits, and without a server
//! nothing here does anything.

mod card;
pub mod complete;
mod edits;
mod hover;
mod navigate;
mod rename;
mod signature;
pub mod status;
mod stops;
mod sync;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use claudette::lsp::{self, Answer, Ask, Features, State, Status, Update};
use claudette::model::CodeTrust;

#[cfg(test)]
use super::DocStatus;
use super::problems::Problem;
use super::{Doc, DocKey, Pos, Selection, key};
use crate::backend::ToastKind;
use crate::i18n::t as tr;
use crate::state::AppState;

pub use complete::accept_later;
pub use hover::{Grid, track};
pub use navigate::{back, can_go_back, go};
pub use rename::show as show_rename;
pub use sync::{ENABLED, config, setting, sync};

/// What the app knows about the servers.
#[derive(Default)]
pub struct Language {
    /// By workspace, server and project folder.
    pub status: HashMap<(String, &'static str, PathBuf), Status>,
    /// The servers on this computer, once Settings asked.
    pub installed: Option<Vec<(&'static str, Option<PathBuf>)>>,
    /// The settings the servers have, and their text.
    config: lsp::Config,
    config_text: Option<(Option<String>, Option<String>)>,
    /// The files the servers know.
    open: HashSet<DocKey>,
    /// The workspace on screen.
    shown: Option<String>,
    trust: HashMap<String, CodeTrust>,
    touched: Option<(DocKey, Instant)>,
    saved: Vec<DocKey>,
    disk: Vec<(String, Vec<String>)>,
    writes: Vec<(String, u64, lsp::Write)>,
    staged: HashMap<u64, edits::Staged>,
    /// In this workspace the first changes of an action were made, and its
    /// command runs: from here on it is not true that nothing was changed.
    partly: Option<String>,
    /// What became of the edits that servers asked for.
    applied: Vec<(String, u64, bool)>,
    restart: Vec<(String, &'static str)>,
    /// Where Go Back leads.
    back: Vec<(String, String, Pos)>,
}

impl Language {
    pub fn on_saved(&mut self, workspace: &str, path: &str) {
        self.saved.push(key(workspace, path));
    }

    /// Files that something else may have changed.
    pub fn on_disk(&mut self, workspace: &str, paths: Vec<String>) {
        if !paths.is_empty() && self.open.iter().any(|k| k.0 == workspace) {
            self.disk.push((workspace.to_owned(), paths));
        }
    }

    /// The list of files was read again. `git`: those that differ from the last
    /// commit. A server hears of the others when they came or went.
    pub fn on_listing<'a>(
        &mut self,
        workspace: &str,
        git: impl Iterator<Item = &'a String>,
        old: Option<&[String]>,
        new: &[String],
    ) {
        if !self.open.iter().any(|k| k.0 == workspace) {
            return;
        }
        let mut paths: Vec<String> = git.cloned().collect();
        // Both are sorted.
        let (mut old, mut now) = (old.unwrap_or(new), new);
        while let (Some(a), Some(b)) = (old.first(), now.first()) {
            let order = a.cmp(b);
            if order.is_lt() {
                paths.push(a.clone());
            } else if order.is_gt() {
                paths.push(b.clone());
            }
            old = &old[order.is_le() as usize..];
            now = &now[order.is_ge() as usize..];
        }
        paths.extend(old.iter().chain(now).cloned());
        paths.sort_unstable();
        paths.dedup();
        self.on_disk(workspace, paths);
    }

    /// Git describes these files, or did. Which of them changed is found out
    /// beside the UI: an edit can leave the numbers here as they were.
    pub fn on_changes(&mut self, workspace: &str, old: Option<&Files>, new: Option<&Files>) {
        if !self.open.iter().any(|k| k.0 == workspace) {
            return;
        }
        let all = [old, new].into_iter().flatten().flatten().flatten();
        let mut paths: Vec<String> = all.map(|f| f.path.clone()).collect();
        paths.sort_unstable();
        paths.dedup();
        self.on_disk(workspace, paths);
    }

    pub fn restart(&mut self, workspace: &str, server: &'static str) {
        self.restart.push((workspace.to_owned(), server));
    }
}

/// A question that opens something when it is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waiting {
    Definition,
    References,
    /// Of the name here. It is not asked for once the caret is elsewhere.
    Rename(Pos),
    Actions(Selection),
    Format,
    /// The edit of a rename or an action.
    Edit,
}

/// The servers' part of a [`Doc`].
#[derive(Default)]
pub struct Intel {
    wire: sync::Wire,
    /// The project folder this file belongs to.
    root: Option<PathBuf>,
    /// The server runs.
    pub on: bool,
    pub features: Arc<Features>,
    asks: Vec<(u64, Ask)>,
    items: Option<complete::Request>,
    accepted: Option<complete::Accepted>,
    /// The first line that changed since.
    low: usize,
    stops: Option<stops::Stops>,
    hover: hover::Hover,
    signature: signature::Help,
    rename: Option<rename::Input>,
    waiting: Option<(u64, Waiting, u64)>,
    pub places: Option<Box<crate::views::palette::places::Places>>,
    /// Go here once the file is on screen.
    pub go: Option<lsp::Location>,
    say: Option<(ToastKind, String)>,
    /// Where the caret was drawn last.
    caret: Option<egui::Rect>,
}

impl Intel {
    /// Queue a question. Its answer carries the returned id.
    fn ask(&mut self, ask: Ask) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        self.asks.push((id, ask));
        id
    }

    pub fn splice(&mut self, sp: super::Splice) {
        self.wire.splice(sp);
        self.low = self.low.min(sp.start);
    }

    /// The text is new as a whole.
    pub fn reset(&mut self) {
        self.wire.reset();
        self.stops = None;
        self.accepted = None;
        self.items = None;
        self.signature = Default::default();
        self.hover = Default::default();
        self.rename = None;
    }

    pub fn moved(&mut self, moved: &super::cursors::Moved) {
        if let Some(stops) = &mut self.stops {
            stops.moved(moved);
        }
    }

    /// Undo and redo put text back that the stops know nothing of.
    /// `content`: the text that is there now.
    pub fn replayed(&mut self, content: u64) {
        self.stops = None;
        // Imports of an item that is gone again are not wanted.
        self.accepted = self.accepted.filter(|a| a.content <= content);
    }

    pub fn wants_escape(&self) -> bool {
        self.stops.is_some()
            || self.signature.is_open()
            || self.hover.is_pinned()
            || self.rename.is_some()
            || self.places.is_some()
    }

    /// The caret moved without typing.
    pub fn caret_moved(&mut self) {
        self.items = None;
    }

    /// Escape: close what floats over the text.
    pub fn escape(&mut self) -> bool {
        let open = self.signature.is_open() || self.hover.is_pinned();
        self.signature.close();
        self.hover.close();
        open
    }

    pub fn close_hover(&mut self) {
        self.hover.close();
    }

    /// The editor lost the keyboard.
    pub fn rest(&mut self) {
        self.signature.close();
        self.items = None;
    }

    fn wait(&mut self, what: Waiting, version: u64, ask: Ask) {
        let id = self.ask(ask);
        self.waiting = Some((id, what, version));
    }
}

type Files = Result<Vec<claudette::model::diff::DiffFile>, String>;

/// The commands that need a server. Each does nothing without one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Definition,
    References,
    Rename,
    Actions,
    NextProblem,
    PrevProblem,
}

impl Do {
    pub const ALL: [Self; 6] = [
        Self::Definition,
        Self::References,
        Self::Rename,
        Self::Actions,
        Self::NextProblem,
        Self::PrevProblem,
    ];
    /// Those in the context menu.
    pub const MENU: [Self; 4] = [
        Self::Definition,
        Self::References,
        Self::Rename,
        Self::Actions,
    ];

    /// Its string in `chat`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Definition => "editor_menu_go_to_definition",
            Self::References => "editor_menu_go_to_references",
            Self::Rename => "editor_menu_edit_rename",
            Self::Actions => "editor_menu_edit_quick_fix",
            Self::NextProblem => "editor_menu_go_next_problem",
            Self::PrevProblem => "editor_menu_go_previous_problem",
        }
    }

    /// Its entry in Settings › Keyboard.
    pub fn hotkey(self) -> &'static str {
        match self {
            Self::Definition => "file-viewer.go-to-definition",
            Self::References => "file-viewer.find-references",
            Self::Rename => "file-viewer.rename-symbol",
            Self::Actions => "file-viewer.quick-fix",
            Self::NextProblem => "file-viewer.next-problem",
            Self::PrevProblem => "file-viewer.previous-problem",
        }
    }

    pub fn offered(self, d: &Doc) -> bool {
        let f = &d.intel.features;
        match self {
            Self::Definition => d.intel.on && f.definition,
            Self::References => d.intel.on && f.references,
            Self::Rename => d.intel.on && f.rename && !d.buf.read_only(),
            Self::Actions => d.intel.on && f.actions && !d.buf.read_only(),
            Self::NextProblem | Self::PrevProblem => d.problems.count() != (0, 0),
        }
    }
}

impl Doc {
    pub fn intel(&mut self, what: Do) {
        if !what.offered(self) {
            return;
        }
        let (at, version) = (self.sel.head, self.version);
        match what {
            Do::Definition => {
                self.intel
                    .wait(Waiting::Definition, version, Ask::Definition(at.into()));
            }
            Do::References => {
                self.intel
                    .wait(Waiting::References, version, Ask::References(at.into()));
            }
            Do::Rename => self.start_rename(),
            Do::Actions => {
                let (a, b) = self.sel.range();
                let ask = Ask::Actions((a.into(), b.into()));
                self.intel.wait(Waiting::Actions(self.sel), version, ask);
            }
            Do::NextProblem | Do::PrevProblem => self.go_to_problem(what == Do::NextProblem),
        }
    }

    /// Whether the server formats this file. Asks it to when it does.
    pub fn format_by_server(&mut self) -> bool {
        if !self.intel.on || !self.intel.features.format || self.buf.read_only() {
            return false;
        }
        let (width, spaces) = self.indentation.size();
        let ask = Ask::Format { width, spaces };
        self.intel.wait(Waiting::Format, self.version, ask);
        true
    }

    fn go_to_problem(&mut self, forward: bool) {
        let at = self.sel.head;
        let Some(p) = self.problems.next(at, forward) else {
            return;
        };
        let (from, problem) = (p.from, p.clone());
        self.move_to(from, false);
        self.reveal = Some(super::Reveal::Show(from.line));
        self.intel.hover.pin(problem);
    }

    fn answer(&mut self, id: u64, answer: Answer) {
        let waiting = self.intel.waiting.filter(|w| w.0 == id);
        if waiting.is_some() {
            self.intel.waiting = None;
        }
        let fresh = waiting.is_some_and(|w| w.2 == self.version);
        let say = |key: &'static str| Some((ToastKind::Info, tr("chat", key).to_owned()));
        match (answer, waiting.map(|w| w.1)) {
            (Answer::Items(items, more), _) => self.on_items(id, items, more),
            (Answer::Item { index, doc, extra }, _) => self.on_item(id, index, &doc, extra),
            (Answer::Hover(hover), _) => self.intel.hover.on_answer(id, hover),
            (Answer::Signature(help), _) => self.intel.signature.on_answer(id, help),
            (Answer::Definition(places), Some(_)) if fresh => self.on_definition(places),
            (Answer::References(places), Some(_)) if places.is_empty() => {
                self.intel.say = say("editor_no_references");
            }
            (Answer::References(places), Some(_)) => self.list(places),
            (Answer::RenameAt(span, name), Some(Waiting::Rename(at)))
                if fresh && at == self.sel.head =>
            {
                self.on_rename(at, span, name);
            }
            (Answer::Actions(list), Some(Waiting::Actions(sel))) if fresh && sel == self.sel => {
                if list.is_empty() {
                    self.intel.say = say("editor_no_fixes");
                } else {
                    self.show_actions(id, list);
                }
            }
            (Answer::Format(edits), Some(_)) if fresh => self.reformat_with(edits),
            (Answer::Outdated, Some(_)) => {
                let text = tr("chat", "editor_edit_outdated").to_owned();
                self.intel.say = Some((ToastKind::Error, text));
            }
            (Answer::Failed(why), waiting) => {
                self.on_items_failed(id);
                self.intel.hover.on_answer(id, None);
                self.intel.signature.on_answer(id, None);
                let Some(what) = waiting else { return };
                if what == Waiting::Format && self.format().is_ok() {
                    return;
                }
                self.intel.say = if !why.is_empty() {
                    let first = why.lines().next().unwrap_or_default();
                    Some((ToastKind::Error, first.chars().take(300).collect()))
                } else if matches!(what, Waiting::Rename(_)) {
                    say("editor_cannot_rename")
                } else {
                    None
                };
            }
            _ => {}
        }
    }
}

/// `Event::Language`.
pub fn on_update(s: &mut AppState, update: Update) {
    match update {
        Update::Status(status) => {
            let status = *status;
            for d in s.docs.values_mut() {
                if d.workspace_id == status.workspace
                    && d.intel.root.as_ref() == Some(&status.root)
                    && lsp::for_path(&d.path).is_some_and(|(server, _)| server.id == status.server)
                {
                    d.on_status(&status);
                }
            }
            let k = (status.workspace.clone(), status.server, status.root.clone());
            s.language.status.insert(k, status);
        }
        Update::Attached {
            workspace,
            path,
            root,
        } => {
            let Some((server, _)) = lsp::for_path(&path) else {
                return;
            };
            let k = (workspace, server.id, root);
            if let Some(d) = s.docs.get_mut(&key(&k.0, &path)) {
                if let Some(status) = s.language.status.get(&k) {
                    d.on_status(status);
                }
                d.intel.root = Some(k.2);
            }
        }
        Update::Diagnostics {
            workspace,
            path,
            version,
            list,
        } => {
            if let Some(d) = s.docs.get_mut(&key(&workspace, &path)) {
                d.on_diagnostics(version, list);
            }
        }
        Update::Answer {
            workspace,
            path,
            id,
            answer,
        } => {
            let k = key(&workspace, &path);
            if let Answer::Edit { edit, then } = answer {
                return edits::on_answer(s, &k, id, edit, then);
            }
            let Some(d) = s.docs.get_mut(&k) else { return };
            // The command of an action ends here, whose first changes stay.
            let ends = |w: (u64, Waiting, u64)| w.0 == id && w.1 == Waiting::Edit;
            let ends = d.intel.waiting.is_some_and(ends);
            let partly = s.language.partly.take_if(|_| ends).is_some();
            let partly = partly && answer == Answer::Outdated;
            d.answer(id, answer);
            if let Some((kind, mut text)) = d.intel.say.take() {
                if partly {
                    text = tr("chat", "editor_edit_partly").to_owned();
                }
                s.toasts.push(kind, text);
            }
        }
        Update::Edit {
            workspace,
            token,
            edit,
        } => edits::on_request(s, &workspace, token, edit),
        Update::Written {
            workspace,
            id,
            result,
        } => edits::on_written(s, &workspace, id, result),
        Update::Browse(url) => s.act(crate::state::Action::OpenUrl(url)),
    }
}

impl Doc {
    fn on_status(&mut self, status: &Status) {
        let on = status.state == State::Ready;
        if on && !self.intel.on {
            self.problems.checked_by_server();
        }
        if !on && self.intel.on {
            // What a resting server found is still true.
            if status.state != State::Idle {
                self.problems.set(Vec::new());
            }
            self.problems.checked_by_nobody();
        }
        self.intel.on = on;
        self.intel.features = status.features.clone();
    }

    fn on_diagnostics(&mut self, version: u64, list: Vec<lsp::Diagnostic>) {
        // Typed on since: what is there moved along with the text and is
        // better than places in an older one.
        if version != self.version {
            return;
        }
        let problem = |d: lsp::Diagnostic| Problem {
            from: self.buf.clamp(d.span.0.into()),
            to: self.buf.clamp(d.span.1.into()),
            message: d.message.into(),
            severity: d.severity,
            source: d.source,
            unused: d.unused,
        };
        let list = list.into_iter().map(problem).collect();
        self.problems.set(list);
    }
}

/// What floats at the caret, drawn after the text.
pub fn show(ui: &egui::Ui, t: &crate::theme::ThemeTokens, d: &mut Doc, at: egui::Rect, size: f32) {
    d.intel.caret = Some(at);
    signature::show(ui, t, d, at, size);
    hover::pinned(ui, t, d, at);
}

/// One caret and nothing selected, as for typing a word.
fn single(d: &Doc) -> bool {
    d.more.is_empty() && d.sel == Selection::caret(d.sel.head)
}
