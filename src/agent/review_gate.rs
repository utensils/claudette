//! Host-side answers to the approval requests of a factory reviewer (the
//! `review` level) on Codex or Antigravity, so a review run never waits on
//! the owner (T27).
//!
//! The rule is the Claude `review` level's, not a second list:
//!
//! - A shell command is allowed only when
//!   [`crate::permissions::is_review_read_command`] accepts it (one plain
//!   `gh` or `git` read). Codex's one-level shell wrapper (`/bin/zsh -lc
//!   '…'`) is unwrapped first; compound commands are refused.
//!   The command must run in the worktree itself.
//! - Any other tool is allowed only when its Claude name is on
//!   `tools_for_level("review")`: file reads and searches (`Read`, `Grep`),
//!   and of the MCP tools only `mcp__claudette__report_submit`, matched by
//!   exact name. No web tools (`fetch`, `search_web`, `read_url_content`).
//!   Antigravity sends an MCP call as its generic `call_mcp_tool`; that is
//!   judged by the server and tool in its input, never by its title.
//!   An allowed read-only command such as `gh pr view` may still reach the
//!   network: the gate keeps a reviewer from changing files, not offline.
//! - Everything else is refused. The refusal is logged and sent to the
//!   session as a notice, and the agent's own tool call ends declined, so the
//!   run continues without it.
//!
//! One exception, for a session in a workspace made to review a pull request
//! from the project page (never a factory reviewer): the command approval of
//! one post on that pull request goes to the user ([`is_codex_review_post`]).
//!
//! Questions (Codex `item/tool/requestUserInput`, ACP `interaction_*`
//! permission requests and `elicitation/create` forms) are not approvals and
//! still go to the owner.

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::AsyncWrite;
use tokio::sync::broadcast;

use super::AgentEvent;
use super::acp::{
    AcpRpcMessage, AcpRpcRequest, build_acp_approval_response_payload,
    build_acp_server_response_from_control_response, normalize_acp_tool_input,
};
use super::codex_app_server::{
    CodexPermissionLevel, JsonRpcMessage, JsonRpcRequest, write_jsonrpc_message,
};
use crate::permissions::shell_words::unwrap_shell;

/// The host's answer to one approval request of a review session.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewAnswer<R> {
    /// Whether the request was allowed.
    pub allowed: bool,
    /// The command or tool the request was for, for the log and the notice.
    pub subject: String,
    /// The raw request kind for the log: the Codex method, or the ACP tool
    /// call's `kind` and `title`.
    pub raw: String,
    /// The JSON-RPC reply to write back to the agent.
    pub response: R,
}

/// How every refusal notice starts; see [`is_review_notice`].
const NOTICE_PREFIX: &str = "Review runs are read-only: refused ";

/// The longest `subject` a log line or notice carries, in characters.
const MAX_SUBJECT_CHARS: usize = 200;

impl<R> ReviewAnswer<R> {
    /// The notice shown in the session for a refusal; `None` when allowed.
    pub fn notice(&self) -> Option<String> {
        (!self.allowed).then(|| {
            format!(
                "{NOTICE_PREFIX}{}. Continue the review without it.",
                self.short_subject()
            )
        })
    }

    /// `subject`, cut to [`MAX_SUBJECT_CHARS`].
    fn short_subject(&self) -> String {
        cap(&self.subject)
    }

    /// `raw`, cut to [`MAX_SUBJECT_CHARS`] like the subject.
    fn short_raw(&self) -> String {
        cap(&self.raw)
    }
}

