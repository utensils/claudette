//! Problems, underlined: what a language server reports, or the parse errors
//! of JSON without one. The rules and the messages of those are the ones of
//! vscode-json-languageservice: comments are fine, a trailing comma is not.
use super::buffer::{Pos, Splice};
use super::cursors::Moved;
use super::format::extension;
use super::format::json::{self, Kind, Token};
use super::{Buffer, Doc};
use crate::theme::ThemeTokens;
use crate::ui::syntax::Lang;
use claudette::lsp::Severity;
use egui::{Color32, Galley, Painter, Pos2, Rect, Stroke, pos2};
use std::borrow::Cow;
use std::time::Duration;

/// Wait this long after a change.
const DELAY: Duration = Duration::from_millis(500);
/// Nobody reads more; a file that is not JSON at all would have thousands.
const MOST: usize = 100;
/// And from a server.
const MOST_SERVED: usize = 2_000;
/// Deeper than this the rest of the file is not checked.
const DEEPEST: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub from: Pos,
    pub to: Pos,
    pub message: Cow<'static, str>,
    pub severity: Severity,
    /// The tool that found it.
    pub source: String,
    /// The code is not used: it is drawn faint.
    pub unused: bool,
}

pub fn tint(t: &ThemeTokens, severity: Severity) -> Color32 {
    match severity {
        Severity::Error => t.c.accent_error,
        Severity::Warning => t.c.accent_warning,
        Severity::Info => t.c.accent_info,
        Severity::Hint => t.c.text_dim,
    }
}

#[derive(Debug, Default)]
pub struct Problems {
    checked: Option<u64>,
    pub list: Vec<Problem>,
}

impl Problems {
    /// Keep the marks at their text, and drop those whose text is gone.
    pub fn moved(&mut self, moved: &Moved) {
        self.list.retain_mut(|p| {
            let empty = p.from == p.to;
            (p.from, p.to) = (moved.at(p.from, true), moved.at(p.to, false));
            empty || p.from < p.to
        });
    }

    /// The same for undo and redo, which only know the lines.
    pub fn splice(&mut self, sp: Splice) {
        let end = sp.start + sp.old_len;
        if sp.old_len != sp.new_len {
            self.list
                .retain(|p| p.to.line < sp.start || p.from.line >= end);
        }
        for p in self.list.iter_mut().filter(|p| p.from.line >= end) {
            p.from.line = p.from.line - sp.old_len + sp.new_len;
            p.to.line = p.to.line - sp.old_len + sp.new_len;
        }
    }

    /// What a server found.
    pub fn set(&mut self, mut list: Vec<Problem>) {
        claudette::lsp::text::sort(&mut list, |p| {
            [p.from.line, p.from.col, p.severity as usize, 0, 0]
        });
        list.truncate(MOST_SERVED);
        self.list = list;
    }

    /// A server takes over: what was found here goes.
    pub fn checked_by_server(&mut self) {
        self.list.clear();
    }

    /// The server is gone, so the next frame checks here again.
    pub fn checked_by_nobody(&mut self) {
        self.checked = None;
    }

    /// Errors and warnings.
    pub fn count(&self) -> (usize, usize) {
        let of = |s| self.list.iter().filter(|p| p.severity == s).count();
        (of(Severity::Error), of(Severity::Warning))
    }

    /// The error or warning after (or before) `at`, around the end of the file.
    pub fn next(&self, at: Pos, forward: bool) -> Option<&Problem> {
        let mut all = self.list.iter().filter(|p| p.severity <= Severity::Warning);
        if forward {
            let next = all.clone().find(|p| p.from > at);
            next.or_else(|| all.next())
        } else {
            let last = all.clone().rfind(|p| p.from < at);
            last.or_else(|| all.next_back())
        }
    }

    /// What is wrong with the character at `at`.
    pub fn at(&self, at: Pos) -> impl Iterator<Item = &Problem> {
        self.list
            .iter()
            .filter(move |p| p.from <= at && at < p.to || p.from == at)
    }

