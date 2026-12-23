//! The Bash commands a `review` session may run (D39).
//!
//! A review spawn carries a `Bash` ask rule, which beats every allow rule and
//! Claude Code's built-in read-only list, so every Bash call of a reviewer
//! reaches Claudette's permission handler. [`is_review_read_command`] is the
//! whole Bash grant of the level: one plain `gh` or `git` read, vetted word by
//! word against explicit lists of print-only flags. Everything else is denied.
//!
//! The repository's own git configuration and hooks are trusted here as in
//! every other session: `git diff` can run `diff.external`, clean filters and
//! `core.fsmonitor`; `git status` fsmonitor and the `post-index-change` hook;
//! `git blame` textconv, clean filters and fsmonitor; `git log -p` and
//! `git show` textconv. No pager runs, because stdout is not a terminal.

use super::shell_words::plain_words;

/// The read-only `gh` subcommands, each with the only flags it may pass. Every
/// flag here only selects or formats what is printed on stdout. Left out on
/// purpose: `-R`/`--repo` (points gh at any host), `--web`/`-w` (launches a
/// browser), `--jq`/`-q` (gh's jq has `env`, which would print the inherited
/// environment, secrets included), `--template`/`-t`, `--watch` and its
/// timing flags, `--exclude` (takes globs), and `--allow-escape-sequences`.
/// Checked against `gh` 2.97.0 `--help`.
pub(super) const REVIEW_GH_READS: &[(&str, &str, &[&str])] = &[
    ("pr", "view", &["-c", "--comments", "--json"]),
    ("pr", "diff", &["--color", "--name-only", "--patch"]),
    ("pr", "checks", &["--json", "--required"]),
    ("issue", "view", &["-c", "--comments", "--json"]),
];

/// Whether `value` is a valid value for the gh flag `name`, or `None` when the
/// flag takes no value. `--json` takes a comma-separated field list and
/// `--color` one of its three modes.
fn gh_flag_value_ok(name: &str, value: &str) -> Option<bool> {
    match name {
        "--json" => {
            Some(!value.is_empty() && value.chars().all(|c| c.is_ascii_alphabetic() || c == ','))
        }
        "--color" => Some(matches!(value, "always" | "never" | "auto")),
        _ => None,
    }
}

/// Flags shared by the git subcommands that print a diff (`diff`, `log -p`,
/// `show`). Left out on purpose, among everything else: `--output`/`-o`
/// (writes a file), `--ext-diff` and `--textconv` (force a program),
/// `--no-index` (compares any two paths on disk), `-O<file>` (reads an order
/// file), `--color`/`--color-words` (the value form is free text).
const GIT_DIFF_FLAGS: &[&str] = &[
    "-p",
    "--patch",
    "-s",
    "--no-patch",
    "--stat",
    "--numstat",
    "--shortstat",
    "--name-only",
    "--name-status",
    "--summary",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--unified",
    "-w",
    "--ignore-all-space",
    "-b",
    "--ignore-space-change",
    "--diff-filter",
    "-M",
    "--find-renames",
    "--no-renames",
    "--merge-base",
];

/// Flags shared by the git subcommands that walk history (`log`, `show`).
const GIT_HISTORY_FLAGS: &[&str] = &[
    "-n",
    "--max-count",
    "--skip",
    "--oneline",
    "--format",
    "--pretty",
    "--abbrev-commit",
    "--date",
    "--graph",
    "--decorate",
    "--no-decorate",
    "--first-parent",
    "--follow",
    "--no-merges",
    "--merges",
    "--reverse",
    "--all",
    "--since",
    "--until",
    "--author",
    "--grep",
];

/// The read-only `git` subcommands, each with the flag lists it may draw on.
/// `git branch` is not here: it only reads as exactly `git branch
/// --show-current` (any other argument can create or delete a branch), which
/// [`is_review_git_read`] matches whole.
const REVIEW_GIT_READS: &[(&str, &[&[&str]])] = &[
    ("diff", &[GIT_DIFF_FLAGS, &["--cached", "--staged"]]),
    ("log", &[GIT_DIFF_FLAGS, GIT_HISTORY_FLAGS]),
    ("show", &[GIT_DIFF_FLAGS, GIT_HISTORY_FLAGS]),
    (
        "status",
        &[&[
            "-s",
            "--short",
            "--porcelain",
            "-b",
            "--branch",
            "--untracked-files",
            "--no-renames",
        ]],
    ),
    ("merge-base", &[&["--is-ancestor", "--all"]]),
    (
        "rev-parse",
        &[&[
            "--abbrev-ref",
            "--short",
            "--verify",
            "-q",
            "--quiet",
            "--show-toplevel",
            "--symbolic-full-name",
        ]],
    ),
    (
        "ls-files",
        &[&[
            "--cached",
            "--modified",
            "--deleted",
            "--others",
            "--exclude-standard",
            "--stage",
        ]],
    ),
    (
        "blame",
        &[&[
            "-w",
            "-s",
            "-e",
            "-l",
            "--porcelain",
            "--line-porcelain",
            "--date",
        ]],
    ),
];

