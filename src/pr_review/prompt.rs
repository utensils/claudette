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
//!   can start neither, nor become part of a mention the template opened: the
//!   one character that would becomes its full-width twin (`＠`, `／`), which is
//!   what the chat then shows, too.
//!
//! The result goes to the agent as a message, never to a shell.

use serde::Serialize;

use crate::permissions::is_pull_request_url;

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

/// How to see the whole diff of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BaseDiff {
    /// From [`crate::permissions::base_diff_command`].
    pub command: String,
    /// The base branch could not be brought up to date.
    pub stale: bool,
}

impl BaseDiff {
    fn text(&self, pr: &PullRequestVars<'_>) -> String {
        let command = &self.command;
        if !self.stale {
            return format!("The diff against the base branch: `{command}`");
        }
        let instead = if is_pull_request_url(pr.url, pr.number) {
            format!("Go by `gh pr diff {}` instead. If you can't, s", pr.number)
        } else {
            "S".to_string()
        };
        format!(
            "The base branch could not be updated, so `{command}` may show changes that don't \
             belong to this pull request. {instead}ay so in your review."
        )
    }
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

/// The command that shows the pull request's own commits in `range`. Not `git
/// diff`: once the author merges the base branch in, that also shows what other
/// people merged there.
pub(super) fn new_commits_command(range: &str) -> String {
    format!("git log -p --first-parent --no-merges {range}")
}

/// The commits a review is narrowed to when an earlier one covered the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewAgain {
    reviewed: String,
    head: String,
}

impl ReviewAgain {
    /// `None` when there is nothing to narrow to, and the whole pull request
    /// is reviewed: nothing is new, or `reviewed` is no longer part of `head`
    /// (`reviewed_in_head`), as after a force-push.
    pub fn since(reviewed: &str, head: &str, reviewed_in_head: bool) -> Option<Self> {
        let full =
            |sha: &str| matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit());
        let narrow = reviewed_in_head
            && full(reviewed)
            && full(head)
            && !reviewed.eq_ignore_ascii_case(head);
        narrow.then(|| Self {
            reviewed: reviewed.to_string(),
            head: head.to_string(),
        })
    }

    fn text(&self) -> String {
        let range = format!("{}..{}", self.reviewed, self.head);
        format!(
            "You have reviewed this pull request before. This time review only the new commits, \
             {range}. See them with `{command}`. Read the code around them where you need to. \
             Don't repeat earlier findings, but say which of them are now fixed.",
            command = new_commits_command(&range),
        )
    }
}

/// The message that starts a review: `template` with the pull request's values
/// in it, then what changed since the last review or else how to see
/// the whole diff, then `note`, the user's own words for this one review.
/// Only `template` has variables.
pub fn build_review_prompt(
    template: &str,
    pr: &PullRequestVars<'_>,
    again: Option<&ReviewAgain>,
    base_diff: Option<&BaseDiff>,
    note: Option<&str>,
) -> String {
    let mut prompt = substitute(template, pr);
    let note = note.and_then(|n| super::set_text(Some(n)));
    let scope = again
        .map(ReviewAgain::text)
        .or_else(|| base_diff.map(|diff| diff.text(pr)));
    for part in scope.into_iter().chain(note) {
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
                // Digits can't lead a mention anywhere the template didn't.
                if &rest[1..close] != "number" {
                    end_open_mentions(&mut out);
                }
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
    let start = out.len() - out.trim_start().len();
    if out[start..].starts_with('/') && substituted_any(first_word, pr) {
        // An `@` right behind the slash was no mention; behind `／` it may be.
        let rest = out.split_off(start + 1);
        out.truncate(start);
        out.push('\u{FF0F}');
        let path = rest.trim_start_matches('@');
        out.extend(std::iter::repeat_n('\u{FF20}', rest.len() - path.len()));
        out.push_str(path);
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

/// Whether an `@` right after `before` is read as a file mention. Claude Code
/// reads one at the start, after white space, and after punctuation outside
/// ASCII, but not after a visible ASCII character (`a@b.c`, `npm/@types/node`).
fn can_mention(before: &str) -> bool {
    !before.ends_with(|c: char| c.is_ascii_graphic())
}

/// Disarm each mention at the end of `out` that the next value would extend,
/// or with an empty value leave to the text after it: `@docs/{title}` and
/// `@"{title}"` would let a title pick the file.
fn end_open_mentions(out: &mut String) {
    // White space ends a mention. U+0085 is not white space to Claude Code.
    let has_space = |s: &str| s.contains(|c: char| c.is_whitespace() && c != '\u{85}');
    let is_open = |path: &str| match path.strip_prefix('"') {
        Some(quoted) => quoted
            .split_once('"')
            .is_none_or(|(_, after)| !has_space(after)),
        None => !has_space(path),
    };
    let mut safe = String::with_capacity(out.len());
    for (at, c) in out.char_indices() {
        let mention = c == '@' && can_mention(&safe) && is_open(&out[at + 1..]);
        safe.push(if mention { '\u{FF20}' } else { c });
    }
    *out = safe;
}

/// Append a value so that no `@` in it is read as a file mention.
fn push_value(out: &mut String, value: &str) {
    for c in value.chars() {
        let mention = c == '@' && can_mention(out);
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
