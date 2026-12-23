//! The `@` picker: session directory, workspace files and folders, then
//! documents.
use std::time::Duration;

use egui::{Id, Key, Modifiers, Rect, TextEdit, Ui, pos2, vec2};

use crate::backend::Command;
use crate::backend::documents::DocsCmd;
use crate::chat_state::mention::{ADD_DIR, offers_add_dir, query};
use crate::doc_refs::{AddResult, add_doc_ref, make_doc_ref};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::truncated;
use crate::ui::slash::List;

/// 13px at 1.55 plus 6px on each side.
const ROW: f32 = 13. * 1.55 + 12.;
/// Wait after the last keystroke before searching documents.
const DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Clone, Copy)]
enum Choice {
    AddDir,
    File(usize),
    Document(usize),
}

/// Run before the editor. Returns whether it used the frame's keys.
pub(super) fn popup(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    card: Rect,
    workspace_id: &str,
    cs: &str,
) -> bool {
    let editor = super::editor_id(cs);
    let caret = TextEdit::load_state(ui.ctx(), editor)
        .and_then(|st| st.cursor.char_range())
        .map(|r| r.primary.index.0);
    let listing = s.file_lists.get(workspace_id).and_then(|l| l.files.clone());
    let listing = listing.and_then(Result::ok);
    let Some(c) = s.composers.get_mut(cs) else {
        return false;
    };
    let picker = &mut c.input.mention;
    let found = caret
        .filter(|_| !c.input.shell)
        .and_then(|caret| query(&c.text, caret));
    let Some((token, query)) = found else {
        *picker = Default::default();
        return false;
    };
    let query = query.to_owned();
    let changed = picker.follow(&query, listing.as_ref());
    let mut search = false;
    if let Some(typed) = picker.typed {
        match DEBOUNCE.checked_sub(typed.elapsed()) {
            Some(wait) => ui.ctx().request_repaint_after(wait),
            None => {
                picker.typed = None;
                search = true;
            }
        }
    }
    if search {
        s.send(Command::Documents(DocsCmd::Mention {
            chat_session_id: cs.to_owned(),
            query: query.clone(),
        }));
    }
    let picker = &mut s.composer(cs).input.mention;
    let choices: Vec<Choice> = offers_add_dir(&query)
        .then_some(Choice::AddDir)
        .into_iter()
        .chain((0..picker.files.len()).map(Choice::File))
        .chain((0..picker.documents.len()).map(Choice::Document))
        .collect();
    if choices.is_empty() || picker.dismissed {
        return false;
    }
    let mut selected = picker.selected.min(choices.len() - 1);
    let previous = selected;
    let (mut enter, mut tab, mut escape) = (false, false, false);
    ui.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
            selected = (selected + 1).min(choices.len() - 1);
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
            selected = selected.saturating_sub(1);
        }
        enter = i.consume_key(Modifiers::NONE, Key::Enter);
        // Shift+Tab stays the plan-mode shortcut.
        tab = !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Tab);
        escape = i.consume_key(Modifiers::NONE, Key::Escape);
    });
    if escape {
        picker.dismissed = true;
        ui.memory_mut(|m| m.request_focus(editor));
        return true;
    }
    let shown = List {
        count: choices.len(),
        row: ROW,
        max_height: 390.,
        reveal: changed || selected != previous,
    };
    let id = Id::unique(("mention-popup", cs));
    let picker = &s.composer(cs).input.mention.clone();
    let clicked = shown.show(ui, t, card, id, &mut selected, |ui, r, i| {
        paint(ui, t, r, picker, choices[i]);
    });
    s.composer(cs).input.mention.selected = selected;
    if !(enter || tab || clicked) {
        return false;
    }
    let caret = match choices[selected] {
        Choice::AddDir => {
            let c = s.composer(cs);
            let alone =
                c.text[..token.start].trim().is_empty() && c.text[token.end..].trim().is_empty();
            if alone && !tab {
                c.text = format!("@{ADD_DIR}");
                s.act(Action::Send {
                    workspace_id: workspace_id.to_owned(),
                    chat_session_id: cs.to_owned(),
                });
                None
            } else {
                let caret = insert(&mut c.text, token, &format!("@{ADD_DIR} "));
                c.input.mention.follow("", None);
                c.input.mention.dismissed = true;
                Some(caret)
            }
        }
        Choice::File(i) => {
            let file = picker.files[i].clone();
            let c = s.composer(cs);
            // A folder stays open to narrow further; a file closes the mention.
            let end = if file.is_dir() { "" } else { " " };
            let caret = insert(&mut c.text, token, &format!("@{}{end}", file.path));
            if !file.is_dir() {
                c.input.mention(file.path);
            }
            Some(caret)
        }
        Choice::Document(i) => attach(s, cs, token, &picker.documents[i].document),
    };
    if let Some(caret) = caret {
        super::place_caret(ui.ctx(), editor, caret);
    }
    ui.memory_mut(|m| m.request_focus(editor));
    ui.ctx().request_repaint();
    true
}

