//! Shell commands the lead may never approve (rule 1 of the module docs).
//!
//! A command is read with the review gate's own parsing
//! (`permissions::shell_words`) first: a simple shell wrapper around one
//! plain word list is judged word by word. Anything else (quotes, Codex's
//! shlex-quoted wrappers, `&&`, pipes, redirects, substitutions) is split by
//! [`super::lex`] into its simple commands, quotes grouping words as the
//! shell does; each command is judged like a plain one, nested scripts
//! (`bash -c`, `eval`, substitutions) are judged in turn, and redirect
//! targets are checked. Only text a reader cannot see (piped into a shell,
//! a substitution run as code, an unbalanced line) is judged by what it
//! mentions instead.

use crate::permissions::shell_words::{WRAPPER_SHELLS, plain_words, unwrap_shell};

use super::lex::{Heredoc, Segment, Sub, lex, substitutions};
use super::{ApprovalScope, Base, OwnerOnly, Place, place};

type Verdict = Result<(), OwnerOnly>;

/// How deep commands may nest (`bash -c`, `eval`, substitutions) before
/// the command is the owner's.
const MAX_DEPTH: usize = 6;

/// Judge one command line, run in `cwd` (the worktree when `None`).
pub(super) fn judge(command: &str, cwd: Option<&str>, scope: &ApprovalScope) -> Verdict {
    let command = command.trim();
    if command.is_empty() {
        return Err(OwnerOnly::new("it does not show the command it would run"));
    }
    let mut state = State::new(Base::start(cwd, scope));
    judge_text(command, &mut state, scope)
}

/// Judge `text`, a command line, from `state`.
fn judge_text(text: &str, state: &mut State, scope: &ApprovalScope) -> Verdict {
    if state.depth > MAX_DEPTH {
        return Err(OwnerOnly::new("it nests commands too deeply to read"));
    }
    let text = text.trim();
    // The review gate's path: one wrapper level around one plain command.
    if let Some(inner) = unwrap_shell(text)
        && let Some(words) = plain_words(inner)
    {
        return judge_words(&words, state, scope);
    }
    rough(text, state, scope)
}

/// What earlier segments of a compound command changed.
struct State {
    /// Where relative paths resolve (`cd` moves it).
    base: Base,
    /// A `git checkout`/`switch` to a protected branch came first.
    on_protected: bool,
    /// The words of the command whose output this one reads (`a | b`).
    feeder: Option<Vec<String>>,
    /// How deep in nested scripts this command is.
    depth: usize,
}

impl State {
    fn new(base: Base) -> Self {
        Self {
            base,
            on_protected: false,
            feeder: None,
            depth: 0,
        }
    }

    /// The state a nested script starts from.
    fn nested(&self) -> Self {
        Self {
            base: self.base.clone(),
            on_protected: self.on_protected,
            feeder: None,
            depth: self.depth + 1,
        }
    }
}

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

/// Drop leading assignments, shell keywords and the wrappers that run the
/// rest as a command (`env X=1`, `nohup`, `time`, `xargs`, ...). `sudo` and
/// an `env` that only prints are refused here. The flag is whether `xargs`
/// was passed: the command's arguments then come from its input.
fn strip_prefixes<'w, 'a>(mut words: &'w [&'a str]) -> Result<(&'w [&'a str], bool), OwnerOnly> {
    let mut via_xargs = false;
    loop {
        let Some(first) = words.first() else {
            return Ok((words, via_xargs));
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
            // Shell keywords and groups lead the command they guard.
            "if" | "then" | "else" | "elif" | "do" | "while" | "until" | "{" | "!" => {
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
                via_xargs = true;
                words = skip_flags(
                    &words[1..],
                    &["-I", "-n", "-P", "-L", "-d", "-s", "-E", "-a"],
                );
            }
            _ => return Ok((words, via_xargs)),
        }
    }
}