/// `text`, cut to [`MAX_SUBJECT_CHARS`] characters.
fn cap(text: &str) -> String {
    let mut chars = text.chars();
    let short: String = chars.by_ref().take(MAX_SUBJECT_CHARS).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// Whether a stderr line is a review gate notice. The host keeps these out of
/// its stderr scans (auth-failure detection), since a refused command's text
/// is the agent's, not the harness's.
pub fn is_review_notice(line: &str) -> bool {
    line.starts_with(NOTICE_PREFIX)
}

/// Whether a session at this Codex-mapped level is a factory reviewer whose
/// approvals the host answers. `chat::send` sets the Antigravity
/// `review_session` flag from this.
pub fn is_review_session(level: CodexPermissionLevel) -> bool {
    level == CodexPermissionLevel::Review
}

/// Whether a review session may call the tool with this Claude name: it is on
/// the `review` list. A `Bash(…)` rule is never a tool name, so it can't
/// match here.
fn review_allows_tool(name: &str) -> bool {
    crate::permissions::tools_for_level("review")
        .iter()
        .any(|tool| tool == name)
}

/// Whether a review session may call this MCP tool (`mcp__<server>__<tool>`).
fn review_allows_mcp_tool(name: &str) -> bool {
    name.starts_with("mcp__") && review_allows_tool(name)
}

// ---------------------------------------------------------------------------
// Codex app-server
// ---------------------------------------------------------------------------

/// The answer to a Codex server request of a review session, or `None` for a
/// question (`item/tool/requestUserInput`), which keeps its normal route.
///
/// The `review` mapping keeps approval policy `untrusted`, so Codex routes its
/// approvals here (with `never` it declines MCP calls itself, `report_submit`
/// included). Every answer is decided from the request, never from "an
/// approved command still runs sandboxed":
///
/// - A command approval is accepted (once) only when the command, after
///   unwrapping one level of Codex's shell wrapper, is a review read, runs
///   in the worktree itself, and the request is a plain `command` approval
///   with no `reason` (the model asking for escalation carries one) and no
///   network context. The sandbox is no backstop: Codex (rust-v0.174.0,
///   `tools/orchestrator.rs`) retries an accepted command that the sandbox
///   blocks without the sandbox and without asking again, so an accept must
///   be safe to run unsandboxed.
/// - An MCP tool-call approval (`mcpServer/elicitation/request` with
///   `_meta.codex_approval_kind = "mcp_tool_call"`) is accepted only for a
///   tool on the review list; every other MCP elicitation is declined.
/// - File-change and permission approvals are declined, and any other
///   request kind gets a JSON-RPC error.
pub fn codex_review_answer(
    request: &JsonRpcRequest,
    worktree: &Path,
) -> Option<ReviewAnswer<Value>> {
    let params = request.params.as_ref().unwrap_or(&Value::Null);
    let raw = codex_raw(request, params);
    let id = serde_json::to_value(&request.id).ok()?;
    let reply = |result: Value| json!({ "id": id, "result": result });
    let (allowed, subject, response) = match request.method.as_str() {
        "item/tool/requestUserInput" => return None,
        "item/commandExecution/requestApproval" => {
            let (allowed, subject) = codex_command_decision(params, worktree);
            let decision = if allowed { "accept" } else { "decline" };
            (allowed, subject, reply(json!({ "decision": decision })))
        }
        "item/fileChange/requestApproval" => (
            false,
            "a file change".to_string(),
            reply(json!({ "decision": "decline" })),
        ),
        "item/permissions/requestApproval" => (
            false,
            "a request for more permissions".to_string(),
            reply(json!({ "permissions": {}, "scope": "turn" })),
        ),
        "mcpServer/elicitation/request" => {
            let tool = codex_mcp_tool_call(params);
            let allowed = tool.as_deref().is_some_and(review_allows_mcp_tool);
            let action = if allowed { "accept" } else { "decline" };
            let subject = match tool {
                Some(tool) => format!("MCP tool `{tool}`"),
                None => format!(
                    "a request from MCP server `{}`",
                    params
                        .get("serverName")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown")
                ),
            };
            (
                allowed,
                subject,
                reply(json!({ "action": action, "content": null, "_meta": null })),
            )
        }
        other => (
            false,
            format!("a `{other}` request"),
            json!({
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Review runs are read-only: `{other}` is refused."),
                },
            }),
        ),
    };
    Some(ReviewAnswer {
        allowed,
        subject,
        raw,
        response,
    })
}

