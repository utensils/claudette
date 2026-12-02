//! Agent CLI recognition from a program name and its arguments. Pure, so it
//! can run on a live process snapshot or on argv before a spawn.

use super::AgentCli;

/// Which agent CLI `program args…` runs, if any.
///
/// `program` is the executable (path or bare name); `args` are the
/// arguments after it, as passed to `Command::new(program).args(args)`.
/// A full argv (with argv\[0\] repeating the program) is accepted too:
/// a leading arg with the same basename as `program` is skipped.
/// Matches the executable's basename, or, when the executable is a script
/// runtime (node, bun, deno, python), the script it runs: either a known
/// npm package path or the script's basename.
pub fn classify_argv(program: &str, args: &[String]) -> Option<AgentCli> {
    let base = stem(program);
    if let Some(cli) = by_name(&base) {
        return Some(cli);
    }
    let runtime = Runtime::of(&base)?;
    let args = match args.split_first() {
        Some((first, rest)) if stem(first) == base => rest,
        _ => args,
    };
    let script = runtime.script_arg(args)?;
    by_package_path(script).or_else(|| by_name(&stem(script)))
}

/// Lowercased basename with directories and a known executable/script
/// extension removed. Handles both `/` and `\` separators.
fn stem(path: &str) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = base.to_ascii_lowercase();
    for ext in [
        ".exe", ".cmd", ".bat", ".ps1", ".js", ".mjs", ".cjs", ".ts", ".py",
    ] {
        if let Some(s) = lower.strip_suffix(ext) {
            return s.to_string();
        }
    }
    lower
}

fn by_name(stem: &str) -> Option<AgentCli> {
    Some(match stem {
        "claude" | "claude-code" => AgentCli::Claude,
        "codex" => AgentCli::Codex,
        "agy" | "antigravity" => AgentCli::Antigravity,
        "gemini" => AgentCli::Gemini,
        "cursor-agent" => AgentCli::CursorAgent,
        "copilot" => AgentCli::Copilot,
        _ => return None,
    })
}

/// npm packages whose entry script has a generic name (`cli.js`,
/// `index.js`) so the basename alone says nothing.
fn by_package_path(script: &str) -> Option<AgentCli> {
    let norm = script.replace('\\', "/").to_ascii_lowercase();
    const PACKAGES: &[(&str, AgentCli)] = &[
        ("/@anthropic-ai/claude-code/", AgentCli::Claude),
        ("/@openai/codex/", AgentCli::Codex),
        ("/@google/gemini-cli/", AgentCli::Gemini),
        ("/@github/copilot/", AgentCli::Copilot),
    ];
    PACKAGES
        .iter()
        .find(|(pkg, _)| norm.contains(pkg))
        .map(|(_, cli)| *cli)
}

#[derive(Clone, Copy)]
enum Runtime {
    Node,
    Bun,
    Deno,
    Python,
}