/// How a shell is called: whether its flags hand it a script (`-c`
/// anywhere among them, alone or in a cluster such as `-ec` or `-euc`) or
/// tell it to read its input (`-s`), and the words after its flags.
struct ShellCall<'w, 'a> {
    script_flag: bool,
    stdin_flag: bool,
    rest: &'w [&'a str],
}

fn shell_call<'w, 'a>(args: &'w [&'a str]) -> ShellCall<'w, 'a> {
    let mut call = ShellCall {
        script_flag: false,
        stdin_flag: false,
        rest: args,
    };
    let mut i = 0;
    while let Some(arg) = args.get(i) {
        i += 1;
        match *arg {
            // Flags that take an argument.
            "-o" | "+o" | "-O" | "+O" | "--rcfile" | "--init-file" => i += 1,
            "--" => break,
            "/c" | "/C" | "-Command" | "-command" => {
                call.script_flag = true;
                break;
            }
            a if a.starts_with("--") => {}
            a => {
                let Some(cluster) = a.strip_prefix('-').or_else(|| a.strip_prefix('+')) else {
                    i -= 1;
                    break;
                };
                if cluster.is_empty() || !cluster.chars().all(|c| c.is_ascii_alphabetic()) {
                    i -= 1;
                    break;
                }
                call.script_flag |= cluster.contains('c');
                call.stdin_flag |= cluster.contains('s');
            }
        }
    }
    call.rest = args.get(i..).unwrap_or_default();
    call
}

/// Whether a shell called with `args` reads its script from its input.
fn shell_reads_input(args: &[&str]) -> bool {
    let call = shell_call(args);
    !call.script_flag && (call.stdin_flag || call.rest.is_empty())
}

/// Interpreters whose one-liners are judged by what they mention.
fn is_interpreter(name: &str) -> bool {
    name.starts_with("python")
        || matches!(
            name,
            "node" | "nodejs" | "ruby" | "perl" | "php" | "deno" | "bun"
        )
}

