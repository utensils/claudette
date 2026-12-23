//! C-like and scripting languages.

use super::*;

pub(super) fn code(tk: &mut Tk<'_>, lang: Lang) {
    match tk.st.mode {
        Mode::Normal => {}
        Mode::BlockComment if lang.block_comments() => tk.block_comment(lang == Lang::Rust),
        Mode::Str => {
            let (q, raw) = (tk.st.aux, tk.st.aux2 & 1 != 0);
            tk.string_body(lang, q, raw);
        }
        Mode::Triple if lang.triple_quotes() => tk.triple_body(),
        Mode::RawStr if lang == Lang::Rust => tk.raw_body(),
        Mode::NixIndented if lang == Lang::Nix => tk.nix_indented_body(),
        Mode::Heredoc if lang == Lang::Shell => heredoc_line(tk),
        _ => tk.st.reset_mode(),
    }
    let kws = keywords(lang);
    let mut pending = Pending::None;
    let mut line_start = tk.pos == 0;
    let mut heredoc = None;
    while tk.pos < tk.n() {
        let i = tk.pos;
        let b = tk.b[i];
        let nx = tk.at(i + 1);
        if is_ws(b) {
            tk.ws();
            continue;
        }
        let first = std::mem::replace(&mut line_start, false);
        let pend = std::mem::replace(&mut pending, Pending::None);

        // Comments and preprocessor lines.
        if b == b'/' && nx == b'/' && lang.slash_comments() {
            tk.comment_to_eol();
            break;
        }
        if b == b'/' && nx == b'*' && lang.block_comments() {
            tk.open_block_comment(lang == Lang::Rust);
            continue;
        }
        if b == b'#' {
            let prev = if i == 0 { b' ' } else { tk.at(i - 1) };
            let comment = match lang {
                Lang::Python | Lang::Nix => true,
                Lang::Shell => is_ws(prev) || matches!(prev, b';' | b'|' | b'&' | b'('),
                _ => false,
            };
            if comment {
                tk.comment_to_eol();
                break;
            }
            if first && matches!(lang, Lang::C | Lang::Generic) {
                preprocessor(tk);
                continue;
            }
        }
        if b == b'-' && nx == b'-' {
            let lua = lang == Lang::Generic
                && (i == 0 || is_ws(tk.at(i - 1)))
                && matches!(tk.at(i + 2), 0 | b' ' | b'\t' | b'[');
            if lang == Lang::Sql || lua {
                tk.comment_to_eol();
                break;
            }
        }

        if lang == Lang::Nix && nix_path(tk) {
            continue;
        }
        if lang == Lang::Shell && b == b'<' && nx == b'<' && tk.at(i + 2) != b'<' {
            heredoc = heredoc_start(tk).or(heredoc);
            continue;
        }
        if matches!(b, b'"' | b'\'' | b'`') && quote(tk, lang, false) {
            continue;
        }
        if b == b'$' && lang != Lang::TypeScript && dollar(tk, lang) {
            continue;
        }
        if b == b'@' {
            at_sign(tk, lang);
            continue;
        }
        if b.is_ascii_digit()
            || (b == b'.'
                && nx.is_ascii_digit()
                && !is_ident_cont(tk.prev_byte)
                && !matches!(tk.prev_byte, b')' | b']'))
        {
            let e = tk.number_end(i);
            tk.emit(e, Kind::Number);
            continue;
        }
        if is_ident_start(b) || (b == b'$' && lang == Lang::TypeScript) {
            pending = word(tk, lang, kws, pend);
            continue;
        }
        match b {
            b'(' | b')' | b'[' | b']' | b'{' | b'}' => tk.bracket(),
            b',' => tk.emit(i + 1, Kind::Delimiter),
            // Rust leaves `;` and `.` uncolored: Operator renders that way in Editor
            // and as punctuation in Markdown.
            b';' | b'.' if lang == Lang::Rust => tk.emit(i + 1, Kind::Operator),
            b';' | b'.' => tk.emit(i + 1, Kind::Delimiter),
            // Generics, but not the `>` of `->`.
            b'<' | b'>' if lang == Lang::Rust => tk.emit(i + 1, Kind::Delimiter),
            b'/' if lang == Lang::TypeScript && regex_allowed(tk) && regex(tk) => {}
            _ if is_op(b) => op_run(tk, lang),
            _ => tk.plain_char(),
        }
    }
    if let Some((hash, len)) = heredoc
        && tk.st.mode == Mode::Normal
    {
        tk.st.set(Mode::Heredoc, hash, len);
    }
}

