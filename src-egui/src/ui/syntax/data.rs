//! Data formats: JSON, TOML, YAML.

use super::*;

pub(super) fn json(tk: &mut Tk<'_>) {
    match tk.st.mode {
        Mode::Normal => {}
        Mode::BlockComment => tk.block_comment(false),
        _ => tk.st.reset_mode(),
    }
    while tk.pos < tk.n() {
        let i = tk.pos;
        let b = tk.b[i];
        let nx = tk.at(i + 1);
        if is_ws(b) {
            tk.ws();
        } else if b == b'/' && nx == b'/' {
            tk.comment_to_eol();
        } else if b == b'/' && nx == b'*' {
            tk.open_block_comment(false);
        } else if b == b'"' || b == b'\'' {
            let e = tk.find_string_end(i, b, true);
            if tk.at(tk.skip_ws(e)) == b':' {
                tk.emit(e, Kind::Variable);
            } else {
                tk.emit(i + 1, Kind::String);
                tk.string_body(Lang::Json, b, false);
            }
        } else if b.is_ascii_digit() || (b == b'-' && nx.is_ascii_digit()) {
            let start = if b == b'-' { i + 1 } else { i };
            let e = tk.number_end(start);
            tk.emit(e, Kind::Number);
        } else if is_ident_start(b) {
            let e = tk.ident_end(i, |_, _| false);
            let kind = match tk.s.get(i..e).unwrap_or("") {
                "true" | "false" | "null" => Kind::Keyword,
                "NaN" | "Infinity" => Kind::Number,
                _ if tk.at(tk.skip_ws(e)) == b':' => Kind::Variable,
                _ => Kind::Plain,
            };
            tk.emit(e, kind);
        } else if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}') {
            tk.bracket();
        } else if matches!(b, b',' | b':') {
            tk.emit(i + 1, Kind::Delimiter);
        } else {
            tk.plain_char();
        }
    }
}

pub(super) fn toml(tk: &mut Tk<'_>) {
    match tk.st.mode {
        Mode::Normal => {}
        Mode::Triple => tk.triple_body(),
        _ => tk.st.reset_mode(),
    }
    let mut first = tk.pos == 0;
    while tk.pos < tk.n() {
        let i = tk.pos;
        let b = tk.b[i];
        let nx = tk.at(i + 1);
        if is_ws(b) {
            tk.ws();
            continue;
        }
        let is_first = std::mem::replace(&mut first, false);
        if b == b'#' {
            tk.comment_to_eol();
            break;
        }
        if b == b'[' && is_first && tk.st.depth == 0 {
            let end = if nx == b'[' {
                tk.find_sub(i + 2, b"]]").map(|k| k + 2)
            } else {
                tk.find_byte(i + 1, b']').map(|k| k + 1)
            };
            if let Some(e) = end {
                tk.emit(e, Kind::Type);
                continue;
            }
        }
        if b == b'"' || b == b'\'' {
            if nx == b && tk.at(i + 2) == b {
                tk.open_triple(b, b == b'\'');
                continue;
            }
            let e = tk.find_string_end(i, b, b == b'"');
            if tk.at(tk.skip_ws(e)) == b'=' || tk.at(e) == b'.' {
                tk.emit(e, Kind::Variable);
            } else {
                tk.emit(i + 1, Kind::String);
                tk.string_body(Lang::Toml, b, false);
            }
            continue;
        }
        if b.is_ascii_digit() || (matches!(b, b'+' | b'-') && nx.is_ascii_digit()) {
            let mut j = i + 1;
            while tk.at(j).is_ascii_alphanumeric()
                || matches!(tk.at(j), b'_' | b'.' | b':' | b'+' | b'-')
            {
                j += 1;
            }
            tk.emit(j, Kind::Number);
            continue;
        }
        if is_ident_start(b) || b == b'-' {
            let e = tk.ident_end(i, |c, _| c == b'-');
            let kind = match tk.s.get(i..e).unwrap_or("") {
                "true" | "false" => Kind::Keyword,
                "inf" | "nan" => Kind::Number,
                _ => Kind::Variable,
            };
            tk.emit(e, kind);
            continue;
        }
        match b {
            b'=' => tk.emit(i + 1, Kind::Operator),
            b'.' | b',' => tk.emit(i + 1, Kind::Delimiter),
            b'(' | b')' | b'[' | b']' | b'{' | b'}' => tk.bracket(),
            _ => tk.plain_char(),
        }
    }
}