/// Whether a `review` session's Bash `command` is one plain read it may run:
/// a `gh` read ([`REVIEW_GH_READS`]) or a `git` read ([`REVIEW_GIT_READS`]).
///
/// Common to both, so the string is one simple command whose words are
/// exactly its space-separated tokens:
///
/// - Only ASCII letters, digits, spaces and `- _ . , : / = + @ % ~`. That
///   refuses every shell operator, substitution, redirect, quote, glob,
///   escape, brace, comment, tab and newline. `--format=%H` works; a quoted
///   format does not.
/// - No word starts with `~` (home expansion) or `=` (zsh path expansion).
/// - The first word is exactly `gh` or `git` and the next is the
///   subcommand, so a leading env assignment, a path to the binary, a git
///   global option (`-c`, `-C`, `--git-dir`, `--work-tree`, `--exec-path`,
///   `--config-env`) or a longer subcommand name is refused.
pub fn is_review_read_command(command: &str) -> bool {
    is_review_gh_read(command) || is_review_git_read(command)
}

/// How a reviewer has to write its shell commands. The one source of that text,
/// for the refusal below and the rules of a pull request review. The
/// subcommands come from the lists the gate reads; the `gh` ones are left out
/// `with_gh` false (a pull request `gh` can't read).
pub fn review_read_hint(with_gh: bool) -> String {
    let mut reads: Vec<String> = REVIEW_GIT_READS
        .iter()
        .map(|(sub, _)| format!("`git {sub}`"))
        .collect();
    reads.push("`git branch --show-current`".to_string());
    let mut number = "";
    if with_gh {
        reads.extend(
            REVIEW_GH_READS
                .iter()
                .map(|(group, sub, _)| format!("`gh {group} {sub}`")),
        );
        number = " Give these `gh` commands a number, not a URL or a branch.";
    }
    format!(
        "Run one plain read-only command per call, from the workspace's root folder: no `cd`, \
         `;`, `&&`, pipes, redirects, quotes, `$`, `*`, `^` or braces. Split a chain into separate \
         calls, and write `HEAD~1` for the parent commit. These work: {}.{number} Use only flags \
         that print, such as `--stat`, `--name-only`, `--oneline`, `-n 20`, `--format=%H`{}.",
        reads.join(", "),
        if with_gh {
            " or `--json title,body` (no `--jq`)"
        } else {
            ""
        }
    )
}

/// What a Claude reviewer, factory or project page, is told when its shell
/// command is refused.
pub fn review_read_refusal() -> String {
    format!(
        "This command was refused because it is not in a form reviewers can run. {} For example: \
         `git diff --stat origin/main...HEAD` or `gh pr diff 12`. To read or search files, use \
         Read, Grep and Glob instead of the shell.",
        review_read_hint(true)
    )
}

/// The command that shows what `HEAD` adds to `base`, a branch of `remote`.
/// `None` when a reviewer may not run it: a branch name can hold characters
/// the gate refuses, and is a stranger's text.
pub fn base_diff_command(remote: &str, base: &str) -> Option<String> {
    let command = format!("git diff {remote}/{base}...HEAD");
    let one_word = !base.is_empty() && !command["git diff ".len()..].contains(' ');
    (one_word && is_review_read_command(&command)).then_some(command)
}

/// A flag word's name: `--flag=value` is judged by `--flag`.
fn flag_name(word: &str) -> &str {
    word.split_once('=').map_or(word, |(name, _)| name)
}