/// 8-bit FNV-1a of a heredoc terminator (with its length, enough to make
/// an accidental early end vanishingly rare).
pub(super) fn heredoc_hash(word: &[u8]) -> u8 {
    let h = word.iter().fold(0x811c_9dc5_u32, |h, &c| {
        (h ^ u32::from(c)).wrapping_mul(0x0100_0193)
    });
    h.to_le_bytes()[0] ^ h.to_le_bytes()[3]
}

/// `<<WORD`, `<<-WORD`, `<<'WORD'`: emit it and return the terminator.
pub(super) fn heredoc_start(tk: &mut Tk<'_>) -> Option<(u8, u8)> {
    let i = tk.pos;
    let mut j = i + 2;
    if tk.at(j) == b'-' {
        j += 1;
    }
    tk.emit(j, Kind::Operator);
    let k = tk.skip_ws(j);
    let q = tk.at(k);
    let quoted = matches!(q, b'\'' | b'"');
    let ws = if quoted { k + 1 } else { k };
    if !(tk.at(ws).is_ascii_alphabetic() || tk.at(ws) == b'_') {
        return None;
    }
    let mut we = ws;
    while tk.at(we).is_ascii_alphanumeric() || tk.at(we) == b'_' {
        we += 1;
    }
    let len = u8::try_from(we - ws).ok().filter(|&l| l > 0)?;
    let hash = heredoc_hash(tk.b.get(ws..we)?);
    let end = if quoted && tk.at(we) == q { we + 1 } else { we };
    tk.ws();
    tk.emit(end, Kind::String);
    Some((hash, len))
}

/// One heredoc body line: String, ending the heredoc at its terminator.
pub(super) fn heredoc_line(tk: &mut Tk<'_>) {
    let word = tk.s.trim().as_bytes();
    let done = usize::from(tk.st.aux2) == word.len() && heredoc_hash(word) == tk.st.aux;
    let n = tk.n();
    tk.emit(n, Kind::String);
    if done {
        tk.st.reset_mode();
    }
}

/// A C/C#/Swift `#directive` at line start, plus an `<include>` path.
pub(super) fn preprocessor(tk: &mut Tk<'_>) {
    let j = tk.skip_ws(tk.pos + 1);
    let e = if is_ident_start(tk.at(j)) {
        tk.ident_end(j, |_, _| false)
    } else {
        j
    };
    let directive = tk.s.get(j..e).unwrap_or("");
    tk.emit(e.max(tk.pos + 1), Kind::Keyword);
    if matches!(directive, "include" | "import" | "include_next") {
        tk.ws();
        if tk.at(tk.pos) == b'<'
            && let Some(close) = tk.find_byte(tk.pos, b'>')
        {
            tk.emit(close + 1, Kind::String);
        }
    }
}

/// Nix `<nixpkgs>` and `./relative` / `~/home` paths → String.
pub(super) fn nix_path(tk: &mut Tk<'_>) -> bool {
    let i = tk.pos;
    let (b, nx) = (tk.at(i), tk.at(i + 1));
    let path_char =
        |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'/' | b'_' | b'-' | b'+');
    let mut j = i + 1;
    if b == b'<' && nx.is_ascii_alphabetic() {
        while path_char(tk.at(j)) {
            j += 1;
        }
        if tk.at(j) != b'>' {
            return false;
        }
        tk.emit(j + 1, Kind::String);
        return true;
    }
    let starts = (b == b'.' && (nx == b'/' || (nx == b'.' && tk.at(i + 2) == b'/')))
        || (b == b'~' && nx == b'/');
    if !starts {
        return false;
    }
    while path_char(tk.at(j)) {
        j += 1;
    }
    tk.emit(j, Kind::String);
    true
}

/// Handle a quote at `pos`. Returns false when the byte isn't a string
/// opener in `lang` (the caller then treats it as punctuation).
pub(super) fn quote(tk: &mut Tk<'_>, lang: Lang, raw: bool) -> bool {
    let i = tk.pos;
    let q = tk.at(i);
    match (lang, q) {
        (Lang::Rust, b'\'') => return rust_quote(tk),
        (Lang::Nix, b'\'') => {
            if tk.at(i + 1) != b'\'' {
                return false;
            }
            tk.emit(i + 2, Kind::String);
            tk.st.set(Mode::NixIndented, 0, 0);
            tk.nix_indented_body();
            return true;
        }
        (Lang::Rust | Lang::C | Lang::Python | Lang::Nix, b'`') => return false,
        _ => {}
    }
    if q != b'`' && lang.triple_quotes() && tk.at(i + 1) == q && tk.at(i + 2) == q {
        tk.open_triple(q, raw || (lang == Lang::Toml && q == b'\''));
        return true;
    }
    tk.emit(i + 1, Kind::String);
    tk.string_body(lang, q, raw);
    true
}

