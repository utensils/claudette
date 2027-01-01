//! Takes the effect out of text that bots wrote, and leaves how it reads.
//!
//! GitHub and GitLab act on what a description says: `@name` notifies a person
//! or a whole team, `fixes #12` closes an issue once it is merged, and GitLab
//! carries out a line such as `/merge`. A character without width breaks the
//! first two up, and a backslash the third. Code stays as it is: nothing in it
//! has an effect, and it is there to be copied.
//!
//! **In doubt it is not code.** What is taken for code without being it would
//! keep its effect, and the other mistake only adds characters nobody sees.

use std::ops::Range;

/// Has no width, and ends a name or a keyword.
const BREAK: char = '\u{200b}';

/// Every form that closes an issue on GitHub or GitLab.
const CLOSES: [&str; 16] = [
    "close",
    "closes",
    "closed",
    "closing",
    "fix",
    "fixes",
    "fixed",
    "fixing",
    "resolve",
    "resolves",
    "resolved",
    "resolving",
    "implement",
    "implements",
    "implemented",
    "implementing",
];

/// A fence that is open.
struct Fence {
    mark: char,
    length: usize,
    indent: usize,
}

/// How far the line is indented, and the run of marks it begins with.
fn fence_of(line: &str) -> Option<(Fence, &str)> {
    let start = line.trim_start_matches(' ');
    let mark = start.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = start.trim_start_matches(mark);
    let length = start.len() - rest.len();
    let indent = line.len() - start.len();
    let fence = Fence {
        mark,
        length,
        indent,
    };
    (length >= 3).then_some((fence, rest))
}

/// The lines of a text, and what in them is code.
pub(super) struct Lines<'a> {
    fence: Option<Fence>,
    /// Nobody can tell what is code from here on, so nothing is taken for it:
    /// a fence ended where a list did or began in a place that is not followed
    /// here, such as behind the mark of a list, or there is HTML.
    lost: bool,
    /// A code span may go on from the line before.
    span_open: bool,
    /// The line before is empty, or there is none.
    after_blank: bool,
    rest: std::str::Lines<'a>,
}

pub(super) struct Line<'a> {
    pub text: &'a str,
    /// It is in a fence, or opens or closes one.
    pub fenced: bool,
    /// The code spans in it.
    spans: Vec<Range<usize>>,
}

impl<'a> Lines<'a> {
    pub fn of(text: &'a str) -> Self {
        Self {
            fence: None,
            lost: false,
            span_open: false,
            after_blank: true,
            rest: text.lines(),
        }
    }

    /// What closes the fence that is open after the last line.
    pub fn closing(&self) -> Option<String> {
        let fence = self.fence.as_ref()?;
        let marks = fence.mark.to_string().repeat(fence.length);
        Some(format!("{}{marks}", " ".repeat(fence.indent)))
    }

    /// Whether `line` is in the fence that was open before it.
    fn goes_on(&mut self, line: &str) -> bool {
        let Some(open) = &self.fence else {
            return false;
        };
        let indent = line.len() - line.trim_start_matches(' ').len();
        if !line.trim().is_empty() && indent < open.indent {
            // The fence was part of a list, which is over.
            self.fence = None;
            self.lost = true;
            return false;
        }
        let closes = fence_of(line).is_some_and(|(fence, rest)| {
            fence.mark == open.mark && fence.length >= open.length && rest.trim().is_empty()
        });
        if closes {
            // Too far in, it may be a part of the code.
            self.lost = indent > open.indent;
            self.fence = None;
        }
        true
    }

    fn opens(&mut self, line: &str) -> bool {
        // After a backtick in its first line it is a code span.
        let fence = fence_of(line).filter(|(f, rest)| f.mark == '~' || !rest.contains('`'));
        // That far in, it is the text of a paragraph that goes on.
        let begins = |f: &Fence| f.indent < 4 || self.after_blank;
        let Some((fence, _)) = fence.filter(|(f, _)| !self.lost && begins(f)) else {
            return false;
        };
        self.fence = Some(fence);
        self.span_open = false;
        true
    }

    /// Only those that begin and end in this line.
    fn spans(&mut self, line: &str) -> Vec<Range<usize>> {
        if line.trim().is_empty() {
            self.span_open = false;
        }
        let mut spans = Vec::new();
        if self.lost || self.span_open {
            return spans;
        }
        // With a backslash before it, a backtick may be only a backtick.
        if line.contains("\\`") {
            self.span_open = true;
            return spans;
        }
        let mut runs = runs(line).into_iter();
        while let Some(open) = runs.next() {
            let mut later = runs.clone();
            match later.find(|run| run.len() == open.len()) {
                Some(close) => {
                    spans.push(open.start..close.end);
                    runs = later;
                }
                None => self.span_open = true,
            }
        }
        spans
    }
}

