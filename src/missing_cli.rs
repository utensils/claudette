//! Detection + UX data for "required CLI is not installed" failures.
//!
//! When `Command::new("claude" | "git" | ...)`.spawn()` fails with
//! `io::ErrorKind::NotFound`, the raw OS error ("No such file or directory /
//! program not found") is useless to a new user. This module provides:
//!
//! 1. A sentinel error format ([`format_err`] / [`parse_err`]) that spawn sites
//!    return so the Tauri layer can detect the failure and surface a structured
//!    dialog instead of leaking the subprocess error.
//! 2. Per-tool × per-OS install guidance ([`guidance_for`]) rendered by the
//!    `MissingCliModal` on the frontend.
//!
//! ## A note on `ErrorKind::NotFound`
//!
//! `Command::spawn()` collapses several distinct OS-level failures into a
//! single `ErrorKind::NotFound`: a failed `chdir(current_dir)`, a failed
//! `execvp(program)`, and on Windows a failed `CreateProcess`. So a missing
//! worktree directory and a missing `claude` binary are
//! indistinguishable at the spawn-error level.
//!
//! That ambiguity caused a real-world bug: deleting a workspace's worktree
//! would surface as "Claude CLI not installed" and pop the install modal,
//! because every chat-send went through `cmd.spawn()` with `current_dir =
//! <missing path>` and we mapped *every* `NotFound` to MISSING_CLI.
//!
//! The fix is to validate the inputs *we* control before spawning: pre-check
//! that the working directory exists (see [`precheck_cwd`]) and emit a
//! distinct [`MISSING_CWD_PREFIX`] sentinel when it doesn't. The
//! `map_spawn_err` mapping for executables is then unambiguous.

use std::path::Path;

use serde::Serialize;

/// Prefix on error strings returned by spawn sites when the underlying cause
/// is `io::ErrorKind::NotFound`. Format: `"MISSING_CLI:<tool>"` (optionally
/// followed by `: <original error>` — the parser ignores anything after the
/// tool token).
pub const SPAWN_ERR_PREFIX: &str = "MISSING_CLI:";

/// Prefix on error strings returned when a spawn-site's `current_dir`
/// no longer exists (e.g. the worktree directory was deleted out from under
/// us). Format: `"MISSING_CWD:<absolute-path>"`.
///
/// We need this distinct from [`SPAWN_ERR_PREFIX`] because the OS error code
/// for "chdir failed" and "exec failed" is identical (`ENOENT` →
/// `ErrorKind::NotFound`); without the pre-check the missing-CWD case would
/// be misreported as a missing CLI.
pub const MISSING_CWD_PREFIX: &str = "MISSING_CWD:";

/// Produce the sentinel error string for a spawn site that failed because the
/// named CLI is not on PATH.
pub fn format_err(tool: &str) -> String {
    format!("{SPAWN_ERR_PREFIX}{tool}")
}

/// If `err` carries the sentinel [`SPAWN_ERR_PREFIX`], return the tool token.
pub fn parse_err(err: &str) -> Option<&str> {
    let rest = err.strip_prefix(SPAWN_ERR_PREFIX)?;
    // The optional original-error suffix (produced by [`format_err`] callers
    // that append context) is documented as `": <original error>"`. Split only
    // on that unambiguous delimiter so colons inside the tool token — e.g.
    // Windows drive letters in absolute paths (`C:\Tools\gh.exe`) — are
    // preserved. Host-side normalization in `host_exec` usually collapses
    // paths to bare names before emitting the sentinel, but parsing has to
    // stay robust for legacy/hand-crafted payloads.
    Some(rest.split_once(": ").map(|(tool, _)| tool).unwrap_or(rest))
}

/// Returns `true` when the I/O error's root cause is "executable not found".
pub fn is_not_found(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::NotFound
}

/// Map an `io::Error` from a `.spawn()` / `.output()` call to either the
/// sentinel missing-CLI error (when `kind == NotFound`) or `fallback()`
/// otherwise. Keeps the call-site clean:
///
/// ```ignore
/// cmd.spawn().map_err(|e| missing_cli::map_spawn_err(&e, "claude",
///     || format!("Failed to spawn claude at {:?}: {e}", path)))?;
/// ```
///
/// Callers that pass a `current_dir` to the command **must** also call
/// [`precheck_cwd`] first; otherwise a missing working directory will
/// surface here as a misleading MISSING_CLI sentinel.
pub fn map_spawn_err(
    err: &std::io::Error,
    tool: &str,
    fallback: impl FnOnce() -> String,
) -> String {
    if is_not_found(err) {
        format_err(tool)
    } else {
        fallback()
    }
}

