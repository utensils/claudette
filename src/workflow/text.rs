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
    /// Nothing to see in it. A text nobody wants to give is left out.
    Blank,
    TooLong,
    /// More than one line, or a character that is not shown: a control or
    /// invisible one, or one that changes the direction of the text around it.
    NotPlain,
}

/// What is wrong with `text` as one line of plain text.
pub(super) fn problem(text: &str, max_chars: usize) -> Option<TextProblem> {
    if text.chars().any(is_not_plain) {
        Some(TextProblem::NotPlain)
    } else if !text.chars().any(is_visible) {
        Some(TextProblem::Blank)
    } else if text.chars().count() > max_chars {
        Some(TextProblem::TooLong)
    } else {
        None
    }
}

/// Characters that show nothing by themselves, but that ordinary text needs:
/// the joiners (Persian, emoji), the direction marks, which do not reorder what
/// follows, and the choice between an emoji and a text symbol.
fn is_helper(c: char) -> bool {
    matches!(
        c,
        '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{FE0E}' | '\u{FE0F}'
    )
}

fn is_visible(c: char) -> bool {
    !c.is_whitespace() && !is_helper(c)
}

/// Control characters, line separators, and every format or invisible
/// character that is no [helper](is_helper).
fn is_not_plain(c: char) -> bool {
    if is_helper(c) {
        return false;
    }
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}')
        // Format characters (Unicode category Cf).
        || matches!(c,
            '\u{00AD}' | '\u{0600}'..='\u{0605}' | '\u{06DD}' | '\u{070F}'
            | '\u{0890}'..='\u{0891}' | '\u{08E2}' | '\u{180E}' | '\u{200B}'
            | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}' | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}')
        // The others that are not drawn (Default_Ignorable_Code_Point), with
        // the tag characters.
        || matches!(c,
            '\u{034F}' | '\u{115F}'..='\u{1160}' | '\u{17B4}'..='\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0D}' | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFF8}' | '\u{E0000}'..='\u{E0FFF}')
        // Drawn, but empty: the blank Braille pattern and the null notehead.
        || matches!(c, '\u{2800}' | '\u{1D159}')
}
