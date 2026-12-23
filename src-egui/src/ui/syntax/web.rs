//! CSS/SCSS and HTML/XML/Vue/Svelte.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CssPhase {
    Selector,
    Prop,
    Value,
}

/// Guess whether the rest of the line from `from` is a selector or a
/// declaration by looking for the next `{`, `;` or `}`.
pub(super) fn css_phase(tk: &Tk<'_>, from: usize) -> CssPhase {
    let n = tk.n();
    let mut k = from;
    let mut colon = false;
    while k < n {
        match tk.b[k] {
            b'{' => return CssPhase::Selector,
            b';' | b'}' => return CssPhase::Prop,
            b':' => colon = true,
            q @ (b'"' | b'\'') => {
                k = tk.find_string_end(k, q, true);
                continue;
            }
            b'/' if tk.at(k + 1) == b'*' => break,
            _ => {}
        }
        k += 1;
    }
    if tk.st.depth > 0 && colon {
        CssPhase::Prop
    } else {
        CssPhase::Selector
    }
}

pub(super) fn css_ident_end(tk: &Tk<'_>, i: usize) -> usize {
    tk.ident_end(i, |c, _| c == b'-')
}

pub(super) fn css(tk: &mut Tk<'_>) {
    match tk.st.mode {
        Mode::Normal => {}
        Mode::BlockComment => tk.block_comment(false),
        _ => tk.st.reset_mode(),
    }
    let mut phase = css_phase(tk, tk.pos);
    while tk.pos < tk.n() {
        let i = tk.pos;
        let b = tk.b[i];
        let nx = tk.at(i + 1);
        if is_ws(b) {
            tk.ws();
            continue;
        }
        if b == b'/' && nx == b'*' {
            tk.open_block_comment(false);
            continue;
        }
        let prev = if i == 0 { b' ' } else { tk.at(i - 1) };
        if b == b'/' && nx == b'/' && (is_ws(prev) || matches!(prev, b';' | b'{' | b'}')) {
            tk.comment_to_eol();
            break;
        }
        match b {
            b'"' | b'\'' => {
                tk.emit(i + 1, Kind::String);
                tk.string_body(Lang::Css, b, false);
                continue;
            }
            b'{' | b'}' => {
                tk.bracket();
                phase = css_phase(tk, tk.pos);
                continue;
            }
            b';' => {
                tk.emit(i + 1, Kind::Delimiter);
                phase = css_phase(tk, tk.pos);
                continue;
            }
            b',' => {
                tk.emit(i + 1, Kind::Delimiter);
                continue;
            }
            b'@' if is_ident_start(nx) => {
                let e = css_ident_end(tk, i + 1);
                tk.emit(e, Kind::Keyword);
                phase = CssPhase::Value;
                continue;
            }
            _ => {}
        }
        match phase {
            CssPhase::Selector => match b {
                b'>' | b'+' | b'~' | b'=' => tk.emit(i + 1, Kind::Operator),
                b'(' | b')' | b'[' | b']' => tk.bracket(),
                _ => {
                    let n = tk.n();
                    let mut j = i;
                    while j < n {
                        let c = tk.b[j];
                        let stop = is_ws(c)
                            || matches!(
                                c,
                                b',' | b'{'
                                    | b'}'
                                    | b'['
                                    | b']'
                                    | b'('
                                    | b')'
                                    | b'>'
                                    | b'+'
                                    | b'~'
                                    | b'"'
                                    | b'\''
                                    | b';'
                                    | b'='
                            )
                            || (c == b'/' && matches!(tk.at(j + 1), b'*' | b'/'));
                        if stop {
                            break;
                        }
                        j += 1;
                    }
                    if j == i {
                        tk.plain_char();
                    } else {
                        tk.emit(j, Kind::Tag);
                    }
                }
            },
            CssPhase::Prop => {
                if b == b':' {
                    tk.emit(i + 1, Kind::Delimiter);
                    phase = CssPhase::Value;
                } else if (b == b'-' && nx == b'-') || b == b'$' {
                    let e = css_ident_end(tk, i + 1);
                    tk.emit(e, Kind::Variable);
                } else if is_ident_start(b) || b == b'-' {
                    let e = css_ident_end(tk, i);
                    tk.emit(e, Kind::Attribute);
                } else if matches!(b, b'(' | b')' | b'[' | b']') {
                    tk.bracket();
                } else {
                    tk.plain_char();
                }
            }
            CssPhase::Value => css_value(tk),
        }
    }
}