/// Format the missing-cwd sentinel for a given path.
pub fn format_cwd_err(path: &Path) -> String {
    format!("{MISSING_CWD_PREFIX}{}", path.display())
}

/// If `err` carries the [`MISSING_CWD_PREFIX`] sentinel, return the path
/// portion. Symmetric with [`parse_err`].
///
/// Unlike [`parse_err`], the cwd sentinel format is strictly `MISSING_CWD:<path>`
/// with no optional `": "` suffix, so this returns the full remainder
/// verbatim. Splitting on `": "` would corrupt valid Unix paths that
/// contain it (e.g. `/Users/me/Project: v2`) — the path is the entire
/// payload. If a future revision needs to append diagnostics, switch to
/// an escaping or length-prefixed scheme rather than reintroducing a
/// raw delimiter that can collide with valid path characters.
pub fn parse_cwd_err(err: &str) -> Option<&str> {
    err.strip_prefix(MISSING_CWD_PREFIX)
}

/// Returns `true` if the error carries either the missing-cli or missing-cwd
/// sentinel. Useful for callers that just want to know "this is a structured
/// not-found we already classified — don't double-report".
pub fn is_sentinel(err: &str) -> bool {
    err.starts_with(SPAWN_ERR_PREFIX) || err.starts_with(MISSING_CWD_PREFIX)
}

/// Pre-spawn check that the `current_dir` we're about to hand to
/// `Command::current_dir()` actually exists. Returns the [`MISSING_CWD_PREFIX`]
/// sentinel when it doesn't, so the Tauri layer can surface a "worktree
/// missing" UX instead of mistakenly blaming the executable.
///
/// This **must** be called before spawning any subprocess that uses
/// `current_dir(...)` — see the module docs for why.
///
/// We deliberately *don't* use `Path::is_dir()` here because it collapses
/// every metadata error — `NotFound`, `PermissionDenied`, transient IO
/// failures — into `false`. Treating a permission error as "worktree
/// missing" would surface the wrong recovery UX (Archive / Recreate)
/// for a workspace whose worktree exists but isn't readable. Instead we
/// pull metadata explicitly and only emit the sentinel for `NotFound`
/// (or for the case where the path exists but is not a directory —
/// `chdir(2)` will fail with `ENOTDIR` for that, which we want to
/// classify the same way). Other error kinds get a non-sentinel
/// message so the calling surface falls through to its default error
/// handler.
pub fn precheck_cwd(path: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            // Follow symlinks for the dir check — `current_dir` accepts a
            // symlink that resolves to a directory.
            if meta.file_type().is_symlink() {
                match std::fs::metadata(path) {
                    Ok(m) if m.is_dir() => Ok(()),
                    Ok(_) => Err(format_cwd_err(path)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        // Broken symlink — chdir would ENOENT. Same UX as
                        // a missing path.
                        Err(format_cwd_err(path))
                    }
                    Err(e) => Err(format!(
                        "Cannot stat working directory {}: {e}",
                        path.display()
                    )),
                }
            } else if meta.is_dir() {
                Ok(())
            } else {
                // Regular file or other non-directory — chdir will ENOTDIR.
                // From the user's perspective this is the same recovery
                // case as "worktree missing": the path Claudette has
                // recorded is no longer a usable working directory.
                Err(format_cwd_err(path))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(format_cwd_err(path)),
        Err(e) => Err(format!(
            "Cannot stat working directory {}: {e}",
            path.display()
        )),
    }
}

/// One install method shown in the dialog. Either `command` (copy-paste) or
/// `url` (open in browser) is populated — the UI renders whichever is present.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct InstallOption {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl InstallOption {
    fn cmd(label: &str, command: &str) -> Self {
        Self {
            label: label.to_string(),
            command: Some(command.to_string()),
            url: None,
        }
    }
    fn link(label: &str, url: &str) -> Self {
        Self {
            label: label.to_string(),
            command: None,
            url: Some(url.to_string()),
        }
    }
}