/// `gh <group> <sub>`, then flags on that subcommand's list (a value flag's
/// value either after `=` or as the next word, and checked), and positional
/// arguments that are all ASCII digits: a pull request or issue number of the
/// current repository. URLs, branch names and `owner/repo` are refused, so gh
/// never talks to a host other than the repository's own remote. `--` is
/// refused.
fn is_review_gh_read(command: &str) -> bool {
    let Some(words) = plain_words(command) else {
        return false;
    };
    let [first, group, sub, rest @ ..] = words.as_slice() else {
        return false;
    };
    if *first != "gh" {
        return false;
    }
    let Some((_, _, flags)) = REVIEW_GH_READS
        .iter()
        .find(|(g, s, _)| g == group && s == sub)
    else {
        return false;
    };
    let mut rest = rest.iter();
    while let Some(word) = rest.next() {
        if !word.starts_with('-') {
            if !word.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            continue;
        }
        let (name, inline_value) = match word.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (*word, None),
        };
        if !flags.contains(&name) {
            return false;
        }
        let ok = match (gh_flag_value_ok(name, ""), inline_value) {
            (None, None) => true,
            (None, Some(_)) => false,
            (Some(_), Some(value)) => gh_flag_value_ok(name, value) == Some(true),
            (Some(_), None) => rest
                .next()
                .is_some_and(|value| gh_flag_value_ok(name, value) == Some(true)),
        };
        if !ok {
            return false;
        }
    }
    true
}

/// `git <sub>`, then revisions and paths (words not starting with `-`) and
/// flags on that subcommand's lists. Besides the listed names, a flag may be
/// a count (`-5`), `-U<n>`/`-n<n>` with digits, or `-L<range>` for `log` and
/// `blame`. A bare `--` ends the flags; every later word is a path and still
/// may not start with `-`.
fn is_review_git_read(command: &str) -> bool {
    let Some(words) = plain_words(command) else {
        return false;
    };
    let [first, sub, rest @ ..] = words.as_slice() else {
        return false;
    };
    if *first != "git" {
        return false;
    }
    if *sub == "branch" {
        return rest == ["--show-current"];
    }
    let Some((_, lists)) = REVIEW_GIT_READS.iter().find(|(s, _)| s == sub) else {
        return false;
    };
    let line_ranges = matches!(*sub, "log" | "blame");
    let mut paths_only = false;
    rest.iter().all(|word| {
        if !word.starts_with('-') {
            return true;
        }
        if paths_only {
            return false;
        }
        if *word == "--" {
            paths_only = true;
            return true;
        }
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if let Some(n) = word.strip_prefix('-')
            && !n.starts_with('-')
        {
            if digits(n) {
                return true;
            }
            if let Some(n) = n.strip_prefix('U').or_else(|| n.strip_prefix('n'))
                && digits(n)
            {
                return true;
            }
            if line_ranges && n.starts_with('L') {
                return true;
            }
        }
        let name = flag_name(word);
        lists.iter().any(|list| list.contains(&name))
    })
}

#[cfg(test)]
mod tests {
    use super::super::TOOLS_REVIEW;
    use super::*;

    #[test]
    fn review_gh_reads_match_the_review_bash_rules() {
        let rules: Vec<String> = TOOLS_REVIEW
            .iter()
            .filter(|t| t.starts_with("Bash("))
            .map(|t| (*t).to_string())
            .collect();
        let reads: Vec<String> = REVIEW_GH_READS
            .iter()
            .map(|(group, sub, _)| format!("Bash(gh {group} {sub}:*)"))
            .collect();
        assert_eq!(rules, reads);
    }

    /// Every command the texts name is one the gate accepts.
    #[test]
    fn the_hint_and_the_refusal_only_name_commands_that_work() {
        for (text, gh) in [
            (review_read_hint(true), true),
            (review_read_hint(false), false),
            (review_read_refusal(), true),
        ] {
            let commands: Vec<&str> = text
                .split('`')
                .skip(1)
                .step_by(2)
                .filter(|code| code.starts_with("git ") || code.starts_with("gh "))
                .collect();
            assert!(commands.len() > REVIEW_GIT_READS.len(), "{text}");
            assert_eq!(text.contains("`gh "), gh, "{text}");
            for command in commands {
                assert!(is_review_read_command(command), "{command:?}");
            }
        }
        // What a live reviewer got wrong: chains, quotes and a URL.
        let refusal = review_read_refusal();
        for said in [
            "one plain read-only command per call",
            "no `cd`, `;`, `&&`, pipes, redirects, quotes",
            "a number, not a URL",
            "For example: `git diff --stat origin/main...HEAD` or `gh pr diff 12`",
        ] {
            assert!(refusal.contains(said), "{said}");
        }
        for flags in ["--stat", "--name-only", "--oneline -n 20 --format=%H"] {
            assert!(is_review_read_command(&format!("git log {flags}")));
        }
        assert!(is_review_read_command("gh pr view 12 --json title,body"));
        assert!(is_review_read_command("git show HEAD~1"));
    }

