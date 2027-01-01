//! Takes the effect out of text that bots wrote, and leaves how it reads.
//!
//! GitHub and GitLab act on what a description says: `@name` notifies a person
//! or a whole team, `fixes #12` closes an issue once it is merged, and GitLab
//! carries out a line such as `/merge`. A character without width breaks the
//! first two up, and a backslash the third.
//!
//! The first two are broken up in code as well. There they have no effect, but
//! what is code is for the site to say: a table, a tag or a space of another
//! kind is enough to make it see that differently. Only the backslash, which
//! can be seen, is left out of a fence. **In doubt it is not a fence.**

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
    /// The line before is empty, or there is none.
    after_blank: bool,
    rest: std::str::Lines<'a>,
}

pub(super) struct Line<'a> {
    pub text: &'a str,
    /// It is in a fence, or opens or closes one.
    pub fenced: bool,
}

impl<'a> Lines<'a> {
    pub fn of(text: &'a str) -> Self {
        Self {
            fence: None,
            lost: false,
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
        if !is_blank(line) && indent < open.indent {
            // The fence was part of a list, which is over.
            self.fence = None;
            self.lost = true;
            return false;
        }
        let closes = fence_of(line).is_some_and(|(fence, rest)| {
            fence.mark == open.mark && fence.length >= open.length && is_blank(rest)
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
        true
    }
}

/// As the sites see it: a space of another kind is text.
fn is_blank(text: &str) -> bool {
    text.chars().all(|c| matches!(c, ' ' | '\t'))
}

/// Whether a line outside of a fence can change what the next ones are.
fn is_hard_to_follow(line: &str) -> bool {
    let html =
        |rest: &str| rest.starts_with(|c: char| c.is_ascii_alphabetic() || "!/?".contains(c));
    let begins = line.trim_start_matches(|c: char| !c.is_alphabetic() && c != '<');
    line.contains("```") || line.contains("~~~") || begins.strip_prefix('<').is_some_and(html)
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        let text = self.rest.next()?;
        let fenced = self.goes_on(text) || self.opens(text);
        self.lost |= !fenced && is_hard_to_follow(text);
        self.after_blank = is_blank(text);
        Some(Line { text, fenced })
    }
}

impl Line<'_> {
    /// Without what would notify somebody or close an issue. `next` is the line
    /// after it.
    pub fn defused(&self, next: &str) -> String {
        let text = self.text;
        let mut kept = String::with_capacity(text.len());
        let mut word = 0;
        for (at, c) in text.char_indices() {
            if !c.is_alphanumeric() {
                let keyword = &text[word..at];
                if closes(keyword, &text[at..], next) {
                    kept.push(BREAK);
                }
                word = at + c.len_utf8();
            }
            kept.push(c);
            if c == '@' && self.mentions(at) || c == '&' && self.hides_a_sign(at) {
                kept.push(BREAK);
            }
        }
        if closes(&text[word..], "", next) {
            kept.push(BREAK);
        }
        kept
    }

    fn mentions(&self, at: usize) -> bool {
        let (before, after) = (&self.text[..at], &self.text[at + 1..]);
        let named = after.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        // An address of mail is no mention. After another letter it is one.
        let mail = before.ends_with(|c: char| c.is_ascii_alphanumeric());
        named && !mail && !in_link(before)
    }

    /// `&#64;` and `&commat;` are an `@`, and `&#35;` and `&num;` a `#`.
    fn hides_a_sign(&self, at: usize) -> bool {
        let after = &self.text[at + 1..];
        let sign = ["#", "commat", "num"];
        sign.iter().any(|sign| after.starts_with(sign))
    }
}

/// Whether `word` and what follows close an issue.
fn closes(word: &str, after: &str, next: &str) -> bool {
    if !CLOSES.iter().any(|known| word.eq_ignore_ascii_case(known)) {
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
