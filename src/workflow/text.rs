//! What a title or description may contain. Workflows are shared as files, so
//! the text in one may come from anybody and is shown to people who approve
//! what the workflow does.

use serde::Serialize;

/// Longest title of a workflow or a step, in characters.
pub const MAX_TITLE_CHARS: usize = 80;
/// Longest description of a workflow, in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextProblem {
    /// Nothing but spaces. A text nobody wants to give is left out.
    Blank,
    TooLong,
    /// More than one line, a control character, or one that changes the
    /// direction of the text around it, so it reads as something else.
    NotPlain,
}

/// What is wrong with `text` as one line of plain text.
pub(super) fn problem(text: &str, max_chars: usize) -> Option<TextProblem> {
    if text.trim().is_empty() {
        Some(TextProblem::Blank)
    } else if text.chars().any(is_not_plain) {
        Some(TextProblem::NotPlain)
    } else if text.chars().count() > max_chars {
        Some(TextProblem::TooLong)
    } else {
        None
    }
}

/// The marks U+200E, U+200F and U+061C stay: text that mixes directions needs
/// them, and they do not reorder what follows. So do the joiners in emoji.
fn is_not_plain(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}
