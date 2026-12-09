//! Shell commands the lead may never approve (rule 1 of the module docs).
//!
//! A command is read with the review gate's own parsing
//! (`permissions::shell_words`): shell wrappers are unwrapped, and a command
//! that is one plain word list is judged word by word. Anything else (quotes,
//! `&&`, pipes, redirects, substitutions) is scanned roughly: split into
//! segments at the shell's operators, each judged like a plain command, and
//! redirect targets checked. The scan over-splits on purpose and is used only
//! to refuse; it never makes a command more trusted than its words.

use crate::permissions::shell_words::{WRAPPER_SHELLS, plain_words, unwrap_shell};

use super::{ApprovalScope, Base, OwnerOnly, Place, place};

type Verdict = Result<(), OwnerOnly>;

/// How deep nested shell wrappers are unwrapped.
const MAX_WRAPPERS: usize = 4;

/// Judge one command line, run in `cwd` (the worktree when `None`).
pub(super) fn judge(command: &str, cwd: Option<&str>, scope: &ApprovalScope) -> Verdict {
    let command = command.trim();
    if command.is_empty() {
        return Err(OwnerOnly::new("it does not show the command it would run"));
    }
    let base = Base::start(cwd, scope);
    let mut text = command;
    let mut malformed = false;
    for _ in 0..MAX_WRAPPERS {
        match unwrap_shell(text) {
            Some(inner) if inner != text => text = inner.trim(),
            Some(_) => break,
            None => {
                malformed = true;
                break;
            }
        }
    }
    let mut state = State::new(base);
    if !malformed && let Some(words) = plain_words(text) {
        return judge_words(&words, &mut state, scope);
    }
    rough(text, state, malformed, scope)
}

/// What earlier segments of a compound command changed.
struct State {
    /// Where relative paths resolve (`cd` moves it).
    base: Base,
    /// A `git checkout`/`switch` to a protected branch came first.
    on_protected: bool,
}

impl State {
    fn new(base: Base) -> Self {
        Self {
            base,
            on_protected: false,
        }
    }
}

/// The command's name: its last path part, lower-cased, without `.exe`.
fn command_name(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe")
        .map_or(name.clone(), str::to_string)
}

fn is_shell(name: &str) -> bool {
    WRAPPER_SHELLS.contains(&name) || matches!(name, "fish" | "pwsh" | "powershell" | "cmd")
}

/// `NAME=value` before a command.
fn is_assignment(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Drop leading assignments and the wrappers that run the rest as a
/// command (`env X=1`, `nohup`, `time`, `xargs`, `bash -c`, ...). `sudo`
/// and an `env` that only prints are refused here.
fn strip_prefixes<'w, 'a>(mut words: &'w [&'a str]) -> Result<&'w [&'a str], OwnerOnly> {
    loop {
        let Some(first) = words.first() else {
            return Ok(words);
        };
        if is_assignment(first) {
            words = &words[1..];
            continue;
        }
        let name = command_name(first);
        match name.as_str() {
            "sudo" | "doas" | "su" | "run0" | "pkexec" | "runas" => {
                return Err(OwnerOnly::new(format!(
                    "it runs as another user (`{name}`)"
                )));
            }
            "env" => {
                words = skip_flags(&words[1..], &["-u", "-C", "-S", "--unset", "--chdir"]);
                while words.first().is_some_and(|w| is_assignment(w)) {
                    words = &words[1..];
                }
                if words.is_empty() {
                    return Err(OwnerOnly::new(
                        "it prints every environment variable, secrets included",
                    ));
                }
            }
            // Shell keywords and groups lead the command they guard; `eval`
            // runs its arguments as one.
            "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "{" | "!" | "eval"
            | "invoke-expression" | "iex" => {
                words = &words[1..];
            }
            "command" | "builtin" | "exec" | "nohup" | "time" | "nice" | "stdbuf"
            | "caffeinate" => {
                words = skip_flags(&words[1..], &["-n"]);
            }
            "timeout" => {
                words = skip_flags(&words[1..], &["-s", "-k", "--signal", "--kill-after"]);
                words = words.get(1..).unwrap_or_default();
            }
            "xargs" => {
                words = skip_flags(
                    &words[1..],
                    &["-I", "-n", "-P", "-L", "-d", "-s", "-E", "-a"],
                );
            }
            _ if is_shell(&name)
                && words.get(1).is_some_and(|f| {
                    matches!(*f, "-c" | "-lc" | "-ic" | "/c" | "-Command" | "-command")
                }) =>
            {
                words = &words[2..];
            }
            _ => return Ok(words),
        }
    }
}

/// `words` past its leading flags; a flag in `with_value` also takes the
/// next word.
fn skip_flags<'w, 'a>(mut words: &'w [&'a str], with_value: &[&str]) -> &'w [&'a str] {
    while let Some(first) = words.first() {
        if !first.starts_with('-') || *first == "-" {
            break;
        }
        let skip = if with_value.contains(first) { 2 } else { 1 };
        words = words.get(skip..).unwrap_or_default();
    }
    words
}

