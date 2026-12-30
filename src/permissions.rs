// AskUserQuestion and ExitPlanMode are the mechanism the agent uses to talk
// to the user — they are always legitimate regardless of permission level.
// They are ALSO gated by the CLI's own `requiresUserInteraction` step (which
// runs before --allowedTools), so their round-trip is driven through the
// `--permission-prompt-tool stdio` control-request protocol. Listing them
// here is a correctness policy statement and a guard against future CLI
// changes that might drop the requiresUserInteraction short-circuit.
//
// `mcp__claudette__report_submit` is on every list (D33): a factory worker
// at any level must be able to hand in its report, or its run is a certain
// `missing_report`. Pre-approving it grants nothing else: the app decides
// from the calling session whether there is a run to report for, and
// ordinary sessions neither see the tool nor get past `no_active_run`.
const TOOLS_STANDARD: &[&str] = &[
    "Read",
    "Write",
    "Edit",
    "Glob",
    "Grep",
    "WebSearch",
    "WebFetch",
    "AskUserQuestion",
    "ExitPlanMode",
    "mcp__claudette__report_submit",
];

const TOOLS_READONLY: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "WebSearch",
    "WebFetch",
    "AskUserQuestion",
    "ExitPlanMode",
    "mcp__claudette__report_submit",
];

/// The `review` level: the `readonly` set plus read-only GitHub CLI
/// subcommands and the factory report tool. Factory reviewer sessions run
/// under it; it is assignable only through recipes and the API, never the
/// permission picker.
///
/// Local read-only commands (`git diff`/`log`/`show`/`blame`/`status`, `ls`,
/// `rg`) are deliberately NOT listed as `Bash(<prefix>:*)` rules. A prefix
/// rule matches only the start of the command, so it pre-approves every flag.
/// Against Claude Code 2.1.332, `Bash(git diff:*)` let `git diff
/// --output=<any path>` write a file outside the repo, `Bash(git log:*)` let
/// `git log -p --output=<path>` do the same, and `Bash(rg:*)` let `rg --pre
/// <program>` run an arbitrary program.
///
/// Since #1050 a review spawn also carries a `Bash` ask rule
/// ([`ask_rules_for_session`]), which beats every allow rule and Claude
/// Code's built-in read-only list. So every Bash call goes to Claudette's
/// permission handler, which allows only the `gh` and `git` reads that
/// [`is_review_read_command`] accepts, each with an explicit list of
/// print-only flags (D39), and denies the rest (`ls`, `rg`, `cat`: use Read,
/// Grep, Glob). The `Bash(gh …:*)` entries stay as the statement of the `gh`
/// grant; the handler enforces it.
///
/// No `Write`, no `Edit`, no bare `Bash`.
const TOOLS_REVIEW: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "WebSearch",
    "WebFetch",
    "AskUserQuestion",
    "ExitPlanMode",
    "Bash(gh pr view:*)",
    "Bash(gh pr diff:*)",
    "Bash(gh pr checks:*)",
    "Bash(gh issue view:*)",
    "mcp__claudette__report_submit",
];

/// True when `tools` is exactly the `review` list. A secondary signal only:
/// the argv builders key review protections on `AgentSettings::review_session`
/// (set from the level by every caller) OR this, so a review session stays
/// protected even if one signal is missing. Also picks the reviewer wording
/// of the deny message, where the session state carries no level.
pub fn is_review_tools(tools: &[String]) -> bool {
    tools.len() == TOOLS_REVIEW.len() && tools.iter().zip(TOOLS_REVIEW).all(|(a, b)| a == b)
}

/// True when `tools` is exactly the `standard` list: the one level whose
/// off-list requests are put to the user ([`crate::tool_requests`]).
pub fn is_standard_tools(tools: &[String]) -> bool {
    tools.len() == TOOLS_STANDARD.len() && tools.iter().zip(TOOLS_STANDARD).all(|(a, b)| a == b)
}