    /// The worst error or warning on a line, for its number.
    pub fn worst(&self, line: usize) -> Option<Severity> {
        let found = self.on(line).map(|p| p.severity).min();
        found.filter(|s| *s <= Severity::Warning)
    }

    pub fn on(&self, line: usize) -> impl Iterator<Item = &Problem> {
        self.list
            .iter()
            .filter(move |p| p.from.line <= line && line <= p.to.line)
    }
}

/// Whether trailing commas are fine, for the files that are checked. JSON5
/// has its own grammar, and JSON Lines has a document on each line.
fn rules(lang: Lang, path: &str) -> Option<bool> {
    let ext = extension(path);
    (lang == Lang::Json && !matches!(ext.as_str(), "json5" | "jsonl" | "ndjson")).then(|| {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        ext == "jsonc" || name == "bun.lock"
    })
}

impl Doc {
    /// Check the text if it changed: at once after loading, and then when
    /// typing pauses.
    pub fn check(&mut self, ctx: &egui::Context) {
        if self.problems.checked == Some(self.version) || self.buf.read_only() || self.intel.on {
            return;
        }
        let Some(commas) = rules(self.lang, &self.path) else {
            return;
        };
        let since = self.last_edit.elapsed();
        if self.problems.checked.is_some() && since < DELAY {
            ctx.request_repaint_after(DELAY - since);
            return;
        }
        self.problems = Problems {
            checked: Some(self.version),
            list: check(&self.buf, commas),
        };
    }
}

struct Parser<'a> {
    text: &'a str,
    /// Without the comments.
    tokens: Vec<Token>,
    at: usize,
    trailing: bool,
    found: Vec<(usize, usize, &'static str)>,
}

/// Too deep to go on.
struct Stop;

fn number(word: &str) -> bool {
    let digits = |s: &str| {
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| s[n..].to_owned())
    };
    let word = word.strip_prefix('-').unwrap_or(word);
    let Some(mut rest) = digits(word) else {
        return false;
    };
    if word.starts_with('0') && word.len() - rest.len() > 1 {
        return false;
    }
    if let Some(part) = rest.strip_prefix('.') {
        let Some(after) = digits(part) else {
            return false;
        };
        rest = after;
    }
    if let Some(part) = rest.strip_prefix(['e', 'E']) {
        let part = part.strip_prefix(['+', '-']).unwrap_or(part);
        let Some(after) = digits(part) else {
            return false;
        };
        rest = after;
    }
    rest.is_empty()
}

/// What is wrong inside a string, quotes included.
fn string(s: &str) -> Option<&'static str> {
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c.is_ascii_control() {
            return Some("Invalid characters in string. Control characters must be escaped.");
        }
        if c != '\\' {
            continue;
        }
        match chars.next() {
            Some('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't') => {}
            Some('u') if (0..4).all(|_| chars.next().is_some_and(|c| c.is_ascii_hexdigit())) => {}
            Some('u') => return Some("Invalid unicode sequence in string."),
            _ => return Some("Invalid escape character in string."),
        }
    }
    None
}