/// The words that are not flags; every word after `--`.
fn positional<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut flags_done = false;
    for arg in args {
        if !flags_done && *arg == "--" {
            flags_done = true;
        } else if flags_done || !arg.starts_with('-') {
            out.push(*arg);
        }
    }
    out
}

/// Every `targets` path must be inside the worktree.
fn targets(targets: &[&str], verb: &str, state: &State, scope: &ApprovalScope) -> Verdict {
    for target in targets {
        match place(target, &state.base, scope) {
            Place::Inside => {}
            Place::Outside => {
                return Err(OwnerOnly::new(format!(
                    "it {verb} `{target}`, outside the run's worktree"
                )));
            }
            Place::Unknown => {
                return Err(OwnerOnly::new(format!(
                    "it {verb} `{target}`, and where that is cannot be told"
                )));
            }
        }
    }
    Ok(())
}

/// Judge one simple command, given as its words.
fn judge_words(words: &[&str], state: &mut State, scope: &ApprovalScope) -> Verdict {
    for word in words {
        if let Some(what) = credential_path(word, &state.base, scope) {
            return Err(OwnerOnly::new(format!("it reads {what}")));
        }
    }
    let words = strip_prefixes(words)?;
    let Some((first, args)) = words.split_first() else {
        return Ok(());
    };
    let name = command_name(first);
    let pos = positional(args);
    match name.as_str() {
        "cd" | "pushd" | "chdir" | "set-location" | "sl" => {
            state.base = state.base.cd(pos.first().copied());
            Ok(())
        }
        "git" => git(args, state, scope),
        "gh" => gh(args, scope),
        "rm" | "rmdir" | "unlink" | "shred" | "truncate" | "remove-item" | "ri" | "del"
        | "erase" | "rd" => targets(&pos, "deletes", state, scope),
        "mv" | "move-item" | "move" | "mi" => targets(&pos, "moves", state, scope),
        "tee" | "set-content" | "add-content" | "out-file" | "sc" | "ac" => {
            targets(&pos, "writes", state, scope)
        }
        "cp" | "copy-item" | "copy" | "cpi" | "install" | "rsync" | "ln" => {
            targets(&destination(args, &pos), "writes", state, scope)
        }
        "dd" => {
            let outs: Vec<&str> = args.iter().filter_map(|a| a.strip_prefix("of=")).collect();
            targets(&outs, "writes", state, scope)
        }
        "find" => find(args, state, scope),
        "printenv" => printenv(&pos),
        "export" | "set" | "declare" | "typeset" if lists_variables(&name, args) => Err(
            OwnerOnly::new("it prints every environment variable, secrets included"),
        ),
        "get-childitem" | "gci" | "ls" | "dir" | "get-item" | "gi"
            if args.iter().any(|a| {
                let a = a.to_ascii_lowercase();
                matches!(a.as_str(), "env:" | "env:\\" | "env:/" | "env:*")
            }) =>
        {
            Err(OwnerOnly::new(
                "it prints every environment variable, secrets included",
            ))
        }
        "security"
            if pos.first().is_some_and(|sub| {
                sub.starts_with("find-") || sub.starts_with("dump-") || sub.starts_with("export")
            }) =>
        {
            Err(OwnerOnly::new("it reads the keychain"))
        }
        "aws" | "gcloud" | "vault" | "op" => secrets_fetch(&name, args),
        _ => Ok(()),
    }
}

