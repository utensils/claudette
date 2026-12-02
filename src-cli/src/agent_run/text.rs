//! Pure helpers that shape what the launcher sends to `child_run.*`.
//!
//! The GUI rejects (rather than truncates) fields over its limits, so the
//! launcher truncates on a char boundary first. Credentials are redacted
//! before truncating: a cut through `CLAUDETTE_CHILD_AUTH=<value>` could
//! otherwise leave a prefix of the credential that the GUI's exact-match
//! scrub no longer recognises.

use std::borrow::Cow;

use claudette::child_run::redact_child_auth_text;
use claudette::process_tree::classify_argv;

/// Marks a value the launcher shortened.
const ELLIPSIS: char = '…';

/// `value` limited to `max` Unicode chars, the last one an ellipsis when
/// anything was dropped. Never splits a char.
pub fn truncate_chars(value: &str, max: usize) -> Cow<'_, str> {
    if value.chars().count() <= max {
        return Cow::Borrowed(value);
    }
    if max == 0 {
        return Cow::Borrowed("");
    }
    let mut out: String = value.chars().take(max - 1).collect();
    out.push(ELLIPSIS);
    Cow::Owned(out)
}

/// Redact the credential, then truncate. The order matters; see the module
/// docs.
pub fn scrub_and_truncate(value: &str, child_auth: &str, max: usize) -> String {
    let redacted = redact_child_auth_text(value, Some(child_auth));
    truncate_chars(&redacted, max).into_owned()
}

/// A shell-like, display-only rendering of argv: arguments that a POSIX
/// shell would need quoted are single-quoted.
pub fn display_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn quote_arg(arg: &str) -> Cow<'_, str> {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c));
    if plain {
        Cow::Borrowed(arg)
    } else {
        Cow::Owned(format!("'{}'", arg.replace('\'', r"'\''")))
    }
}

/// The agent CLI `argv` runs, as the snake_case name the GUI stores, or
/// `None` when it isn't a known agent CLI.
pub fn harness_for(argv: &[String]) -> Option<String> {
    let (program, args) = argv.split_first()?;
    let cli = classify_argv(program, args)?;
    serde_json::to_value(cli)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
}