pub(super) fn yaml(tk: &mut Tk<'_>) {
    let n = tk.n();
    let indent = tk.b.iter().take_while(|&&c| c == b' ').count();
    match tk.st.mode {
        Mode::YamlBlock => {
            if tk.b.iter().all(|&c| is_ws(c)) {
                tk.emit(n, Kind::Plain);
                return;
            }
            if indent > usize::from(tk.st.aux) {
                tk.emit(n, Kind::String);
                return;
            }
            tk.st.reset_mode();
        }
        Mode::Normal => {}
        _ => tk.st.reset_mode(),
    }
    if (tk.starts_with(0, b"---") || tk.starts_with(0, b"...")) && (n == 3 || is_ws(tk.at(3))) {
        tk.emit(3, Kind::Operator);
    }
    while tk.pos < n {
        let i = tk.pos;
        let b = tk.b[i];
        let nx = tk.at(i + 1);
        let flow = tk.st.depth > 0;
        if is_ws(b) {
            tk.ws();
            continue;
        }
        if b == b'#' && (i == 0 || is_ws(tk.at(i - 1))) {
            tk.comment_to_eol();
            break;
        }
        let value_pos = tk.prev_kind.is_none() || tk.prev_kind == Some(Kind::Operator);
        if b == b'-' && (is_ws(nx) || nx == 0) && (tk.prev_kind.is_none() || tk.prev_byte == b'-') {
            tk.emit(i + 1, Kind::Operator);
            continue;
        }
        if b == b'"' || b == b'\'' {
            let e = tk.find_string_end(i, b, b == b'"');
            let k = tk.skip_ws(e);
            if tk.at(k) == b':' && (is_ws(tk.at(k + 1)) || tk.at(k + 1) == 0 || flow) {
                tk.emit(e, Kind::Variable);
            } else {
                tk.emit(i + 1, Kind::String);
                tk.string_body(Lang::Yaml, b, false);
            }
            continue;
        }
        if matches!(b, b'[' | b']' | b'{' | b'}') {
            tk.bracket();
            continue;
        }
        if b == b',' && flow {
            tk.emit(i + 1, Kind::Delimiter);
            continue;
        }
        if b == b':' && (is_ws(nx) || nx == 0 || (flow && matches!(nx, b',' | b']' | b'}'))) {
            tk.emit(i + 1, Kind::Operator);
            continue;
        }
        if matches!(b, b'&' | b'*') && is_ident_cont(nx) {
            let mut j = i + 1;
            while j < n && !is_ws(tk.b[j]) && !matches!(tk.b[j], b',' | b'[' | b']' | b'{' | b'}') {
                j += 1;
            }
            tk.emit(j, Kind::Type);
            continue;
        }
        if b == b'!' {
            let mut j = i + 1;
            while j < n && !is_ws(tk.b[j]) {
                j += 1;
            }
            tk.emit(j, Kind::Keyword);
            continue;
        }
        if matches!(b, b'|' | b'>') && value_pos {
            let mut j = i + 1;
            while matches!(tk.at(j), b'-' | b'+' | b'0'..=b'9') {
                j += 1;
            }
            let k = tk.skip_ws(j);
            if k >= n || tk.at(k) == b'#' {
                tk.emit(j, Kind::Operator);
                tk.st
                    .set(Mode::YamlBlock, u8::try_from(indent).unwrap_or(u8::MAX), 0);
                continue;
            }
        }
        // Plain scalar (key or value).
        let mut j = i;
        while j < n {
            let c = tk.b[j];
            let d = tk.at(j + 1);
            if c == b':' && (is_ws(d) || d == 0 || (flow && matches!(d, b',' | b']' | b'}'))) {
                break;
            }
            if c == b'#' && j > i && is_ws(tk.b[j - 1]) {
                break;
            }
            if flow && matches!(c, b',' | b'[' | b']' | b'{' | b'}') {
                break;
            }
            j += 1;
        }
        if j == i {
            tk.plain_char();
            continue;
        }
        let mut e = j;
        while e > i + 1 && is_ws(tk.b[e - 1]) {
            e -= 1;
        }
        let kind = if tk.at(j) == b':' {
            Kind::Variable
        } else {
            yaml_scalar_kind(tk.s.get(i..e).unwrap_or(""))
        };
        tk.emit(e, kind);
    }
}

pub(super) fn yaml_scalar_kind(text: &str) -> Kind {
    const KW: [&str; 8] = ["true", "false", "yes", "no", "on", "off", "null", "~"];
    if KW.iter().any(|k| text.eq_ignore_ascii_case(k)) {
        return Kind::Keyword;
    }
    let b = text.as_bytes();
    let numeric_start = b.first().is_some_and(u8::is_ascii_digit)
        || (b.len() > 1 && matches!(b[0], b'+' | b'-' | b'.') && b[1].is_ascii_digit());
    if numeric_start
        && b.iter()
            .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'+' | b'-' | b':'))
    {
        return Kind::Number;
    }
    Kind::String
}