/// The user-supplied extra Claude flags (Settings -> Claude flags, globally
/// or per repository) to append to a session's argv.
///
/// A review session takes none of them: fail closed. A deny-list of flag
/// names cannot work, because the store keeps `(name, value)` pairs and the
/// builders push the value as its own argv token, so a blocked flag passed
/// as the value of a flag with an optional value (`--debug
/// --dangerously-skip-permissions`) reaches Claude Code as a flag. Dropped
/// flags are logged by name only, never by value. Other levels get `flags`
/// unchanged.
pub fn extra_flags_for_session(
    review_session: bool,
    flags: &[(String, Option<String>)],
) -> &[(String, Option<String>)] {
    if !review_session {
        return flags;
    }
    if !flags.is_empty() {
        let names: Vec<&str> = flags
            .iter()
            .map(|(name, _)| name.split_once('=').map_or(name.as_str(), |(flag, _)| flag))
            .collect();
        tracing::info!(
            target: "claudette::permissions",
            flags = %names.join(","),
            "ignored all extra Claude flags for a review session"
        );
    }
    &[]
}

/// Test fixture for the skip-permissions flag. Kept out of `agent/args.rs`
/// and `agent/session.rs` so `claude_help::all_emitted_flags_are_reserved`,
/// which scans those files for flag literals, does not mistake a fixture for
/// a flag Claudette emits.
#[cfg(test)]
pub(crate) const SKIP_PERMISSIONS_FLAG: &str = "--dangerously-skip-permissions";

/// Every permission level Claudette understands, in display order. The
/// factory recipe validator uses this list as its allowed permissions.
pub const KNOWN_LEVELS: &[&str] = &["readonly", "standard", "full", "review"];

/// True when `level` is one of [`KNOWN_LEVELS`]. Call sites log a warning for
/// any other string; [`tools_for_level`] then treats it as `readonly`.
pub fn is_known_level(level: &str) -> bool {
    KNOWN_LEVELS.contains(&level)
}

/// Tools pre-approved for Claudette Chat (the app-level configuration &
/// orchestration assistant): read-only codebase inspection plus every
/// `mcp__claudette__<tool>` exposed for app chat and `mcp__claudette__ask_user`.
///
/// Never includes any write or shell tool (`GATED_TOOLS`), so
/// [`ask_rules_for`] continues to gate every write/shell tool.
pub fn app_chat_allowed_tools() -> Vec<String> {
    let mut tools: Vec<String> = vec![
        "Read".to_string(),
        "Glob".to_string(),
        "Grep".to_string(),
        "AskUserQuestion".to_string(),
        "mcp__claudette__ask_user".to_string(),
    ];
    for name in crate::app_chat::tools::ALL_TOOL_NAMES {
        tools.push(format!("mcp__claudette__{name}"));
    }
    tools
}

/// Map a permission level name to the tools to pre-approve.
/// "full" returns the wildcard sentinel `["*"]`, which `build_claude_args`
/// interprets as `--permission-mode bypassPermissions` (skips all permission
/// checks, including for MCP tools).
pub fn tools_for_level(level: &str) -> Vec<String> {
    let tools: &[&str] = match level {
        "full" => return vec!["*".to_string()],
        "standard" => TOOLS_STANDARD,
        "review" => TOOLS_REVIEW,
        _ => TOOLS_READONLY,
    };
    tools.iter().map(|s| (*s).to_string()).collect()
}

/// Returns true when `tools` is the singleton wildcard sentinel `["*"]` — the
/// shape `tools_for_level("full")` produces and `build_claude_args` /
/// `build_persistent_args` treat as "spawn with `--permission-mode
/// bypassPermissions`". The control-request handler uses this same predicate
/// to decide whether a stray `can_use_tool` should be auto-allowed.
pub fn is_bypass_tools(tools: &[String]) -> bool {
    tools.len() == 1 && tools[0] == "*"
}

/// Built-in tools that change the machine or the worktree. A restricted
/// level must route every call of these it doesn't pre-approve through
/// Claudette's permission handler (which denies with the escalation path).
///
/// `--allowedTools` alone can't guarantee that: the Claude CLI merges it
/// with `allow` rules from the user's own settings files, and it runs
/// read-only Bash commands (`ls`, `cat`, `git log`, …) without a prompt in
/// every mode. An `ask` rule wins over both (the CLI checks deny, then ask,
/// then allow), so these become `ask` rules for the spawn.
const GATED_TOOLS: &[&str] = &[
    "Bash",
    "PowerShell",
    "Write",
    "Edit",
    "MultiEdit",
    "NotebookEdit",
];