/// Whether a Codex command approval is one post on the pull request at `url`, which a
/// project-page reviewer may put to the user: the same plain request in the
/// worktree that a review read needs, with a command the strict post parser
/// accepts. The user's approval runs it once, and Codex may run it outside the
/// sandbox, so the parser must know the whole command.
fn is_codex_review_post(request: &JsonRpcRequest, worktree: &Path, url: &str) -> bool {
    let params = request.params.as_ref().unwrap_or(&Value::Null);
    request.method == "item/commandExecution/requestApproval"
        && codex_command_refusal(params, worktree).is_none()
        && codex_command_is_post(params, url)
}

fn codex_command_is_post(input: &Value, url: &str) -> bool {
    input
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| crate::permissions::is_wrapped_review_post_command(c, url))
}

/// Why an approval is refused in a project-page review session.
pub const PROJECT_REVIEW_REFUSED: &str = "review_permission_ceiling: a pull request review stays \
     read-only. Only one comment or review on its own pull request can be approved.";

/// The refusal for approving this pending prompt in a workspace made to review
/// a pull request, or `None` to allow it. The command is judged again here,
/// when it is approved, so nothing that reached the queue another way is run.
/// `post_url` is the pull request the session may post on
/// ([`crate::factory::orchestration::SessionFactoryInfo::post_url`]).
/// Approving a plan or answering a question grants nothing: the level is
/// pinned.
pub fn project_review_refusal(
    post_url: Option<&str>,
    tool_name: &str,
    input: &Value,
) -> Option<&'static str> {
    let allowed = match tool_name {
        "ExitPlanMode" | "AskUserQuestion" => true,
        "Bash" => post_url.is_some_and(|url| {
            input
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|c| crate::permissions::is_review_post_command(c, url))
        }),
        super::codex_app_server::CODEX_COMMAND_APPROVAL_TOOL => {
            post_url.is_some_and(|url| codex_command_is_post(input, url))
        }
        _ => false,
    };
    (!allowed).then_some(PROJECT_REVIEW_REFUSED)
}

/// Whether a review session may run the command of a Codex command approval,
/// and what it is.
fn codex_command_decision(params: &Value, worktree: &Path) -> (bool, String) {
    if let Some(refused) = codex_command_refusal(params, worktree) {
        return (false, refused);
    }
    let command = params.get("command").and_then(Value::as_str);
    let subject = command.map_or_else(|| "a command".to_string(), |c| format!("`{c}`"));
    let allowed = command
        .and_then(unwrap_shell)
        .is_some_and(crate::permissions::is_review_read_command);
    (allowed, subject)
}

/// What rules out a Codex command approval whatever its command is: it is not
/// a plain request to run one command in the worktree.
fn codex_command_refusal(params: &Value, worktree: &Path) -> Option<String> {
    let command = params.get("command").and_then(Value::as_str);
    let subject = command.map_or_else(|| "a command".to_string(), |c| format!("`{c}`"));
    let kind = params
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("command");
    if kind != "command" {
        return Some(format!("{subject} ({kind})"));
    }
    if let Some(reason) = params
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        return Some(format!("{subject} (asked for more: {reason})"));
    }
    if params
        .get("networkApprovalContext")
        .is_some_and(|c| !c.is_null())
    {
        return Some(format!("{subject} (network access)"));
    }
    if !cwd_is_worktree(params.get("cwd").and_then(Value::as_str), worktree) {
        return Some(format!("{subject} outside the worktree"));
    }
    None
}

