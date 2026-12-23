//! A small reader and writer for `server.toml`'s fixed shape (`[server]`,
//! `[auth]`, `[[sessions]]`; string and integer values), used when the crate
//! is built without the `toml` feature (the egui shell, where the `toml`
//! crate would cost ~120 KB for this one file). It reads everything the
//! `toml` crate writes for [`ServerConfig`], plus comments, literal strings
//! and hand-edited spacing; `tests` checks both directions against the
//! `toml` crate. Unknown tables and keys are ignored, as serde does.

use super::auth::{AuthSection, ServerConfig, ServerSection, SessionEntry};

#[derive(Default)]
struct Fields {
    name: Option<String>,
    port: Option<u16>,
    bind: Option<String>,
    pairing_token: Option<String>,
}

#[derive(Default)]
struct Session {
    token: Option<String>,
    name: Option<String>,
    created_at: Option<String>,
    last_seen: Option<String>,
}

enum Table {
    TopLevel,
    Server,
    Auth,
    Session,
    Other,
}

enum Value {
    Str(String),
    Int(i64),
    Other,
}

fn err(line: usize, msg: &str) -> String {
    format!("server.toml line {line}: {msg}")
}

/// Drop a trailing `# comment` from a header line (no strings there).
fn strip_header_comment(line: &str) -> &str {
    line.split_once('#').map_or(line, |(l, _)| l)
}

fn parse_basic(s: &str, line: usize) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(w) if w.is_whitespace() => {
                // Line-ending backslash (multi-line basic strings): trim
                // the whitespace and newlines that follow.
                let rest = chars.as_str().trim_start();
                chars = rest.chars();
            }
            Some('b') => out.push('\u{8}'),
            Some('f') => out.push('\u{c}'),
            Some(u @ ('u' | 'U')) => {
                let n = if u == 'u' { 4 } else { 8 };
                let hex: String = chars.by_ref().take(n).collect();
                let ch = u32::from_str_radix(&hex, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or_else(|| err(line, "bad unicode escape"))?;
                out.push(ch);
            }
            _ => return Err(err(line, "bad escape")),
        }
    }
    Ok(out)
}

/// One value and whatever follows it on the line (which may only be a
/// comment). Strings: `"basic"`, `'literal'`, and the one-line forms of
/// `"""multi-line basic"""` and `'''multi-line literal'''`, which the `toml`
/// crate writes when a value contains quotes.
fn parse_value(raw: &str, line: usize) -> Result<Value, String> {
    let raw = raw.trim_start();
    let unterminated = || err(line, "unterminated (or multi-line) string");
    let (value, rest) = if let Some(body) = raw.strip_prefix("\'\'\'") {
        let body = body.strip_prefix('\n').unwrap_or(body);
        let end = closing_literal(body).ok_or_else(unterminated)?;
        (Value::Str(body[..end].to_string()), &body[end + 3..])
    } else if let Some(body) = raw.strip_prefix("\"\"\"") {
        let body = body.strip_prefix('\n').unwrap_or(body);
        let end = closing_quote(body, "\"\"\"").ok_or_else(unterminated)?;
        (
            Value::Str(parse_basic(&body[..end], line)?),
            &body[end + 3..],
        )
    } else if let Some(body) = raw.strip_prefix('\'') {
        let end = body.find('\'').ok_or_else(unterminated)?;
        (Value::Str(body[..end].to_string()), &body[end + 1..])
    } else if let Some(body) = raw.strip_prefix('"') {
        let end = closing_quote(body, "\"").ok_or_else(unterminated)?;
        (
            Value::Str(parse_basic(&body[..end], line)?),
            &body[end + 1..],
        )
    } else {
        let end = raw.find('#').unwrap_or(raw.len());
        let token = raw[..end].trim().replace('_', "");
        // Booleans, floats, dates, arrays: not part of this file.
        let v = token.parse::<i64>().map_or(Value::Other, Value::Int);
        (v, &raw[end..])
    };
    let rest = rest.trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err(err(line, "unexpected text after the value"));
    }
    Ok(value)
}

/// Byte offset of the closing `delim` in a basic string body. A triple
/// delimiter may be preceded by one or two quotes that belong to the content
/// (`"""say "hi""""`), so the close is the last three of a run of quotes.
fn closing_quote(body: &str, delim: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if body[i..].starts_with(delim) {
            return Some(i + run_extra(&body[i..], delim));
        }
    }
    None
}

/// Extra quotes (at most two) in the run starting here, for a triple delimiter.
fn run_extra(rest: &str, delim: &str) -> usize {
    if delim.len() < 3 {
        return 0;
    }
    let q = delim.as_bytes()[0];
    rest.bytes().take_while(|&b| b == q).count().min(5) - 3
}

