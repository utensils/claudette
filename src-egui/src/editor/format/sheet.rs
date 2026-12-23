//! The lines of a text that is being re-indented, and what becomes of each.
use crate::editor::indent::Indent;

/// Where a line starts from now on.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Put {
    Blank,
    /// It starts inside a string, a comment or the like.
    Stay,
    At(usize),
}

/// A line's indentation as written, and as it will be. What follows a line
/// is placed by the second and compared by the first.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Base {
    pub was: usize,
    pub now: usize,
}

impl Base {
    /// The place of a line that goes on from this one: as far in as it was
    /// written, `least` or more.
    pub fn carry(self, was: usize, least: usize) -> usize {
        self.now + was.saturating_sub(self.was).max(least)
    }
}

pub struct Sheet<'a> {
    pub text: &'a str,
    /// Start and end of each line, without its line break.
    lines: Vec<(usize, usize)>,
    put: Vec<Put>,
    /// Where the last token of each line ends. Space after it goes.
    ends: Vec<usize>,
    indent: Indent,
    /// The line of the last lookup. Tokens come in order.
    at: usize,
}

pub fn blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

impl<'a> Sheet<'a> {
    pub fn new(text: &'a str, indent: Indent) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            lines.push((start, start + line.len()));
            start += line.len() + 1;
        }
        Self {
            text,
            put: vec![Put::Blank; lines.len()],
            ends: lines.iter().map(|l| l.0).collect(),
            lines,
            indent,
            at: 0,
        }
    }

    pub fn unit(&self) -> usize {
        self.indent.width()
    }

    /// The line of a byte. Bytes must not go backwards by much.
    pub fn line(&mut self, byte: usize) -> usize {
        while self.at + 1 < self.lines.len() && self.lines[self.at + 1].0 <= byte {
            self.at += 1;
        }
        while self.lines[self.at].0 > byte {
            self.at -= 1;
        }
        self.at
    }

    /// Columns before the first character of a line.
    pub fn was(&self, line: usize) -> usize {
        let (start, end) = self.lines[line];
        let tab = self.unit();
        let mut cols = 0;
        for c in self.text[start..end].chars().take_while(|c| blank(*c)) {
            cols += match c {
                '\t' => tab - cols % tab,
                ' ' => 1,
                _ => 0,
            };
        }
        cols
    }

    /// Is `byte` the first character of its line?
    pub fn leads(&mut self, byte: usize) -> bool {
        let line = self.line(byte);
        self.text[self.lines[line].0..byte].chars().all(blank)
    }

    /// A token: the lines it runs over stay, and what it covers is kept.
    /// Returns its first and last line.
    pub fn cover(&mut self, start: usize, end: usize) -> (usize, usize) {
        let first = self.line(start);
        let last = self.line(end.max(start + 1) - 1);
        for line in first..=last {
            if line > first {
                self.put[line] = Put::Stay;
            }
            self.ends[line] = end.min(self.lines[line].1);
        }
        (first, last)
    }

    pub fn stay(&mut self, line: usize) {
        self.put[line] = Put::Stay;
    }

    pub fn stays(&self, line: usize) -> bool {
        self.put[line] == Put::Stay
    }

    pub fn place(&mut self, line: usize, cols: usize) {
        if !self.stays(line) {
            self.put[line] = Put::At(cols);
        }
    }

    pub fn finish(self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.lines.len());
        for (i, &(start, stop)) in self.lines.iter().enumerate() {
            let line = &self.text[start..self.ends[i].max(start)];
            let mut new = match self.put[i] {
                Put::Blank => String::new(),
                Put::Stay => line.to_owned(),
                Put::At(cols) => {
                    let mut s = match self.indent {
                        Indent::Tabs => {
                            let tab = self.unit();
                            "\t".repeat(cols / tab) + &" ".repeat(cols % tab)
                        }
                        Indent::Spaces(_) => " ".repeat(cols),
                    };
                    s.push_str(line.trim_start_matches(blank));
                    s
                }
            };
            // A line break of the other kind, in a file that mixes them.
            if self.text[start..stop].ends_with('\r') && !new.ends_with('\r') {
                new.push('\r');
            }
            out.push(new);
        }
        out
    }
}