/// The `permissions.ask` rules a Claude spawn needs so its level can't be
/// widened by the user's saved `allow` rules or the CLI's read-only
/// auto-approval: every [`GATED_TOOLS`] entry the level doesn't pre-approve.
///
/// Empty for "full" (bypass) and for an empty tool list, which no
/// permission level produces.
pub fn ask_rules_for(allowed_tools: &[String]) -> Vec<String> {
    if allowed_tools.is_empty() || is_bypass_tools(allowed_tools) {
        return Vec::new();
    }
    GATED_TOOLS
        .iter()
        .filter(|tool| !allowed_tools.iter().any(|allowed| allowed == *tool))
        .map(|tool| (*tool).to_string())
        .collect()
}

/// [`ask_rules_for`] for a spawn that may be a `review` session. A review
/// session pre-approves none of [`GATED_TOOLS`], whatever its tool list (the
/// argv builders also refuse it bypass mode), so it asks for every one of
/// them. Its `Bash(gh …:*)` allow rules lose to the `Bash` ask rule; the
/// permission handler answers those calls with [`is_review_read_command`].
pub fn ask_rules_for_session(review_session: bool, allowed_tools: &[String]) -> Vec<String> {
    if review_session {
        return GATED_TOOLS.iter().map(|tool| (*tool).to_string()).collect();
    }
    ask_rules_for(allowed_tools)
}