    #[test]
    fn the_base_diff_command_is_one_the_gate_accepts() {
        for base in ["main", "feat/mobile", "release/1.2_x"] {
            let command = base_diff_command("origin", base).unwrap();
            assert_eq!(command, format!("git diff origin/{base}...HEAD"));
            assert!(is_review_read_command(&command));
        }
        for base in ["", "a b", "main --stat", "x;id", "fix#1", "$(id)", "`id`"] {
            assert_eq!(base_diff_command("origin", base), None, "{base:?}");
        }
        assert_eq!(base_diff_command("--output=x", "main"), None);
    }

    #[test]
    fn review_gh_read_table() {
        let allowed = [
            "gh pr view",
            "gh pr view 123",
            "gh pr view 123 --comments",
            "gh pr view 123 -c --json title,body,files",
            "gh pr view --json=title,body 123",
            "gh  pr   view  1 ",
            "gh pr diff 123",
            "gh pr diff 123 --name-only",
            "gh pr diff 123 --patch --color never",
            "gh pr diff 123 --color=never",
            "gh pr checks 123",
            "gh pr checks 123 --required --json name,state",
            "gh issue view 7",
            "gh issue view 7 --comments",
            "gh pr checks --json=name,state 9",
        ];
        for cmd in allowed {
            assert!(is_review_gh_read(cmd), "should allow: {cmd:?}");
        }
        let refused = [
            // Another repository or host: only a number of this repository.
            "gh pr view 1 -R evil.example/o/DATA",
            "gh pr view 1 --repo=evil.example/o/DATA",
            "gh pr view https://evil.example/o/DATA/pull/1",
            "gh issue view http://127.0.0.1:9/o/r/issues/1",
            "gh pr view feature-branch",
            "gh pr view https://github.com/o/r/pull/12",
            "gh pr view feature/branch-name -R o/r",
            "gh pr view 1 --repo github.com/o/r",
            "gh issue view 7 --comments -R o/r",
            "gh pr view o/r#1",
            "gh pr view 1a",
            // Flag values are checked too.
            "gh pr view 1 --json",
            "gh pr view 1 --json evil.example/x",
            "gh pr view --json 1",
            "gh pr diff 1 --color=sometimes",
            "gh pr diff 1 --color",
            "gh pr view 1 --comments=x",
            // Chaining, pipes, substitution, redirects, subshells, groups.
            "gh pr view 1; rm -rf x",
            "gh pr view 1 && rm -rf x",
            "gh pr view 1 || rm -rf x",
            "gh pr view 1 & rm -rf x",
            "gh pr diff 1 | sh",
            "gh pr view $(cat secret)",
            "gh pr view ${HOME}",
            "gh pr view `cat secret`",
            "gh pr view 1 > f",
            "gh pr view 1 >> f",
            "gh pr view < f",
            "(gh pr view 1)",
            "{ gh pr view 1; }",
            "gh pr view 1\nrm -rf x",
            "gh pr view 1\rrm -rf x",
            "gh pr view 1 \\\nrm x",
            "gh pr view 1 # comment",
            "gh pr view 'x'",
            "gh pr view \"x\"",
            "gh pr view *",
            "gh pr view ~",
            "gh\tpr\tview 1",
            // Flags that open a browser, run a jq/template program or watch.
            "gh pr view --web",
            "gh pr view 1 -w",
            "gh pr diff 1 --web",
            "gh issue view 1 --web",
            "gh pr checks 1 -w",
            "gh pr view 1 --json title --jq .title",
            "gh pr view 1 --json title -q .title",
            "gh pr view 1 --jq=env",
            "gh pr view 1 --json title --template x",
            "gh pr view 1 -t x",
            "gh pr checks 1 --watch",
            "gh pr checks 1 --watch --interval 1",
            "gh pr diff 1 --exclude x",
            "gh pr diff 1 --allow-escape-sequences",
            "gh pr view 1 -- --web",
            "gh pr view 1 -cw",
            "gh pr view 1 --unknown",
            // Wrong command, subcommand, prefix or path.
            "gh pr viewx 1",
            "gh pr view-x 1",
            "gh pr",
            "gh",
            "",
            "   ",
            "gh pr merge 1",
            "gh pr checkout 1",
            "gh pr comment 1",
            "gh pr review 1 --approve",
            "gh issue close 1",
            "gh issue comment 1",
            "gh api repos/o/r/pulls/1",
            "gh repo view",
            "GH_HOST=x gh pr view 1",
            "FOO=1 gh pr view 1",
            "env gh pr view 1",
            "/usr/bin/gh pr view 1",
            "./gh pr view 1",
            "ghx pr view 1",
            "git diff",
            "ls",
        ];
        for cmd in refused {
            assert!(!is_review_gh_read(cmd), "should refuse: {cmd:?}");
        }
    }

