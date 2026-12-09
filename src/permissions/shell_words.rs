//! The two shell-command parsing steps the factory's command rules share:
//! unwrapping one level of a harness's shell wrapper ([`unwrap_shell`]) and
//! splitting a command that is one plain word list ([`plain_words`]). The
//! review gate (`agent::review_gate`), the review read rule
//! (`review_reads`) and the lead's approval ceiling
//! (`factory::lead_ceiling`) all read commands through these, so there is
//! one parser, not three.

/// The shells Codex wraps commands in, by bare name or absolute path.
pub(crate) const WRAPPER_SHELLS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "/bin/sh",
    "/bin/bash",
    "/bin/zsh",
    "/usr/bin/sh",
    "/usr/bin/bash",
    "/usr/bin/zsh",
    "/usr/local/bin/bash",
    "/usr/local/bin/zsh",
    "/opt/homebrew/bin/bash",
    "/opt/homebrew/bin/zsh",
];

/// The command a Codex shell wrapper runs: `<shell> -lc '<cmd>'` or
/// `<shell> -c '<cmd>'` gives `<cmd>`, one level only, and `None` when the
/// wrapper is malformed or the inner command has a quote of its own. A
/// command that is not wrapped is returned as it is. The inner command still
/// has to pass the review read rule, which refuses pipes, `;`, `&&`,
/// redirects, substitutions and nested shells.
pub(crate) fn unwrap_shell(command: &str) -> Option<&str> {
    let command = command.trim();
    let Some((shell, rest)) = command.split_once(' ') else {
        return Some(command);
    };
    if !WRAPPER_SHELLS.contains(&shell) {
        return Some(command);
    }
    let (flag, script) = rest.split_once(' ')?;
    if !matches!(flag, "-c" | "-lc") {
        return None;
    }
    let inner = script.strip_prefix('\'')?.strip_suffix('\'')?;
    (!inner.contains('\'')).then_some(inner)
}

/// The words of `command` when it passes the shared character and word
/// rules, else `None`.
pub(crate) fn plain_words(command: &str) -> Option<Vec<&str>> {
    let allowed_char = |c: char| c.is_ascii_alphanumeric() || " -_.,:/=+@%~".contains(c);
    if !command.chars().all(allowed_char) {
        return None;
    }
    let words: Vec<&str> = command.split(' ').filter(|w| !w.is_empty()).collect();
    if words
        .iter()
        .any(|w| w.starts_with('~') || w.starts_with('='))
    {
        return None;
    }
    Some(words)
}