mod review_posts;
mod review_reads;
pub(crate) mod shell_words;
pub use review_posts::{
    is_pull_request_url, is_review_post_command, is_wrapped_review_post_command,
    looks_like_review_post, post_form_hint,
};
pub use review_reads::{
    base_diff_command, is_review_read_command, review_read_hint, review_read_refusal,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_session_asks_for_every_gated_tool_whatever_its_list() {
        let all: Vec<String> = GATED_TOOLS.iter().map(|t| (*t).to_string()).collect();
        assert_eq!(ask_rules_for_session(true, &tools_for_level("review")), all);
        assert_eq!(ask_rules_for(&tools_for_level("review")), all);
        // The review flag with a bypass or widened list still asks for all.
        assert_eq!(ask_rules_for_session(true, &strings(&["*"])), all);
        assert_eq!(
            ask_rules_for_session(true, &strings(&["Bash", "Write"])),
            all
        );
        assert_eq!(ask_rules_for_session(true, &[]), all);
        // Other sessions keep main's rules exactly.
        for level in ["readonly", "standard", "full"] {
            let tools = tools_for_level(level);
            assert_eq!(ask_rules_for_session(false, &tools), ask_rules_for(&tools));
        }
    }

    #[test]
    fn readonly_gates_every_write_capable_tool() {
        let ask = ask_rules_for(&tools_for_level("readonly"));
        for tool in GATED_TOOLS {
            assert!(ask.contains(&(*tool).to_string()), "{tool} not gated");
        }
    }

    #[test]
    fn standard_gates_shell_but_not_its_own_edit_tools() {
        let ask = ask_rules_for(&tools_for_level("standard"));
        assert!(ask.contains(&"Bash".to_string()));
        assert!(ask.contains(&"PowerShell".to_string()));
        assert!(ask.contains(&"NotebookEdit".to_string()));
        // An ask rule beats allow, so gating a pre-approved tool would
        // make standard prompt (and be denied) for its own Write/Edit.
        assert!(!ask.contains(&"Write".to_string()));
        assert!(!ask.contains(&"Edit".to_string()));
    }

    #[test]
    fn full_and_empty_add_no_ask_rules() {
        assert!(ask_rules_for(&tools_for_level("full")).is_empty());
        assert!(ask_rules_for(&[]).is_empty());
    }

    #[test]
    fn full_returns_wildcard() {
        assert_eq!(tools_for_level("full"), vec!["*"]);
    }

    #[test]
    fn standard_excludes_bash() {
        let tools = tools_for_level("standard");
        assert!(tools.contains(&"Read".to_string()));
        assert!(!tools.contains(&"Bash".to_string()));
    }

    #[test]
    fn readonly_is_restrictive() {
        let tools = tools_for_level("readonly");
        assert!(tools.contains(&"Read".to_string()));
        assert!(!tools.contains(&"Write".to_string()));
        assert!(!tools.contains(&"Edit".to_string()));
        assert!(!tools.contains(&"Bash".to_string()));
    }

    #[test]
    fn unknown_level_defaults_to_readonly() {
        assert_eq!(tools_for_level("unknown"), tools_for_level("readonly"));
    }

    #[test]
    fn is_bypass_tools_recognizes_singleton_wildcard() {
        assert!(is_bypass_tools(&["*".to_string()]));
        assert!(!is_bypass_tools(&[]));
        assert!(!is_bypass_tools(&["Read".to_string()]));
        assert!(!is_bypass_tools(&["*".to_string(), "Read".to_string()]));
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    /// Pins the `readonly` list: as it was before `review` existed, plus
    /// the factory report tool (D33).
    #[test]
    fn readonly_list_is_unchanged() {
        assert_eq!(
            tools_for_level("readonly"),
            strings(&[
                "Read",
                "Glob",
                "Grep",
                "WebSearch",
                "WebFetch",
                "AskUserQuestion",
                "ExitPlanMode",
                "mcp__claudette__report_submit",
            ])
        );
    }

    /// Pins the `standard` list: as it was before `review` existed, plus
    /// the factory report tool (D33).
    #[test]
    fn standard_list_is_unchanged() {
        assert_eq!(
            tools_for_level("standard"),
            strings(&[
                "Read",
                "Write",
                "Edit",
                "Glob",
                "Grep",
                "WebSearch",
                "WebFetch",
                "AskUserQuestion",
                "ExitPlanMode",
                "mcp__claudette__report_submit",
            ])
        );
    }

    /// D33: a factory worker can hand in its report at every level, and the
    /// report tool is the only `mcp__` tool any list pre-approves.
    #[test]
    fn every_level_may_submit_a_factory_report() {
        use crate::agent_mcp::tools::factory::REPORT_SUBMIT_CLAUDE_TOOL;
        for level in ["readonly", "standard", "review", "unknown"] {
            let tools = tools_for_level(level);
            assert!(
                tools.iter().any(|t| t == REPORT_SUBMIT_CLAUDE_TOOL),
                "{level}: {tools:?}"
            );
            let mcp: Vec<&String> = tools.iter().filter(|t| t.starts_with("mcp__")).collect();
            assert_eq!(mcp, vec![REPORT_SUBMIT_CLAUDE_TOOL], "{level}");
        }
        assert!(is_bypass_tools(&tools_for_level("full")));
    }

    #[test]
    fn review_list_is_exactly_the_review_set() {
        assert_eq!(
            tools_for_level("review"),
            strings(&[
                "Read",
                "Glob",
                "Grep",
                "WebSearch",
                "WebFetch",
                "AskUserQuestion",
                "ExitPlanMode",
                "Bash(gh pr view:*)",
                "Bash(gh pr diff:*)",
                "Bash(gh pr checks:*)",
                "Bash(gh issue view:*)",
                "mcp__claudette__report_submit",
            ])
        );
    }

    /// `review` must never pre-approve a tool that writes files or runs an
    /// arbitrary command. A Bash rule is acceptable only when it names a
    /// `gh` read subcommand; a bare `Bash`, the bypass wildcard, or a prefix
    /// rule for a command with a writing or executing flag is not.
    #[test]
    fn review_list_has_no_write_or_arbitrary_command_tool() {
        let tools = tools_for_level("review");
        assert!(!is_bypass_tools(&tools));
        for forbidden in ["*", "Write", "Edit", "MultiEdit", "NotebookEdit", "Bash"] {
            assert!(
                !tools.iter().any(|t| t == forbidden),
                "review must not allow {forbidden}"
            );
        }
        let read_only_gh = [
            "Bash(gh pr view:*)",
            "Bash(gh pr diff:*)",
            "Bash(gh pr checks:*)",
            "Bash(gh issue view:*)",
        ];
        for tool in tools.iter().filter(|t| t.starts_with("Bash")) {
            assert!(
                read_only_gh.contains(&tool.as_str()),
                "review allows a Bash rule outside the read-only gh set: {tool}"
            );
        }
    }

    /// Local commands are covered by Claude Code's built-in read-only check;
    /// a prefix rule for them would admit `git diff --output=<path>` (file
    /// write) and `rg --pre <program>` (arbitrary execution).
    #[test]
    fn review_list_has_no_git_rg_or_ls_bash_rule() {
        for tool in tools_for_level("review") {
            for prefix in ["Bash(git", "Bash(rg", "Bash(ls"] {
                assert!(
                    !tool.starts_with(prefix),
                    "review must not pre-approve {tool}"
                );
            }
        }
    }

    #[test]
    fn is_review_tools_matches_only_the_review_list() {
        assert!(is_review_tools(&tools_for_level("review")));
        for level in ["readonly", "standard", "full", "unknown"] {
            assert!(!is_review_tools(&tools_for_level(level)), "{level}");
        }
        let mut reordered = tools_for_level("review");
        reordered.reverse();
        assert!(!is_review_tools(&reordered));
        assert!(!is_review_tools(&[]));
    }

    fn flag(name: &str, value: Option<&str>) -> (String, Option<String>) {
        (name.to_string(), value.map(str::to_string))
    }

    fn user_flags() -> Vec<(String, Option<String>)> {
        vec![
            // A blocked flag smuggled in as the value of an optional-value flag.
            flag("--debug", Some(SKIP_PERMISSIONS_FLAG)),
            flag(SKIP_PERMISSIONS_FLAG, None),
            flag("--permission-mode=acceptEdits", None),
            flag("--add-dir", Some("/x")),
        ]
    }

    #[test]
    fn review_session_takes_no_extra_flags() {
        assert!(extra_flags_for_session(true, &user_flags()).is_empty());
    }

    #[test]
    fn other_sessions_keep_every_extra_flag() {
        let flags = user_flags();
        assert_eq!(extra_flags_for_session(false, &flags), flags.as_slice());
    }

    #[test]
    fn known_levels_are_the_four_levels() {
        assert_eq!(KNOWN_LEVELS, ["readonly", "standard", "full", "review"]);
        for level in KNOWN_LEVELS {
            assert!(is_known_level(level), "{level} should be known");
        }
        for unknown in ["", "admin", "Review", "default", "bypassPermissions"] {
            assert!(!is_known_level(unknown), "{unknown:?} should be unknown");
        }
    }

    #[test]
    fn ask_user_question_is_allowed_at_readonly_and_standard_levels() {
        // `full` returns the wildcard sentinel `["*"]`, so the explicit
        // names only need to be present at the more restricted levels.
        for level in ["readonly", "standard", "review"] {
            let tools = tools_for_level(level);
            assert!(
                tools.contains(&"AskUserQuestion".to_string()),
                "AskUserQuestion missing at level {level}"
            );
            assert!(
                tools.contains(&"ExitPlanMode".to_string()),
                "ExitPlanMode missing at level {level}"
            );
        }
    }

    #[test]
    fn app_chat_allowed_tools_grants_readonly_and_mcp_tools_while_gating_writes_and_shell() {
        let tools = app_chat_allowed_tools();
        assert!(!is_bypass_tools(&tools));

        // Read-only tools + interaction + every app-chat MCP tool are present.
        for required in [
            "Read",
            "Glob",
            "Grep",
            "AskUserQuestion",
            "mcp__claudette__ask_user",
        ] {
            assert!(
                tools.iter().any(|t| t == required),
                "missing required app-chat tool {required}"
            );
        }
        for name in crate::app_chat::tools::ALL_TOOL_NAMES {
            let qualified = format!("mcp__claudette__{name}");
            assert!(
                tools.contains(&qualified),
                "missing app-chat MCP tool {qualified}"
            );
        }

        // Every write / shell tool in GATED_TOOLS must stay absent and gated by ask_rules_for.
        let ask = ask_rules_for(&tools);
        let expected_gated: Vec<String> = GATED_TOOLS.iter().map(|t| (*t).to_string()).collect();
        assert_eq!(ask, expected_gated);
        for forbidden in GATED_TOOLS {
            assert!(
                !tools.iter().any(|t| t == forbidden),
                "app_chat_allowed_tools must not allow {forbidden}"
            );
        }
        assert!(!tools.iter().any(|t| t == "*"));
    }
}
