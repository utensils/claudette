//! What a pull request review is asked to do: each repository's review prompt
//! and model, and the prompt built from them for one pull request.
//!
//! A pull request's title, author and branch are a stranger's text. They reach
//! the agent only as values in [`prompt::build_review_prompt`], and never
//! choose the prompt, the model or the permission level.

pub mod config;
pub mod model;
pub mod prompt;
pub mod rules;
pub mod settings;

/// The permission level of every review session. Fixed: a review never edits
/// files, so there is no setting behind it.
pub const REVIEW_PERMISSION_LEVEL: &str = "review";

/// `text` with `\n` line endings, or `None` when there is nothing in it: a
/// blank setting means "not set", whoever wrote it.
fn set_text(text: Option<&str>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
        .map(|t| t.replace("\r\n", "\n").replace('\r', "\n"))
}