pub(super) fn css_value(tk: &mut Tk<'_>) {
    let i = tk.pos;
    let b = tk.b[i];
    let nx = tk.at(i + 1);
    if b == b'#' && nx.is_ascii_hexdigit() {
        let mut j = i + 1;
        while tk.at(j).is_ascii_alphanumeric() {
            j += 1;
        }
        tk.emit(j, Kind::Number);
    } else if b.is_ascii_digit()
        || (b == b'.' && nx.is_ascii_digit())
        || (b == b'-'
            && (nx.is_ascii_digit() || (nx == b'.' && tk.at(i + 2).is_ascii_digit()))
            && !is_ident_cont(tk.prev_byte))
    {
        let start = if b == b'-' { i + 1 } else { i };
        let mut e = tk.number_end(start);
        if tk.at(e) == b'%' {
            e += 1;
        }
        tk.emit(e, Kind::Number);
    } else if (b == b'-' && nx == b'-') || b == b'$' {
        let e = css_ident_end(tk, i + 1);
        tk.emit(e, Kind::Variable);
    } else if b == b'!' && nx.is_ascii_alphabetic() {
        let e = css_ident_end(tk, i + 1);
        tk.emit(e, Kind::Keyword);
    } else if is_ident_start(b) || (b == b'-' && is_ident_start(nx)) {
        let e = css_ident_end(tk, i);
        let is_url =
            tk.s.get(i..e)
                .is_some_and(|w| w.eq_ignore_ascii_case("url"));
        if tk.at(e) == b'(' {
            tk.emit(e, Kind::Function);
            if is_url && !matches!(tk.at(tk.skip_ws(e + 1)), b'"' | b'\'') {
                tk.bracket();
                let close = tk.find_byte(tk.pos, b')').unwrap_or(tk.n());
                tk.emit(close, Kind::String);
            }
        } else {
            tk.emit(e, Kind::Plain);
        }
    } else if matches!(b, b'(' | b')' | b'[' | b']') {
        tk.bracket();
    } else if b == b':' {
        tk.emit(i + 1, Kind::Delimiter);
    } else if is_op(b) {
        tk.emit(i + 1, Kind::Operator);
    } else {
        tk.plain_char();
    }
}

// ---------------------------------------------------------------------------
// HTML / XML / Vue / Svelte
// ---------------------------------------------------------------------------

pub(super) fn html(tk: &mut Tk<'_>) {
    while tk.pos < tk.n() {
        if tk.st.embed != Embed::None {
            html_embed(tk);
            continue;
        }
        match tk.st.mode {
            Mode::HtmlComment => tk.html_comment_body(),
            Mode::Tag => html_tag(tk),
            Mode::Normal => html_text(tk),
            _ => tk.st.reset_mode(),
        }
    }
}

/// A `<script>` or `<style>` body: tokenize up to the closing tag as
/// TypeScript or CSS, sharing this state's mode and bracket depth.
pub(super) fn html_embed(tk: &mut Tk<'_>) {
    let (needle, lang): (&[u8], Lang) = match tk.st.embed {
        Embed::Script => (b"</script", Lang::TypeScript),
        _ => (b"</style", Lang::Css),
    };
    let found = tk.find_ci(tk.pos, needle);
    let end = found.unwrap_or(tk.n());
    if end > tk.pos {
        let base = tk.pos;
        let mut sub = LineState {
            embed: Embed::None,
            ..tk.st
        };
        for sp in tokenize_line(tk.s.get(base..end).unwrap_or(""), lang, &mut sub) {
            tk.push(base + sp.start, base + sp.end, sp.kind);
        }
        tk.pos = end;
        tk.st = LineState {
            embed: tk.st.embed,
            ..sub
        };
    }
    if found.is_some() {
        tk.st.embed = Embed::None;
        tk.st.reset_mode();
    }
}

