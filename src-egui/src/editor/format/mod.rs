//! Format Document (⇧⌥F). JSON is laid out anew; the other languages are only
//! re-indented and lose trailing spaces. A formatter changes nothing but the
//! space between tokens: strings, templates, regular expressions and comments
//! keep every character. Text whose brackets or tags do not pair up is left
//! alone, because its structure cannot be told.
pub mod json;
pub mod markup;
pub mod script;
mod sheet;
pub mod style;

use super::cursors::Change;
use super::indent::Indent;
use super::{Doc, Pos, Selection};
use crate::ui::syntax::Lang;

/// Why a document stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No formatter for this language.
    Unsupported,
    /// A bracket, quote or tag without its other half, on this one-based line.
    Unbalanced(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Formatter {
    Json,
    Style,
    Script { jsx: bool },
    Markup,
}

pub fn extension(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    ext.to_ascii_lowercase()
}

/// Files that can hold JSX. In the others `<T>x` is a type assertion.
pub fn holds_jsx(path: &str) -> bool {
    !matches!(extension(path).as_str(), "ts" | "mts" | "cts")
}

/// The highlighter groups more file types than can be formatted alike: a
/// line is a record in JSON Lines, and indentation is syntax in Sass.
fn formatter(lang: Lang, path: &str) -> Option<Formatter> {
    let ext = extension(path);
    Some(match lang {
        Lang::Json if !matches!(ext.as_str(), "jsonl" | "ndjson") => Formatter::Json,
        Lang::Css if ext != "sass" => Formatter::Style,
        Lang::TypeScript => Formatter::Script {
            jsx: holds_jsx(path),
        },
        Lang::Html if matches!(ext.as_str(), "html" | "htm" | "xhtml") => Formatter::Markup,
        _ => return None,
    })
}

/// The formatted lines, or the one-based line that cannot be paired up.
fn format(lines: &[String], how: Formatter, unit: Indent) -> Result<Vec<String>, usize> {
    let text = lines.join("\n");
    let done = match how {
        Formatter::Json => json::format(&text, unit),
        Formatter::Style => style::format(lines, &text, unit),
        Formatter::Script { jsx } => script::format(&text, jsx, unit),
        Formatter::Markup => markup::format(&text, unit),
    };
    let line = |at: usize| {
        text.as_bytes()[..at]
            .iter()
            .filter(|b| **b == b'\n')
            .count()
            + 1
    };
    let done = done.map_err(line)?;
    // Whatever a formatter gets wrong, it may not cost the user any text.
    let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    if solid(&text) != solid(&done.concat()) {
        debug_assert!(false, "a formatter changed more than space");
        return Err(1);
    }
    Ok(done)
}

/// Where positions of the old text are in the new one: after as many
/// characters that are not space.
struct Places<'a> {
    old: &'a [String],
    new: &'a [String],
    /// Solid characters before each new line. Unused while lines stay lines.
    before: Vec<usize>,
}

fn solid(line: &str) -> usize {
    line.chars().filter(|c| !c.is_whitespace()).count()
}

/// The column in `line` after `n` solid characters, or before the next one.
fn column(line: &str, n: usize, before_next: bool) -> usize {
    let mut seen = 0;
    let mut end = 0;
    for (col, c) in line.chars().enumerate() {
        if c.is_whitespace() {
            continue;
        }
        if seen == n && before_next {
            return col;
        }
        if seen == n {
            break;
        }
        seen += 1;
        end = col + 1;
    }
    end
}

impl Places<'_> {
    fn at(&self, p: Pos) -> Pos {
        let line = &self.old[p.line];
        let head: String = line.chars().take(p.col).collect();
        let mut n = solid(&head);
        let after_space = head.chars().next_back().is_none_or(char::is_whitespace);
        if self.old.len() == self.new.len() {
            return Pos::new(p.line, column(&self.new[p.line], n, after_space));
        }
        n += self.old[..p.line].iter().map(|l| solid(l)).sum::<usize>();
        // The last line that starts at or before the character.
        let past = self
            .before
            .partition_point(|b| *b < n + after_space as usize);
        let line = past.saturating_sub(1);
        let in_line = n - self.before[line].min(n);
        Pos::new(line, column(&self.new[line], in_line, after_space))
    }
}