/// The code of an interpreter one-liner (`python -c <code>`, `node -e`,
/// `perl -pi -e`, …), and the words after it.
fn one_liner<'w, 'a>(args: &'w [&'a str]) -> Option<(&'a str, &'w [&'a str])> {
    let at = args
        .iter()
        .position(|a| matches!(*a, "-c" | "-e" | "-E" | "--eval" | "-p" | "--print" | "-r"))?;
    Some((args.get(at + 1)?, args.get(at + 2..).unwrap_or_default()))
}

/// Commands that delete or overwrite the paths they are given.
const OVERWRITE_VERBS: &[&str] = &[
    "rm", "rmdir", "unlink", "shred", "truncate", "mv", "cp", "ln", "install", "rsync", "dd",
    "tee", "chmod", "chown", "chgrp", "sed", "touch",
];

/// Whether the command feeding an `xargs` names only paths inside the
/// worktree, and is one that lists paths.
fn fed_from_worktree(state: &State, scope: &ApprovalScope) -> bool {
    let Some(feeder) = &state.feeder else {
        return false;
    };
    let words: Vec<&str> = feeder.iter().map(String::as_str).collect();
    let Ok((words, _)) = strip_prefixes(&words) else {
        return false;
    };
    let Some((first, args)) = words.split_first() else {
        return false;
    };
    let lists = matches!(
        command_name(first).as_str(),
        "find" | "fd" | "ls" | "git" | "rg" | "grep" | "echo" | "printf"
    );
    // From a directory outside the worktree, even a bare `ls` lists
    // paths outside it.
    lists
        && place(".", &state.base, scope) == Place::Inside
        && positional(args)
            .iter()
            .all(|w| place(w, &state.base, scope) == Place::Inside)
}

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
    let (words, via_xargs) = strip_prefixes(words)?;
    let Some((first, args)) = words.split_first() else {
        return Ok(());
    };
    let name = command_name(first);
    if via_xargs && OVERWRITE_VERBS.contains(&name.as_str()) && !fed_from_worktree(state, scope) {
        return Err(OwnerOnly::new(format!(
            "it runs `{name}` on paths read from its input (`xargs`), which may be outside \
             the run's worktree"
        )));
    }
    let pos = positional(args);
    match name.as_str() {
        "cd" | "pushd" | "chdir" | "set-location" | "sl" => {
            state.base = state.base.cd(pos.first().copied());
            Ok(())
        }
        "eval" | "invoke-expression" | "iex" => {
            judge_text(&args.join(" "), &mut state.nested(), scope)
        }
        _ if is_shell(&name) => {
            let call = shell_call(args);
            match call.rest.first() {
                // `cmd /c` and PowerShell's `-Command` run every word after
                // the flag; a POSIX shell's script is one word.
                Some(_)
                    if call.script_flag
                        && matches!(name.as_str(), "cmd" | "pwsh" | "powershell") =>
                {
                    judge_text(&call.rest.join(" "), &mut state.nested(), scope)
                }
                Some(script) if call.script_flag => judge_text(script, &mut state.nested(), scope),
                // Reads its input: judged where that input comes from.
                None => Ok(()),
                _ if call.stdin_flag => {
                    match mention_in(call.rest.iter().copied(), &state.base, scope) {
                        Some(what) => Err(hidden(what)),
                        None => Ok(()),
                    }
                }
                // A script file in the worktree runs like any command of the
                // run; anything else is text nobody reads.
                Some(file) if place(file, &state.base, scope) == Place::Inside => Ok(()),
                Some(_) => match mention_in(call.rest.iter().copied(), &state.base, scope) {
                    Some(what) => Err(hidden(what)),
                    None => Ok(()),
                },
            }
        }
        _ if is_interpreter(&name) => {
            let touched = one_liner(args).and_then(|(code, rest)| {
                std::iter::once(code)
                    .chain(rest.iter().copied())
                    .find_map(|text| code_mention(text, &state.base, scope))
            });
            match touched {
                Some(what) => Err(OwnerOnly::new(format!(
                    "its `{name}` one-liner touches {what}"
                ))),
                None => Ok(()),
            }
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
        "sed" => sed(args, state, scope),
        "curl" => curl(args, state, scope),
        "wget" => wget(args, state, scope),
        "tar" | "bsdtar" | "gtar" => tar(args, state, scope),
        "unzip" => {
            let dir = args
                .iter()
                .position(|a| *a == "-d")
                .and_then(|at| args.get(at + 1).copied())
                .unwrap_or(".");
            targets(&[dir], "extracts into", state, scope)
        }
        "chmod" | "chown" | "chgrp" => {
            let recursive = args.iter().any(|a| {
                *a == "--recursive"
                    || (a.starts_with('-') && !a.starts_with("--") && a.contains('R'))
            });
            if recursive {
                targets(pos.get(1..).unwrap_or_default(), "changes", state, scope)
            } else {
                Ok(())
            }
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

/// `sed -i`: the files it edits in place.
fn sed(args: &[&str], state: &State, scope: &ApprovalScope) -> Verdict {
    let in_place = args.iter().any(|a| {
        a.starts_with("--in-place")
            || (a.starts_with('-') && !a.starts_with("--") && a.contains('i'))
    });
    if !in_place {
        return Ok(());
    }
    let mut has_script = false;
    let mut pos = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "-e" | "-f" | "--expression" | "--file" => {
                has_script = true;
                iter.next();
            }
            a if a.starts_with("--expression=") || a.starts_with("--file=") => has_script = true,
            a if a.starts_with('-') && a.len() > 1 => {}
            a => pos.push(a),
        }
    }
    let files = if has_script {
        &pos[..]
    } else {
        pos.get(1..).unwrap_or_default()
    };
    targets(files, "edits in place", state, scope)
}

/// Where `curl` writes: `-o`/`--output`, and with `-O` the current (or
/// `--output-dir`) directory.
fn curl(args: &[&str], state: &State, scope: &ApprovalScope) -> Verdict {
    let mut outs: Vec<&str> = Vec::new();
    let mut remote_name = false;
    let mut dir = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "--output" => outs.extend(iter.next().copied()),
            "--output-dir" => dir = iter.next().copied(),
            "--remote-name" | "--remote-name-all" => remote_name = true,
            a if a.starts_with("--output=") => outs.push(&a["--output=".len()..]),
            a if a.starts_with("--output-dir=") => dir = Some(&a["--output-dir=".len()..]),
            a if a.starts_with('-') && !a.starts_with("--") => {
                let flags = &a[1..];
                remote_name |= flags.contains('O');
                if let Some(at) = flags.find('o') {
                    let rest = &flags[at + 1..];
                    if rest.is_empty() {
                        outs.extend(iter.next().copied());
                    } else {
                        outs.push(rest);
                    }
                }
            }
            _ => {}
        }
    }
    if remote_name {
        outs.push(dir.unwrap_or("."));
    }
    outs.retain(|o| *o != "-");
    targets(&outs, "downloads to", state, scope)
}

