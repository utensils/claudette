//! Applying what a rename or a fix changes, in open files and others: all of
//! it, or nothing. Whatever has to be on disk is written first and at once, the
//! open files without changes of the user's own as well, because only there
//! something can fail. The text in the tabs and what follows an edit come once
//! that is done.

use claudette::lsp::text::{Encoding, Text};
use claudette::lsp::{
    Ask, Change as FileChange, ClosedEdit, NotWritten, OpenEdit, TextEdit, Trouble, Why,
    WorkspaceEdit, Write, Written,
};

use super::super::buffer::{Buffer, Pos};
use super::super::cursors::Change;
use super::super::disk::{hold, release};
use super::super::{Doc, DocKey, DocStatus, key};
use super::Waiting;
use crate::backend::ToastKind;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;

/// What waits for the end of an edit.
pub(super) enum Then {
    Nothing,
    /// The action has a command as well. It is for this version of the file, or
    /// for what the edit makes of it.
    Ask {
        file: DocKey,
        version: u64,
        list: u64,
        index: usize,
    },
    /// The server asked for the edit and wants to know.
    Tell(u64),
}

pub(super) struct Tab {
    edit: OpenEdit,
    /// Its new text is written with the other files.
    saves: bool,
}

/// What is being written.
pub(super) enum Staged {
    Edit {
        tabs: Vec<Tab>,
        /// The files that were not open.
        closed: Vec<String>,
        then: Then,
    },
    /// The way back, because the user typed on meanwhile.
    Back { held: Vec<String>, then: Then },
}

pub fn on_answer(
    s: &mut AppState,
    k: &DocKey,
    id: u64,
    edit: WorkspaceEdit,
    then: Option<(u64, usize)>,
) {
    let Some(d) = s.docs.get_mut(k) else { return };
    let mine = |w: &mut (u64, Waiting, u64)| w.0 == id;
    let Some((_, _, version)) = d.intel.waiting.take_if(mine) else {
        return;
    };
    let current = d.version;
    s.language.partly = None;
    // A command is for the text the action was picked in, too.
    if version != current && !(edit.is_empty() && then.is_none()) {
        return outdated(s, &k.0);
    }
    let file = k.clone();
    let then = then.map_or(Then::Nothing, |(list, index)| Then::Ask {
        file,
        version,
        list,
        index,
    });
    start(s, &k.0, edit, then);
}

/// `Update::Edit`.
pub fn on_request(s: &mut AppState, ws: &str, token: u64, edit: Result<WorkspaceEdit, Trouble>) {
    match edit {
        Ok(edit) => start(s, ws, edit, Then::Tell(token)),
        Err(Trouble::Outdated) => outdated(s, ws),
        Err(Trouble::Other(why)) => failed(s, ws, &Why::Other(why).into()),
    }
}

fn outdated(s: &mut AppState, ws: &str) {
    nothing(s, ws, tr("chat", "editor_edit_outdated").to_owned());
}

/// `text` says that nothing was changed. An action can have several steps, and
/// those before this one stay.
fn nothing(s: &mut AppState, ws: &str, text: String) {
    let partly = s.language.partly.as_deref() == Some(ws);
    let text = if partly {
        tr("chat", "editor_edit_partly").to_owned()
    } else {
        text
    };
    s.toasts.push(ToastKind::Error, text);
}

/// Say why nothing was changed, and what was all the same.
fn failed(s: &mut AppState, ws: &str, not: &NotWritten) {
    let partly = s.language.partly.as_deref() == Some(ws);
    let partly = partly.then(|| tr("chat", "editor_edit_partly"));
    let failed = |why: &str| tf("chat", "editor_edit_failed", &[("error", &why)]);
    let mut text = match &not.why {
        Why::Changed(path) => failed(&tf("chat", "editor_edit_meanwhile", &[("path", path)])),
        Why::Alias { path, .. } if partly.is_some() => failed(path),
        Why::Alias { path, tab } => {
            let names: [(&str, &dyn std::fmt::Display); 2] = [("path", path), ("other", tab)];
            tf("chat", "editor_edit_alias", &names)
        }
        Why::Other(why) => failed(why),
    };
    for (what, paths) in [
        ("editor_edit_restored", &not.restored),
        ("editor_edit_left", &not.left),
    ] {
        if !paths.is_empty() {
            text.push('\n');
            text.push_str(&tf("chat", what, &[("paths", &paths.join(", "))]));
        }
    }
    if let Some(partly) = partly {
        text.push('\n');
        text.push_str(partly);
    }
    s.toasts.push(ToastKind::Error, text);
}