/// Replace the typed token; returns the caret after it, in characters.
fn insert(text: &mut String, token: std::ops::Range<usize>, with: &str) -> usize {
    let end = token.start + with.len();
    text.replace_range(token, with);
    text[..end].chars().count()
}

/// A document becomes a pill and leaves nothing in the text.
fn attach(
    s: &mut AppState,
    cs: &str,
    token: std::ops::Range<usize>,
    document: &claudette::model::Document,
) -> Option<usize> {
    let version = document.current_version;
    let doc = make_doc_ref(&document.id, &document.title, version, None)?;
    let refs = s.documents.refs.entry(cs.to_owned()).or_default();
    let result = add_doc_ref(refs, doc);
    if result == AddResult::Added {
        return Some(insert(&mut s.composer(cs).text, token, ""));
    }
    // Keep what was typed and say why nothing was added.
    crate::documents_state::report(s, result);
    None
}

fn paint(
    ui: &Ui,
    t: &ThemeTokens,
    rect: Rect,
    picker: &crate::chat_state::mention::Picker,
    choice: Choice,
) {
    let rect = rect.shrink2(vec2(12., 0.));
    let font = |w| mono(13., w);
    let at = |x: f32, size: egui::Vec2| pos2(x, rect.center().y - size.y / 2.);
    let badge = match choice {
        Choice::AddDir => tr("chat", "mention_add_dir_badge").to_owned(),
        Choice::File(i) if picker.files[i].is_dir() => "dir".to_owned(),
        Choice::File(_) => String::new(),
        Choice::Document(i) => {
            let version = picker.documents[i].document.current_version;
            tf("documents", "ask.mention_badge", &[("version", &version)])
        }
    };
    let dim = t.c.text_dim.gamma_multiply(0.7);
    let g = ui
        .painter()
        .layout_no_wrap(badge, mono(11., Weight::Regular), dim);
    let right = rect.right() - g.size().x - 8.;
    let pos = at(rect.right() - g.size().x, g.size());
    ui.painter().galley(pos, g, dim);
    let mut x = rect.left();
    if let Choice::Document(_) = choice {
        let icon = Rect::from_center_size(pos2(x + 7., rect.center().y), egui::Vec2::splat(14.));
        icons::paint(ui.painter(), icon, "docs", t.c.text_dim);
        x += 16.;
    }
    let mut part = |text: &str, font, color, gap: f32| {
        x += gap;
        if text.is_empty() || right - x < 6. {
            return;
        }
        let g = truncated(ui, text, font, color, right - x);
        let size = g.size();
        ui.painter().galley(at(x, size), g, color);
        x += size.x;
    };
    match choice {
        Choice::AddDir => {
            part("@", font(Weight::Regular), t.c.text_dim, 0.);
            part(ADD_DIR, font(Weight::SemiBold), t.c.accent_primary, 2.);
            let about = tr("chat", "mention_add_dir_desc");
            part(about, sans(12., Weight::Regular), t.c.text_dim, 8.);
        }
        Choice::File(i) => {
            let file = &picker.files[i];
            let hit = file.hit.clone();
            part("@", font(Weight::Regular), t.c.text_dim, 0.);
            part(
                &file.path[..hit.start],
                font(Weight::Regular),
                t.c.text_dim,
                2.,
            );
            part(
                &file.path[hit.clone()],
                font(Weight::SemiBold),
                t.c.accent_primary,
                0.,
            );
            part(
                &file.path[hit.end..],
                font(Weight::Regular),
                t.c.text_dim,
                0.,
            );
        }
        Choice::Document(i) => {
            let title = picker.documents[i].document.title.trim();
            let title = if title.is_empty() {
                tr("documents", "ask.untitled")
            } else {
                title
            };
            part(title, font(Weight::Regular), t.c.text_dim, 0.);
        }
    }
}
