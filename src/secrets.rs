//! A small secret detector for text about to be stored or shared (D9 of the
//! rich blocks effort): known token formats, plus exact matches of values
//! from a workspace's `.env*` files. No entropy guessing and no new
//! dependency.
//!
//! **Never leaks what it found.** A [`SecretFinding`] carries the kind and
//! the line, nothing else, and [`EnvValues`] neither prints nor clones its
//! values. Callers must not log, echo or slice the text around a finding.

use std::path::Path;

/// What kind of secret a finding looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    /// `AKIA…` / `ASIA…` access key id.
    AwsAccessKeyId,
    /// A 40-character secret access key next to its label.
    AwsSecretAccessKey,
    /// `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` and `github_pat_` tokens.
    GithubToken,
    /// Anthropic, OpenAI and other `sk-` style API keys.
    SkApiKey,
    /// `xox?-` tokens and incoming-webhook URLs.
    SlackToken,
    /// A PEM `-----BEGIN … PRIVATE KEY-----` block.
    PrivateKey,
    /// A JWT-shaped bearer token (`eyJ….eyJ….sig`).
    Jwt,
    /// A value from one of the workspace's `.env*` files.
    EnvValue,
}

impl SecretKind {
    /// Stable machine-readable name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AwsAccessKeyId => "aws_access_key_id",
            Self::AwsSecretAccessKey => "aws_secret_access_key",
            Self::GithubToken => "github_token",
            Self::SkApiKey => "sk_api_key",
            Self::SlackToken => "slack_token",
            Self::PrivateKey => "private_key",
            Self::Jwt => "jwt",
            Self::EnvValue => "env_value",
        }
    }

    /// For messages: "an AWS access key id".
    pub fn describe(self) -> &'static str {
        match self {
            Self::AwsAccessKeyId => "an AWS access key id",
            Self::AwsSecretAccessKey => "an AWS secret access key",
            Self::GithubToken => "a GitHub token",
            Self::SkApiKey => "an API key (sk-…)",
            Self::SlackToken => "a Slack token",
            Self::PrivateKey => "a private key",
            Self::Jwt => "a JWT bearer token",
            Self::EnvValue => "a value from the workspace's .env files",
        }
    }
}

/// Where a secret was found: its kind and 1-based line. Holds no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretFinding {
    pub kind: SecretKind,
    pub line: u32,
}

/// Shortest `.env*` value that counts as a secret.
pub const MIN_ENV_VALUE_CHARS: usize = 8;
/// Bytes read from one `.env*` file; the rest is ignored.
const MAX_ENV_FILE_BYTES: u64 = 256 * 1024;
/// `.env*` files read from one folder.
const MAX_ENV_FILES: usize = 32;

/// Values from a workspace's `.env*` files. Deliberately neither `Debug`
/// nor `Clone`, so the values cannot reach a log line by accident.
#[derive(Default)]
pub struct EnvValues {
    values: Vec<String>,
}

impl EnvValues {
    /// No values (a write with no workspace).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Values of every regular file named `.env*` directly in `root` (never
    /// below it). Unreadable files are skipped silently: nothing about them
    /// is logged.
    pub fn load(root: &Path) -> Self {
        let mut values = Vec::new();
        let Ok(dir) = std::fs::read_dir(root) else {
            return Self::default();
        };
        let mut names: Vec<_> = dir
            .filter_map(Result::ok)
            .filter(|e| is_env_file_name(&e.file_name().to_string_lossy()))
            .collect();
        names.sort_by_key(|e| e.file_name());
        for entry in names.into_iter().take(MAX_ENV_FILES) {
            let path = entry.path();
            // Follows a symlink; a directory (a virtualenv named `.env`) is
            // skipped.
            if !std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else {
                continue;
            };
            let mut text = Vec::new();
            use std::io::Read;
            if file
                .take(MAX_ENV_FILE_BYTES)
                .read_to_end(&mut text)
                .is_err()
            {
                continue;
            }
            parse_env_into(&String::from_utf8_lossy(&text), &mut values);
        }
        values.sort();
        values.dedup();
        Self { values }
    }