/// The method, plus the fields the decision used: for a command approval
/// its `kind` and whether it carried a `reason` or network context; for an
/// MCP elicitation its server, approval kind and tool name. Never a tool's
/// arguments.
fn codex_raw(request: &JsonRpcRequest, params: &Value) -> String {
    let field = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    match request.method.as_str() {
        "item/commandExecution/requestApproval" => format!(
            "{} kind={:?} reason={:?} network={}",
            request.method,
            field(params, "kind"),
            field(params, "reason"),
            params
                .get("networkApprovalContext")
                .is_some_and(|c| !c.is_null()),
        ),
        "mcpServer/elicitation/request" => {
            let meta = params
                .get("_meta")
                .or_else(|| params.pointer("/request/_meta"))
                .unwrap_or(&Value::Null);
            format!(
                "{} server={:?} codex_approval_kind={:?} tool_name={:?}",
                request.method,
                field(params, "serverName"),
                field(meta, "codex_approval_kind"),
                field(meta, "tool_name"),
            )
        }
        _ => request.method.clone(),
    }
}

/// `mcp__<server>__<tool>` for a Codex MCP tool-call approval, else `None`.
/// Codex puts `message`, `mode` and `_meta` flat on the params; an older
/// shape nests them under `request`, so both are read.
fn codex_mcp_tool_call(params: &Value) -> Option<String> {
    let meta = params
        .get("_meta")
        .or_else(|| params.pointer("/request/_meta"))?;
    if meta.get("codex_approval_kind").and_then(Value::as_str) != Some("mcp_tool_call") {
        return None;
    }
    let tool = meta
        .get("tool_name")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())?;
    let server = params
        .get("serverName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())?;
    let prefix = format!("mcp__{server}__");
    if tool.starts_with("mcp__") {
        // Already qualified: it must name the requesting server.
        return tool.starts_with(&prefix).then(|| tool.to_string());
    }
    Some(format!("{prefix}{tool}"))
}

// ---------------------------------------------------------------------------
// ACP (Antigravity)
// ---------------------------------------------------------------------------

/// The answer to an ACP server request of a review session, or `None` for a
/// request that is not an approval (`interaction_*` questions and
/// `elicitation/create` forms keep their normal route).
///
/// The reply selects the request's `allow_once` option, or a reject option.
/// It never selects an "always" option: if the request offers no
/// `allow_once` with an id, an allowed call is refused instead. ACP carries
/// no message with the reply, so the reason goes to the session notice.
pub fn acp_review_answer(request: &AcpRpcRequest, worktree: &Path) -> Option<ReviewAnswer<Value>> {
    if request.method != "session/request_permission" {
        return None;
    }
    let params = request.params.as_ref()?;
    let tool_call = params.get("toolCall").unwrap_or(&Value::Null);
    if tool_call
        .get("toolCallId")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with("interaction_"))
    {
        return None;
    }
    let (allowed, mut subject) = acp_review_decision(tool_call, worktree);
    let options = params.get("options").cloned().unwrap_or(json!([]));
    let allow_once = options.as_array().and_then(|opts| {
        opts.iter().find_map(|o| {
            (o.get("kind").and_then(Value::as_str) == Some("allow_once"))
                .then(|| o.get("optionId").and_then(Value::as_str))
                .flatten()
                .filter(|id| !id.is_empty())
        })
    });
    let id = serde_json::to_value(&request.id).ok()?;
    let response = match (allowed, allow_once) {
        (true, Some(option_id)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "outcome": { "outcome": "selected", "optionId": option_id } },
        }),
        _ => {
            if allowed {
                subject = format!("{subject} (no allow-once option)");
            }
            let payload =
                build_acp_approval_response_payload(&json!({ "acpOptions": options }), false)
                    .ok()?;
            let request_id = serde_json::to_string(&request.id).ok()?;
            build_acp_server_response_from_control_response(&request_id, payload).ok()?
        }
    };
    let allowed = allowed && allow_once.is_some();
    let field = |key: &str| tool_call.get(key).and_then(Value::as_str).unwrap_or("");
    let raw = format!(
        "kind={:?} name={:?} title={:?}",
        field("kind"),
        field("name"),
        field("title")
    );
    Some(ReviewAnswer {
        allowed,
        subject,
        raw,
        response,
    })
}

