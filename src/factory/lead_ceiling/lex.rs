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
    /// Here-documents and here-strings fed to this segment.
    pub heredocs: Vec<Heredoc>,
}

/// A here-document body (verbatim) or a here-string's word.
#[derive(Debug, Clone, Default)]
pub(super) struct Heredoc {
    pub body: String,
    /// Whether the shell expands `$(…)` and backticks in the body: an
    /// unquoted delimiter. (A here-string's substitutions are lifted by the
    /// lexer like any word's.)
    pub expands: bool,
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
    HereString,
}

struct Lexer {
    segments: Vec<Segment>,
    word: String,
    /// The current word has begun (an empty `""` is still a word).
    started: bool,
    pending: Pending,
    balanced: bool,
    /// Here-documents opened on this line: delimiter, `<<-`, quoted
    /// delimiter, segment.
    heredocs: Vec<(String, bool, bool, usize)>,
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
            Pending::HereString => self.seg().heredocs.push(Heredoc {
                body: w,
                expands: false,
            }),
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

    /// Read the bodies of this line's here-documents from `j` (the start
    /// of the next line), verbatim; returns where the line after them
    /// starts.
    fn read_heredocs(&mut self, chars: &[char], mut j: usize) -> usize {
        for (delim, strip, quoted, seg) in std::mem::take(&mut self.heredocs) {
            let (body, next, found) = heredoc_body(chars, j, &delim, strip);
            j = next;
            self.balanced &= found;
            self.segments[seg].heredocs.push(Heredoc {
                body,
                expands: !quoted,
            });
        }
        j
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
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '<' if chars.get(i + 1) == Some(&'<') => match heredoc_op(chars, i) {
                Some((delim, strip, _, j)) => {
                    heredocs.push((delim, strip));
                    i = j;
                    continue;
                }
                // `<<<`: a here-string.
                None => i += 2,
            },
            '\n' if !heredocs.is_empty() => {
                i += 1;
                for (delim, strip) in std::mem::take(&mut heredocs) {
                    let (_, next, found) = heredoc_body(chars, i, &delim, strip);
                    if !found {
                        return None;
                    }
                    i = next;
                }
                continue;
            }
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

/// A here-document operator (`<<WORD`, `<<-'WORD'`, not `<<<`) at `i`:
/// its delimiter with quotes removed, whether it strips leading tabs,
/// whether the delimiter was quoted (a literal body), and where the text
/// after the delimiter starts.
fn heredoc_op(chars: &[char], i: usize) -> Option<(String, bool, bool, usize)> {
    if chars.get(i..i + 2) != Some(&['<', '<']) || chars.get(i + 2) == Some(&'<') {
        return None;
    }
    let mut j = i + 2;
    let strip = chars.get(j) == Some(&'-');
    if strip {
        j += 1;
    }
    while matches!(chars.get(j), Some(' ' | '\t')) {
        j += 1;
    }
    let mut delim = String::new();
    let mut quoted = false;
    while let Some(&d) = chars.get(j) {
        if d.is_whitespace() || ";|&<>()".contains(d) {
            break;
        }
        if matches!(d, '\'' | '"' | '\\') {
            quoted = true;
        } else {
            delim.push(d);
        }
        j += 1;
    }
    Some((delim, strip, quoted, j))
}

/// The `$(…)` and backtick substitutions in an expanding here-document
/// body. One that never closes yields the rest of the body.
pub(super) fn substitutions(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let found = match chars[i] {
            '\\' => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'(') => paren_body(&chars, i + 2).ok_or(i + 2),
            '`' => backtick_body(&chars, i + 1).ok_or(i + 1),
            _ => {
                i += 1;
                continue;
            }
        };
        match found {
            Ok((body, end)) => {
                out.push(body);
                i = end;
            }
            Err(start) => {
                out.push(chars[start..].iter().collect());
                break;
            }
        }
    }
    out
}

/// A here-document body from `j` (a line start) up to its delimiter line:
/// the body, where the line after the delimiter starts, and whether the
/// delimiter was found.
fn heredoc_body(chars: &[char], mut j: usize, delim: &str, strip: bool) -> (String, usize, bool) {
    let mut body = String::new();
    while j < chars.len() {
        let end = chars[j..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(chars.len(), |p| j + p);
        let line: String = chars[j..end].iter().collect();
        j = end + 1;
        let bare = if strip {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if bare == delim {
            return (body, j, true);
        }
        body.push_str(&line);
        body.push('\n');
    }
    (body, j, false)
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
        // ANSI-C quoting (`$'…'`) is not modelled: read it as unbalanced.
        balanced: !text.contains("$'"),
        heredocs: Vec::new(),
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
                                // Keep the rest for the unbalanced-text check.
                                lx.word.extend(&chars[i..]);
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
                    lx.word.extend(&chars[i..]);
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
                if c == '\n' && !lx.heredocs.is_empty() {
                    lx.end_word();
                    i = lx.read_heredocs(&chars, i + 1) - 1;
                }
                let piped = c == '|' && next != Some('|');
                if c == '|' || c == '&' {
                    // `||`, `&&` and `|&` are one operator.
                    while matches!(chars.get(i + 1), Some('|' | '&')) {
                        i += 1;
                    }
                }
                lx.new_segment(piped);
            }
            '<' if heredoc_op(&chars, i).is_some() => {
                // A here-document: its body is read verbatim at the end of
                // the line.
                lx.end_word();
                if let Some((delim, strip, quoted, j)) = heredoc_op(&chars, i) {
                    let seg = lx.segments.len() - 1;
                    lx.heredocs.push((delim, strip, quoted, seg));
                    i = j;
                }
                continue;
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
                let here_string = c == '<' && chars.get(i + 1) == Some(&'<');
                // `>>`, `>|`, and the `<<<` of a here-string.
                while matches!(chars.get(i + 1), Some('>' | '|' | '<')) {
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
                    } else if here_string {
                        Pending::HereString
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