impl Runtime {
    fn of(stem: &str) -> Option<Self> {
        match stem {
            "node" | "nodejs" => Some(Self::Node),
            "bun" => Some(Self::Bun),
            "deno" => Some(Self::Deno),
            s if s.starts_with("python")
                && s["python".len()..]
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == 'w') =>
            {
                Some(Self::Python)
            }
            _ => None,
        }
    }

    /// The script (or `-m` module) the runtime will execute: the first
    /// positional argument, after the runtime's own subcommand.
    fn script_arg(self, args: &[String]) -> Option<&str> {
        let mut it = args.iter().map(String::as_str);
        while let Some(arg) = it.next() {
            if arg == "--" {
                return it.next();
            }
            if matches!(self, Self::Python) && arg == "-m" {
                return it.next();
            }
            if arg.starts_with('-') {
                continue;
            }
            if matches!((self, arg), (Self::Deno, "run") | (Self::Bun, "run")) {
                continue;
            }
            return Some(arg);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(argv: &[&str]) -> Option<AgentCli> {
        let args: Vec<String> = argv[1..].iter().map(|s| s.to_string()).collect();
        classify_argv(argv[0], &args)
    }

    #[test]
    fn bare_executables() {
        assert_eq!(c(&["claude", "-p", "hi"]), Some(AgentCli::Claude));
        assert_eq!(c(&["/usr/local/bin/codex", "exec"]), Some(AgentCli::Codex));
        assert_eq!(c(&["agy", "-p", "x"]), Some(AgentCli::Antigravity));
        assert_eq!(c(&["antigravity"]), Some(AgentCli::Antigravity));
        assert_eq!(c(&["gemini"]), Some(AgentCli::Gemini));
        assert_eq!(c(&["cursor-agent", "-p"]), Some(AgentCli::CursorAgent));
        assert_eq!(c(&["copilot"]), Some(AgentCli::Copilot));
    }

    #[test]
    fn windows_paths_and_extensions() {
        assert_eq!(
            c(&[r"C:\Users\me\AppData\Roaming\npm\codex.cmd", "exec"]),
            Some(AgentCli::Codex)
        );
        assert_eq!(c(&["CLAUDE.EXE"]), Some(AgentCli::Claude));
    }

    #[test]
    fn node_package_paths() {
        assert_eq!(
            c(&[
                "node",
                "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
                "exec",
                "review"
            ]),
            Some(AgentCli::Codex)
        );
        assert_eq!(
            c(&[
                "/usr/bin/node",
                "--no-warnings",
                "/home/me/.npm/lib/node_modules/@anthropic-ai/claude-code/cli.js",
                "-p"
            ]),
            Some(AgentCli::Claude)
        );
        assert_eq!(
            c(&[
                r"C:\Program Files\nodejs\node.exe",
                r"C:\Users\me\AppData\Roaming\npm\node_modules\@google\gemini-cli\dist\index.js"
            ]),
            Some(AgentCli::Gemini)
        );
        assert_eq!(
            c(&["node", "/x/node_modules/@github/copilot/index.js"]),
            Some(AgentCli::Copilot)
        );
    }

    #[test]
    fn shebang_shims() {
        // `#!/usr/bin/env node` scripts run as `node /path/to/codex …`.
        assert_eq!(
            c(&["node", "/usr/local/bin/codex", "exec"]),
            Some(AgentCli::Codex)
        );
        assert_eq!(c(&["bun", "run", "/x/claude.ts"]), Some(AgentCli::Claude));
        assert_eq!(
            c(&["deno", "run", "-A", "/x/gemini.ts"]),
            Some(AgentCli::Gemini)
        );
        assert_eq!(
            c(&["python3.12", "/opt/bin/cursor-agent"]),
            Some(AgentCli::CursorAgent)
        );
        assert_eq!(c(&["python", "-m", "codex"]), Some(AgentCli::Codex));
    }

    #[test]
    fn full_argv_with_argv0_repeated() {
        let full = |argv: &[&str]| {
            let all: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
            classify_argv(argv[0], &all)
        };
        assert_eq!(
            full(&["node", "/x/node_modules/@openai/codex/bin/codex.js"]),
            Some(AgentCli::Codex)
        );
        assert_eq!(
            full(&["/usr/bin/python3", "/opt/bin/gemini"]),
            Some(AgentCli::Gemini)
        );
        assert_eq!(full(&["claude", "-p"]), Some(AgentCli::Claude));
        assert_eq!(full(&["node", "server.js"]), None);
    }

    #[test]
    fn only_the_script_counts_not_later_args() {
        assert_eq!(c(&["node", "server.js", "claude", "codex"]), None);
        assert_eq!(c(&["python3", "-u", "build.py", "--agent", "codex"]), None);
        // A non-runtime with an agent name as an argument is not an agent.
        assert_eq!(c(&["make", "codex"]), None);
        assert_eq!(c(&["sh", "-c", "claude -p hi"]), None);
    }

    #[test]
    fn unrelated_and_degenerate() {
        assert_eq!(c(&["sleep", "30"]), None);
        assert_eq!(c(&["node"]), None);
        assert_eq!(c(&["node", "--inspect"]), None);
        assert_eq!(c(&[""]), None);
        assert_eq!(c(&["pythonista", "/x/codex"]), None);
        assert_eq!(c(&["claudette"]), None);
    }
}