/// Whether a review session may run this ACP tool call, and what it is.
fn acp_review_decision(tool_call: &Value, worktree: &Path) -> (bool, String) {
    let kind = tool_call.get("kind").and_then(Value::as_str).unwrap_or("");
    let text = |key: &str| {
        tool_call
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
    };
    // The tool's name, or its title when it has no name: never one or the
    // other, whichever happens to parse.
    let label = text("name").or_else(|| text("title"));
    let shown = label.unwrap_or("untitled");
    // Kinds that change files are refused whatever the tool is called.
    if matches!(kind, "edit" | "delete" | "move") {
        return (false, format!("{kind} ({shown})"));
    }
    // Before the kinds below: this is an MCP call whatever its kind says, so
    // it is never judged as a shell command or a file read.
    if text("name") == Some(CALL_MCP_TOOL) {
        return acp_call_mcp_tool_decision(tool_call, kind);
    }
    let names_mcp = label.is_some_and(names_mcp_tool);
    match kind {
        // A plain tool call that names an MCP tool is judged as that tool.
        // Only for `other` or no kind: an `execute` is judged by its command
        // whatever its title says.
        "other" | "" if names_mcp => match label.and_then(acp_review_mcp_tool) {
            Some(tool) => (true, format!("MCP tool `{tool}`")),
            None => (false, format!("MCP tool `{shown}`")),
        },
        "execute" => acp_execute_decision(tool_call, worktree, shown),
        // A read or search kind naming an MCP tool is refused, not read.
        "read" | "search" if names_mcp => (false, format!("MCP tool `{shown}`")),
        // Web tools: Antigravity's `search_web` and `read_url_content`, or
        // anything aimed at an http(s) URL.
        "read" | "search" if acp_is_web_tool(tool_call) => {
            (false, format!("a web request ({shown})"))
        }
        // Local file reads and searches, as the Claude review level's `Read`
        // and `Grep`.
        "read" => (review_allows_tool("Read"), format!("Read ({shown})")),
        "search" => (review_allows_tool("Grep"), format!("Grep ({shown})")),
        "fetch" => (false, format!("a web request ({shown})")),
        _ => (
            false,
            format!(
                "{} ({shown})",
                if kind.is_empty() { "a tool" } else { kind }
            ),
        ),
    }
}

/// Antigravity's generic MCP tool: the server and tool are in its input.
const CALL_MCP_TOOL: &str = "call_mcp_tool";

