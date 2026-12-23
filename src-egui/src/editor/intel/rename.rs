//! Rename: a field over the name.

use claudette::lsp::{Ask, Span};
use egui::{Area, Id, Key, Modifiers, Order, Rect, Ui, pos2};

use super::super::Doc;
use super::super::buffer::Pos;
use super::super::overlay::{input, take_key, widget_frame};
use super::Waiting;
use crate::backend::ToastKind;
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;

pub struct Input {
    at: Pos,
    /// The text the name was in.
    version: u64,
    old: String,
    text: String,
    opened: bool,
}

impl Doc {
    pub(super) fn start_rename(&mut self) {
        let at = self.sel.head;
        if self.intel.features.prepare_rename {
            let ask = Ask::PrepareRename(at.into());
            self.intel.wait(Waiting::Rename(at), self.version, ask);
        } else {
            self.on_rename(at, None, None);
        }
    }

    /// The server says what can be renamed at `at`.
    pub(super) fn on_rename(&mut self, at: Pos, span: Option<Span>, name: Option<String>) {
        let span = span.map(|s| (s.0.into(), s.1.into()));
        let Some((from, to)) = span.or_else(|| self.word_here(at)) else {
            let text = tr("chat", "editor_cannot_rename").to_owned();
            self.intel.say = Some((ToastKind::Info, text));
            return;
        };
        let old = name.unwrap_or_else(|| self.buf.text_range(from, to));
        self.suggest = None;
        self.intel.hover.close();
        self.intel.rename = Some(Input {
            at,
            version: self.version,
            text: old.clone(),
            old,
            opened: false,
        });
    }
}

/// Draw the field while it is open. True when it just closed.
pub fn show(ui: &Ui, t: &ThemeTokens, doc: &mut Doc, code: Rect) -> bool {
    let id = Id::unique(("rename", &doc.workspace_id, &doc.path));
    let caret = doc.intel.caret;
    let version = doc.version;
    let Some(rename) = &mut doc.intel.rename else {
        return false;
    };
    let focused = ui.memory(|m| m.has_focus(id));
    let enter = take_key(ui, id, Modifiers::NONE, Key::Enter);
    let esc = take_key(ui, id, Modifiers::NONE, Key::Escape);
    let left = rename.opened && !focused;
    if esc || left || rename.version != version {
        doc.intel.rename = None;
        // A click elsewhere has the keyboard already.
        return !left;
    }
    if enter {
        let (name, at) = (rename.text.trim().to_owned(), rename.at.into());
        let same = name.is_empty() || name == rename.old;
        doc.intel.rename = None;
        if !same {
            let ask = Ask::Rename { at, name };
            doc.intel.wait(Waiting::Edit, version, ask);
        }
        return true;
    }
    let at = caret.map_or(code.center_top(), |r| r.left_bottom());
    let width = 260f32.min(code.width() - 32.).max(80.);
    let x = at.x.min(code.right() - width - 20.).max(code.left());
    Area::new(id.with("area"))
        .order(Order::Foreground)
        .constrain(true)
        .fixed_pos(pos2(x, at.y + 2.))
        .show(ui.ctx(), |ui| {
            widget_frame(t).show(ui, |ui| {
                ui.set_width(width);
                let hint = tr("chat", "editor_rename_placeholder");
                let resp = input(ui, t, &mut rename.text, hint, id, width - 14.);
                if !std::mem::replace(&mut rename.opened, true) {
                    resp.request_focus();
                    let end = egui::text::CCursor::new(rename.text.chars().count());
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
                    let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), id);
                }
            });
        });
    false
}