impl Parser<'_> {
    fn kind(&self) -> Option<Kind> {
        self.tokens.get(self.at).map(|t| t.kind)
    }

    fn report(&mut self, start: usize, end: usize, message: &'static str) {
        if self.found.last().is_none_or(|f| f.0 != start) {
            self.found.push((start, end, message));
        }
    }

    /// Report the token here, or the last character of the file.
    fn error(&mut self, message: &'static str) {
        if let Some(t) = self.tokens.get(self.at).copied() {
            return self.report(t.start, t.end, message);
        }
        let end = self.text.trim_end().len();
        let start = self.text[..end].char_indices().last().map_or(0, |c| c.0);
        self.report(start, end, message);
    }

    fn skip_to(&mut self, close: Kind) {
        while self.kind().is_some_and(|k| k != close && k != Kind::Comma) {
            self.at += 1;
        }
    }

    /// The items of an array or the properties of an object.
    fn items(&mut self, open: u8, depth: usize) -> Result<(), Stop> {
        let object = open == b'{';
        let missing = if object {
            "Property expected"
        } else {
            "Value expected"
        };
        let close = Kind::Close(open);
        self.at += 1;
        let mut comma_due = false;
        while self.kind().is_some_and(|k| k != close) {
            if self.kind() == Some(Kind::Comma) {
                if !comma_due {
                    self.error(missing);
                }
                let comma = self.tokens[self.at];
                self.at += 1;
                if self.kind() == Some(close) {
                    if comma_due && !self.trailing {
                        self.report(comma.start, comma.end, "Trailing comma");
                    }
                    continue;
                }
            } else if comma_due {
                self.error("Expected comma");
            }
            let found = if object {
                self.property(depth)?
            } else {
                self.value(depth)?
            };
            if !found {
                self.error(missing);
                self.skip_to(close);
            }
            comma_due = true;
        }
        if self.kind().is_none() {
            self.error(if object {
                "Expected comma or closing brace"
            } else {
                "Expected comma or closing bracket"
            });
        }
        self.at += 1;
        Ok(())
    }

    fn property(&mut self, depth: usize) -> Result<bool, Stop> {
        let key = match self.tokens.get(self.at) {
            Some(t) if t.kind == Kind::String => *t,
            Some(t) if t.kind == Kind::Word => {
                let key = *t;
                let word = &self.text[key.start..key.end];
                if number(word) || matches!(word, "true" | "false" | "null") {
                    return Ok(false);
                }
                self.error("Property keys must be doublequoted");
                key
            }
            _ => return Ok(false),
        };
        self.at += 1;
        if self.kind() == Some(Kind::Colon) {
            self.at += 1;
        } else {
            self.error("Colon expected");
            // The next line has a property of its own.
            if let Some(next) = self.tokens.get(self.at)
                && next.kind == Kind::String
                && self.text[key.end..next.start].contains('\n')
            {
                return Ok(true);
            }
        }
        if !self.value(depth)? {
            self.error("Value expected");
            self.skip_to(Kind::Close(b'{'));
        }
        Ok(true)
    }

    fn value(&mut self, depth: usize) -> Result<bool, Stop> {
        let Some(t) = self.tokens.get(self.at).copied() else {
            return Ok(false);
        };
        let word = &self.text[t.start..t.end];
        match t.kind {
            Kind::Open(_) if depth == DEEPEST => return Err(Stop),
            Kind::Open(c) => {
                self.items(c, depth + 1)?;
                return Ok(true);
            }
            Kind::String => {}
            Kind::Word if number(word) || matches!(word, "true" | "false" | "null") => {}
            _ => return Ok(false),
        }
        self.at += 1;
        Ok(true)
    }

    fn document(&mut self) -> Result<(), Stop> {
        if self.tokens.is_empty() {
            return Ok(());
        }
        if !self.value(0)? {
            self.error("Expected a JSON object, array or literal.");
        } else if self.at < self.tokens.len() {
            self.error("End of file expected.");
        }
        Ok(())
    }
}

