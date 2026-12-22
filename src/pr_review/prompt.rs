//! Building the prompt for one pull request.
//!
//! The template (the user's, the repository's or the built-in one) is trusted.
//! The values put into it are not: anyone who can open a pull request writes
//! them. So a value is
//!
//! - **never scanned**: substitution is one pass over the template, and
//!   `{title}` inside a title stays as it is;
//! - **one line**: line breaks and other control characters become spaces, and
//!   characters that hide or reorder text are dropped, so a value can't pose as
//!   the lines around it or say something the user can't see;
//! - **not a command**: Claude Code runs a prompt that starts with `/name` as a
//!   slash command, and attaches the file behind an `@path` mention without
//!   asking (seen with an absolute path and every tool turned off). A value
//!   can start neither.
//!
//! The result goes to the agent as a message, never to a shell.

/// The prompt used when neither the user nor the repository set one.
pub const DEFAULT_REVIEW_PROMPT: &str = "\
Review pull request {number}: {title}
{url}

This workspace is checked out at the pull request's latest commit. Read the diff against {base}, then the code it touches.

Lead with real problems, worst first, each with a file and line. Skip style nits. Say what you didn't check.

Show me the review here. Don't post to GitHub until I ask.";

/// The pull request a prompt is about, as its provider describes it. A missing
/// value is an empty string.
#[derive(Debug, Clone, Copy, Default)]
pub struct PullRequestVars<'a> {
    pub number: u64,
    pub title: &'a str,
    pub url: &'a str,
    pub author: &'a str,
    pub branch: &'a str,
    pub base: &'a str,
}

impl PullRequestVars<'_> {
    fn value(&self, name: &str) -> Option<String> {
        let text = match name {
            "number" => return Some(self.number.to_string()),
            "title" => self.title,
            "url" => self.url,
            "author" => self.author,
            "branch" => self.branch,
            "base" => self.base,
            _ => return None,
        };
        Some(one_line(text))
    }
}

/// What to look at when the pull request was reviewed before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewAgain {
    /// Only the commits after `reviewed`, up to `head`.
    Commits { reviewed: String, head: String },
    /// The last reviewed commit is no longer part of the pull request.
    Changes,
}

impl ReviewAgain {
    /// `reviewed_in_head`: whether `reviewed` is an ancestor of `head`, which
    /// it stops being after a force-push. `None` when nothing is new, so there
    /// is nothing to narrow the review to.
    pub fn since(reviewed: &str, head: &str, reviewed_in_head: bool) -> Option<Self> {
        if reviewed.eq_ignore_ascii_case(head) {
            return None;
        }
        let full =
            |sha: &str| matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit());
        Some(if reviewed_in_head && full(reviewed) && full(head) {
            Self::Commits {
                reviewed: reviewed.to_string(),
                head: head.to_string(),
            }
        } else {
            Self::Changes
        })
    }

    fn text(&self) -> String {
        let (what, how) = match self {
            Self::Commits { reviewed, head } => (
                format!("the new commits, {reviewed}..{head}"),
                "Read the code around them where you need to",
            ),
            Self::Changes => (
                "the changes since the last review".to_string(),
                "The commits you read then may have been rewritten, so go by what you reported",
            ),
        };
        format!(
            "You have reviewed this pull request before. This time review only {what}. {how}. \
             Don't repeat earlier findings, but say which of them are now fixed."
        )
    }
}

/// The message that starts a review: `template` with the pull request's values
/// in it, then what changed since the last review, then `note`, the user's own
/// words for this one review. Only `template` has variables.
pub fn build_review_prompt(
    template: &str,
    pr: &PullRequestVars<'_>,
    again: Option<&ReviewAgain>,
    note: Option<&str>,
) -> String {
    let mut prompt = substitute(template, pr);
    let note = note.and_then(|n| super::set_text(Some(n)));
    for part in again.map(ReviewAgain::text).into_iter().chain(note) {
        prompt.truncate(prompt.trim_end().len());
        prompt.push_str("\n\n");
        prompt.push_str(&part);
    }
    prompt
}

/// Replace each known `{name}`; everything else stays as typed.
fn substitute(template: &str, pr: &PullRequestVars<'_>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let var = rest
            .find('}')
            .and_then(|close| Some((pr.value(&rest[1..close])?, close)));
        match var {
            Some((value, close)) => {
                push_value(&mut out, &value);
                rest = &rest[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);

    // The template may start with a slash command; a value may not name one.
    let first_word = template.split_whitespace().next().unwrap_or_default();
    if out.trim_start().starts_with('/') && substituted_any(first_word, pr) {
        out.insert_str(0, "Pull request: ");
    }
    out
}

fn substituted_any(text: &str, pr: &PullRequestVars<'_>) -> bool {
    text.match_indices('{').any(|(open, _)| {
        let rest = &text[open + 1..];
        rest.find('}')
            .is_some_and(|close| pr.value(&rest[..close]).is_some())
    })
}

/// Append a value so that no `@` in it, or before it, is read as a file
/// mention. Claude Code reads one after white space, at the start, and after
/// punctuation outside ASCII, so `@` stays only right after a visible ASCII
/// character (`a@b.c`, `npm/@types/node`).
fn push_value(out: &mut String, value: &str) {
    // The template's own `@{author}` is fine for a login, not for a path.
    let login = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '[' | ']');
    if out.ends_with('@') && !value.chars().all(login) {
        out.push(' ');
    }
    for c in value.chars() {
        let mention = c == '@' && !out.ends_with(|p: char| p.is_ascii_graphic());
        out.push(if mention { '\u{FF20}' } else { c });
    }
}

fn one_line(value: &str) -> String {
    let visible: String = value
        .chars()
        .filter(|c| !is_hidden(*c))
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    visible.trim().to_string()
}

/// Invisible characters that reorder or hide text. The joiners U+200C and
/// U+200D stay: Persian and joined emoji need them.
fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{00AD}'
        | '\u{061C}'
        | '\u{200B}'
        | '\u{200E}'..='\u{200F}'
        | '\u{202A}'..='\u{202E}'
        | '\u{2060}'..='\u{206F}'
        | '\u{FEFF}'
        | '\u{E0000}'..='\u{E007F}')
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