/// Whether a value that opens with a triple delimiter has its closing one.
fn multiline_closed(value: &str, delim: &str) -> bool {
    let body = &value[3..];
    let body = body.strip_prefix('\n').unwrap_or(body);
    if delim == "'''" {
        closing_literal(body).is_some()
    } else {
        closing_quote(body, delim).is_some()
    }
}

/// Byte offset of the closing `'''` of a multi-line literal body.
fn closing_literal(body: &str) -> Option<usize> {
    body.find("'''").map(|i| i + run_extra(&body[i..], "'''"))
}

/// Net `[` minus `]` outside quoted strings and `#` comments, for skipping
/// multi-line arrays in ignored unknown tables.
fn bracket_depth(s: &str) -> i32 {
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut in_comment = false;
    for c in s.chars() {
        if in_comment {
            if c == '\n' {
                in_comment = false;
            }
            continue;
        }
        if in_double {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        match c {
            '#' => in_comment = true,
            '"' => in_double = true,
            '\'' => in_single = true,
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
    }
    depth
}

fn key_of(raw: &str) -> String {
    let k = raw.trim();
    k.strip_prefix('"')
        .and_then(|k| k.strip_suffix('"'))
        .or_else(|| k.strip_prefix('\'').and_then(|k| k.strip_suffix('\'')))
        .unwrap_or(k)
        .to_string()
}

fn want_str(v: Value, key: &str, line: usize) -> Result<String, String> {
    match v {
        Value::Str(s) => Ok(s),
        _ => Err(err(line, &format!("`{key}` must be a string"))),
    }
}

fn finish(session: Session) -> Result<SessionEntry, String> {
    let missing = |k: &str| format!("server.toml: a [[sessions]] entry is missing `{k}`");
    Ok(SessionEntry {
        token: session.token.ok_or_else(|| missing("token"))?,
        name: session.name.ok_or_else(|| missing("name"))?,
        created_at: session.created_at.ok_or_else(|| missing("created_at"))?,
        last_seen: session.last_seen.ok_or_else(|| missing("last_seen"))?,
    })
}

pub fn parse(text: &str) -> Result<ServerConfig, String> {
    let mut f = Fields::default();
    let mut sessions = Vec::new();
    let mut current: Option<Session> = None;
    let mut table = Table::TopLevel;
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let n = i + 1;
        let line = lines[i].trim();
        i += 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let header = strip_header_comment(line).trim();
        if let Some(name) = header.strip_prefix("[[").and_then(|l| l.strip_suffix("]]")) {
            if let Some(s) = current.take() {
                sessions.push(finish(s)?);
            }
            table = if key_of(name) == "sessions" {
                current = Some(Session::default());
                Table::Session
            } else {
                Table::Other
            };
            continue;
        }
        if let Some(name) = header.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            if let Some(s) = current.take() {
                sessions.push(finish(s)?);
            }
            table = match key_of(name).as_str() {
                "server" => Table::Server,
                "auth" => Table::Auth,
                _ => Table::Other,
            };
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| err(n, "expected `key = value`"))?;
        let key = key_of(key);
        // A multi-line string (`"""` or `'''`, as the `toml` crate writes
        // for values with newlines) continues until its closing delimiter.
        let mut value = value.to_string();
        let start = value.trim_start();
        let multi = if start.starts_with("\"\"\"") || start.starts_with("'''") {
            Some(&start[..3])
        } else {
            None
        };
        if let Some(delim) = multi.map(str::to_string) {
            while !multiline_closed(value.trim_start(), &delim) && i < lines.len() {
                value.push('\n');
                value.push_str(lines[i]);
                i += 1;
            }
        } else if matches!(table, Table::Other) && start.starts_with('[') {
            // Skip multi-line arrays in unknown tables so forward-compatible
            // sections don't fail parsing with `expected key = value`.
            while bracket_depth(&value) > 0 && i < lines.len() {
                value.push('\n');
                value.push_str(lines[i]);
                i += 1;
            }
            continue;
        }
        // Reject an unsupported inline `sessions = [...]` array at top level
        // rather than silently discarding paired sessions on startup rewrite.
        if matches!(table, Table::TopLevel) && key == "sessions" {
            let trimmed = value.split('#').next().unwrap_or("").trim();
            if trimmed == "[]" {
                continue;
            }
            return Err(err(
                n,
                "inline `sessions = [...]` is unsupported without the `toml` feature; use `[[sessions]]` tables",
            ));
        }
        let value = parse_value(&value, n)?;
        match (&table, key.as_str()) {
            (Table::Server, "name") => f.name = Some(want_str(value, "name", n)?),
            (Table::Server, "bind") => f.bind = Some(want_str(value, "bind", n)?),
            (Table::Server, "port") => match value {
                Value::Int(p) => {
                    f.port = Some(u16::try_from(p).map_err(|_| err(n, "port out of range"))?)
                }
                _ => return Err(err(n, "`port` must be an integer")),
            },
            (Table::Auth, "pairing_token") => {
                f.pairing_token = Some(want_str(value, "pairing_token", n)?)
            }
            (Table::Session, k) => {
                let s = current.get_or_insert_with(Session::default);
                let slot = match k {
                    "token" => &mut s.token,
                    "name" => &mut s.name,
                    "created_at" => &mut s.created_at,
                    "last_seen" => &mut s.last_seen,
                    _ => continue,
                };
                *slot = Some(want_str(value, k, n)?);
            }
            _ => {}
        }
    }
    if let Some(s) = current.take() {
        sessions.push(finish(s)?);
    }
    let missing = |k: &str| format!("server.toml: missing `{k}`");
    Ok(ServerConfig {
        server: ServerSection {
            name: f.name.ok_or_else(|| missing("server.name"))?,
            port: f.port.ok_or_else(|| missing("server.port"))?,
            bind: f.bind.ok_or_else(|| missing("server.bind"))?,
        },
        auth: AuthSection {
            pairing_token: f
                .pairing_token
                .ok_or_else(|| missing("auth.pairing_token"))?,
        },
        sessions,
    })
}