/// The changes that turn one text into the other: line by line when the
/// lines still correspond, so folds, marks and undo stay small.
fn changes(old: &[String], new: &[String]) -> Vec<Change> {
    let same = |(a, b): &(&String, &String)| a == b;
    let shared = |a: &str, b: &str| a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    if old.len() == new.len() {
        let mut out = Vec::new();
        for (i, (a, b)) in old.iter().zip(new).enumerate() {
            if a == b {
                continue;
            }
            // Never part of a change, which would read it as a line break.
            let (a, b) = match (a.strip_suffix('\r'), b.strip_suffix('\r')) {
                (Some(a), Some(b)) => (a, b),
                _ => (a.as_str(), b.as_str()),
            };
            // Only the space around the content differs, as a rule.
            let (x, y) = (a.trim(), b.trim());
            let lead = |s: &str| s.chars().take_while(|c| c.is_whitespace()).count();
            if x == y && !x.is_empty() {
                let (from, to) = (lead(a), lead(b));
                let keep = shared(a, b).min(from).min(to);
                let start: String = b.chars().take(to).skip(keep).collect();
                if from != keep || to != keep {
                    out.push(Change::new(Pos::new(i, keep), Pos::new(i, from), start));
                }
                let end = from + x.chars().count();
                let tail = &b[b.trim_end().len()..];
                if a.trim_end().len() != a.len() || !tail.is_empty() {
                    let all = a.chars().count();
                    out.push(Change::new(Pos::new(i, end), Pos::new(i, all), tail));
                }
            } else {
                let all = a.chars().count();
                out.push(Change::new(Pos::new(i, 0), Pos::new(i, all), b));
            }
        }
        return out;
    }
    let top = old.iter().zip(new).take_while(same).count();
    let rest = old.len().min(new.len()) - top;
    let tail = old.iter().rev().zip(new.iter().rev());
    let tail = tail.take(rest).take_while(same).count();
    let (a, b) = (&old[top..old.len() - tail], &new[top..new.len() - tail]);
    // Whole lines, with a line break on the side that has a neighbour.
    let (start, end, text) = if top > 0 {
        let start = Pos::new(top - 1, old[top - 1].chars().count());
        let last = top + a.len() - 1;
        let end = Pos::new(last, old[last].chars().count());
        let text: String = b.iter().map(|l| format!("\n{l}")).collect();
        (start, end, text)
    } else {
        let end = match old.get(a.len()) {
            Some(_) => Pos::new(a.len(), 0),
            None => Pos::new(a.len() - 1, old[a.len() - 1].chars().count()),
        };
        let mut text = b.join("\n");
        if tail > 0 && !b.is_empty() {
            text.push('\n');
        }
        (Pos::default(), end, text)
    };
    vec![Change::new(start, end, text)]
}

impl Doc {
    pub fn can_format(&self) -> bool {
        let server = self.intel.on && self.intel.features.format;
        !self.buf.read_only() && (server || formatter(self.lang, &self.path).is_some())
    }

    /// Format the document as one undo step. The cursors stay at the text
    /// they are at, and a document that needs nothing stays clean.
    pub fn format(&mut self) -> Result<(), Refusal> {
        if self.buf.read_only() {
            return Ok(());
        }
        let how = formatter(self.lang, &self.path).ok_or(Refusal::Unsupported)?;
        let old = self.buf.lines();
        let new = format(old, how, self.indentation).map_err(Refusal::Unbalanced)?;
        self.reformat(&new);
        Ok(())
    }

    /// Replace the text by the same text in another form.
    pub(super) fn reformat(&mut self, new: &[String]) {
        let old = self.buf.lines().to_vec();
        if old == new {
            return;
        }
        let mut before = Vec::new();
        if old.len() != new.len() {
            let mut n = 0;
            before.extend(new.iter().map(|l| {
                n += solid(l);
                n - solid(l)
            }));
        }
        let places = Places {
            old: &old,
            new,
            before,
        };
        let sels = self.all().into_iter().map(|s| Selection {
            anchor: places.at(s.anchor),
            head: places.at(s.head),
        });
        let sels = sels.collect();
        let closed = self.folds.closed.iter();
        let closed = closed.map(|&l| places.at(Pos::new(l, self.buf.first_non_ws(l))).line);
        let mut closed: Vec<usize> = closed.collect();
        closed.dedup();
        self.history.seal();
        self.change(changes(&old, new), false, |_| sels);
        self.folds.closed = closed;
        self.history.seal();
        debug_assert_eq!(self.buf.lines(), new);
    }
}

#[cfg(test)]
mod tests;
