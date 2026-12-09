//! A command line that is not one plain word list, split into the simple
//! commands it runs. Quotes group words as the shell does (a commit message
//! stays one word), command substitutions are lifted out to be judged on
//! their own, and redirects are collected. It reads a command for the
//! deny-list only: what it cannot read (unbalanced quotes) it reports.

/// One simple command of a command line.
#[derive(Debug, Default)]
pub(super) struct Segment {
    pub words: Vec<String>,
    /// Paths written by `>`/`>>` redirects.
    pub writes: Vec<String>,
    /// Paths read by `<` redirects.
    pub reads: Vec<String>,
    /// It reads the previous segment's output (`a | b`).
    pub piped: bool,
    /// Command substitutions (`$(…)`, backticks, `<(…)`) in this segment,
    /// with the index of the word they stand in.
    pub subs: Vec<Sub>,
}

/// A command substitution: its text, and the word it stands in.
#[derive(Debug)]
pub(super) struct Sub {
    pub text: String,
    pub word: usize,
}

/// A command line, split.
#[derive(Debug)]
pub(super) struct Lexed {
    pub segments: Vec<Segment>,
    /// False when a quote or substitution never closed.
    pub balanced: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Pending {
    Word,
    Write,
    Read,
}

struct Lexer {
    segments: Vec<Segment>,
    word: String,
    /// The current word has begun (an empty `""` is still a word).
    started: bool,
    pending: Pending,
    balanced: bool,
}

impl Lexer {
    fn seg(&mut self) -> &mut Segment {
        self.segments.last_mut().expect("one segment")
    }

    fn end_word(&mut self) {
        if !self.started && self.word.is_empty() {
            return;
        }
        let w = std::mem::take(&mut self.word);
        self.started = false;
        match self.pending {
            Pending::Word => self.seg().words.push(w),
            Pending::Write => self.seg().writes.push(w),
            Pending::Read => self.seg().reads.push(w),
        }
        self.pending = Pending::Word;
    }

    fn new_segment(&mut self, piped: bool) {
        self.end_word();
        self.segments.push(Segment {
            piped,
            ..Segment::default()
        });
    }

    /// A substitution standing in the current word.
    fn sub(&mut self, text: String) {
        let word = self.seg().words.len();
        self.seg().subs.push(Sub { text, word });
        self.word.push('$');
        self.started = true;
    }
}

/// The text of a `$(…)` starting after its `(` at `i`, and the index past
/// its `)`. Quotes inside are skipped; `None` when it never closes.
fn paren_body(chars: &[char], mut i: usize) -> Option<(String, usize)> {
    let start = i;
    let mut depth = 1;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '\'' => {
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
            }
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((chars[start..i].iter().collect(), i + 1));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The text of a backtick substitution starting after its first backtick.
fn backtick_body(chars: &[char], mut i: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            '`' => return Some((out, i + 1)),
            c => out.push(c),
        }
        i += 1;
    }
    None
}

/// Split `text` into its simple commands.
pub(super) fn lex(text: &str) -> Lexed {
    let chars: Vec<char> = text.chars().collect();
    let mut lx = Lexer {
        segments: vec![Segment::default()],
        word: String::new(),
        started: false,
        pending: Pending::Word,
        balanced: true,
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\'' => {
                lx.started = true;
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    lx.word.push(chars[i]);
                    i += 1;
                }
                if i >= chars.len() {
                    lx.balanced = false;
                }
            }
            '"' => {
                lx.started = true;
                i += 1;
                loop {
                    let Some(&d) = chars.get(i) else {
                        lx.balanced = false;
                        break;
                    };
                    match d {
                        '"' => break,
                        '\\' if matches!(chars.get(i + 1), Some('$' | '`' | '"' | '\\' | '\n')) => {
                            lx.word.push(chars[i + 1]);
                            i += 1;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => match paren_body(&chars, i + 2) {
                            Some((body, end)) => {
                                lx.sub(body);
                                i = end - 1;
                            }
                            None => {
                                lx.balanced = false;
                                i = chars.len();
                                break;
                            }
                        },
                        '`' => match backtick_body(&chars, i + 1) {
                            Some((body, end)) => {
                                lx.sub(body);
                                i = end - 1;
                            }
                            None => {
                                lx.balanced = false;
                                i = chars.len();
                                break;
                            }
                        },
                        d => lx.word.push(d),
                    }
                    i += 1;
                }
            }
            '\\' => {
                // An escape only before a character the shell treats
                // specially, so `C:\Users` stays a Windows path.
                match next {
                    Some(n) if " \t;|&<>()'\"`$\\\n#".contains(n) => {
                        lx.word.push(n);
                        lx.started = true;
                        i += 1;
                    }
                    _ => lx.word.push(c),
                }
            }
            '$' if next == Some('(') => match paren_body(&chars, i + 2) {
                Some((body, end)) => {
                    lx.sub(body);
                    i = end - 1;
                }
                None => {
                    lx.balanced = false;
                    break;
                }
            },
            '`' => match backtick_body(&chars, i + 1) {
                Some((body, end)) => {
                    lx.sub(body);
                    i = end - 1;
                }
                None => {
                    lx.balanced = false;
                    break;
                }
            },
            '#' if !lx.started && lx.word.is_empty() => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            ' ' | '\t' => lx.end_word(),
            '&' if next == Some('>') => lx.end_word(),
            '\n' | ';' | '|' | '&' | '(' | ')' => {
                let piped = c == '|' && next != Some('|');
                if c == '|' || c == '&' {
                    // `||`, `&&` and `|&` are one operator.
                    while matches!(chars.get(i + 1), Some('|' | '&')) {
                        i += 1;
                    }
                }
                lx.new_segment(piped);
            }
            '>' | '<' => {
                if !lx.started && lx.word.chars().all(|d| d.is_ascii_digit()) {
                    lx.word.clear();
                } else {
                    lx.end_word();
                }
                if chars.get(i + 1) == Some(&'(') {
                    // Process substitution: a substitution like `$(…)`.
                    match paren_body(&chars, i + 2) {
                        Some((body, end)) => {
                            lx.sub(body);
                            i = end;
                            continue;
                        }
                        None => {
                            lx.balanced = false;
                            break;
                        }
                    }
                }
                while matches!(chars.get(i + 1), Some('>' | '|')) {
                    i += 1;
                }
                if chars.get(i + 1) == Some(&'&') {
                    // `2>&1`, `>&-`: a descriptor, not a file.
                    i += 1;
                    while chars
                        .get(i + 1)
                        .is_some_and(|d| d.is_ascii_digit() || *d == '-')
                    {
                        i += 1;
                    }
                } else {
                    lx.pending = if c == '>' {
                        Pending::Write
                    } else {
                        Pending::Read
                    };
                }
            }
            _ => {
                lx.word.push(c);
                lx.started = true;
            }
        }
        i += 1;
    }
    lx.end_word();
    Lexed {
        segments: lx.segments,
        balanced: lx.balanced,
    }
}
