//! Going to definitions and references, and back.

use claudette::lsp::{Ask, Location};

use super::super::buffer::Pos;
use super::super::{Doc, Jump, key};
use super::{Do, Waiting};
use crate::backend::{ToastKind, viewer};
use crate::i18n::t as tr;
use crate::state::{Action, AppState, Pane};
use crate::views::palette::places;

/// Go Back remembers this many places.
const MOST: usize = 50;

impl Doc {
    pub(super) fn on_definition(&mut self, mut places: Vec<Location>) {
        places.dedup_by(|a, b| a.path == b.path && a.span.0.line == b.span.0.line);
        let head = self.sel.head;
        let here = |l: &Location| {
            l.path == self.path && Pos::from(l.span.0) <= head && head <= Pos::from(l.span.1)
        };
        // Already there: show who uses it.
        if places.iter().any(here) && Do::References.offered(self) {
            let ask = Ask::References(head.into());
            self.intel.wait(Waiting::References, self.version, ask);
            return;
        }
        match places.len() {
            0 => {
                let text = tr("chat", "editor_no_definition").to_owned();
                self.intel.say = Some((ToastKind::Info, text));
            }
            1 => self.intel.go = places.pop(),
            _ => self.list(places),
        }
    }

    pub(super) fn list(&mut self, places: Vec<Location>) {
        self.intel.places = Some(places::Places::new(places));
    }
}

/// Go where `path`'s document wants to, if it does.
pub fn go(s: &mut AppState, ws: &str, path: &str) {
    let Some(d) = s.docs.get_mut(&key(ws, path)) else {
        return;
    };
    let Some(to) = d.intel.go.take() else { return };
    let head = d.sel.head;
    let from = d.origin.clone().unwrap_or_else(|| path.to_owned());
    s.language.back.push((ws.to_owned(), path.to_owned(), head));
    if s.language.back.len() > MOST {
        s.language.back.remove(0);
    }
    if std::path::Path::new(&to.path).is_absolute() {
        // A library. The server named it, and the user asked to see it.
        viewer::allow_library(&to.path);
        let k = key(ws, &to.path);
        let d = s.docs.entry(k).or_insert_with(|| Doc::new(ws, &to.path));
        d.origin = Some(from);
    }
    open(s, ws, &to.path, to.span.0.into());
}

fn open(s: &mut AppState, ws: &str, path: &str, at: Pos) {
    let jump = Jump::At(at);
    let shown = matches!(s.pane(ws), Pane::File { path: p } if p == path);
    match s.docs.get_mut(&key(ws, path)) {
        Some(d) if shown => {
            d.jump(jump);
            d.refocus = true;
        }
        _ => s.act(Action::OpenFileAt {
            workspace_id: ws.to_owned(),
            path: path.to_owned(),
            jump,
        }),
    }
}

pub fn can_go_back(s: &AppState, ws: &str) -> bool {
    s.language.back.last().is_some_and(|b| b.0 == ws)
}

pub fn back(s: &mut AppState, ws: &str) {
    if can_go_back(s, ws)
        && let Some((ws, path, at)) = s.language.back.pop()
    {
        open(s, &ws, &path, at);
    }
}