fn start(s: &mut AppState, ws: &str, edit: WorkspaceEdit, then: Then) {
    let edit = match sorted_out(s, ws, edit) {
        Ok(edit) => edit,
        Err(why) => {
            nothing(s, ws, why);
            return finish(s, ws, then, false);
        }
    };
    s.next_request += 1;
    let id = s.next_request;
    // Files that change together are saved together, except where the user has
    // changes of their own.
    let several = edit.open.len() + edit.closed.len() > 1;
    let closed = edit.closed.iter().map(|e| e.path.clone()).collect();
    let mut changes: Vec<_> = edit.closed.into_iter().map(ClosedEdit::change).collect();
    let mut tabs = Vec::new();
    for edit in edit.open {
        let d = s.docs.get_mut(&key(ws, &edit.path)).filter(|_| several);
        let d = d.filter(|d| !d.is_dirty() && d.saving.is_none());
        let print = d.as_ref().and_then(|d| d.disk_hash);
        let saves = d.zip(print).map(|(d, print)| {
            hold(d, id);
            let now = after(d, &edit.edits);
            changes.push(FileChange::of_print(edit.path.clone(), print, now));
        });
        let saves = saves.is_some();
        tabs.push(Tab { edit, saves });
    }
    if changes.is_empty() {
        if !tabs.is_empty() {
            kept(s, ws, &then);
        }
        change(s, ws, tabs);
        return finish(s, ws, then, true);
    }
    let open = s.docs.keys().filter(|k| k.0 == ws).map(|k| k.1.clone());
    let write = Write::All {
        changes,
        tabs: open.collect(),
    };
    s.language.writes.push((ws.to_owned(), id, write));
    let staged = Staged::Edit { tabs, closed, then };
    s.language.staged.insert(id, staged);
}

/// The file as it is once `edits` are made and saved.
fn after(d: &Doc, edits: &[TextEdit]) -> String {
    let (text, newline) = Text::of_file(&d.text(), Encoding::default());
    text.edited(edits.to_vec(), newline)
}

/// A server knows the tabs of its own project and language. For it a file in
/// any other tab is what is on disk, which is right while the tab shows that.
fn sorted_out(s: &AppState, ws: &str, mut edit: WorkspaceEdit) -> Result<WorkspaceEdit, String> {
    for e in std::mem::take(&mut edit.closed) {
        let tab = s.docs.get(&key(ws, &e.path));
        match tab.filter(|d| d.status == DocStatus::Ready) {
            None => edit.closed.push(e),
            Some(d) if d.text() == e.before() => edit.open.push(OpenEdit {
                version: d.version,
                edits: e.edits,
                path: e.path,
            }),
            Some(d) if d.is_dirty() => {
                let path = [("path", &e.path as _)];
                return Err(tf("chat", "editor_edit_unsaved", &path));
            }
            Some(_) => return Err(tr("chat", "editor_edit_outdated").to_owned()),
        }
    }
    let busy = |e: &ClosedEdit| s.explorer.changing(ws, &e.path);
    if !edit.open.iter().all(|e| fits(s, ws, e)) || edit.closed.iter().any(busy) {
        return Err(tr("chat", "editor_edit_outdated").to_owned());
    }
    Ok(edit)
}

/// Whether the open file is still what the edit is for.
fn fits(s: &AppState, ws: &str, e: &OpenEdit) -> bool {
    let d = s.docs.get(&key(ws, &e.path));
    d.is_some_and(|d| {
        d.version == e.version
            && d.status == DocStatus::Ready
            && !d.buf.read_only()
            && !s.explorer.changing(ws, &e.path)
    })
}

fn change(s: &mut AppState, ws: &str, tabs: Vec<Tab>) {
    for Tab { edit, .. } in tabs {
        if let Some(d) = s.docs.get_mut(&key(ws, &edit.path)) {
            d.edit_text(&edit.edits);
        }
    }
}

/// Something was changed. If more is to follow, that can still fail.
fn kept(s: &mut AppState, ws: &str, then: &Then) {
    if !matches!(then, Then::Nothing) {
        s.language.partly = Some(ws.to_owned());
    }
}

