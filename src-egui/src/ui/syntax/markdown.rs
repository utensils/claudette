//! Markdown.

use super::*;

pub(super) fn markdown(tk: &mut Tk<'_>) {
    match tk.st.mode {
        Mode::Fence => {
            md_fence_line(tk);
            return;
        }
        Mode::HtmlComment => {
            tk.html_comment_body();
            if tk.st.mode == Mode::HtmlComment {
                return;
            }
        }
        Mode::Normal => {}
        _ => tk.st.reset_mode(),
    }
    if tk.pos == 0 && md_block_start(tk) {
        return;
    }
    md_inline(tk);
}

pub(super) fn md_fence_line(tk: &mut Tk<'_>) {
    let q = tk.st.aux2;
    let need = usize::from(tk.st.aux).max(3);
    let i = tk.skip_ws(0);
    let mut j = i;
    while q != 0 && tk.at(j) == q {
        j += 1;
    }
    let closing = q != 0
        && i < 4
        && j - i >= need
        && tk.b.get(j..).is_some_and(|r| r.iter().all(|&c| is_ws(c)));
    let n = tk.n();
    if closing {
        tk.emit(n, Kind::String);
        tk.st.reset_mode();
    } else {
        tk.emit(n, Kind::Plain);
    }
}

/// Block-level prefixes. Returns true when the whole line was consumed.
pub(super) fn md_block_start(tk: &mut Tk<'_>) -> bool {
    let n = tk.n();
    tk.ws();
    let i = tk.pos;
    let indent = i;
    let b = tk.at(i);
    if matches!(b, b'`' | b'~') && indent < 4 {
        let mut j = i;
        while tk.at(j) == b {
            j += 1;
        }
        let len = j - i;
        if len >= 3 && (b == b'~' || !tk.b.get(j..).is_some_and(|r| r.contains(&b'`'))) {
            tk.emit(n, Kind::String);
            tk.st
                .set(Mode::Fence, u8::try_from(len).unwrap_or(u8::MAX), b);
            return true;
        }
    }
    if b == b'#' {
        let mut j = i;
        while tk.at(j) == b'#' {
            j += 1;
        }
        if j - i <= 6 && (j == n || is_ws(tk.at(j))) {
            // Color headings as Keyword while still emitting bracket tokens so
            // bracket-pair colorization matches Monaco on headings containing
            // `(...)`, `[...]`, or `{...}`.
            let mut k = i;
            let mut depth: u8 = 0;
            while k < n {
                match tk.b[k] {
                    b'(' | b'[' | b'{' => {
                        if k > tk.pos {
                            tk.emit(k, Kind::Keyword);
                        }
                        tk.emit(k + 1, Kind::Bracket(depth));
                        depth = depth.saturating_add(1);
                    }
                    b')' | b']' | b'}' => {
                        if k > tk.pos {
                            tk.emit(k, Kind::Keyword);
                        }
                        depth = depth.saturating_sub(1);
                        tk.emit(k + 1, Kind::Bracket(depth));
                    }
                    _ => {}
                }
                k += 1;
            }
            if tk.pos < n {
                tk.emit(n, Kind::Keyword);
            }
            return true;
        }
    }
    let rest = tk.b.get(i..).unwrap_or(&[]);
    let marks = rest
        .iter()
        .filter(|&&c| matches!(c, b'-' | b'*' | b'_' | b'='))
        .count();
    if marks >= 3
        && rest
            .iter()
            .all(|&c| matches!(c, b'-' | b'*' | b'_' | b'=') || is_ws(c))
    {
        tk.emit(n, Kind::Operator);
        return true;
    }
    if rest.first() == Some(&b'|')
        && rest.contains(&b'-')
        && rest
            .iter()
            .all(|&c| matches!(c, b'|' | b'-' | b':') || is_ws(c))
    {
        tk.emit(n, Kind::Operator);
        return true;
    }
    while tk.at(tk.pos) == b'>' {
        tk.emit(tk.pos + 1, Kind::Operator);
        tk.ws();
    }
    let i = tk.pos;
    let b = tk.at(i);
    let after = tk.at(i + 1);
    if matches!(b, b'-' | b'*' | b'+') && (is_ws(after) || i + 1 == n) {
        tk.emit(i + 1, Kind::Operator);
    } else if b.is_ascii_digit() {
        let mut j = i;
        while tk.at(j).is_ascii_digit() && j - i < 9 {
            j += 1;
        }
        if matches!(tk.at(j), b'.' | b')') && (is_ws(tk.at(j + 1)) || j + 1 == n) {
            tk.emit(j + 1, Kind::Operator);
        }
    }
    tk.ws();
    let i = tk.pos;
    if (tk.starts_with(i, b"[ ]") || tk.starts_with(i, b"[x]") || tk.starts_with(i, b"[X]"))
        && (is_ws(tk.at(i + 3)) || i + 3 == n)
    {
        tk.emit(i + 3, Kind::Keyword);
    }
    false
}