    /// Values parsed from `.env` text, for tests.
    #[cfg(test)]
    pub(crate) fn from_text(text: &str) -> Self {
        let mut values = Vec::new();
        parse_env_into(text, &mut values);
        Self { values }
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }
}

/// `KEY=VALUE` lines, with an optional `export `, quotes stripped and an
/// unquoted value's ` #` comment dropped. Values shorter than
/// [`MIN_ENV_VALUE_CHARS`] are not kept.
fn parse_env_into(text: &str, out: &mut Vec<String>) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
        {
            continue;
        }
        let value = value.trim();
        let value = match value.chars().next() {
            Some(q @ ('"' | '\'' | '`')) => match value[1..].find(q) {
                Some(end) => &value[1..1 + end],
                None => &value[1..],
            },
            _ => match value.find(" #") {
                Some(p) => value[..p].trim_end(),
                None => value,
            },
        };
        if counts_as_secret(key, value) {
            out.push(value.to_string());
        }
    }
}

/// Name segments that mark a `.env*` file as an example, not real values
/// (D24): `.env.example`, `.env-sample`, `.env.dist`, ...
const EXAMPLE_SEGMENTS: [&str; 5] = ["example", "sample", "template", "dist", "defaults"];

/// A `.env*` file whose values are read: `.env`, `.env.local`, `.envrc`,
/// but not `.env.example` and the like.
pub fn is_env_file_name(name: &str) -> bool {
    // Case-insensitive: `.ENV` and `.Env` are the same file on the default
    // macOS and Windows file systems.
    let lower = name.to_ascii_lowercase();
    lower.starts_with(".env")
        && !lower
            .split(['.', '-', '_'])
            .any(|seg| EXAMPLE_SEGMENTS.contains(&seg))
}

/// Parts of a key name that mark its value as secret (D24).
const SECRET_KEY_PARTS: [&str; 12] = [
    "KEY",
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "PASS",
    "PWD",
    "CREDENTIAL",
    "AUTH",
    "PRIVATE",
    "SIGNATURE",
    "DSN",
];

/// Shortest value under a neutral key name that counts (D24).
pub const MIN_NEUTRAL_ENV_VALUE_CHARS: usize = 20;

/// Whether a `.env` value is matched against documents (D24): at least
/// [`MIN_ENV_VALUE_CHARS`] characters, and either under a secret-looking
/// key (or a URL with `user:password@`), or at least
/// [`MIN_NEUTRAL_ENV_VALUE_CHARS`] characters and not a plain path, plain
/// URL, boolean, number or single lower-case word. So `NODE_ENV=production`
/// never refuses a document that says "production".
fn counts_as_secret(key: &str, value: &str) -> bool {
    let n = value.chars().count();
    if n < MIN_ENV_VALUE_CHARS {
        return false;
    }
    let upper = key.to_ascii_uppercase();
    if SECRET_KEY_PARTS.iter().any(|p| upper.contains(p)) || url_with_password(value) {
        return true;
    }
    n >= MIN_NEUTRAL_ENV_VALUE_CHARS
        && !is_plain_path(value)
        && !is_plain_url(value)
        && !matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off"
        )
        && value.parse::<f64>().is_err()
        && !value.chars().all(|c| c.is_ascii_lowercase())
}

/// The authority part of `scheme://authority/...`, if `value` is a URL.
fn url_authority(value: &str) -> Option<&str> {
    let (scheme, rest) = value.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return None;
    }
    Some(rest.split(['/', '?', '#']).next().unwrap_or(""))
}

/// `scheme://user:password@host...`.
fn url_with_password(value: &str) -> bool {
    url_authority(value)
        .and_then(|a| a.rsplit_once('@'))
        .is_some_and(|(userinfo, _)| userinfo.contains(':'))
}

