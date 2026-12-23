//! Completion from a server. The list itself is `editor::suggest`.

use std::sync::Arc;

use claudette::lsp::snippet::Snippet;
use claudette::lsp::{Action, Ask, Item, Items, TextEdit};

use super::super::Doc;
use super::super::buffer::Pos;
use super::super::cursors::Change;
use super::super::suggest::{Source, Suggest};
use super::stops::Stops;
use super::{Intel, single};

/// A list that was asked for.
#[derive(Debug, Clone, Copy)]
pub struct Request {
    id: u64,
    /// Where the word starts, and where the caret was.
    start: Pos,
    at: Pos,
    /// ⌃Space.
    asked: bool,
}

/// An item that was inserted before its imports were known.
#[derive(Debug, Clone, Copy)]
pub struct Accepted {
    id: u64,
    line: usize,
    /// The text once it was in.
    pub(super) content: u64,
}

impl Doc {
    /// Whether a server completes here, instead of the words of the file.
    pub fn completes(&self) -> bool {
        self.intel.on && self.intel.features.completion
    }

    /// Open or narrow the server's list. `old`: the list that was open.
    pub fn suggest_by_server(&mut self, old: Option<Suggest>, asked: bool) {
        let (start, typed) = self.typed_word();
        let was_open = old.is_some();
        if let Some(mut list) = old.filter(|l| l.start == start && !asked)
            && let Source::Server { more, .. } = list.source
        {
            list.filter(self);
            if !list.is_empty() {
                self.suggest = Some(list);
                if more {
                    self.ask_items(start, None, true, false);
                }
                return;
            }
        }
        // The answer on its way is narrowed when it is here.
        let waiting = self.intel.items.is_some_and(|r| r.start == start);
        if waiting && !asked && !typed.is_empty() {
            return;
        }
        let before = start.col.checked_sub(1);
        let before = before.and_then(|c| self.buf.line(start.line).chars().nth(c));
        let triggers = &self.intel.features.completion_triggers;
        let trigger = before.filter(|c| typed.is_empty() && triggers.contains(c));
        let number = typed.starts_with(|c: char| c.is_ascii_digit());
        let word = !typed.is_empty() && !number && (was_open || self.in_code(start));
        if asked || trigger.is_some() || word {
            self.ask_items(start, trigger, false, asked);
        } else {
            self.intel.items = None;
        }
    }

    fn ask_items(&mut self, start: Pos, trigger: Option<char>, again: bool, asked: bool) {
        let at = self.sel.head;
        let id = self.intel.ask(Ask::Complete {
            at: at.into(),
            trigger,
            again,
        });
        self.intel.items = Some(Request {
            id,
            start,
            at,
            asked,
        });
    }

    pub(super) fn on_items(&mut self, id: u64, items: Arc<Items>, more: bool) {
        let Some(request) = self.intel.items.take_if(|r| r.id == id) else {
            return;
        };
        let (start, typed) = self.typed_word();
        if start != request.start || !single(self) {
            return;
        }
        let source = Source::Server {
            id,
            asked_at: request.at,
            more,
        };
        let mut list = Suggest::new(items, start, source);
        list.filter(self);
        if !list.is_empty() {
            self.suggest = Some(list);
        } else if request.asked || !typed.is_empty() && self.in_code(start) {
            self.suggest_words(request.asked, true);
        } else {
            self.suggest = None;
        }
    }

    pub(super) fn on_items_failed(&mut self, id: u64) {
        self.on_items(id, Arc::default(), false);
    }

    /// The fixes and refactorings for the selection, as a list.
    pub(super) fn show_actions(&mut self, id: u64, actions: Vec<Action>) {
        let item = |a: Action| Item {
            label: a.title,
            kind: if a.fix { FIX } else { REFACTOR },
            ..Item::default()
        };
        let items = Arc::new(Items::new(actions.into_iter().map(item).collect()));
        let mut list = Suggest::new(items, self.sel.head, Source::Actions(id));
        list.filter(self);
        self.suggest = Some(list);
    }

    pub(in crate::editor) fn act(&mut self, list: u64, index: usize) {
        let ask = Ask::Act { list, index };
        self.intel.wait(super::Waiting::Edit, self.version, ask);
    }

    /// Insert an item of a server's list. `known`: its edits elsewhere, when
    /// they came already.
    pub(in crate::editor) fn accept_item(
        &mut self,
        item: &Item,
        (from, to): (Pos, Pos),
        known: Option<&[TextEdit]>,
    ) {
        // Further lines start where this one does.
        let indent = self.buf.indent_of(from.line);
        let mut text = item.insert.replace("\r\n", "\n");
        if !item.as_is && text.contains(['\n', '\t']) {
            text = text.replace('\t', self.indentation.unit());
            text = text.replace('\n', &format!("\n{indent}"));
        }
        let snippet = if item.snippet {
            Snippet::parse(&text)
        } else {
            let end = text.chars().count();
            Snippet {
                text,
                stops: vec![vec![(end, end)]],
            }
        };
        let mut changes = vec![Change::new(from, to, snippet.text.as_str())];
        let extra = known.unwrap_or(&item.extra).iter();
        let extra = extra.map(|e| Change::new(e.span.0.into(), e.span.1.into(), e.text.as_str()));
        changes.extend(extra.filter(|c| c.end <= from || to <= c.start));
        self.history.seal();
        self.intel.stops = None;
        let mut stops = None;
        self.change(changes, false, |m| {
            let new = Stops::new(m.at(from, false), &snippet.text, &snippet.stops);
            let sels = new.current();
            stops = Some(new).filter(|s| !s.is_last());
            sels
        });
        self.intel.stops = stops;
        self.history.seal();
        // The parameters of a call that is filled in now.
        let head = self.sel.range().0;
        if self.before(head).ends_with('(') {
            self.signature_help(Some('('));
        }
    }

    pub(super) fn on_item(&mut self, id: u64, index: usize, doc: &str, extra: Vec<TextEdit>) {
        if let Some(accepted) = self.intel.accepted.take_if(|a| a.id == id) {
            // Imports are above. Nothing up there may have changed since.
            let above = extra.iter().all(|e| e.span.1.line < accepted.line);
            if above && !extra.is_empty() && self.intel.low >= accepted.line {
                let alone = self.content_id == accepted.content;
                self.edit_text(&extra);
                if alone {
                    // One undo takes the item and its imports back.
                    self.history.join();
                }
            }
            return;
        }
        if let Some(list) = &mut self.suggest {
            list.on_detail(id, index, doc, extra);
        }
    }
}

/// Kinds of our own, past the protocol's 25.
pub const FIX: u8 = 100;
pub const REFACTOR: u8 = 101;

impl Intel {
    pub(in crate::editor) fn ask_item(&mut self, list: u64, index: usize) -> Option<u64> {
        let ask = Ask::Item { list, index };
        self.features.completion_resolve.then(|| self.ask(ask))
    }
}

/// The item was inserted, and its imports are still to come.
pub fn accept_later(d: &mut Doc, list: u64, index: usize, line: usize) {
    if let Some(id) = d.intel.ask_item(list, index) {
        let content = d.content_id;
        d.intel.accepted = Some(Accepted { id, line, content });
        d.intel.low = usize::MAX;
    }
}