/// Where `wget` writes: `-O`/`--output-document`, else the current (or
/// `-P`) directory.
fn wget(args: &[&str], state: &State, scope: &ApprovalScope) -> Verdict {
    let mut outs: Vec<&str> = Vec::new();
    let mut dir = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match *arg {
            "-O" | "--output-document" => outs.extend(iter.next().copied()),
            "-P" | "--directory-prefix" => dir = iter.next().copied(),
            a if a.starts_with("--output-document=") => {
                outs.push(&a["--output-document=".len()..]);
            }
            a if a.starts_with("--directory-prefix=") => {
                dir = Some(&a["--directory-prefix=".len()..]);
            }
            a if a.starts_with("-O") => outs.push(&a[2..]),
            a if a.starts_with("-P") => dir = Some(&a[2..]),
            // A cluster such as `-qO`.
            a if a.starts_with('-') && !a.starts_with("--") && a.contains('O') => {
                let rest = &a[a.find('O').unwrap_or(0) + 1..];
                if rest.is_empty() {
                    outs.extend(iter.next().copied());
                } else {
                    outs.push(rest);
                }
            }
            _ => {}
        }
    }
    if outs.is_empty() {
        outs.push(dir.unwrap_or("."));
    }
    outs.retain(|o| *o != "-");
    targets(&outs, "downloads to", state, scope)
}

/// `tar`: extracting writes into `-C` (or the current directory); creating
/// writes the `-f` archive.
fn tar(args: &[&str], state: &State, scope: &ApprovalScope) -> Verdict {
    // Short flag clusters: the first word (old style `xzf`) and `-xzf`.
    let clusters: Vec<(usize, &str)> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            (*i == 0 && !a.starts_with("--")) || (a.starts_with('-') && !a.starts_with("--"))
        })
        .map(|(i, a)| (i, a.trim_start_matches('-')))
        .filter(|(_, a)| a.chars().all(|c| c.is_ascii_alphabetic()))
        .collect();
    let long = |names: &[&str]| args.iter().any(|a| names.contains(a));
    let extract = long(&["--extract", "--get"]) || clusters.iter().any(|(_, c)| c.contains('x'));
    let create = long(&["--create", "--append", "--update"])
        || clusters.iter().any(|(_, c)| c.contains(['c', 'r', 'u']));
    let mut dir = ".";
    let mut file = None;
    let mut iter = args.iter().enumerate();
    while let Some((i, arg)) = iter.next() {
        match *arg {
            "-C" | "--directory" => {
                if let Some((_, d)) = iter.next() {
                    dir = d;
                }
            }
            "--file" => file = iter.next().map(|(_, f)| *f),
            a if a.starts_with("--directory=") => dir = &a["--directory=".len()..],
            a if a.starts_with("--file=") => file = Some(&a["--file=".len()..]),
            _ if clusters.iter().any(|(at, c)| *at == i && c.contains('f')) => {
                file = args.get(i + 1).copied();
            }
            _ => {}
        }
    }
    if extract {
        targets(&[dir], "extracts into", state, scope)?;
    }
    if create && let Some(file) = file.filter(|f| *f != "-") {
        targets(&[file], "writes", state, scope)?;
    }
    Ok(())
}