/// Structured payload for the `missing-dependency` Tauri event.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct MissingCli {
    /// Raw executable token — `"claude"`, `"git"`, `"gh"`.
    pub tool: String,
    /// Human-friendly name for the dialog title — `"Claude CLI"`.
    pub display_name: String,
    /// One-sentence explanation of why Claudette needs this tool.
    pub purpose: String,
    /// `"macos"`, `"linux"`, or `"windows"` — drives which install options the
    /// frontend shows most prominently.
    pub platform: String,
    /// Install options — ordered by recommendation. Common options (e.g. `npm`)
    /// appear on all platforms; platform-native options (`brew`, `winget`)
    /// appear only where relevant.
    pub install_options: Vec<InstallOption>,
}

/// Current OS token used in the payload.
pub fn current_platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// Build the guidance payload for a given tool, targeting [`current_platform`].
/// Unknown tools fall back to a minimal "not found" entry so the dialog still
/// renders something useful.
pub fn guidance_for(tool: &str) -> MissingCli {
    let platform = current_platform().to_string();
    match tool {
        "claude" => MissingCli {
            tool: tool.to_string(),
            display_name: "Claude CLI".to_string(),
            purpose: "Claudette orchestrates Claude Code agents by running the \
                `claude` CLI as a subprocess — it needs to be installed and on PATH."
                .to_string(),
            platform,
            install_options: claude_options(),
        },
        "git" => MissingCli {
            tool: tool.to_string(),
            display_name: "Git".to_string(),
            purpose: "Claudette uses Git for repository detection, worktrees, \
                diffs, and checkpoints."
                .to_string(),
            platform,
            install_options: git_options(),
        },
        "gh" => MissingCli {
            tool: tool.to_string(),
            display_name: "GitHub CLI".to_string(),
            purpose: "Some Claudette features talk to GitHub through the `gh` CLI \
                (for example the GitHub SCM plugin)."
                .to_string(),
            platform,
            install_options: gh_options(),
        },
        "grok" => MissingCli {
            tool: tool.to_string(),
            display_name: "Grok Build CLI".to_string(),
            purpose: "Install Grok Build on PATH and run `grok login` in a terminal.".to_string(),
            platform,
            install_options: vec![InstallOption::link(
                "Install Grok Build",
                "https://docs.grok.com/build/overview",
            )],
        },
        "agy" => MissingCli {
            tool: tool.to_string(),
            display_name: "Antigravity CLI".to_string(),
            purpose: "Claudette runs Antigravity agents through the `agy` CLI's \
                ACP server — it needs to be installed and on PATH."
                .to_string(),
            platform,
            install_options: agy_options(),
        },
        other => MissingCli {
            tool: other.to_string(),
            display_name: other.to_string(),
            purpose: format!("Claudette needs `{other}` on PATH, but it wasn't found."),
            platform,
            install_options: Vec::new(),
        },
    }
}

fn claude_options() -> Vec<InstallOption> {
    if cfg!(target_os = "windows") {
        vec![
            InstallOption::cmd(
                "Install with PowerShell (recommended)",
                "irm https://claude.ai/install.ps1 | iex",
            ),
            InstallOption::cmd(
                "Install with CMD",
                "curl -fsSL https://claude.ai/install.cmd -o install.cmd && install.cmd && del install.cmd",
            ),
            InstallOption::cmd(
                "Install with npm",
                "npm install -g @anthropic-ai/claude-code",
            ),
            InstallOption::link(
                "Installation guide",
                "https://code.claude.com/docs/en/setup",
            ),
        ]
    } else {
        vec![
            InstallOption::cmd(
                "Install (recommended)",
                "curl -fsSL https://claude.ai/install.sh | bash",
            ),
            InstallOption::cmd(
                "Install with npm",
                "npm install -g @anthropic-ai/claude-code",
            ),
            InstallOption::link(
                "Installation guide",
                "https://code.claude.com/docs/en/setup",
            ),
        ]
    }
}