/// A TOML basic string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The same layout `toml::to_string_pretty` produces for this struct.
pub fn write(c: &ServerConfig) -> String {
    let mut out = format!(
        "[server]\nname = {}\nport = {}\nbind = {}\n\n[auth]\npairing_token = {}\n",
        quote(&c.server.name),
        c.server.port,
        quote(&c.server.bind),
        quote(&c.auth.pairing_token),
    );
    for s in &c.sessions {
        out.push_str(&format!(
            "\n[[sessions]]\ntoken = {}\nname = {}\ncreated_at = {}\nlast_seen = {}\n",
            quote(&s.token),
            quote(&s.name),
            quote(&s.created_at),
            quote(&s.last_seen),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ServerConfig {
        ServerConfig {
            server: ServerSection {
                name: "James's \"Mac\" \\ studio\tü".into(),
                port: 7683,
                bind: "0.0.0.0".into(),
            },
            auth: AuthSection {
                pairing_token: "abc-_DEF123".into(),
            },
            sessions: vec![
                SessionEntry {
                    token: "t1".into(),
                    name: "iPhone # 1".into(),
                    created_at: "2026-01-01T00:00:00Z".into(),
                    last_seen: "2026-01-02T00:00:00Z".into(),
                },
                SessionEntry {
                    token: "t2".into(),
                    name: "laptop".into(),
                    created_at: "c".into(),
                    last_seen: "l".into(),
                },
            ],
        }
    }

    fn same(a: &ServerConfig, b: &ServerConfig) {
        assert_eq!(a.server.name, b.server.name);
        assert_eq!(a.server.port, b.server.port);
        assert_eq!(a.server.bind, b.server.bind);
        assert_eq!(a.auth.pairing_token, b.auth.pairing_token);
        assert_eq!(a.sessions.len(), b.sessions.len());
        for (x, y) in a.sessions.iter().zip(&b.sessions) {
            assert_eq!(
                (&x.token, &x.name, &x.created_at, &x.last_seen),
                (&y.token, &y.name, &y.created_at, &y.last_seen)
            );
        }
    }

    #[test]
    fn round_trips_its_own_output() {
        same(&parse(&write(&sample())).unwrap(), &sample());
    }

    #[test]
    fn no_sessions_round_trips() {
        let mut c = sample();
        c.sessions.clear();
        let text = write(&c);
        assert!(!text.contains("sessions"));
        same(&parse(&text).unwrap(), &c);
    }

    /// Files written by the `toml` crate (the Tauri app and the standalone
    /// server) read the same, and the `toml` crate reads ours.
    #[cfg(feature = "toml")]
    #[test]
    fn matches_the_toml_crate_both_ways() {
        let theirs = toml::to_string_pretty(&sample()).unwrap();
        same(&parse(&theirs).unwrap(), &sample());
        let ours: ServerConfig = toml::from_str(&write(&sample())).unwrap();
        same(&ours, &sample());
    }

    #[test]
    fn reads_hand_edited_files() {
        let text = "# my server\n\n[server] # main\n  name='Studio'   # literal\nport = 7_700\nbind = \"127.0.0.1\"\nextra = true\n\n[auth]\npairing_token = \"x#y\" # comment\n\n[other]\nk = 1\n";
        let c = parse(text).unwrap();
        assert_eq!(c.server.name, "Studio");
        assert_eq!(c.server.port, 7700);
        assert_eq!(c.auth.pairing_token, "x#y");
        assert!(c.sessions.is_empty());
    }

    #[test]
    fn reports_missing_and_malformed_fields() {
        assert!(
            parse("[server]\nname = \"a\"\n")
                .unwrap_err()
                .contains("server.port")
        );
        assert!(parse("[server]\nport = \"x\"\n").is_err());
        assert!(parse("[server]\nport = 70000\n").is_err());
        assert!(parse("[server]\nname = \"open\n").is_err());
        let s = "[server]\nname = \"a\"\nport = 1\nbind = \"b\"\n[auth]\npairing_token = \"t\"\n[[sessions]]\ntoken = \"t\"\n";
        assert!(parse(s).unwrap_err().contains("name"));
    }

    #[test]
    fn reads_triple_quoted_one_line_strings() {
        let s = "[server]\nname = \'\'\'It's \"x\" # y\'\'\' # c\nport = 1\nbind = \"\"\"a\\\"b\"\"\"\n[auth]\npairing_token = \"t\"\n";
        let c = parse(s).unwrap();
        assert_eq!(c.server.name, "It's \"x\" # y");
        assert_eq!(c.server.bind, "a\"b");
        assert!(parse("[server]\nname = 'a' junk\n").is_err());
    }

    #[test]
    fn unicode_escapes_decode() {
        let s = "[server]\nname = \"\\u00FC\\U0001F600\"\nport = 1\nbind = \"b\"\n[auth]\npairing_token = \"t\"\n";
        assert_eq!(parse(s).unwrap().server.name, "ü😀");
    }

    const TRICKY: &[&str] = &[
        "Mom's \"iPad\"",
        r"C:\path\to\n",
        "line1\nline2\r\n\ttabbed",
        "it's",
        "trailing quote\"",
        "\"\"\"triple\"\"\"",
        "'''lit'''",
        "ends with backslash\\",
        "ü 😀 日本語",
        "ctrl\u{1}\u{7f}x",
        "a = b # not a comment",
        "[table]",
        "",
    ];

    fn with_name(name: &str) -> ServerConfig {
        let mut c = sample();
        c.server.name = name.into();
        c.server.bind = name.into();
        c.auth.pairing_token = name.into();
        c.sessions[0].name = name.into();
        c.sessions[1].token = name.into();
        c
    }

    #[test]
    fn tricky_strings_round_trip_through_our_writer() {
        for t in TRICKY {
            let c = with_name(t);
            let text = write(&c);
            same(
                &parse(&text).unwrap_or_else(|e| panic!("{t:?}: {e}\n{text}")),
                &c,
            );
        }
    }

    #[cfg(feature = "toml")]
    #[test]
    fn tricky_strings_agree_with_the_toml_crate() {
        for t in TRICKY {
            let c = with_name(t);
            let ours: ServerConfig = toml::from_str(&write(&c))
                .unwrap_or_else(|e| panic!("toml rejects our output for {t:?}: {e}"));
            same(&ours, &c);
            let theirs = toml::to_string_pretty(&c).unwrap();
            same(
                &parse(&theirs).unwrap_or_else(|e| panic!("{t:?}: {e}\n{theirs}")),
                &c,
            );
        }
    }

    #[test]
    fn rejects_non_empty_inline_sessions_array_and_allows_empty() {
        let with_inline = "\
sessions = [{ token = \"t1\", name = \"dev\", created_at = \"c\", last_seen = \"l\" }]

[server]
name = \"box\"
bind = \"0.0.0.0\"
port = 7683

[auth]
pairing_token = \"p\"
";
        assert!(parse(with_inline).is_err());

        let with_empty = "\
sessions = []

[server]
name = \"box\"
bind = \"0.0.0.0\"
port = 7683

[auth]
pairing_token = \"p\"
";
        assert!(parse(with_empty).unwrap().sessions.is_empty());
    }

    #[test]
    fn allows_sessions_key_and_multiline_arrays_in_unknown_tables() {
        let text = "\
[server]
name = \"box\"
bind = \"0.0.0.0\"
port = 7683

[auth]
pairing_token = \"p\"

[extra]
sessions = \"keep\"
items = [
  \"a\",
  \"b\",
]
";
        let cfg = parse(text).unwrap();
        assert_eq!(cfg.server.name, "box");
        assert!(cfg.sessions.is_empty());
    }
}