/// Directories a one-liner may name although they are outside the worktree.
fn temp_path(path: &str) -> bool {
    [
        "/tmp",
        "/private/tmp",
        "/var/folders",
        "/private/var/folders",
        "/dev",
    ]
    .iter()
    .any(|t| path == *t || path.starts_with(&format!("{t}/")))
}

/// What an interpreter one-liner's code reaches outside the worktree: the
/// home folder, a credential, an absolute path (temp dirs aside) or a `..`
/// escape.
fn code_mention(code: &str, base: &Base, scope: &ApprovalScope) -> Option<String> {
    let home = [
        "$HOME",
        "${HOME}",
        "expanduser",
        "homedir",
        "Path.home",
        "\"HOME\"",
        "'HOME'",
    ];
    if home.iter().any(|m| code.contains(m)) {
        return Some("your home folder".to_string());
    }
    let tokens = code.split(|c: char| !(c.is_ascii_alphanumeric() || "._~/-+@%:\\".contains(c)));
    for token in tokens.filter(|t| !t.is_empty()) {
        if let Some(what) = credential_path(token, base, scope) {
            return Some(what);
        }
        if token.starts_with('~') {
            return Some(format!("`{token}`, your home folder"));
        }
        let rooted = token.starts_with('/') && token.split('/').any(|p| !p.is_empty());
        let escapes = token.split(['/', '\\']).any(|p| p == "..");
        if ((rooted && !temp_path(token)) || escapes) && place(token, base, scope) == Place::Outside
        {
            return Some(format!("`{token}`, outside the run's worktree"));
        }
    }
    None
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
        let mut inner = state.nested();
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
        feeder: None,
        depth: state.depth,
    };
    let pos = positional(rest);
    match sub {
        "push" => push(rest, scope, state.on_protected),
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
fn push(rest: &[&str], scope: &ApprovalScope, on_protected: bool) -> Verdict {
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
    // After a checkout of a protected branch, a push of the current branch
    // pushes that branch.
    if on_protected && pos.iter().skip(1).all(|spec| *spec == "HEAD") {
        return Err(OwnerOnly::new(
            "it pushes the protected branch it checked out",
        ));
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
// Compound command lines
// ---------------------------------------------------------------------------

/// Redirect targets that write nowhere.
fn harmless_device(target: &str) -> bool {
    matches!(
        target.to_ascii_lowercase().as_str(),
        "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty" | "nul" | "$null"
    )
}

/// The index of `words`' command once prefixes are dropped, and its name.
fn command_at(words: &[&str]) -> Option<(usize, String)> {
    let (rest, _) = strip_prefixes(words).ok()?;
    let first = rest.first()?;
    Some((words.len() - rest.len(), command_name(first)))
}

/// Whether a segment runs what it reads on its input as code: a shell with
/// no script flag, an interpreter with no one-liner, or `source`.
fn runs_its_input(segment: &Segment) -> bool {
    let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
    let Some((at, name)) = command_at(&words) else {
        return false;
    };
    let args = &words[at + 1..];
    (is_shell(&name) && shell_reads_input(args))
        || (is_interpreter(&name) && one_liner(args).is_none())
        || matches!(name.as_str(), "source" | ".")
}

/// Whether a substitution's output runs as code: it stands in the command
/// itself, or is handed to `eval`, `source` or a shell's script flag.
fn runs_as_code(segment: &Segment, sub: &Sub) -> bool {
    let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
    let Some((at, name)) = command_at(&words) else {
        return sub.word >= words.len().saturating_sub(1);
    };
    sub.word == at
        || (sub.word > at
            && (matches!(
                name.as_str(),
                "eval" | "invoke-expression" | "iex" | "source" | "."
            ) || (is_shell(&name) && shell_call(&words[at + 1..]).script_flag)))
}

/// Command words that make hidden text the owner's.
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

/// What sensitive thing `words` (text that is not judged as commands)
/// mention: a sensitive verb, a credential path, or a `~`/`..` path out of
/// the worktree.
fn mention_in<'a>(
    words: impl IntoIterator<Item = &'a str>,
    base: &Base,
    scope: &ApprovalScope,
) -> Option<String> {
    for word in words {
        for part in word.split_whitespace() {
            if SENSITIVE_WORDS.contains(&command_name(part).as_str()) {
                return Some(format!("`{part}`"));
            }
            if let Some(what) = credential_path(part, base, scope) {
                return Some(what);
            }
            let escapes = part.split(['/', '\\']).any(|p| p == "..");
            if (part.starts_with('~') || escapes) && place(part, base, scope) != Place::Inside {
                return Some(format!("`{part}`, outside the run's worktree"));
            }
        }
    }
    None
}

/// Every word of `segment`, its redirects, its substitutions' text and its
/// here-documents.
fn all_words(segment: &Segment) -> Vec<&str> {
    segment
        .words
        .iter()
        .chain(&segment.writes)
        .chain(&segment.reads)
        .map(String::as_str)
        .chain(segment.subs.iter().map(|s| s.text.as_str()))
        .chain(segment.heredocs.iter().map(|doc| doc.body.as_str()))
        .collect()
}

fn hidden(what: String) -> OwnerOnly {
    OwnerOnly::new(format!(
        "it runs text that cannot be read with confidence and mentions {what}"
    ))
}

/// Judge a here-document fed to the command `words`: a shell reading it
/// runs each line as a command, an interpreter runs it as code; anything
/// else reads it as data.
fn heredoc(words: &[&str], doc: &Heredoc, state: &State, scope: &ApprovalScope) -> Verdict {
    // An unquoted delimiter: the shell runs the body's substitutions
    // whoever reads it.
    if doc.expands {
        for sub in substitutions(&doc.body) {
            judge_text(&sub, &mut state.nested(), scope)?;
        }
    }
    let body = doc.body.as_str();
    let Some((at, name)) = command_at(words) else {
        return Ok(());
    };
    let args = &words[at + 1..];
    if is_shell(&name) && shell_reads_input(args) {
        for line in body.lines() {
            judge_text(line, &mut state.nested(), scope)?;
        }
    } else if is_interpreter(&name)
        && one_liner(args).is_none()
        && let Some(what) = code_mention(body, &state.base, scope)
    {
        return Err(OwnerOnly::new(format!(
            "the `{name}` code it is fed touches {what}"
        )));
    }
    Ok(())
}

/// Judge a command line that is not one plain word list.
fn rough(text: &str, state: &mut State, scope: &ApprovalScope) -> Verdict {
    let start = state.base.clone();
    let lexed = lex(text);
    let segments = &lexed.segments;
    let mut previous: Option<Vec<String>> = None;
    for (i, segment) in segments.iter().enumerate() {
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
        targets(&writes, "writes", state, scope)?;
        state.feeder = if segment.piped { previous.take() } else { None };
        let words: Vec<&str> = segment.words.iter().map(String::as_str).collect();
        judge_words(&words, state, scope)?;
        for doc in &segment.heredocs {
            heredoc(&words, doc, state, scope)?;
        }
        for sub in &segment.subs {
            judge_text(&sub.text, &mut state.nested(), scope)?;
            // The substitution's output, run as code, is hidden.
            if runs_as_code(segment, sub)
                && let Some(what) = mention_in([sub.text.as_str()], &state.base, scope)
            {
                return Err(hidden(what));
            }
        }
        // What this segment prints, a shell runs: hidden.
        if segments
            .get(i + 1)
            .is_some_and(|next| next.piped && runs_its_input(next))
            && let Some(what) = mention_in(all_words(segment), &state.base, scope)
        {
            return Err(hidden(what));
        }
        previous = Some(segment.words.clone());
    }
    state.feeder = None;
    if !lexed.balanced
        && let Some(what) = mention_in(segments.iter().flat_map(all_words), &start, scope)
    {
        return Err(hidden(what));
    }
    Ok(())
}