/// A URL with no credentials in it.
fn is_plain_url(value: &str) -> bool {
    url_authority(value).is_some_and(|a| !a.contains('@')) && !value.contains(char::is_whitespace)
}

/// An absolute, home- or dot-relative path with only path characters.
fn is_plain_path(value: &str) -> bool {
    let b = value.as_bytes();
    let rooted = value.starts_with('/')
        || value.starts_with("./")
        || value.starts_with("../")
        || value.starts_with("~/")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'));
    rooted
        && value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | '~' | ':')
        })
}

/// The first secret in `text` (by position), with the 1-based line it
/// starts on.
pub fn find(text: &str, env: &EnvValues) -> Option<SecretFinding> {
    let (offset, kind) = first_match(text, env)?;
    Some(SecretFinding {
        kind,
        line: line_at(text, offset),
    })
}

/// 1-based line of byte `offset` in `text`.
pub fn line_at(text: &str, offset: usize) -> u32 {
    let end = offset.min(text.len());
    1 + text.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u32
}

fn first_match(text: &str, env: &EnvValues) -> Option<(usize, SecretKind)> {
    let b = text.as_bytes();
    let mut best: Option<(usize, SecretKind)> = None;
    let mut consider = |found: Option<usize>, kind: SecretKind| {
        if let Some(at) = found
            && best.is_none_or(|(b, _)| at < b)
        {
            best = Some((at, kind));
        }
    };
    consider(aws_access_key_id(b), SecretKind::AwsAccessKeyId);
    consider(aws_secret_access_key(b), SecretKind::AwsSecretAccessKey);
    consider(github_token(b), SecretKind::GithubToken);
    consider(sk_key(b), SecretKind::SkApiKey);
    consider(slack_token(b), SecretKind::SlackToken);
    consider(private_key(b), SecretKind::PrivateKey);
    consider(jwt(b), SecretKind::Jwt);
    consider(
        env.values
            .iter()
            .filter_map(|v| text.find(v.as_str()))
            .min(),
        SecretKind::EnvValue,
    );
    best
}