pub(super) fn md_special(b: u8) -> bool {
    matches!(b, b'`' | b'\\' | b'*' | b'_' | b'!' | b'[' | b'<' | b'|')
}

pub(super) fn md_inline(tk: &mut Tk<'_>) {
    let n = tk.n();
    while tk.pos < n {
        let i = tk.pos;
        let b = tk.b[i];
        match b {
            b'`' => {
                let r = run_len(tk, i, b'`');
                let mut k = i + r;
                let mut close = None;
                while k < n {
                    if tk.b[k] == b'`' {
                        let rl = run_len(tk, k, b'`');
                        if rl == r {
                            close = Some(k + r);
                            break;
                        }
                        k += rl;
                    } else {
                        k += 1;
                    }
                }
                match close {
                    // Monaco's Monarch Markdown grammar tags inline code as
                    // `variable.source` (`--syntax-variable`).
                    Some(e) => tk.emit(e, Kind::Variable),
                    None => tk.emit(i + r, Kind::Plain),
                }
            }
            b'\\' if tk.at(i + 1).is_ascii_punctuation() => tk.emit(i + 2, Kind::Escape),
            b'*' | b'_' => md_emphasis(tk),
            b'!' if tk.at(i + 1) == b'[' => md_link(tk, i + 1),
            b'[' => md_link(tk, i),
            b'<' => {
                if tk.starts_with(i, b"<!--") {
                    tk.emit(i + 4, Kind::Comment);
                    tk.html_comment_body();
                } else if (tk.at(i + 1).is_ascii_alphabetic() || tk.at(i + 1) == b'/')
                    && let Some(close) = tk.find_byte(i, b'>')
                {
                    let inner = tk.b.get(i + 1..close).unwrap_or(&[]);
                    let link = inner.starts_with(b"http://")
                        || inner.starts_with(b"https://")
                        || inner.starts_with(b"mailto:");
                    tk.emit(close + 1, if link { Kind::Function } else { Kind::Tag });
                } else {
                    tk.plain_char();
                }
            }
            b'|' => tk.emit(i + 1, Kind::Operator),
            _ => {
                let mut j = i + 1;
                while j < n && !md_special(tk.b[j]) {
                    j += 1;
                }
                tk.emit(j, Kind::Plain);
            }
        }
    }
}

pub(super) fn run_len(tk: &Tk<'_>, i: usize, c: u8) -> usize {
    let mut j = i;
    while tk.at(j) == c {
        j += 1;
    }
    j - i
}

/// `*em*`, `**strong**`, `_em_`, `__strong__` → Type.
pub(super) fn md_emphasis(tk: &mut Tk<'_>) {
    let n = tk.n();
    let i = tk.pos;
    let c = tk.b[i];
    let r = run_len(tk, i, c);
    let left_word = i > 0 && tk.at(i - 1).is_ascii_alphanumeric();
    if (c == b'_' && left_word) || i + r >= n || is_ws(tk.at(i + r)) {
        tk.emit(i + r, Kind::Plain);
        return;
    }
    let want = r.min(3);
    let mut k = i + r;
    while k < n {
        if tk.b[k] == c && !is_ws(tk.b[k - 1]) {
            let rl = run_len(tk, k, c);
            if rl >= want && !(c == b'_' && tk.at(k + rl).is_ascii_alphanumeric()) {
                tk.emit(k + want, Kind::Type);
                return;
            }
            k += rl;
        } else {
            k += 1;
        }
    }
    tk.emit(i + r, Kind::Plain);
}

/// `[text](url)`, `[text][ref]`, `![alt](src)`, `[ref]: url` → Function.
pub(super) fn md_link(tk: &mut Tk<'_>, open: usize) {
    if let Some(c) = tk.find_byte(open + 1, b']') {
        let end = match tk.at(c + 1) {
            b'(' => tk.find_byte(c + 2, b')').map(|p| p + 1),
            b'[' => tk.find_byte(c + 2, b']').map(|p| p + 1),
            b':' if tk.prev_kind.is_none() => Some(tk.n()),
            _ => None,
        };
        if let Some(e) = end {
            tk.emit(e, Kind::Function);
            return;
        }
    }
    tk.plain_char();
}