/// Whether a line outside of a fence can change what the next ones are.
fn is_hard_to_follow(line: &str) -> bool {
    let html =
        |rest: &str| rest.starts_with(|c: char| c.is_ascii_alphabetic() || "!/?".contains(c));
    let begins = line.trim_start_matches(|c: char| !c.is_alphabetic() && c != '<');
    line.contains("```") || line.contains("~~~") || begins.strip_prefix('<').is_some_and(html)
}

/// Where backticks stand together.
fn runs(line: &str) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (at, _) in line.match_indices('`') {
        match runs.last_mut().filter(|run| run.end == at) {
            Some(run) => run.end += 1,
            None => runs.push(at..at + 1),
        }
    }
    runs
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        let text = self.rest.next()?;
        let fenced = self.goes_on(text) || self.opens(text);
        self.lost |= !fenced && is_hard_to_follow(text);
        self.after_blank = text.trim().is_empty();
        let spans = match fenced {
            true => Vec::new(),
            false => self.spans(text),
        };
        Some(Line {
            text,
            fenced,
            spans,
        })
    }
}

impl Line<'_> {
    /// Without what would notify somebody or close an issue. `next` is the line
    /// after it.
    pub fn defused(&self, next: &str) -> String {
        if self.fenced {
            return self.text.into();
        }
        let text = self.text;
        let mut kept = String::with_capacity(text.len());
        let mut word = 0;
        for (at, c) in text.char_indices() {
            if !c.is_alphanumeric() {
                let keyword = &text[word..at];
                if self.closes(keyword, word, &text[at..], next) {
                    kept.push(BREAK);
                }
                word = at + c.len_utf8();
            }
            kept.push(c);
            if c == '@' && self.mentions(at) || c == '&' && self.hides_a_sign(at) {
                kept.push(BREAK);
            }
        }
        if self.closes(&text[word..], word, "", next) {
            kept.push(BREAK);
        }
        kept
    }

    fn is_code(&self, at: usize) -> bool {
        self.spans.iter().any(|span| span.contains(&at))
    }

    fn mentions(&self, at: usize) -> bool {
        let (before, after) = (&self.text[..at], &self.text[at + 1..]);
        let named = after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        // An address of mail is no mention. After another letter it is one.
        let mail = before.ends_with(|c: char| c.is_ascii_alphanumeric());
        named && !mail && !self.is_code(at) && !in_link(before)
    }

    /// `&#64;` and `&commat;` are an `@`, and `&#35;` and `&num;` a `#`.
    fn hides_a_sign(&self, at: usize) -> bool {
        let after = &self.text[at + 1..];
        let sign = ["#", "commat", "num"];
        sign.iter().any(|sign| after.starts_with(sign)) && !self.is_code(at)
    }

    /// Whether `word`, which is at `at`, and what follows close an issue.
    fn closes(&self, word: &str, at: usize, after: &str, next: &str) -> bool {
        if self.is_code(at) || !CLOSES.iter().any(|known| word.eq_ignore_ascii_case(known)) {
            return false;
        }
        let mut words = after
            .split_whitespace()
            .chain(next.split_whitespace())
            .filter(|word| !word.trim_matches([':', '*', '_', '~', '(', '[']).is_empty());
        let mut issue = words.next();
        let is = |word: &str| ["issue", "issues"].contains(&word.to_lowercase().as_str());
        if issue.is_some_and(is) {
            issue = words.next();
        }
        issue.is_some_and(names_issue)
    }
}

/// `#12`, `GH-12`, `owner/repo#12`, `KEY-12` or an address.
fn names_issue(word: &str) -> bool {
    let number = |(at, _): (usize, &str)| word[at + 1..].starts_with(|c: char| c.is_ascii_digit());
    word.contains("://") || word.match_indices(['#', '!', '-']).any(number)
}

/// Whether what follows `before` is part of an address on the web. In one
/// nothing is a mention, and it must stay whole.
fn in_link(before: &str) -> bool {
    let word = before.rsplit(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c));
    let word = word.into_iter().next().unwrap_or_default();
    let after = |scheme: &str| word.rfind(scheme).map(|at| &word[at + scheme.len()..]);
    let host = after("https://").or_else(|| after("http://"));
    host.is_some_and(|host| host.starts_with(char::is_alphanumeric) && host.contains('/'))
}