fn finish(s: &mut AppState, ws: &str, then: Then, applied: bool) {
    match then {
        Then::Ask {
            file, list, index, ..
        } if applied => {
            if let Some(d) = s.docs.get_mut(&file) {
                let ask = Ask::Command { list, index };
                d.intel.wait(Waiting::Edit, d.version, ask);
            }
        }
        Then::Tell(token) => s.language.applied.push((ws.to_owned(), token, applied)),
        Then::Ask { .. } | Then::Nothing => {}
    }
}

/// `Update::Written`.
pub fn on_written(s: &mut AppState, ws: &str, id: u64, result: Result<Vec<Written>, NotWritten>) {
    let Some(staged) = s.language.staged.remove(&id) else {
        return;
    };
    let (tabs, closed, then) = match staged {
        Staged::Edit { tabs, closed, then } => (tabs, closed, then),
        Staged::Back { held, then } => {
            match result {
                Ok(_) => outdated(s, ws),
                Err(not) => failed(s, ws, &not),
            }
            for path in held {
                release(s, ws, &path, id, None);
            }
            return finish(s, ws, then, false);
        }
    };
    let held = tabs.iter().filter(|t| t.saves);
    let held: Vec<String> = held.map(|t| t.edit.path.clone()).collect();
    let done = match result {
        Ok(done) => done,
        Err(not) => {
            failed(s, ws, &not);
            for path in held {
                release(s, ws, &path, id, None);
            }
            return finish(s, ws, then, false);
        }
    };
    let dirty = |path: &String| s.docs.get(&key(ws, path)).is_some_and(Doc::is_dirty);
    let same = match &then {
        Then::Ask { file, version, .. } => s.docs.get(file).is_some_and(|d| d.version == *version),
        _ => true,
    };
    if !same || !tabs.iter().all(|t| fits(s, ws, &t.edit)) || closed.iter().any(dirty) {
        // Typed on meanwhile, also in a file that was not open before.
        s.next_request += 1;
        for path in &held {
            if let Some(d) = s.docs.get_mut(&key(ws, path))
                && d.saving == Some(id)
            {
                d.saving = Some(s.next_request);
            }
        }
        let write = (ws.to_owned(), s.next_request, Write::Back(done));
        s.language.writes.push(write);
        let staged = Staged::Back { held, then };
        s.language.staged.insert(s.next_request, staged);
        return;
    }
    kept(s, ws, &then);
    change(s, ws, tabs);
    for path in &held {
        let now = done.iter().find(|w| w.path == *path).map(Written::now);
        release(s, ws, path, id, now);
    }
    let text = if closed.is_empty() {
        tr("chat", "file_save_success").to_owned()
    } else {
        tf("chat", "editor_edit_files", &[("count", &closed.len())])
    };
    s.toasts.push(ToastKind::Success, text);
    finish(s, ws, then, true);
    // One that was opened in between shows what is on disk now.
    for path in &closed {
        if s.docs.contains_key(&key(ws, path)) {
            super::super::refresh(s, ws, path);
        }
    }
    s.refresh_changes(ws);
}

impl Doc {
    /// Apply edits as one undo step. The cursors stay at their text.
    pub(super) fn edit_text(&mut self, edits: &[TextEdit]) {
        let change = |e: &TextEdit| Change::new(e.span.0.into(), e.span.1.into(), e.text.as_str());
        let sels = self.all();
        let reveal = self.reveal;
        self.history.seal();
        self.change(edits.iter().map(change).collect(), false, |m| {
            sels.iter().map(|s| m.sel(*s)).collect()
        });
        self.history.seal();
        self.reveal = reveal;
    }

    /// Some servers send the whole text again; the cursors must survive that.
    pub(super) fn reformat_with(&mut self, edits: Vec<TextEdit>) {
        let [only] = edits.as_slice() else {
            return self.edit_text(&edits);
        };
        let (from, to): (Pos, Pos) = (only.span.0.into(), only.span.1.into());
        let last = self.buf.line_count() - 1;
        if from == Pos::default() && to.line + 1 >= last && last > 0 {
            let mut whole = Buffer::default();
            whole.replace(Pos::default(), Pos::default(), &self.text());
            let (from, to) = (whole.clamp(from), whole.clamp(to));
            whole.replace(from, to, &only.text.replace("\r\n", "\n"));
            self.reformat(whole.lines());
        } else {
            self.edit_text(&edits);
        }
    }
}