pub(super) fn html_text(tk: &mut Tk<'_>) {
    let i = tk.pos;
    let n = tk.n();
    let b = tk.b[i];
    let nx = tk.at(i + 1);
    if b == b'<' {
        if tk.starts_with(i, b"<!--") {
            tk.emit(i + 4, Kind::Comment);
            tk.html_comment_body();
            return;
        }
        if nx == b'!' || nx == b'?' {
            let e = tk.find_byte(i, b'>').map_or(n, |e| e + 1);
            tk.emit(e, Kind::Keyword);
            return;
        }
        let (closing, name_start) = if nx == b'/' {
            (true, i + 2)
        } else {
            (false, i + 1)
        };
        if tk.at(name_start).is_ascii_alphabetic() {
            tk.emit(name_start, Kind::Delimiter);
            let mut j = name_start;
            while tk.at(j).is_ascii_alphanumeric() || matches!(tk.at(j), b'-' | b':' | b'.' | b'_')
            {
                j += 1;
            }
            let name = tk.s.get(name_start..j).unwrap_or("");
            let embed = if closing {
                0
            } else if name.eq_ignore_ascii_case("script") {
                1
            } else if name.eq_ignore_ascii_case("style") {
                2
            } else {
                0
            };
            tk.emit(j, Kind::Tag);
            tk.st.set(Mode::Tag, embed, 0);
            return;
        }
    }
    if b == b'&' {
        let mut j = i + 1;
        while j < n && j < i + 12 && (tk.b[j].is_ascii_alphanumeric() || tk.b[j] == b'#') {
            j += 1;
        }
        if j > i + 1 && tk.at(j) == b';' {
            tk.emit(j + 1, Kind::Escape);
            return;
        }
    }
    let mut j = i + 1;
    while j < n && tk.b[j] != b'<' && tk.b[j] != b'&' {
        j += 1;
    }
    tk.emit(j, Kind::Plain);
}

/// Inside `<name …` until `>`: attribute names, `=`, values.
pub(super) fn html_tag(tk: &mut Tk<'_>) {
    let n = tk.n();
    let mut after_eq = false;
    while tk.pos < n {
        let i = tk.pos;
        let b = tk.b[i];
        if is_ws(b) {
            tk.ws();
            continue;
        }
        if b == b'>' || (b == b'/' && tk.at(i + 1) == b'>') {
            let self_closing = b == b'/';
            tk.emit(if self_closing { i + 2 } else { i + 1 }, Kind::Delimiter);
            let embed = tk.st.aux;
            tk.st.reset_mode();
            if !self_closing {
                tk.st.embed = match embed {
                    1 => Embed::Script,
                    2 => Embed::Style,
                    _ => Embed::None,
                };
            }
            return;
        }
        if b == b'"' || b == b'\'' {
            let e = tk.find_string_end(i, b, false);
            tk.emit(e, Kind::String);
            after_eq = false;
            continue;
        }
        if b == b'=' {
            tk.emit(i + 1, Kind::Operator);
            after_eq = true;
            continue;
        }
        let mut j = i;
        while j < n {
            let c = tk.b[j];
            if is_ws(c)
                || matches!(c, b'>' | b'=' | b'"' | b'\'')
                || (c == b'/' && tk.at(j + 1) == b'>')
            {
                break;
            }
            j += 1;
        }
        if j == i {
            tk.plain_char();
            continue;
        }
        tk.emit(
            j,
            if after_eq {
                Kind::String
            } else {
                Kind::Attribute
            },
        );
        after_eq = false;
    }
}