fn is_alnum(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

/// No letter or digit right before `at`.
fn starts_word(b: &[u8], at: usize) -> bool {
    at == 0 || !is_alnum(b[at - 1])
}

/// No letter or digit at `at`.
fn ends_word(b: &[u8], at: usize) -> bool {
    at >= b.len() || !is_alnum(b[at])
}

/// Length of the run of bytes matching `ok` from `from`.
fn run(b: &[u8], from: usize, ok: impl Fn(u8) -> bool) -> usize {
    b.get(from..)
        .map_or(0, |s| s.iter().take_while(|&&c| ok(c)).count())
}

/// [`run`], counting at most `max` bytes, so a check costs O(`max`) however
/// long the run is.
fn run_max(b: &[u8], from: usize, max: usize, ok: impl Fn(u8) -> bool) -> usize {
    b.get(from..)
        .map_or(0, |s| s.iter().take(max).take_while(|&&c| ok(c)).count())
}

/// Every start offset of `needle` in `b`.
fn occurrences<'a>(b: &'a [u8], needle: &'a [u8]) -> impl Iterator<Item = usize> + 'a {
    let mut from = 0;
    std::iter::from_fn(move || {
        while from + needle.len() <= b.len() {
            let at = from;
            from += 1;
            if &b[at..at + needle.len()] == needle {
                return Some(at);
            }
        }
        None
    })
}

fn first_of(
    b: &[u8],
    prefixes: &[&[u8]],
    body: impl Fn(&[u8], usize, &[u8]) -> bool,
) -> Option<usize> {
    prefixes
        .iter()
        .filter_map(|p| occurrences(b, p).find(|&at| body(b, at, p)))
        .min()
}

/// `AKIA` or `ASIA` plus exactly 16 upper-case letters or digits. AWS's
/// documentation examples end in `EXAMPLE` and are not keys.
fn aws_access_key_id(b: &[u8]) -> Option<usize> {
    first_of(b, &[b"AKIA", b"ASIA"], |b, at, p| {
        let body = at + p.len();
        starts_word(b, at)
            && run_max(b, body, 17, |c| {
                c.is_ascii_uppercase() || c.is_ascii_digit()
            }) == 16
            && ends_word(b, body + 16)
            && !b[body..body + 16].ends_with(b"EXAMPLE")
    })
}

/// A `secret_access_key` label (any case, `_` optional) followed within a
/// few separator bytes by exactly 40 base64 characters.
fn aws_secret_access_key(b: &[u8]) -> Option<usize> {
    let lower: Vec<u8> = b
        .iter()
        .map(|c| c.to_ascii_lowercase())
        .filter(|&c| c != b'_')
        .collect();
    // Map positions in `lower` back to `b` by walking both.
    let mut map = Vec::with_capacity(lower.len());
    for (i, c) in b.iter().enumerate() {
        if *c != b'_' {
            map.push(i);
        }
    }
    occurrences(&lower, b"secretaccesskey").find_map(|at| {
        let label_end = map[at + b"secretaccesskey".len() - 1] + 1;
        let sep = run_max(b, label_end, 7, |c| {
            matches!(c, b' ' | b'\t' | b':' | b'=' | b'"' | b'\'' | b'>')
        });
        if sep == 0 || sep > 6 {
            return None;
        }
        let start = label_end + sep;
        let n = run_max(b, start, 41, |c| is_alnum(c) || c == b'/' || c == b'+');
        (n == 40
            && (start + n >= b.len()
                || !(is_alnum(b[start + n]) || b[start + n] == b'/' || b[start + n] == b'+'))
            // AWS's documentation example secret key.
            && occurrences(&b[start..start + n], b"EXAMPLEKEY").next().is_none())
        .then_some(start)
    })
}

/// `gh?_` plus at least 36 letters or digits, or `github_pat_` plus at least
/// 50 letters, digits or underscores.
fn github_token(b: &[u8]) -> Option<usize> {
    let classic = first_of(
        b,
        &[b"ghp_", b"gho_", b"ghu_", b"ghs_", b"ghr_"],
        |b, at, p| starts_word(b, at) && run_max(b, at + p.len(), 36, is_alnum) >= 36,
    );
    let fine = first_of(b, &[b"github_pat_"], |b, at, p| {
        starts_word(b, at) && run_max(b, at + p.len(), 50, |c| is_alnum(c) || c == b'_') >= 50
    });
    classic.into_iter().chain(fine).min()
}

/// Shortest random-looking segment of an `sk-` key body.
const SK_SEGMENT_MIN: usize = 16;

/// `sk-` plus at least 20 letters, digits, `-` or `_`, one `-`/`_`-separated
/// segment of which is at least [`SK_SEGMENT_MIN`] letters and digits mixed.
/// Not inside an identifier: nothing before `sk-` may be a letter, digit,
/// `-` or `_`, so `task-`, `risk-` and `my-sk-component-name-2026` never
/// match.
fn sk_key(b: &[u8]) -> Option<usize> {
    // A candidate inside a run that already failed sees a suffix of that
    // run, so it fails too: resume after the run. Keeps the scan linear.
    let mut resume = 0;
    occurrences(b, b"sk-").find(|&at| {
        if at < resume || (at > 0 && (is_alnum(b[at - 1]) || matches!(b[at - 1], b'-' | b'_'))) {
            return false;
        }
        let body = at + 3;
        let n = run(b, body, |c| is_alnum(c) || c == b'-' || c == b'_');
        resume = body + n;
        n >= 20
            && b[body..body + n]
                .split(|c| matches!(c, b'-' | b'_'))
                .any(|seg| {
                    seg.len() >= SK_SEGMENT_MIN
                        && seg.iter().any(u8::is_ascii_digit)
                        && seg.iter().any(u8::is_ascii_alphabetic)
                })
    })
}

/// `xoxb-`, `xoxp-`, `xoxa-`, `xoxr-`, `xoxs-`, `xoxe-` plus at least 10
/// letters, digits or `-`; or a `hooks.slack.com/services/` URL with a path.
fn slack_token(b: &[u8]) -> Option<usize> {
    let token = first_of(
        b,
        &[b"xoxb-", b"xoxp-", b"xoxa-", b"xoxr-", b"xoxs-", b"xoxe-"],
        |b, at, p| {
            starts_word(b, at) && run_max(b, at + p.len(), 10, |c| is_alnum(c) || c == b'-') >= 10
        },
    );
    let hook = first_of(b, &[b"hooks.slack.com/services/"], |b, at, p| {
        run_max(b, at + p.len(), 20, |c| is_alnum(c) || c == b'/') >= 20
    });
    token.into_iter().chain(hook).min()
}

/// A PEM `-----BEGIN [WORDS ]PRIVATE KEY-----` header, or PGP armor
/// `-----BEGIN PGP PRIVATE KEY BLOCK-----`, followed by at least 40 base64
/// characters. Armor header lines (`Version: …`) and blank lines before the
/// body are skipped.
fn private_key(b: &[u8]) -> Option<usize> {
    occurrences(b, b"-----BEGIN ").find(|&at| {
        // The header is one short line: look at most 80 bytes ahead.
        let rest = &b[at + 11..(at + 11 + 80).min(b.len())];
        let line_end = rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len());
        let header = &rest[..line_end];
        let Some(p) = occurrences(header, b"PRIVATE KEY").next() else {
            return false;
        };
        let tail = &header[p + b"PRIVATE KEY".len()..];
        let Some(close) = occurrences(tail, b"-----").next() else {
            return false;
        };
        if !tail[..close]
            .iter()
            .all(|c| c.is_ascii_uppercase() || *c == b' ')
        {
            return false;
        }
        let mut body = at + 11 + line_end;
        // At most a few armor headers, each a short `Name: value` line.
        for _ in 0..8 {
            let rest = &b[body.min(b.len())..(body + 200).min(b.len())];
            let line = rest.split(|&c| c == b'\n').next().unwrap_or(&[]);
            let trimmed = line.trim_ascii();
            if trimmed.is_empty() && body < b.len() || trimmed.contains(&b':') {
                body += line.len() + 1;
            } else {
                break;
            }
        }
        let base64 = b[body.min(b.len())..]
            .iter()
            .take(400)
            .filter(|c| !c.is_ascii_whitespace())
            .take_while(|&&c| is_alnum(c) || matches!(c, b'+' | b'/' | b'='))
            .count();
        base64 >= 40
    })
}

/// `eyJ…` header, `.eyJ…` payload, `.` signature, each part at least ten
/// base64url characters.
fn jwt(b: &[u8]) -> Option<usize> {
    let b64url = |c: u8| is_alnum(c) || c == b'-' || c == b'_';
    // As in `sk_key`: a candidate inside a failed header or payload run
    // fails the same way, so resume after it.
    let mut resume = 0;
    occurrences(b, b"eyJ").find(|&at| {
        if at < resume || !starts_word(b, at) {
            return false;
        }
        let h = run(b, at, b64url);
        resume = at + h;
        let p_start = at + h + 1;
        if h < 10 || b.get(at + h) != Some(&b'.') || !b[p_start..].starts_with(b"eyJ") {
            return false;
        }
        let p = run(b, p_start, b64url);
        resume = p_start + p;
        let s_start = p_start + p + 1;
        p >= 10 && b.get(p_start + p) == Some(&b'.') && run_max(b, s_start, 10, b64url) >= 10
    })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_support;