/// End of a Rust char literal whose `'` is at `q`, if it is one.
pub(super) fn rust_char_end(tk: &Tk<'_>, q: usize) -> Option<usize> {
    let c1 = tk.at(q + 1);
    if c1 == b'\\' {
        let mut k = q + 2;
        if k < tk.n() {
            k += tk.char_len(k);
        }
        let limit = (q + 14).min(tk.n());
        while k < limit {
            if tk.b[k] == b'\'' {
                return Some(k + 1);
            }
            k += 1;
        }
        return None;
    }
    if c1 == 0 || c1 == b'\'' {
        return None;
    }
    let l = tk.char_len(q + 1);
    (tk.at(q + 1 + l) == b'\'').then_some(q + 2 + l)
}

/// Rust `'`: char literal, lifetime, or stray quote.
pub(super) fn rust_quote(tk: &mut Tk<'_>) -> bool {
    let i = tk.pos;
    if rust_char_end(tk, i).is_some() {
        tk.emit(i + 1, Kind::String);
        tk.string_body(Lang::Rust, b'\'', false);
        // A char literal never spans lines.
        if tk.st.mode == Mode::Str {
            tk.st.reset_mode();
        }
        return true;
    }
    if is_ident_start(tk.at(i + 1)) {
        let e = tk.ident_end(i + 1, |_, _| false);
        tk.emit(e, Kind::Type);
        return true;
    }
    false
}

/// `$` outside strings: shell variables, PHP `$x`.
pub(super) fn dollar(tk: &mut Tk<'_>, lang: Lang) -> bool {
    let i = tk.pos;
    let e = match lang {
        Lang::Shell => tk.shell_var_end(i),
        Lang::Generic if is_ident_start(tk.at(i + 1)) => tk.ident_end(i + 1, |_, _| false),
        _ => return false,
    };
    if e <= i + 1 {
        return false;
    }
    tk.emit(e, Kind::Variable);
    true
}

/// `@`: decorators (Python/TS), annotations and ObjC directives, SQL vars.
pub(super) fn at_sign(tk: &mut Tk<'_>, lang: Lang) {
    let i = tk.pos;
    let nx = tk.at(i + 1);
    if is_ident_start(nx) {
        let kind = match lang {
            Lang::Python | Lang::TypeScript => Some(Kind::Function),
            Lang::Sql => Some(Kind::Variable),
            Lang::C | Lang::Generic => Some(Kind::Keyword),
            _ => None,
        };
        if let Some(kind) = kind {
            let e = tk.ident_end(i + 1, |_, _| false);
            tk.emit(e, kind);
            return;
        }
    }
    if lang == Lang::C && nx == b'"' {
        tk.emit(i + 1, Kind::String);
        quote(tk, lang, false);
        return;
    }
    tk.emit(i + 1, Kind::Operator);
}