/// Whether a review session may make this `call_mcp_tool` call, and what it
/// is. Seen live (agy 1.5.28): `kind="execute"`, `title="MCP Tool <tool>"`
/// and `rawInput: { ServerName, ToolName, Arguments }`. The title carries no
/// server, so another server's tool of the same name looks identical there:
/// only `ServerName` and `ToolName` decide, both matched exactly against the
/// review list, and the call is refused when either is missing. A kind other
/// than `execute`, `other` or none is refused.
fn acp_call_mcp_tool_decision(tool_call: &Value, kind: &str) -> (bool, String) {
    let field = |key: &str| {
        tool_call
            .get("rawInput")
            .and_then(|raw| raw.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    };
    let (Some(server), Some(tool)) = (field("ServerName"), field("ToolName")) else {
        return (
            false,
            format!("an MCP call without a server and tool name ({CALL_MCP_TOOL})"),
        );
    };
    let allowed = matches!(kind, "execute" | "other" | "")
        && crate::permissions::tools_for_level("review")
            .iter()
            .any(|listed| split_mcp_tool(listed) == Some((server, tool)));
    (allowed, format!("MCP tool `mcp__{server}__{tool}`"))
}

/// The server and tool of a `mcp__<server>__<tool>` name.
fn split_mcp_tool(name: &str) -> Option<(&str, &str)> {
    name.strip_prefix("mcp__")?.split_once("__")
}

/// Whether a review session may run the command of an ACP `execute` call.
/// The command comes from `rawInput` when the call carries one, never from
/// the title then; a `rawInput` with no command line is refused. Only a call
/// with no `rawInput` at all is judged by its title (seen live:
/// `title="git diff a..b"`).
fn acp_execute_decision(tool_call: &Value, worktree: &Path, shown: &str) -> (bool, String) {
    let (command, cwd) = match tool_call.get("rawInput").filter(|r| !r.is_null()) {
        Some(raw) => {
            // Normalised on its own, so a `content` diff block can't stand in.
            let input = normalize_acp_tool_input(&json!({ "rawInput": raw }));
            let field = |key: &str| {
                input
                    .as_ref()
                    .and_then(|i| i.get(key))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            (field("command"), field("cwd"))
        }
        None => (
            tool_call
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_string),
            None,
        ),
    };
    let Some(command) = command.filter(|c| !c.trim().is_empty()) else {
        return (false, format!("a command with no command line ({shown})"));
    };
    let subject = format!("`{command}`");
    if !cwd_is_worktree(cwd.as_deref(), worktree) {
        return (false, format!("{subject} outside the worktree"));
    }
    (
        crate::permissions::is_review_read_command(&command),
        subject,
    )
}

/// Antigravity's web tools, by name or title.
const WEB_TOOLS: &[&str] = &["search_web", "read_url_content"];

/// Whether an ACP read or search call goes to the web: its name or title
/// names a web tool, its title carries an http(s) URL, or a top-level
/// `rawInput` `url`/`uri` field (any case) holds one.
fn acp_is_web_tool(tool_call: &Value) -> bool {
    let is_http = |s: &str| {
        let s = s.trim().to_ascii_lowercase();
        s.starts_with("http://") || s.starts_with("https://")
    };
    let text = |key: &str| tool_call.get(key).and_then(Value::as_str).unwrap_or("");
    let names_web = |s: &str| {
        let s = s.to_ascii_lowercase();
        WEB_TOOLS.iter().any(|tool| s.contains(tool))
    };
    let title = text("title").to_ascii_lowercase();
    if names_web(text("name"))
        || names_web(&title)
        || title.contains("http://")
        || title.contains("https://")
    {
        return true;
    }
    tool_call
        .get("rawInput")
        .and_then(Value::as_object)
        .is_some_and(|raw| {
            raw.iter().any(|(key, value)| {
                matches!(key.to_ascii_lowercase().as_str(), "url" | "uri")
                    && value.as_str().is_some_and(is_http)
            })
        })
}

/// Whether an ACP label names an MCP tool (`mcp_…`, `mcp__…`, `Run mcp_…`).
fn names_mcp_tool(label: &str) -> bool {
    label
        .strip_prefix("Run ")
        .unwrap_or(label)
        .starts_with("mcp_")
}

/// The review-list MCP tool an ACP label names exactly, or `None`. For each
/// `mcp__<server>__<tool>` on `tools_for_level("review")` the accepted
/// labels are that name, Antigravity's `mcp_<server>_<tool>`, and its title
/// `Run mcp_<server>_<tool>` (both seen live). Nothing looser: the single
/// underscore form is ambiguous, so only these exact strings match.
fn acp_review_mcp_tool(label: &str) -> Option<String> {
    crate::permissions::tools_for_level("review")
        .into_iter()
        .filter(|tool| review_allows_mcp_tool(tool))
        .find(|tool| {
            let Some((server, name)) = split_mcp_tool(tool) else {
                return false;
            };
            let single = format!("mcp_{server}_{name}");
            label == tool || label == single || label == format!("Run {single}")
        })
}

/// Whether a command's working directory is the session's worktree itself:
/// absent (the agent's own cwd, the worktree), or the same directory once
/// both are canonicalised. A subdirectory is refused too: a bare-repository
/// shaped directory committed in the tree could carry its own git config
/// (`diff.external`), and the read rule already refuses `-C`/`--git-dir`.
/// A relative cwd is refused: it would resolve against the host's cwd.
fn cwd_is_worktree(cwd: Option<&str>, worktree: &Path) -> bool {
    let Some(cwd) = cwd.map(str::trim).filter(|c| !c.is_empty()) else {
        return true;
    };
    if !Path::new(cwd).is_absolute() {
        return false;
    }
    match (std::fs::canonicalize(cwd), std::fs::canonicalize(worktree)) {
        (Ok(cwd), Ok(worktree)) => cwd == worktree,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Glue shared by both harnesses
// ---------------------------------------------------------------------------

/// Log the answer on one stable line, send a refusal's notice to the session,
/// and write the reply to the agent. The request never reaches the owner.
async fn deliver<W, R>(
    harness: &'static str,
    pid: u32,
    answer: &ReviewAnswer<R>,
    stdin: Option<&tokio::sync::Mutex<W>>,
    event_tx: &broadcast::Sender<AgentEvent>,
) where
    W: AsyncWrite + Unpin,
    R: Serialize,
{
    tracing::info!(
        target: "claudette::agent",
        harness,
        pid,
        allowed = answer.allowed,
        subject = %answer.short_subject(),
        raw = %answer.short_raw(),
        "review gate answered approval request"
    );
    if let Some(notice) = answer.notice() {
        let _ = event_tx.send(AgentEvent::Stderr(notice));
    }
    let Some(stdin) = stdin else {
        return;
    };
    let mut stdin = stdin.lock().await;
    if let Err(err) = write_jsonrpc_message(&mut *stdin, &answer.response).await {
        tracing::warn!(
            target: "claudette::agent",
            harness,
            pid,
            error = %err,
            "review gate failed to write its reply"
        );
    }
}

/// Answer `message` when it is an approval request of a Codex review session
/// (`level` is [`CodexPermissionLevel::Review`]). Returns `true` when it was
/// answered; `false` leaves it to the normal route. Other levels are never
/// touched. With `review_post_url` (a project-page review), a post on that pull
/// request is left to the normal route too, which asks the user.
pub(crate) async fn intercept_codex<W: AsyncWrite + Unpin>(
    level: CodexPermissionLevel,
    review_post_url: Option<&str>,
    worktree: &Path,
    message: &JsonRpcMessage,
    pid: u32,
    stdin: Option<&tokio::sync::Mutex<W>>,
    event_tx: &broadcast::Sender<AgentEvent>,
) -> bool {
    if !is_review_session(level) {
        return false;
    }
    let JsonRpcMessage::Request(request) = message else {
        return false;
    };
    if review_post_url.is_some_and(|url| is_codex_review_post(request, worktree, url)) {
        return false;
    }
    let Some(answer) = codex_review_answer(request, worktree) else {
        return false;
    };
    deliver("codex", pid, &answer, stdin, event_tx).await;
    true
}

/// Answer `message` when it is a permission request of an ACP review session
/// (`review_session`). Returns `true` when it was answered; `false` leaves it
/// to the normal route.
pub(crate) async fn intercept_acp<W: AsyncWrite + Unpin>(
    review_session: bool,
    worktree: &Path,
    message: &AcpRpcMessage,
    pid: u32,
    stdin: Option<&tokio::sync::Mutex<W>>,
    event_tx: &broadcast::Sender<AgentEvent>,
) -> bool {
    if !review_session {
        return false;
    }
    let AcpRpcMessage::Request(request) = message else {
        return false;
    };
    let Some(answer) = acp_review_answer(request, worktree) else {
        return false;
    };
    deliver("acp", pid, &answer, stdin, event_tx).await;
    true
}

#[cfg(test)]
#[path = "review_gate_tests.rs"]
mod tests;