/// The path a copy or link writes: `-t <dir>` / `--target-directory`,
/// else its last positional word.
fn destination<'a>(args: &[&'a str], pos: &[&'a str]) -> Vec<&'a str> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(dir) = arg.strip_prefix("--target-directory=") {
            return vec![dir];
        }
        if matches!(
            *arg,
            "-t" | "--target-directory" | "-Destination" | "-destination"
        ) && let Some(dir) = iter.next()
        {
            return vec![*dir];
        }
    }
    pos.last().map(|p| vec![*p]).unwrap_or_default()
}

/// `export`, `set`, `declare` or `typeset` that lists the variables: no
/// arguments, `export -p`, or `declare`/`typeset` with only `-x`/`-p`
/// style flags. `set -e` and `export X=1` set, they do not list.
fn lists_variables(name: &str, args: &[&str]) -> bool {
    if args.is_empty() {
        return true;
    }
    let flags_only = args.iter().all(|a| a.starts_with('-'));
    match name {
        "export" => args.iter().all(|a| *a == "-p"),
        "declare" | "typeset" => {
            flags_only && args.iter().any(|a| a.contains('x') || a.contains('p'))
        }
        _ => false,
    }
}

/// `find` that deletes or runs a command is judged by its start paths, and
/// each command it runs (`-exec … ;`) like any other.
fn find(args: &[&str], state: &mut State, scope: &ApprovalScope) -> Verdict {
    let runs = |a: &&str| matches!(*a, "-exec" | "-execdir" | "-ok" | "-okdir");
    let acts = args.iter().any(|a| *a == "-delete" || runs(a));
    if !acts {
        return Ok(());
    }
    let mut rest = args;
    while let Some(at) = rest.iter().position(runs) {
        let command = &rest[at + 1..];
        let end = command
            .iter()
            .position(|w| matches!(*w, ";" | "\\;" | "+"))
            .unwrap_or(command.len());
        let mut inner = State::new(state.base.clone());
        judge_words(&command[..end], &mut inner, scope)?;
        rest = &command[end..];
    }
    let mut roots: Vec<&str> = args
        .iter()
        .take_while(|a| !a.starts_with('-') && !a.starts_with('(') && !a.starts_with('!'))
        .copied()
        .collect();
    if roots.is_empty() {
        roots.push(".");
    }
    targets(&roots, "deletes or runs commands on", state, scope)
}

/// Environment variable names that hold secrets.
fn secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    ["TOKEN", "SECRET", "PASSWORD", "PASSWD", "KEY", "CREDENTIAL"]
        .iter()
        .any(|s| upper.contains(s))
}

fn printenv(pos: &[&str]) -> Verdict {
    if pos.is_empty() {
        return Err(OwnerOnly::new(
            "it prints every environment variable, secrets included",
        ));
    }
    if let Some(name) = pos.iter().find(|n| secret_name(n)) {
        return Err(OwnerOnly::new(format!("it prints the secret `{name}`")));
    }
    Ok(())
}