/// An identifier or keyword at `pos`. Returns what the next identifier is
/// (after `fn`, `struct`…).
pub(super) fn word(tk: &mut Tk<'_>, lang: Lang, kws: &[&str], pend: Pending) -> Pending {
    let i = tk.pos;
    let j = tk.ident_end(i, |c, next| match lang {
        Lang::TypeScript => c == b'$',
        Lang::Shell | Lang::Nix => c == b'-' && is_ident_cont(next),
        _ => false,
    });
    let word = tk.s.get(i..j).unwrap_or("");
    let next = tk.at(j);

    match lang {
        Lang::Rust => {
            if matches!(word, "r" | "br" | "cr") && matches!(next, b'"' | b'#') {
                let mut k = j;
                while tk.at(k) == b'#' {
                    k += 1;
                }
                if tk.at(k) == b'"' {
                    let hashes = u8::try_from(k - j).unwrap_or(u8::MAX);
                    tk.emit(k + 1, Kind::String);
                    tk.st.set(Mode::RawStr, hashes, 0);
                    tk.raw_body();
                    return Pending::None;
                }
                if word == "r" && next == b'#' && is_ident_start(tk.at(j + 1)) {
                    let e = tk.ident_end(j + 1, |_, _| false);
                    tk.emit(e, Kind::Plain);
                    return Pending::None;
                }
            }
            if matches!(word, "b" | "c") && next == b'"' {
                tk.emit(j + 1, Kind::String);
                tk.string_body(Lang::Rust, b'"', false);
                return Pending::None;
            }
            if word == "b" && next == b'\'' && rust_char_end(tk, j).is_some() {
                tk.emit(j, Kind::String);
                rust_quote(tk);
                return Pending::None;
            }
            if next == b'!' && tk.at(j + 1) != b'=' {
                tk.emit(j + 1, Kind::Keyword);
                return Pending::None;
            }
        }
        Lang::Python
            if word.len() <= 2
                && word.bytes().all(|c| b"rRbBuUfF".contains(&c))
                && matches!(next, b'"' | b'\'') =>
        {
            let raw = word.bytes().any(|c| c == b'r' || c == b'R');
            tk.emit(j, Kind::String);
            quote(tk, lang, raw);
            return Pending::None;
        }
        Lang::C if matches!(word, "L" | "u" | "U" | "u8" | "R") && next == b'"' => {
            tk.emit(j, Kind::String);
            quote(tk, lang, false);
            return Pending::None;
        }
        Lang::Shell if next == b'=' && tk.at(j + 1) != b'=' && !word.contains('-') => {
            tk.emit(j, Kind::Variable);
            return Pending::None;
        }
        _ => {}
    }

    if is_kw(kws, word, lang == Lang::Sql) {
        tk.emit(j, Kind::Keyword);
        return match word {
            "fn" | "def" | "func" | "function" | "fun" => Pending::Func,
            "struct" | "enum" | "trait" | "class" | "interface" | "type" | "union" | "record"
            | "typealias" => Pending::Type,
            _ => Pending::None,
        };
    }

    let upper = word.as_bytes().first().is_some_and(u8::is_ascii_uppercase);
    let kind = match pend {
        Pending::Func => Kind::Function,
        Pending::Type => Kind::Type,
        Pending::None => {
            if lang == Lang::Nix {
                // An attribute path (`a.b-c.d = …`) marks every segment.
                let mut k = j;
                while tk.at(k) == b'.' && is_ident_start(tk.at(k + 1)) {
                    k = tk.ident_end(k + 1, |c, next| c == b'-' && is_ident_cont(next));
                }
                let k = tk.skip_ws(k);
                if tk.at(k) == b'=' && tk.at(k + 1) != b'=' {
                    Kind::Variable
                } else {
                    Kind::Plain
                }
            } else if lang == Lang::TypeScript && upper {
                Kind::Type
            } else if next == b'(' {
                Kind::Function
            } else if upper
                && matches!(
                    lang,
                    Lang::Rust | Lang::Go | Lang::C | Lang::Generic | Lang::Python
                )
            {
                Kind::Type
            } else {
                Kind::Plain
            }
        }
    };
    tk.emit(j, kind);
    Pending::None
}

pub(super) fn regex_allowed(tk: &Tk<'_>) -> bool {
    match tk.prev_kind {
        None | Some(Kind::Operator | Kind::Delimiter | Kind::Keyword) => true,
        Some(Kind::Bracket(_)) => matches!(tk.prev_byte, b'(' | b'[' | b'{'),
        _ => false,
    }
}

/// A JS regex literal at `pos`, if one closes on this line.
pub(super) fn regex(tk: &mut Tk<'_>) -> bool {
    let i = tk.pos;
    if matches!(tk.at(i + 1), b'/' | b'*' | 0) {
        return false;
    }
    let n = tk.n();
    let mut j = i + 1;
    let mut class = false;
    while j < n {
        match tk.b[j] {
            b'\\' => {
                j += 1;
                if j < n {
                    j += tk.char_len(j);
                }
                continue;
            }
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                j += 1;
                while tk.at(j).is_ascii_alphabetic() {
                    j += 1;
                }
                tk.emit(j, Kind::String);
                return true;
            }
            _ => {}
        }
        j += 1;
    }
    false
}

pub(super) fn op_run(tk: &mut Tk<'_>, lang: Lang) {
    let i = tk.pos;
    let mut j = i + 1;
    while is_op(tk.at(j)) {
        let (c, d) = (tk.at(j), tk.at(j + 1));
        if c == b'/'
            && ((d == b'/' && lang.slash_comments()) || (d == b'*' && lang.block_comments()))
        {
            break;
        }
        if c == b'-' && d == b'-' && lang == Lang::Sql {
            break;
        }
        j += 1;
    }
    tk.emit(j, Kind::Operator);
}