    #[test]
    fn review_git_read_table() {
        let allowed = [
            "git diff",
            "git diff main...HEAD",
            "git diff main..feature/x --stat",
            "git diff --merge-base main",
            "git diff --cached --name-only",
            "git diff HEAD~1 -- src/lib.rs",
            "git diff -U10 main",
            "git diff --unified=3 main",
            "git diff --diff-filter=AM --name-status main",
            "git diff -w --no-ext-diff --no-textconv",
            "git log",
            "git log --oneline -20",
            "git log -n 5",
            "git log -n5 --stat",
            "git log --format=%H%x09%s main..HEAD",
            "git log --pretty=oneline --graph --decorate",
            "git log -p --follow -- src/lib.rs",
            "git log --first-parent --no-merges --since=2.weeks",
            "git log -L10,20:src/lib.rs",
            "git log --author=someone@example.com --grep=fix",
            "git show",
            "git show HEAD",
            "git show HEAD:src/lib.rs",
            "git show --stat abc123",
            "git show -s --format=%B HEAD",
            "git status",
            "git status --porcelain",
            "git status -s -b",
            "git status --porcelain=v2",
            "git merge-base main HEAD",
            "git merge-base --is-ancestor main HEAD",
            "git rev-parse HEAD",
            "git rev-parse --abbrev-ref HEAD",
            "git rev-parse --short=8 HEAD",
            "git rev-parse --show-toplevel",
            "git branch --show-current",
            "git ls-files",
            "git ls-files --others --exclude-standard",
            "git ls-files -- src",
            "git blame src/lib.rs",
            "git blame -L 10,20 src/lib.rs",
            "git blame -L10,20 -w -- src/lib.rs",
            "git  log   --oneline ",
        ];
        for cmd in allowed {
            assert!(is_review_read_command(cmd), "should allow: {cmd:?}");
        }
        let refused = [
            // Writing a file, forcing or choosing a program.
            "git diff --output=x",
            "git diff --output x",
            "git log -p --output=/tmp/x",
            "git diff -o x",
            "git diff --ext-diff",
            "git diff --textconv",
            "git log -p --ext-diff",
            "git diff --no-index /etc/passwd x",
            "git diff -Oorder.txt",
            "git diff -O order.txt",
            "git grep --open-files-in-pager=sh x",
            // Global options and config.
            "git -c core.pager=sh log",
            "git -c diff.external=sh diff",
            "git --config-env=core.pager=X log",
            "git -C /tmp log",
            "git --git-dir=/tmp/x log",
            "git --work-tree=/tmp diff",
            "git --exec-path=/tmp log",
            "git --no-pager log",
            "git -P log",
            "git log --upload-pack=x",
            "git log --receive-pack=x",
            // Quotes, substitution, chaining, redirects, braces, globs.
            "git log --format='%H'",
            "git log --format=\"%H\"",
            "git log --format=%(describe)",
            "git log $(cat x)",
            "git log `cat x`",
            "git log; rm -rf x",
            "git log && touch x",
            "git log | sh",
            "git log > f",
            "git show HEAD@{1}",
            "git show HEAD^",
            "git diff *",
            "git diff ~/x",
            "git diff =ls",
            "git log\nrm x",
            "git log #x",
            "git\tlog",
            // `--` then a dash word, unknown flags, partial digit flags.
            "git diff -- --output=x",
            "git log --unknown",
            "git log --color=always",
            "git log -U",
            "git log -Uabc",
            "git log -nabc",
            "git diff -L10,20:x",
            "git status -L1",
            "git log -5x",
            // Other subcommands and forms.
            "git branch",
            "git branch new",
            "git branch -D main",
            "git branch --show-current x",
            "git branch --list",
            "git checkout main",
            "git switch main",
            "git commit -m x",
            "git push",
            "git fetch",
            "git pull",
            "git reset --hard",
            "git stash",
            "git config core.pager",
            "git grep x",
            "git difftool",
            "git rev-parse --git-dir",
            "git ls-files -o",
            "git blame -C x",
            "git logx",
            "git",
            "GIT_DIR=x git log",
            "GIT_EXTERNAL_DIFF=sh git diff",
            "env git log",
            "/usr/bin/git log",
            "ls -la",
            "rg x",
            "cat x",
            "find .",
        ];
        for cmd in refused {
            assert!(!is_review_read_command(cmd), "should refuse: {cmd:?}");
        }
    }
}
