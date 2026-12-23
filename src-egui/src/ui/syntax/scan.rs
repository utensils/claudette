//! Scanner core: the `Tk` cursor and shared lexing helpers.

use super::*;

pub(super) fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | 0x0b | 0x0c)
}

/// Non-ASCII bytes count as identifier characters, so identifier runs only
/// ever stop on ASCII bytes (char boundaries).
pub(super) fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

pub(super) fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

pub(super) fn is_op(b: u8) -> bool {
    matches!(
        b,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'='
            | b'<'
            | b'>'
            | b'!'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
            | b':'
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pending {
    None,
    Func,
    Type,
}

/// String-literal rules for one (language, quote) pair.
#[derive(Clone, Copy)]
pub(super) struct StrCfg {
    pub(super) escapes: bool,
    pub(super) multiline: bool,
    pub(super) shell_vars: bool,
    pub(super) doubled: bool,
}

pub(super) fn str_cfg(lang: Lang, quote: u8, raw: bool) -> StrCfg {
    let mut cfg = StrCfg {
        escapes: !raw,
        multiline: false,
        shell_vars: false,
        doubled: false,
    };
    match (lang, quote) {
        (Lang::Rust | Lang::Nix, _) => cfg.multiline = true,
        (Lang::TypeScript, b'`') => cfg.multiline = true,
        (Lang::Go, b'`') => {
            cfg.escapes = false;
            cfg.multiline = true;
        }
        (Lang::Shell, b'"') => {
            cfg.multiline = true;
            cfg.shell_vars = true;
        }
        (Lang::Shell, b'\'') => {
            cfg.escapes = false;
            cfg.multiline = true;
        }
        (Lang::Sql, q) => {
            cfg.escapes = false;
            cfg.doubled = true;
            cfg.multiline = q == b'\'';
        }
        (Lang::Yaml | Lang::Toml, b'\'') => {
            cfg.escapes = false;
            cfg.doubled = lang == Lang::Yaml;
        }
        (Lang::Html, _) => cfg.escapes = false,
        _ => {}
    }
    cfg
}

pub(super) struct Tk<'a> {
    pub(super) s: &'a str,
    pub(super) b: &'a [u8],
    pub(super) pos: usize,
    pub(super) out: Vec<Span>,
    pub(super) st: LineState,
    /// Kind and last byte of the last non-whitespace token on this line.
    pub(super) prev_kind: Option<Kind>,
    pub(super) prev_byte: u8,
}

impl<'a> Tk<'a> {
    pub(super) fn new(s: &'a str, st: LineState) -> Self {
        Self {
            s,
            b: s.as_bytes(),
            pos: 0,
            out: Vec::with_capacity(16),
            st,
            prev_kind: None,
            prev_byte: 0,
        }
    }

    pub(super) fn n(&self) -> usize {
        self.b.len()
    }

    /// Byte at `i`, or 0 past the end.
    pub(super) fn at(&self, i: usize) -> u8 {
        self.b.get(i).copied().unwrap_or(0)
    }

    pub(super) fn char_len(&self, i: usize) -> usize {
        let l = match self.at(i) {
            0xF0..=0xFF => 4,
            0xE0..=0xEF => 3,
            0xC0..=0xDF => 2,
            _ => 1,
        };
        l.min(self.n().saturating_sub(i)).max(1)
    }

    pub(super) fn starts_with(&self, i: usize, pat: &[u8]) -> bool {
        self.b.get(i..).is_some_and(|r| r.starts_with(pat))
    }

    pub(super) fn find_byte(&self, from: usize, byte: u8) -> Option<usize> {
        self.b
            .get(from..)?
            .iter()
            .position(|&c| c == byte)
            .map(|p| p + from)
    }

    pub(super) fn find_sub(&self, from: usize, pat: &[u8]) -> Option<usize> {
        self.b
            .get(from..)?
            .windows(pat.len())
            .position(|w| w == pat)
            .map(|p| p + from)
    }

    pub(super) fn find_ci(&self, from: usize, pat: &[u8]) -> Option<usize> {
        self.b
            .get(from..)?
            .windows(pat.len())
            .position(|w| w.eq_ignore_ascii_case(pat))
            .map(|p| p + from)
    }

    pub(super) fn skip_ws(&self, mut i: usize) -> usize {
        while is_ws(self.at(i)) {
            i += 1;
        }
        i
    }

    pub(super) fn push(&mut self, start: usize, end: usize, kind: Kind) {
        if end <= start {
            return;
        }
        if let Some(last) = self.out.last_mut()
            && last.kind == kind
            && last.end == start
        {
            last.end = end;
            return;
        }
        self.out.push(Span { start, end, kind });
    }

    /// Emit `pos..end` as `kind` and advance. `end` is clamped to the line
    /// and nudged forward onto a char boundary, so a scanner bug can never
    /// produce a span that panics when sliced.
    pub(super) fn emit(&mut self, end: usize, kind: Kind) {
        let mut end = end.min(self.n());
        while !self.s.is_char_boundary(end) {
            end += 1;
        }
        if end <= self.pos {
            return;
        }
        self.push(self.pos, end, kind);
        self.prev_kind = Some(kind);
        self.prev_byte = self.b[end - 1];
        self.pos = end;
    }

    /// Emit a whitespace run as Plain without touching `prev_*`.
    pub(super) fn ws(&mut self) {
        let end = self.skip_ws(self.pos);
        self.push(self.pos, end, Kind::Plain);
        self.pos = end;
    }

    pub(super) fn plain_char(&mut self) {
        let e = self.pos + self.char_len(self.pos);
        self.emit(e, Kind::Plain);
    }

    pub(super) fn bracket(&mut self) {
        let open = matches!(self.at(self.pos), b'(' | b'[' | b'{');
        let d = &mut self.st.depth;
        let kind = if open {
            let k = Kind::Bracket(*d);
            *d = d.saturating_add(1);
            k
        } else {
            *d = d.saturating_sub(1);
            Kind::Bracket(*d)
        };
        self.emit(self.pos + 1, kind);
    }

    pub(super) fn comment_to_eol(&mut self) {
        let n = self.n();
        self.emit(n, Kind::Comment);
    }

    /// End (exclusive) of the escape sequence whose backslash is at `i`.
    pub(super) fn escape_end(&self, i: usize) -> usize {
        let j = i + 1;
        if j >= self.n() {
            return self.n();
        }
        let c = self.b[j];
        let mut k = j + self.char_len(j);
        let take_hex = |mut k: usize, max: usize| {
            let start = k;
            while k - start < max && self.at(k).is_ascii_hexdigit() {
                k += 1;
            }
            k
        };
        match c {
            b'x' => k = take_hex(k, 2),
            b'u' if self.at(k) == b'{' => {
                if let Some(close) = self.find_byte(k, b'}')
                    && close - k <= 8
                {
                    k = close + 1;
                }
            }
            b'u' => k = take_hex(k, 4),
            b'U' => k = take_hex(k, 8),
            b'0'..=b'7' => {
                let start = k;
                while k - start < 2 && matches!(self.at(k), b'0'..=b'7') {
                    k += 1;
                }
            }
            _ => {}
        }
        k
    }

    /// End (exclusive) of the quoted string opening at `i`, or the line end.
    pub(super) fn find_string_end(&self, i: usize, quote: u8, escapes: bool) -> usize {
        let n = self.n();
        let mut j = i + 1;
        while j < n {
            let c = self.b[j];
            if escapes && c == b'\\' {
                j += 1;
                if j < n {
                    j += self.char_len(j);
                }
                continue;
            }
            if c == quote {
                return j + 1;
            }
            j += 1;
        }
        n
    }

    /// Scan a string body from `pos` (just past the opening quote) through
    /// the closing quote, emitting String / Escape / Variable pieces. Leaves
    /// `Mode::Str` set when the string continues onto the next line.
    pub(super) fn string_body(&mut self, lang: Lang, quote: u8, raw: bool) {
        let cfg = str_cfg(lang, quote, raw);
        let n = self.n();
        let mut i = self.pos;
        let mut continued = false;
        while i < n {
            let c = self.b[i];
            if cfg.escapes && c == b'\\' {
                self.emit(i, Kind::String);
                let e = self.escape_end(i);
                continued = e >= n && i + 1 >= n;
                self.emit(e, Kind::Escape);
                i = self.pos;
                continue;
            }
            if c == quote {
                if cfg.doubled && self.at(i + 1) == quote {
                    i += 2;
                    continue;
                }
                self.emit(i + 1, Kind::String);
                self.st.reset_mode();
                return;
            }
            if cfg.shell_vars && c == b'$' {
                let e = self.shell_var_end(i);
                if e > i + 1 {
                    self.emit(i, Kind::String);
                    self.emit(e, Kind::Variable);
                    i = self.pos;
                    continue;
                }
            }
            i += 1;
        }
        self.emit(n, Kind::String);
        if cfg.multiline || continued {
            self.st.set(Mode::Str, quote, u8::from(raw));
        } else {
            self.st.reset_mode();
        }
    }

    /// Body of a `"""` / `'''` string; `Mode::Triple` holds quote and raw flag.
    pub(super) fn triple_body(&mut self) {
        let quote = self.st.aux;
        let escapes = self.st.aux2 & 1 == 0;
        let n = self.n();
        let mut i = self.pos;
        while i < n {
            let c = self.b[i];
            if escapes && c == b'\\' {
                self.emit(i, Kind::String);
                let e = self.escape_end(i);
                self.emit(e, Kind::Escape);
                i = self.pos;
                continue;
            }
            if c == quote && self.at(i + 1) == quote && self.at(i + 2) == quote {
                self.emit(i + 3, Kind::String);
                self.st.reset_mode();
                return;
            }
            i += 1;
        }
        self.emit(n, Kind::String);
    }

    pub(super) fn open_triple(&mut self, quote: u8, raw: bool) {
        self.emit(self.pos + 3, Kind::String);
        self.st.set(Mode::Triple, quote, u8::from(raw));
        self.triple_body();
    }

    /// Body of a Rust raw string; `Mode::RawStr` holds the `#` count.
    pub(super) fn raw_body(&mut self) {
        let hashes = usize::from(self.st.aux);
        let n = self.n();
        let mut i = self.pos;
        while i < n {
            if self.b[i] == b'"' && (1..=hashes).all(|h| self.at(i + h) == b'#') {
                self.emit(i + 1 + hashes, Kind::String);
                self.st.reset_mode();
                return;
            }
            i += 1;
        }
        self.emit(n, Kind::String);
    }

    /// Body of a Nix `''…''` string (`'''`, `''$` and `''\x` are escapes).
    pub(super) fn nix_indented_body(&mut self) {
        let n = self.n();
        let mut i = self.pos;
        while i < n {
            if self.b[i] == b'\'' && self.at(i + 1) == b'\'' {
                match self.at(i + 2) {
                    b'\'' | b'$' => {
                        i += 3;
                        continue;
                    }
                    b'\\' => {
                        i += 3;
                        if i < n {
                            i += self.char_len(i);
                        }
                        continue;
                    }
                    _ => {
                        self.emit(i + 2, Kind::String);
                        self.st.reset_mode();
                        return;
                    }
                }
            }
            i += 1;
        }
        self.emit(n, Kind::String);
    }

    pub(super) fn open_block_comment(&mut self, nested: bool) {
        self.emit(self.pos + 2, Kind::Comment);
        self.st.set(Mode::BlockComment, 1, 0);
        self.block_comment(nested);
    }

    /// Body of a `/* */` comment; `Mode::BlockComment` holds the depth.
    pub(super) fn block_comment(&mut self, nested: bool) {
        let n = self.n();
        let mut depth = self.st.aux.max(1);
        let mut i = self.pos;
        while i < n {
            if self.b[i] == b'*' && self.at(i + 1) == b'/' {
                i += 2;
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if nested && self.b[i] == b'/' && self.at(i + 1) == b'*' {
                i += 2;
                depth = depth.saturating_add(1);
            } else {
                i += 1;
            }
        }
        self.emit(i, Kind::Comment);
        if depth == 0 {
            self.st.reset_mode();
        } else {
            self.st.set(Mode::BlockComment, depth, 0);
        }
    }

    /// Body of an `<!-- -->` comment from `pos`.
    pub(super) fn html_comment_body(&mut self) {
        match self.find_sub(self.pos, b"-->") {
            Some(k) => {
                self.emit(k + 3, Kind::Comment);
                self.st.reset_mode();
            }
            None => {
                self.comment_to_eol();
                self.st.set(Mode::HtmlComment, 0, 0);
            }
        }
    }

    /// End of a shell `$VAR` / `${VAR}` / `$1` / `$@` at `i`; `i + 1` if none.
    pub(super) fn shell_var_end(&self, i: usize) -> usize {
        let nx = self.at(i + 1);
        if nx == b'{' {
            return self.find_byte(i + 2, b'}').map_or(self.n(), |e| e + 1);
        }
        if nx.is_ascii_alphabetic() || nx == b'_' {
            let mut j = i + 2;
            while self.at(j).is_ascii_alphanumeric() || self.at(j) == b'_' {
                j += 1;
            }
            return j;
        }
        if nx.is_ascii_digit() || matches!(nx, b'@' | b'*' | b'#' | b'?' | b'$' | b'!' | b'-') {
            return i + 2;
        }
        i + 1
    }

    /// End of a numeric literal starting at `i` (digit or `.digit`).
    pub(super) fn number_end(&self, i: usize) -> usize {
        let mut j = i;
        let radix = if self.at(j) == b'0' {
            match self.at(j + 1) {
                b'x' | b'X' => 16,
                b'b' | b'B' | b'o' | b'O' => 8,
                _ => 10,
            }
        } else {
            10
        };
        if radix == 16 {
            j += 2;
            while self.at(j).is_ascii_hexdigit() || self.at(j) == b'_' {
                j += 1;
            }
        } else if radix == 8 {
            j += 2;
            while self.at(j).is_ascii_digit() || self.at(j) == b'_' {
                j += 1;
            }
        } else {
            while self.at(j).is_ascii_digit() || self.at(j) == b'_' {
                j += 1;
            }
            if self.at(j) == b'.' && self.at(j + 1).is_ascii_digit() {
                j += 1;
                while self.at(j).is_ascii_digit() || self.at(j) == b'_' {
                    j += 1;
                }
            } else if self.at(j) == b'.'
                && j > i
                && !matches!(self.at(j + 1), b'.')
                && !is_ident_start(self.at(j + 1))
            {
                j += 1;
            }
            if matches!(self.at(j), b'e' | b'E') {
                let mut k = j + 1;
                if matches!(self.at(k), b'+' | b'-') {
                    k += 1;
                }
                if self.at(k).is_ascii_digit() {
                    j = k;
                    while self.at(j).is_ascii_digit() || self.at(j) == b'_' {
                        j += 1;
                    }
                }
            }
        }
        // Suffix: `u32`, `f64`, `n`, `L`, `px`…
        while self.at(j).is_ascii_alphanumeric() || self.at(j) == b'_' {
            j += 1;
        }
        j.max(i + 1)
    }

    pub(super) fn ident_end(&self, i: usize, extra: impl Fn(u8, u8) -> bool) -> usize {
        let mut j = i + 1;
        loop {
            let c = self.at(j);
            if is_ident_cont(c) || (c != 0 && extra(c, self.at(j + 1))) {
                j += 1;
            } else {
                return j;
            }
        }
    }
}