/// A secrets-manager or cloud-credential fetch.
fn secrets_fetch(name: &str, args: &[&str]) -> Verdict {
    let has = |w: &str| args.contains(&w);
    let fetch = match name {
        "aws" => {
            (has("secretsmanager") && (has("get-secret-value") || has("batch-get-secret-value")))
                || (has("ssm")
                    && args.iter().any(|a| a.starts_with("get-parameter"))
                    && has("--with-decryption"))
                || (has("configure") && (has("get") || has("export-credentials")))
        }
        "gcloud" => {
            (has("secrets") && has("versions") && has("access"))
                || (has("auth") && (has("print-access-token") || has("print-identity-token")))
        }
        "vault" => args.first() == Some(&"read") || (has("kv") && has("get")),
        "op" => args.first() == Some(&"read") || (has("item") && has("get")),
        _ => false,
    };
    if fetch {
        return Err(OwnerOnly::new(format!(
            "it fetches a secret or credential (`{name}`)"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// git and gh
// ---------------------------------------------------------------------------

/// git subcommands that only read the repository.
const GIT_READS: &[&str] = &[
    "status",
    "log",
    "diff",
    "show",
    "rev-parse",
    "ls-files",
    "blame",
    "fetch",
    "remote",
    "describe",
    "shortlog",
    "grep",
    "cat-file",
    "ls-tree",
    "for-each-ref",
    "show-ref",
    "merge-base",
    "rev-list",
    "version",
    "help",
];

fn git(args: &[&str], state: &mut State, scope: &ApprovalScope) -> Verdict {
    let mut dir = state.base.clone();
    let mut elsewhere = false;
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        let next = args.get(i + 1).copied();
        match *arg {
            "-C" => {
                dir = dir.cd(next);
                i += 2;
            }
            "--git-dir" | "--work-tree" => {
                elsewhere |= next.is_none_or(|p| place(p, &dir, scope) != Place::Inside);
                i += 2;
            }
            "-c" | "--namespace" | "--config-env" => i += 2,
            a if a.starts_with("--git-dir=") || a.starts_with("--work-tree=") => {
                let value = a.split_once('=').map_or("", |(_, v)| v);
                elsewhere |= place(value, &dir, scope) != Place::Inside;
                i += 1;
            }
            a if a.starts_with('-') => i += 1,
            _ => break,
        }
    }
    let Some(sub) = args.get(i).copied() else {
        return Ok(());
    };
    let rest = &args[i + 1..];
    let in_worktree = !elsewhere && place(".", &dir, scope) == Place::Inside;
    if !in_worktree && !GIT_READS.contains(&sub) {
        return Err(OwnerOnly::new(format!(
            "it runs `git {sub}` outside the run's worktree"
        )));
    }
    let at = State {
        base: dir,
        on_protected: state.on_protected,
    };
    let pos = positional(rest);
    match sub {
        "push" => push(rest, scope),
        "merge" if state.on_protected && !scope.permissions.merge_after_approval => {
            Err(OwnerOnly::new(
                "it merges into a protected branch, and the factory's standing permission \
                 to merge is off",
            ))
        }
        "checkout" | "switch" => {
            let creates = rest
                .iter()
                .any(|a| matches!(*a, "-b" | "-B" | "-c" | "-C" | "--orphan"));
            if let Some(first) = rest.iter().find(|a| !a.starts_with('-')) {
                state.on_protected = !creates && scope.is_protected(first);
            }
            let paths: Vec<&str> = rest
                .iter()
                .skip_while(|a| **a != "--")
                .skip(1)
                .copied()
                .collect();
            targets(&paths, "overwrites", &at, scope)
        }
        "clean" | "rm" | "restore" => targets(&pos, "deletes or overwrites", &at, scope),
        "clone" if pos.len() >= 2 => targets(&pos[pos.len() - 1..], "writes", &at, scope),
        "worktree" => match pos.split_first() {
            Some((op, paths)) if matches!(*op, "add" | "remove" | "move") => {
                let paths: Vec<&str> = if *op == "add" {
                    paths.iter().take(1).copied().collect()
                } else {
                    paths.to_vec()
                };
                targets(&paths, "changes the worktree", &at, scope)
            }
            _ => Ok(()),
        },
        "branch" => {
            let rewrites = rest.iter().any(|a| {
                matches!(
                    *a,
                    "-D" | "-d" | "--delete" | "-M" | "-m" | "--move" | "-f" | "--force" | "-C"
                )
            });
            match pos.iter().find(|b| scope.is_protected(b)) {
                Some(branch) if rewrites => Err(OwnerOnly::new(format!(
                    "it deletes or rewrites the protected branch `{branch}`"
                ))),
                _ => Ok(()),
            }
        }
        "config" => {
            let shared = rest.iter().any(|a| matches!(*a, "--global" | "--system"));
            let writes = pos.len() >= 2
                || rest.iter().any(|a| {
                    a.starts_with("--unset")
                        || matches!(
                            *a,
                            "--add"
                                | "--replace-all"
                                | "--edit"
                                | "-e"
                                | "--remove-section"
                                | "--rename-section"
                        )
                });
            if shared && writes {
                return Err(OwnerOnly::new(
                    "it changes git configuration outside the worktree",
                ));
            }
            Ok(())
        }
        "credential" | "credential-store" | "credential-cache" => {
            Err(OwnerOnly::new("it reads git credentials"))
        }
        _ => Ok(()),
    }
}

/// `git push`: never forced, never to a protected branch, never a delete,
/// and only with the standing permission to push branches.
fn push(rest: &[&str], scope: &ApprovalScope) -> Verdict {
    let force = || OwnerOnly::new("it force-pushes, which can overwrite history on the remote");
    let mut pos = Vec::new();
    let mut flags_done = false;
    let mut iter = rest.iter();
    while let Some(arg) = iter.next() {
        if flags_done || !arg.starts_with('-') {
            pos.push(*arg);
            continue;
        }
        if *arg == "--" {
            flags_done = true;
            continue;
        }
        let name = arg.split_once('=').map_or(*arg, |(n, _)| n);
        if let Some(long) = name.strip_prefix("--") {
            match long {
                "force" | "force-with-lease" | "force-if-includes" | "mirror" => {
                    return Err(force());
                }
                "delete" | "prune" => {
                    return Err(OwnerOnly::new("it deletes a branch on the remote"));
                }
                "all" | "branches" => {
                    return Err(OwnerOnly::new(
                        "it pushes every branch, protected ones included",
                    ));
                }
                "repo" | "push-option" | "receive-pack" | "exec" if !arg.contains('=') => {
                    iter.next();
                }
                _ => {}
            }
            continue;
        }
        let short = &arg[1..];
        if short.contains('f') {
            return Err(force());
        }
        if short.contains('d') {
            return Err(OwnerOnly::new("it deletes a branch on the remote"));
        }
        if short == "o" {
            iter.next();
        }
    }
    for spec in pos.iter().skip(1) {
        if spec.starts_with('+') {
            return Err(force());
        }
        let (src, dst) = spec.split_once(':').unwrap_or((spec, spec));
        if src.is_empty() {
            return Err(OwnerOnly::new("it deletes a branch on the remote"));
        }
        if scope.is_protected(dst) {
            let dst = dst.strip_prefix("refs/heads/").unwrap_or(dst);
            return Err(OwnerOnly::new(format!(
                "it pushes to the protected branch `{dst}`"
            )));
        }
    }
    if !scope.permissions.push_branches {
        return Err(OwnerOnly::new(
            "it pushes a branch, and the factory's standing permission to push branches is off",
        ));
    }
    Ok(())
}

fn gh(args: &[&str], scope: &ApprovalScope) -> Verdict {
    let says = |a: &str, b: &str| args.windows(2).any(|w| w[0] == a && w[1] == b);
    let perms = &scope.permissions;
    let off = |what: &str| {
        Err(OwnerOnly::new(format!(
            "it {what}, and the factory's standing permission for that is off"
        )))
    };
    if says("auth", "token")
        || (says("auth", "status") && args.iter().any(|a| matches!(*a, "-t" | "--show-token")))
    {
        return Err(OwnerOnly::new("it prints the GitHub CLI's token"));
    }
    if says("repo", "delete") {
        return Err(OwnerOnly::new("it deletes a GitHub repository"));
    }
    let merges = says("pr", "merge")
        || (args.first() == Some(&"api") && args.iter().any(|a| a.contains("/merge")));
    if merges && !perms.merge_after_approval {
        return off("merges a pull request");
    }
    if says("pr", "create") && !perms.open_prs {
        return off("opens a pull request");
    }
    if says("pr", "ready") && !(perms.open_prs && perms.mark_ready) {
        return off("marks a pull request ready for review");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Credentials
// ---------------------------------------------------------------------------

/// What credential `word` (a path, or `--flag=<path>`) names, when it is
/// outside the worktree: `~/.ssh`, `~/.aws`, `~/.config/gh`, `~/.gnupg`,
/// a `.netrc`/`.git-credentials`, the keychains, or an `.env*` file.
pub(super) fn credential_path(word: &str, base: &Base, scope: &ApprovalScope) -> Option<String> {
    let value = word.split_once('=').map(|(_, v)| v);
    [Some(word), value]
        .into_iter()
        .flatten()
        .find_map(|candidate| {
            if place(candidate, base, scope) == Place::Inside {
                return None;
            }
            let parts: Vec<&str> = candidate
                .split(['/', '\\'])
                .filter(|p| !p.is_empty())
                .collect();
            let has = |name: &str| parts.contains(&name);
            let last = parts.last().copied().unwrap_or("");
            if has(".ssh") {
                Some("SSH keys (`~/.ssh`)".to_string())
            } else if has(".aws") {
                Some("AWS credentials (`~/.aws`)".to_string())
            } else if has(".gnupg") {
                Some("GPG keys (`~/.gnupg`)".to_string())
            } else if parts.windows(2).any(|w| w == [".config", "gh"]) {
                Some("the GitHub CLI's credentials (`~/.config/gh`)".to_string())
            } else if has("Keychains") {
                Some("the keychain".to_string())
            } else if matches!(last, ".netrc" | ".git-credentials" | ".pgpass") {
                Some(format!("a credentials file (`{last}`)"))
            } else if last.starts_with(".env") {
                Some(format!("an env file outside the worktree (`{candidate}`)"))
            } else {
                None
            }
        })
}

// ---------------------------------------------------------------------------
// The rough scan
// ---------------------------------------------------------------------------

/// One simple command of a compound command line.
#[derive(Debug, Default)]
struct Segment {
    words: Vec<String>,
    /// Paths written by `>`/`>>` redirects.
    writes: Vec<String>,
    /// Paths read by `<` redirects.
    reads: Vec<String>,
    /// It reads the previous segment's output (`a | b`).
    piped: bool,
}

/// Redirect targets that write nowhere.
fn harmless_device(target: &str) -> bool {
    matches!(
        target.to_ascii_lowercase().as_str(),
        "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty" | "nul" | "$null"
    )
}

/// Split `text` into segments at `;`, `&`, `|`, newlines, parentheses and
/// backticks; drop quotes (keeping what they quote); collect redirects.
fn rough_segments(text: &str) -> Vec<Segment> {
    #[derive(Clone, Copy, PartialEq)]
    enum Pending {
        Word,
        Write,
        Read,
    }
    let mut segments = vec![Segment::default()];
    let mut word = String::new();
    let mut pending = Pending::Word;
    let end_word = |segments: &mut Vec<Segment>, word: &mut String, pending: &mut Pending| {
        if word.is_empty() {
            return;
        }
        let seg = segments.last_mut().expect("one segment");
        let w = std::mem::take(word);
        match *pending {
            Pending::Word => seg.words.push(w),
            Pending::Write => seg.writes.push(w),
            Pending::Read => seg.reads.push(w),
        }
        *pending = Pending::Word;
    };
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\'' | '"' => {}
            '\\' => {
                // An escape only before a character the shell treats
                // specially, so `C:\Users` stays a Windows path.
                match chars.get(i + 1) {
                    Some(&n) if " \t;|&<>()'\"`$\\\n".contains(n) => {
                        word.push(n);
                        i += 1;
                    }
                    _ => word.push(c),
                }
            }
            ' ' | '\t' => end_word(&mut segments, &mut word, &mut pending),
            '&' if chars.get(i + 1) == Some(&'>') => {
                end_word(&mut segments, &mut word, &mut pending);
            }
            '\n' | ';' | '|' | '&' | '(' | ')' | '`' => {
                end_word(&mut segments, &mut word, &mut pending);
                let piped = c == '|' && chars.get(i + 1) != Some(&'|');
                if c == '|' || c == '&' {
                    // `||`, `&&` and `|&` are one operator.
                    while matches!(chars.get(i + 1), Some('|' | '&')) {
                        i += 1;
                    }
                }
                segments.push(Segment {
                    piped,
                    ..Segment::default()
                });
            }
            '>' | '<' => {
                if word.chars().all(|d| d.is_ascii_digit()) {
                    word.clear();
                } else {
                    end_word(&mut segments, &mut word, &mut pending);
                }
                while matches!(chars.get(i + 1), Some('>' | '|')) {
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
                } else if chars.get(i + 1) == Some(&'(') {
                    // Process substitution: its own segment.
                } else {
                    pending = if c == '>' {
                        Pending::Write
                    } else {
                        Pending::Read
                    };
                }
            }
            _ => word.push(c),
        }
        i += 1;
    }
    end_word(&mut segments, &mut word, &mut pending);
    segments
}

/// Words that make a command opaque when they lead a segment: it runs text
/// the reader cannot see.
fn runs_hidden_text(segment: &Segment) -> bool {
    let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
    let rest = words
        .iter()
        .skip_while(|w| is_assignment(w))
        .copied()
        .collect::<Vec<_>>();
    let Some(first) = rest.first() else {
        return false;
    };
    let name = command_name(first);
    matches!(
        name.as_str(),
        "eval" | "source" | "." | "invoke-expression" | "iex"
    ) || (is_shell(&name) && (segment.piped || rest.len() == 1))
        || (name == "xargs" && rest.iter().skip(1).any(|w| is_shell(&command_name(w))))
}

/// Command words that make an opaque command the owner's.
const SENSITIVE_WORDS: &[&str] = &[
    "sudo",
    "doas",
    "su",
    "rm",
    "rmdir",
    "unlink",
    "shred",
    "truncate",
    "mv",
    "dd",
    "printenv",
    "env",
    "security",
    "secretsmanager",
    "push",
    "merge",
    "remove-item",
    "del",
];

/// What sensitive thing an opaque command mentions, if any. A verb counts
/// where it would run: as a segment's command, or anywhere in a segment
/// whose output a shell runs (`echo … | sh`) or that `source`s a file. A
/// verb inside a message (`git commit -m "merge …"`) does not. Paths count
/// anywhere.
fn sensitive_mention(segments: &[Segment], base: &Base, scope: &ApprovalScope) -> Option<String> {
    for (i, segment) in segments.iter().enumerate() {
        let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
        let command = strip_prefixes(&words).ok().and_then(|w| w.first().copied());
        let feeds_shell = segments
            .get(i + 1)
            .is_some_and(|next| next.piped && runs_hidden_text(next));
        let sources = command.is_some_and(|c| matches!(command_name(c).as_str(), "source" | "."));
        let verbs: Vec<&str> = if feeds_shell || sources {
            words.clone()
        } else {
            command.into_iter().collect()
        };
        if let Some(verb) = verbs
            .iter()
            .find(|v| SENSITIVE_WORDS.contains(&command_name(v).as_str()))
        {
            return Some(format!("`{verb}`"));
        }
        let all = words
            .iter()
            .copied()
            .chain(segment.writes.iter().map(String::as_str))
            .chain(segment.reads.iter().map(String::as_str));
        for word in all {
            if let Some(what) = credential_path(word, base, scope) {
                return Some(what);
            }
            let escapes = word.split(['/', '\\']).any(|p| p == "..");
            if (word.starts_with('~') || escapes) && place(word, base, scope) != Place::Inside {
                return Some(format!("`{word}`, outside the run's worktree"));
            }
        }
    }
    None
}

/// Judge a command line that is not one plain word list.
fn rough(text: &str, mut state: State, malformed: bool, scope: &ApprovalScope) -> Verdict {
    let start = state.base.clone();
    let segments = rough_segments(text);
    let mut opaque = malformed
        || text.contains("$(")
        || text.contains('`')
        || text.contains("<(")
        || text.contains(">(");
    for segment in &segments {
        for read in &segment.reads {
            if let Some(what) = credential_path(read, &state.base, scope) {
                return Err(OwnerOnly::new(format!("it reads {what}")));
            }
        }
        let writes: Vec<&str> = segment
            .writes
            .iter()
            .map(String::as_str)
            .filter(|w| !harmless_device(w))
            .collect();
        targets(&writes, "writes", &state, scope)?;
        opaque |= runs_hidden_text(segment);
        let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
        judge_words(&words, &mut state, scope)?;
    }
    if opaque && let Some(what) = sensitive_mention(&segments, &start, scope) {
        return Err(OwnerOnly::new(format!(
            "it cannot be read with confidence and mentions {what}"
        )));
    }
    Ok(())
}