fn git_options() -> Vec<InstallOption> {
    if cfg!(target_os = "macos") {
        vec![
            InstallOption::cmd("Install Xcode Command Line Tools", "xcode-select --install"),
            InstallOption::cmd("Install with Homebrew", "brew install git"),
            InstallOption::link("git-scm.com", "https://git-scm.com/download/mac"),
        ]
    } else if cfg!(target_os = "windows") {
        vec![
            InstallOption::cmd("Install with winget", "winget install --id Git.Git -e"),
            InstallOption::link("Git for Windows", "https://git-scm.com/download/win"),
        ]
    } else {
        vec![
            InstallOption::cmd("Debian / Ubuntu", "sudo apt install git"),
            InstallOption::cmd("Fedora / RHEL", "sudo dnf install git"),
            InstallOption::cmd("Arch", "sudo pacman -S git"),
            InstallOption::link("Other distros", "https://git-scm.com/download/linux"),
        ]
    }
}

fn gh_options() -> Vec<InstallOption> {
    if cfg!(target_os = "macos") {
        vec![
            InstallOption::cmd("Install with Homebrew", "brew install gh"),
            InstallOption::link("cli.github.com", "https://cli.github.com/"),
        ]
    } else if cfg!(target_os = "windows") {
        vec![
            InstallOption::cmd("Install with winget", "winget install --id GitHub.cli -e"),
            InstallOption::link("cli.github.com", "https://cli.github.com/"),
        ]
    } else {
        vec![
            InstallOption::cmd("Debian / Ubuntu", "sudo apt install gh"),
            InstallOption::cmd("Fedora / RHEL", "sudo dnf install gh"),
            InstallOption::cmd("Arch", "sudo pacman -S github-cli"),
            InstallOption::link("Install guide", "https://github.com/cli/cli#installation"),
        ]
    }
}