fn check(buf: &Buffer, trailing: bool) -> Vec<Problem> {
    let text = buf.lines().join("\n");
    let mut found = Vec::new();
    let mut tokens = json::tokens(&text);
    // What the scanner finds goes before what the parser makes of it.
    for t in &tokens {
        let message = match t.kind {
            Kind::BlockComment if t.cut => Some("Unexpected end of comment."),
            Kind::String if t.cut => Some("Unexpected end of string."),
            Kind::String => string(&text[t.start..t.end]),
            _ => None,
        };
        found.extend(message.map(|m| (t.start, t.end, m)));
    }
    tokens.retain(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    let mut parser = Parser {
        text: &text,
        tokens,
        at: 0,
        trailing,
        found: Vec::new(),
    };
    let _ = parser.document();
    found.extend(parser.found);
    found.sort_by_key(|f| f.0);
    found.dedup_by_key(|f| f.0);
    found.truncate(MOST);
    let mut starts = vec![0];
    if !found.is_empty() {
        starts.extend(text.match_indices('\n').map(|n| n.0 + 1));
    }
    let pos = |at: usize| {
        let line = starts.partition_point(|&s| s <= at) - 1;
        Pos::new(line, text[starts[line]..at].chars().count())
    };
    let problem = |(from, to, message): (usize, usize, &'static str)| Problem {
        from: pos(from),
        to: pos(to),
        message: message.into(),
        severity: Severity::Error,
        source: String::new(),
        unused: false,
    };
    found.into_iter().map(problem).collect()
}

/// Underline columns `from..to` of a line laid out as `g`. Returns where.
pub fn paint(
    p: &Painter,
    (g, origin): (&Galley, Pos2),
    (from, to): (usize, usize),
    color: Color32,
) -> Vec<Rect> {
    let mut out = Vec::new();
    let mut start = 0;
    for (ri, r) in g.rows.iter().enumerate() {
        let end = start + r.char_count_excluding_newline().0;
        let (a, b) = (from.max(start), to.min(end));
        let spans = if a < b {
            crate::ui::bidi::spans(g, ri, a - start, b - start)
        } else {
            Vec::new()
        };
        for x in spans {
            let top = origin.y + r.pos.y;
            let bottom = top + r.row.size.y;
            let left = origin.x + x.min;
            let right = (origin.x + x.max).max(left + 6.);
            let count = ((right - left) / 2.).ceil() as usize;
            let point = |i: usize| {
                let up = if i.is_multiple_of(2) { 0. } else { 2. };
                pos2((left + i as f32 * 2.).min(right), bottom - 1.5 - up)
            };
            p.line((0..=count).map(point).collect(), Stroke::new(1., color));
            out.push(Rect::from_min_max(pos2(left, top), pos2(right, bottom)));
        }
        start += r.char_count_including_newline().0;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::testing::Stage;

    fn found(path: &str, text: &str) -> Vec<(usize, usize, usize, &'static str)> {
        let commas = rules(Lang::from_path(path), path).expect("checked");
        let list = check(&Buffer::from_text(text), commas).into_iter();
        list.map(|p| {
            assert_eq!(p.from.line, p.to.line);
            let Cow::Borrowed(message) = p.message else {
                panic!("not one of ours: {}", p.message)
            };
            (p.from.line, p.from.col, p.to.col, message)
        })
        .collect()
    }

    #[test]
    fn valid_json_has_no_problems() {
        for text in [
            "",
            " \n// only a comment\n",
            "{\"a\": [1, -2.5e+3, 0, true, null, \"\\u00e9\\n\"], /* x */ \"b\": {}}\n",
            "\"text\"",
            "[]",
        ] {
            assert_eq!(found("a.json", text), [], "{text}");
        }
        assert_eq!(found("a.jsonc", "{\"a\": [1,],}"), []);
        for path in ["a.json5", "a.jsonl", "a.ndjson", "a.ts"] {
            assert_eq!(rules(Lang::from_path(path), path), None, "{path}");
        }
    }

    #[test]
    fn messages_and_places_are_those_of_the_json_service() {
        for (text, want) in [
            ("[1,]", (0, 2, 3, "Trailing comma")),
            ("{\"a\": 1,\n}", (0, 7, 8, "Trailing comma")),
            ("[1 2]", (0, 3, 4, "Expected comma")),
            ("[,1]", (0, 1, 2, "Value expected")),
            ("[1", (0, 1, 2, "Expected comma or closing bracket")),
            (
                "{\"a\": 1\n\n",
                (0, 6, 7, "Expected comma or closing brace"),
            ),
            ("{\"a\" 1}", (0, 5, 6, "Colon expected")),
            ("{\"a\": }", (0, 6, 7, "Value expected")),
            ("{é: 1}", (0, 1, 2, "Property keys must be doublequoted")),
            ("{1: 1}", (0, 1, 2, "Property expected")),
            ("{\"a\": foo}", (0, 6, 9, "Value expected")),
            ("[01]", (0, 1, 3, "Value expected")),
            ("{} {}", (0, 3, 4, "End of file expected.")),
            (
                "nope",
                (0, 0, 4, "Expected a JSON object, array or literal."),
            ),
            (
                "[\"\\x\"]",
                (0, 1, 5, "Invalid escape character in string."),
            ),
            (
                "[\"\\u12g4\"]",
                (0, 1, 9, "Invalid unicode sequence in string."),
            ),
            ("[] /* x", (0, 3, 7, "Unexpected end of comment.")),
        ] {
            assert_eq!(found("a.json", text), [want], "{text}");
        }
        let open = found("a.json", "{\n  \"a\": \"x,\n  \"b\": 1\n}");
        assert_eq!(open[0], (1, 7, 10, "Unexpected end of string."));
        assert_eq!(open[1], (2, 2, 5, "Expected comma"));
    }

    #[test]
    fn deep_and_broken_files_end() {
        assert!(found("a.json", &"[".repeat(100_000)).len() <= MOST);
        assert_eq!(found("a.json", &"} ".repeat(5_000)).len(), 1);
        assert_eq!(
            found("a.json", &format!("[{}]", "1 ".repeat(5_000))).len(),
            MOST
        );
    }

    fn message(s: &Stage) -> bool {
        s.has("Expected comma")
    }

    #[test]
    fn errors_are_underlined_with_a_hover_and_go_when_fixed() {
        let long = format!("\n\"{}\"", "x".repeat(500_000));
        for tail in ["", &long] {
            let mut d = Doc::new("w", "a.json");
            let comma = if tail.is_empty() { "" } else { "," };
            d.load(&format!("[1 2{comma}{tail}]"));
            assert_eq!(d.buf.paged(), !tail.is_empty());
            let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
            let mut s = Stage::new(600., 400.);
            let prefs = super::super::EditorPrefs::default();
            let draw = |s: &mut Stage, d: &mut Doc, events| {
                s.frame(events, egui::Modifiers::NONE, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    super::super::view::code_area(ui, &t, d, &prefs, rect);
                });
            };
            draw(&mut s, &mut d, vec![]);
            assert_eq!(d.problems.list.len(), 1);
            let g = super::super::view::gutter_geometry(&prefs, d.buf.line_count());
            let w = s.ctx.fonts_mut(|f| {
                let font = crate::theme::fonts::mono(
                    prefs.font_size(),
                    crate::theme::fonts::Weight::Regular,
                );
                f.glyph_width(&font, ' ')
            });
            // Over the 1 there is nothing to say; over the 2 there is.
            for (col, says) in [(1.5, false), (3.5, true)] {
                let at = pos2(g.code_x + col * w, prefs.line_height() / 2.);
                draw(&mut s, &mut d, vec![egui::Event::PointerMoved(at)]);
                for _ in 0..30 {
                    draw(&mut s, &mut d, vec![]);
                }
                assert_eq!(message(&s), says, "column {col}");
            }
            // The mark stays until the pause after the last change.
            d.move_to(Pos::new(0, 2), false);
            d.insert(",", true);
            draw(&mut s, &mut d, vec![]);
            assert_eq!(d.problems.list.len(), 1);
            d.last_edit -= DELAY;
            draw(&mut s, &mut d, vec![]);
            assert_eq!(d.problems.list, []);
        }
    }

    #[test]
    fn marks_move_with_their_lines() {
        let mut d = Doc::new("w", "a.json");
        d.load("[\n1,\n1 2\n]");
        d.check(&egui::Context::default());
        assert_eq!(d.problems.list[0].from, Pos::new(2, 2));
        d.move_to(Pos::new(0, 1), false);
        d.insert("\n\n", false);
        assert_eq!(d.problems.list[0].from, Pos::new(4, 2));
        assert_eq!(d.problems.on(4).count(), 1);
        d.load("[]");
        assert_eq!(d.problems.list, []);
    }
}
