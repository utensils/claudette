//! Large pastes stand in the draft as one `[Pasted text #n +N lines]` token.

use std::ops::Range;

use egui::text::{CCursor, CCursorRange};
use egui::{Event, Id, Ui};

use crate::chat_state::{PastedBlock, should_collapse};
use crate::state::{AppState, Composer};

/// Take large pastes from the editor and put a token there instead. ⌘⇧V
/// pastes the text itself, and so does a shell command.
pub(super) fn intercept(ui: &Ui, s: &mut AppState, cs: &str, editor: Id) {
    if s.composer(cs).input.shell || ui.input(|i| i.modifiers.shift) {
        return;
    }
    let mut pasted = Vec::new();
    ui.input_mut(|i| {
        i.events.retain(|e| match e {
            Event::Paste(text) if should_collapse(text) => {
                pasted.push(text.clone());
                false
            }
            _ => true,
        });
    });
    for text in pasted {
        let mut state = egui::TextEdit::load_state(ui.ctx(), editor);
        let selected = state
            .as_ref()
            .and_then(|st| st.cursor.char_range())
            .map(|r| r.as_sorted_char_range());
        let selected = selected.map(|r| r.start.0..r.end.0);
        let caret = collapse(s.composer(cs), text, selected);
        if let Some(mut st) = state.take() {
            let caret = CCursorRange::one(CCursor::new(caret));
            st.cursor.set_char_range(Some(caret));
            st.store(ui.ctx(), editor);
        }
    }
}

/// Replace the selection (characters; none is the end of the draft) with a
/// token for `text`. Returns the caret after it.
fn collapse(c: &mut Composer, text: String, selected: Option<Range<usize>>) -> usize {
    let byte = |n: usize| {
        c.text
            .char_indices()
            .nth(n)
            .map_or(c.text.len(), |(b, _)| b)
    };
    let range = selected.map_or(c.text.len()..c.text.len(), |r| byte(r.start)..byte(r.end));
    c.next_paste_id += 1;
    let block = PastedBlock::new(c.next_paste_id, text.replace("\r\n", "\n"));
    let end = range.start + block.marker().len();
    c.text.replace_range(range, block.marker());
    c.pasted.push(block);
    c.text[..end].chars().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_replaces_the_selection() {
        let mut c = Composer {
            text: "é old text!".into(),
            ..Default::default()
        };
        let big = "x\r\n".repeat(40);
        let caret = collapse(&mut c, big.clone(), Some(2..10));
        let token = c.pasted[0].marker().to_owned();
        assert_eq!(c.text, format!("é {token}!"));
        assert_eq!(caret, 2 + token.chars().count());
        assert_eq!(c.pasted[0].text, big.replace('\r', ""));
        // With no caret known, it goes at the end.
        collapse(&mut c, big, None);
        assert!(c.text.ends_with(c.pasted[1].marker()));
    }

    #[test]
    fn shift_and_shell_commands_paste_the_text_itself() {
        let left = |shift: bool, shell: bool| {
            let ctx = egui::Context::default();
            let mut s = AppState::default();
            s.composer("cs").input.shell = shell;
            let modifiers = egui::Modifiers {
                shift,
                ..egui::Modifiers::COMMAND
            };
            let input = egui::RawInput {
                events: vec![
                    Event::ModifiersChanged(modifiers),
                    Event::Paste("x\n".repeat(40)),
                ],
                ..Default::default()
            };
            let mut left = 0;
            let mut out = ctx.run_ui(input, |ui| {
                intercept(ui, &mut s, "cs", Id::unique("editor"));
                let paste = |e: &&Event| matches!(e, Event::Paste(_));
                left = ui.input(|i| i.events.iter().filter(paste).count());
            });
            out.textures_delta.clear();
            (left, s.composer("cs").pasted.len())
        };
        assert_eq!(left(false, false), (0, 1));
        assert_eq!(left(true, false), (1, 0));
        assert_eq!(left(false, true), (1, 0));
    }
}