fn agy_options() -> Vec<InstallOption> {
    vec![InstallOption::link(
        "Install Antigravity CLI",
        "https://antigravity.google/docs/getting-started",
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precheck_cwd_ok_for_existing_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        assert!(precheck_cwd(tmp.path()).is_ok());
    }

    #[test]
    fn precheck_cwd_returns_sentinel_for_missing_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = tmp.path().join("does-not-exist");
        let err = precheck_cwd(&missing).expect_err("should error");
        assert!(err.starts_with(MISSING_CWD_PREFIX), "got {err:?}");
        let parsed = parse_cwd_err(&err).expect("parses");
        assert_eq!(parsed, missing.to_string_lossy());
    }

    #[test]
    #[cfg(unix)]
    fn precheck_cwd_returns_non_sentinel_on_permission_denied() {
        // Regression for Copilot review on the missing-CLI fix PR: an unreadable worktree
        // directory (mode 000) must NOT be classified as MISSING_CWD,
        // because the recovery UX for a permission error is fundamentally
        // different from "worktree was deleted" — there's no need to
        // archive or recreate, the user just needs to fix permissions.
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = tmp.path().join("locked");
        std::fs::create_dir(&parent).unwrap();
        // Make the *parent* unreadable so symlink_metadata on the child
        // path returns PermissionDenied, not NotFound. Operating on the
        // dir itself in 000 mode still lets stat succeed, which would
        // mask the test.
        let original = std::fs::metadata(&parent).unwrap().permissions();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();

        let target = parent.join("inner");
        let result = precheck_cwd(&target);

        // Restore perms before any assertion that might panic, so the
        // tempdir cleanup doesn't fail.
        std::fs::set_permissions(&parent, original).unwrap();

        let err = result.expect_err("permission-denied parent should produce an error");
        assert!(
            !err.starts_with(MISSING_CWD_PREFIX),
            "permission errors must not produce MISSING_CWD sentinel: {err:?}"
        );
        assert!(
            err.to_lowercase().contains("cannot stat"),
            "expected non-sentinel error wording, got: {err:?}"
        );
    }

    #[test]
    fn precheck_cwd_rejects_files() {
        // A regular file is not a usable working directory — chdir(2) would
        // fail. precheck_cwd must reject this too, not only outright-missing
        // paths.
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        let err = precheck_cwd(&file).expect_err("should error");
        assert!(err.starts_with(MISSING_CWD_PREFIX), "got {err:?}");
    }

    #[test]
    fn parse_cwd_err_rejects_non_sentinel() {
        assert_eq!(parse_cwd_err("Failed: nope"), None);
        assert_eq!(parse_cwd_err("MISSING_CLI:claude"), None);
    }

    #[test]
    fn parse_cwd_err_preserves_paths_containing_colon_space() {
        // Regression for Copilot review on the missing-CLI fix PR: a path
        // like `/Users/me/Project: v2` contains the literal `": "` two-byte
        // sequence. The previous parser split on it and lost the suffix —
        // surfacing `/Users/me/Project` as the worktree path, which then
        // couldn't be matched against any workspace record.
        let path = "/Users/me/Project: v2";
        let s = format_cwd_err(std::path::Path::new(path));
        assert_eq!(parse_cwd_err(&s), Some(path));
    }

    #[test]
    fn is_sentinel_recognizes_both_kinds() {
        assert!(is_sentinel("MISSING_CLI:claude"));
        assert!(is_sentinel("MISSING_CWD:/tmp/gone"));
        assert!(!is_sentinel("Some other error"));
    }

    #[test]
    fn format_and_parse_roundtrip() {
        let s = format_err("claude");
        assert_eq!(parse_err(&s), Some("claude"));
        let s2 = format!("{s}: some suffix");
        assert_eq!(parse_err(&s2), Some("claude"));
    }

    #[test]
    fn parse_err_rejects_non_sentinel() {
        assert_eq!(parse_err("Failed to spawn"), None);
        assert_eq!(parse_err(""), None);
    }

    #[test]
    fn parse_err_preserves_windows_absolute_path_tool() {
        // Regression for Copilot review on PR #417: splitting on the first
        // `:` truncated Windows absolute paths (`MISSING_CLI:C:\Tools\gh.exe`
        // parsed as `tool=C`). `parse_err` now splits only on the documented
        // `": "` suffix delimiter.
        assert_eq!(
            parse_err(r"MISSING_CLI:C:\Tools\gh.exe"),
            Some(r"C:\Tools\gh.exe")
        );
        assert_eq!(
            parse_err(r"MISSING_CLI:C:\Tools\gh.exe: No such file or directory"),
            Some(r"C:\Tools\gh.exe")
        );
    }

    #[test]
    fn is_not_found_maps_errorkind() {
        let not_found = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
        assert!(is_not_found(&not_found));
        let other = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "nope");
        assert!(!is_not_found(&other));
    }

    #[test]
    fn map_spawn_err_returns_sentinel_on_not_found() {
        let err = std::io::Error::new(std::io::ErrorKind::NotFound, "x");
        let out = map_spawn_err(&err, "claude", || "fallback".to_string());
        assert_eq!(out, format_err("claude"));
    }

    #[test]
    fn map_spawn_err_returns_fallback_otherwise() {
        let err = std::io::Error::other("boom");
        let out = map_spawn_err(&err, "claude", || "fallback".to_string());
        assert_eq!(out, "fallback");
    }

    #[test]
    fn guidance_for_claude_has_npm_option() {
        let g = guidance_for("claude");
        assert_eq!(g.tool, "claude");
        assert_eq!(g.display_name, "Claude CLI");
        assert!(!g.purpose.is_empty());
        assert!(
            g.install_options
                .iter()
                .any(|o| o.command.as_deref() == Some("npm install -g @anthropic-ai/claude-code"))
        );
    }

    #[test]
    fn guidance_for_git_has_platform_option() {
        let g = guidance_for("git");
        assert_eq!(g.tool, "git");
        assert!(!g.install_options.is_empty());
    }

    #[test]
    fn guidance_for_gh_has_entries() {
        let g = guidance_for("gh");
        assert_eq!(g.tool, "gh");
        assert!(!g.install_options.is_empty());
    }

    #[test]
    fn guidance_for_agy_has_install_link() {
        let g = guidance_for("agy");
        assert_eq!(g.tool, "agy");
        assert_eq!(g.display_name, "Antigravity CLI");
        assert!(g.install_options.iter().any(|o| {
            o.url
                .as_deref()
                .is_some_and(|url| url.contains("antigravity.google"))
        }));
    }

    #[test]
    fn guidance_for_unknown_tool_returns_fallback() {
        let g = guidance_for("fakebin");
        assert_eq!(g.tool, "fakebin");
        assert!(g.install_options.is_empty());
    }

    #[test]
    fn current_platform_is_one_of_three() {
        let p = current_platform();
        assert!(matches!(p, "macos" | "linux" | "windows"));
    }
}
