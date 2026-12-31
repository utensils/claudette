use std::path::Path;

use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::*;
use crate::agent::acp::AcpRpcId;
use crate::agent::codex_app_server::{
    CodexPermissionLevel, CodexTurnStartRequest, JsonRpcId, build_turn_start_request,
};
use crate::agent::{ControlRequestInner, StreamEvent};

/// A worktree path for answers whose requests carry no `cwd`.
fn wt() -> &'static Path {
    Path::new("/nonexistent-claudette-worktree")
}

fn codex_answer(request: &JsonRpcRequest) -> Option<ReviewAnswer<Value>> {
    codex_review_answer(request, wt())
}

fn acp_answer(request: &AcpRpcRequest) -> Option<ReviewAnswer<Value>> {
    acp_review_answer(request, wt())
}

// ----- Codex ---------------------------------------------------------------

fn codex_request(method: &str, params: Value) -> JsonRpcRequest {
    JsonRpcRequest {
        id: JsonRpcId::Integer(9),
        method: method.to_string(),
        params: Some(params),
    }
}

/// The shape Codex 0.174 sends for an MCP tool-call approval: `message`,
/// `mode` and `_meta` flat on the params.
fn codex_mcp_approval(server: &str, tool: &str) -> JsonRpcRequest {
    codex_request(
        "mcpServer/elicitation/request",
        json!({
            "threadId": "t1",
            "serverName": server,
            "mode": "form",
            "message": format!("Allow {server} to run tool \"{tool}\"?"),
            "requestedSchema": { "type": "object", "properties": {} },
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "tool_name": tool,
                "tool_params": { "report": {} }
            }
        }),
    )
}

#[test]
fn codex_review_turn_keeps_the_readonly_policy_and_sandbox() {
    let turn = |level: &str| {
        build_turn_start_request(CodexTurnStartRequest {
            id: 1,
            thread_id: "t1",
            prompt: "review",
            cwd: Path::new("/tmp/work"),
            model: None,
            permission_level: CodexPermissionLevel::from_claudette_level(level),
            plan_mode: false,
            fast_mode: false,
            reasoning_effort: None,
            cyber_access_program: None,
            attachments: &[],
        })
        .params
        .expect("params")
    };
    let review = turn("review");
    // `untrusted`, not `never`: under `never` Codex declines MCP calls itself.
    assert_eq!(review["approvalPolicy"], "untrusted");
    assert_eq!(
        review["sandboxPolicy"],
        json!({ "type": "readOnly", "networkAccess": false })
    );
    assert_eq!(review, turn("readonly"));
}

fn command_approval(command: &str) -> JsonRpcRequest {
    codex_request(
        "item/commandExecution/requestApproval",
        json!({ "itemId": "i1", "threadId": "t1", "turnId": "u1", "startedAtMs": 0, "command": command }),
    )
}

fn decision(answer: &ReviewAnswer<Value>) -> &Value {
    &answer.response["result"]["decision"]
}

#[test]
fn codex_wrapped_read_commands_are_accepted() {
    // The commands Codex reviewers sent live, plus wrapper variants.
    for command in [
        "/bin/zsh -lc 'git status --short --branch'",
        "/bin/zsh -lc 'git ls-files'",
        "/bin/zsh -lc 'git ls-files --cached --others'",
        "/bin/zsh -lc 'git diff main...sean-callan/calc-power-add-power-a-b-and-modulo-a-b-to'",
        "/bin/zsh -lc 'git log -p -n 4 main..factory/T1-branch'",
        "/bin/zsh -lc 'git show HEAD:calc.py'",
        "bash -lc 'git status'",
        "sh -c 'git log --oneline -n 5'",
        "git ls-files",
    ] {
        let answer = codex_answer(&command_approval(command)).expect("answered");
        assert!(answer.allowed, "{command} was refused");
        assert_eq!(decision(&answer), "accept", "{command}");
        assert_eq!(answer.response["id"], 9);
        assert_eq!(answer.notice(), None);
    }
}

#[test]
fn codex_other_commands_are_declined_with_a_notice() {
    for command in [
        "/bin/zsh -lc 'rm -rf src'",
        "/bin/zsh -lc 'git diff && rm x'",
        "/bin/zsh -lc 'git status; touch x'",
        "/bin/zsh -lc 'git log | sh'",
        "/bin/zsh -lc 'git show HEAD > /tmp/x'",
        "/bin/zsh -lc 'git show $(rm x)'",
        "/bin/zsh -lc 'bash -c git status'",
        "/bin/zsh -lc \"git status\"",
        "/bin/zsh -lc 'git status' extra",
        "/bin/zsh -x 'git status'",
        "/tmp/zsh -lc 'git status'",
        "python3 -c 'print(1)'",
        // Print-only but off the shared review list: refused, not widened here.
        "/bin/zsh -lc 'git diff --check main...factory/T1-branch'",
        "/bin/zsh -lc 'ls'",
    ] {
        let answer = codex_answer(&command_approval(command)).expect("answered");
        assert!(!answer.allowed, "{command} was accepted");
        assert_eq!(decision(&answer), "decline", "{command}");
        let notice = answer.notice().expect("refusal notice");
        assert!(
            notice.contains("read-only") && notice.contains("Continue"),
            "{notice}"
        );
    }
}

#[test]
fn codex_escalation_is_declined_even_for_a_read() {
    let mut retry = command_approval("/bin/zsh -lc 'git status'");
    retry.params.as_mut().unwrap()["reason"] = json!("command failed; retry without sandbox?");
    let answer = codex_answer(&retry).expect("answered");
    assert!(!answer.allowed);
    assert_eq!(decision(&answer), "decline");
    assert!(
        answer.raw.contains("retry without sandbox"),
        "{}",
        answer.raw
    );

    let mut network = command_approval("/bin/zsh -lc 'git status'");
    network.params.as_mut().unwrap()["networkApprovalContext"] =
        json!({ "host": "github.com", "protocol": "https" });
    assert!(!codex_answer(&network).expect("answered").allowed);

    for kind in ["writeStdin", "humanCommand"] {
        let mut other = command_approval("git status");
        other.params.as_mut().unwrap()["kind"] = json!(kind);
        assert!(
            !codex_answer(&other).expect("answered").allowed,
            "{kind} was accepted"
        );
    }
}

#[test]
fn codex_file_change_and_permission_approvals_are_declined() {
    let file = codex_answer(&codex_request(
        "item/fileChange/requestApproval",
        json!({ "itemId": "i2" }),
    ))
    .expect("answered");
    assert!(!file.allowed);
    assert_eq!(
        file.response,
        json!({ "id": 9, "result": { "decision": "decline" } })
    );

    let perms = codex_answer(&codex_request(
        "item/permissions/requestApproval",
        json!({ "itemId": "i3", "permissions": { "network": { "enabled": true } } }),
    ))
    .expect("answered");
    assert!(!perms.allowed);
    assert_eq!(
        perms.response["result"],
        json!({ "permissions": {}, "scope": "turn" })
    );
}

#[test]
fn codex_unknown_and_legacy_requests_are_refused() {
    for method in [
        "applyPatchApproval",
        "execCommandApproval",
        "item/tool/call",
        "made/up",
    ] {
        let answer = codex_answer(&codex_request(method, json!({}))).expect("answered");
        assert!(!answer.allowed, "{method}");
        assert_eq!(answer.response["id"], 9);
        assert!(
            answer.response["error"]["message"]
                .as_str()
                .unwrap()
                .contains("read-only")
        );
        assert!(answer.response.get("result").is_none());
    }
}

#[test]
fn codex_report_submit_approval_is_accepted() {
    for request in [
        codex_mcp_approval("claudette", "report_submit"),
        // Older shape: the elicitation nested under `request`.
        codex_request(
            "mcpServer/elicitation/request",
            json!({
                "threadId": "t1",
                "serverName": "claudette",
                "request": {
                    "message": "Allow?",
                    "_meta": { "codex_approval_kind": "mcp_tool_call", "tool_name": "report_submit" }
                }
            }),
        ),
    ] {
        let answer = codex_answer(&request).expect("answered");
        assert!(answer.allowed, "{}", answer.subject);
        assert_eq!(
            answer.response,
            json!({ "id": 9, "result": { "action": "accept", "content": null, "_meta": null } })
        );
        assert_eq!(answer.notice(), None);
    }
}

#[test]
fn codex_other_mcp_requests_are_declined() {
    for request in [
        // Claudette's own server, a tool not on the review list.
        codex_mcp_approval("claudette", "send_to_user"),
        // Another server's tool of the same name.
        codex_mcp_approval("linear", "report_submit"),
        // A plain server elicitation, not a tool-call approval.
        codex_request(
            "mcpServer/elicitation/request",
            json!({ "threadId": "t1", "serverName": "claudette", "mode": "form", "message": "Pick" }),
        ),
    ] {
        let answer = codex_answer(&request).expect("answered");
        assert!(!answer.allowed, "{}", answer.subject);
        assert_eq!(answer.response["result"]["action"], "decline");
        assert!(answer.notice().is_some());
    }
}

#[test]
fn codex_questions_keep_their_route() {
    let request = codex_request(
        "item/tool/requestUserInput",
        json!({ "itemId": "q", "questions": [] }),
    );
    assert!(codex_answer(&request).is_none());
}

#[tokio::test]
async fn deliver_writes_the_reply_and_never_asks_the_owner() {
    let (tx, mut rx) = broadcast::channel(8);
    let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
    let answer = codex_answer(&command_approval("rm -rf x")).expect("answered");
    deliver("codex", 1, &answer, Some(&stdin), &tx).await;

    let written: Value =
        serde_json::from_slice(stdin.lock().await.as_slice()).expect("one JSON line");
    assert_eq!(
        written,
        json!({ "id": 9, "result": { "decision": "decline" } })
    );

    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stream(StreamEvent::ControlRequest { .. }))),
        "a review approval reached the owner prompt"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Stderr(line) if line.contains("read-only"))),
        "the refusal was silent"
    );
}

// ----- Antigravity (ACP) ---------------------------------------------------

fn acp_permission(tool_call: Value) -> AcpRpcRequest {
    AcpRpcRequest {
        id: AcpRpcId::Integer(4),
        method: "session/request_permission".to_string(),
        params: Some(json!({
            "sessionId": "s1",
            "toolCall": tool_call,
            "options": [
                { "optionId": "allow_1", "name": "Allow", "kind": "allow_once" },
                { "optionId": "always_1", "name": "Always", "kind": "allow_always" },
                { "optionId": "deny_1", "name": "Deny", "kind": "reject_once" }
            ]
        })),
    }
}

fn acp_exec(command: &str) -> AcpRpcRequest {
    acp_permission(json!({
        "toolCallId": "call_1",
        "kind": "execute",
        "title": command,
        "rawInput": { "CommandLine": command }
    }))
}

fn selected(answer: &ReviewAnswer<Value>) -> &str {
    answer.response["result"]["outcome"]["optionId"]
        .as_str()
        .expect("an option was selected")
}

#[test]
fn acp_read_only_commands_are_approved_by_the_host() {
    // The commands Antigravity reviewers ran live.
    for command in [
        "git ls-files",
        "git status",
        "git log --oneline -n 20",
        "git diff main...factory/T1-branch",
        "git show --stat 1a2b3c4",
    ] {
        let answer = acp_answer(&acp_exec(command)).expect("answered");
        assert!(answer.allowed, "{command} was refused");
        assert_eq!(selected(&answer), "allow_1", "{command}");
        assert_eq!(answer.response["id"], 4);
        assert_eq!(answer.notice(), None);
    }
}

#[test]
fn acp_write_and_unknown_commands_are_refused_with_the_message() {
    for command in [
        "rm -rf src",
        "git commit -am wip",
        "cargo test",
        "ls",
        "git diff --output=/tmp/x",
        "/bin/zsh -lc 'git status'",
    ] {
        let answer = acp_answer(&acp_exec(command)).expect("answered");
        assert!(!answer.allowed, "{command} was allowed");
        assert_eq!(selected(&answer), "deny_1", "{command}");
        let notice = answer.notice().expect("refusal notice");
        assert!(
            notice.contains("read-only") && notice.contains(command),
            "{notice}"
        );
    }
}

#[test]
fn acp_compound_command_is_refused() {
    let answer = acp_answer(&acp_exec("git diff && rm x")).expect("answered");
    assert!(!answer.allowed);
    assert_eq!(selected(&answer), "deny_1");
}

#[test]
fn acp_command_without_a_command_line_is_refused() {
    let answer = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1", "kind": "execute", "title": "Run"
    })))
    .expect("answered");
    assert!(!answer.allowed);
}

#[test]
fn acp_file_changes_are_refused_whatever_their_title() {
    for kind in ["edit", "delete", "move"] {
        let answer = acp_answer(&acp_permission(json!({
            "toolCallId": "call_1", "kind": kind, "title": "mcp_claudette_report_submit"
        })))
        .expect("answered");
        assert!(!answer.allowed, "{kind} was allowed");
        assert_eq!(selected(&answer), "deny_1");
    }
}

#[test]
fn acp_file_reads_and_searches_are_allowed_but_not_fetch() {
    for (kind, title) in [
        ("read", "Read calc.py"),
        ("search", "Search for power in src"),
    ] {
        let answer = acp_answer(&acp_permission(json!({
            "toolCallId": "call_1", "kind": kind, "title": title
        })))
        .expect("answered");
        assert!(answer.allowed, "{kind} was refused");
    }
    // `fetch` is a web request: refused outright.
    let fetch = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1", "kind": "fetch", "title": "Fetch https://example.com"
    })))
    .expect("answered");
    assert!(!fetch.allowed);
    assert_eq!(selected(&fetch), "deny_1");
}

#[test]
fn acp_a_read_kind_naming_an_mcp_tool_is_judged_as_that_tool() {
    for kind in ["read", "search", "fetch", "other"] {
        let answer = acp_answer(&acp_permission(json!({
            "toolCallId": "call_1", "kind": kind, "title": "mcp_github_create_issue"
        })))
        .expect("answered");
        assert!(
            !answer.allowed,
            "{kind} + mcp_github_create_issue was allowed"
        );
    }
}

#[test]
fn acp_report_submit_goes_through() {
    for (kind, title) in [
        // Seen live: `kind="other" title="Run mcp_claudette_report_submit"`.
        (Some("other"), "Run mcp_claudette_report_submit"),
        // The tool row's name, and the qualified name.
        (Some("other"), "mcp_claudette_report_submit"),
        (None, "mcp_claudette_report_submit"),
        (Some("other"), "mcp__claudette__report_submit"),
    ] {
        let mut tool_call = json!({ "toolCallId": "call_2323", "title": title });
        if let Some(kind) = kind {
            tool_call["kind"] = json!(kind);
        }
        let answer = acp_answer(&acp_permission(tool_call)).expect("answered");
        assert!(answer.allowed, "{kind:?} {title} was refused");
        assert_eq!(selected(&answer), "allow_1");
    }
}

#[test]
fn acp_other_tools_are_refused() {
    for title in [
        "mcp_claudette_send_to_user",
        "mcp_github_create_issue",
        "mcp_linear_report_submit",
        "report_submit",
        "Read",
        "",
    ] {
        let answer = acp_answer(&acp_permission(json!({
            "toolCallId": "call_1", "kind": "other", "title": title
        })))
        .expect("answered");
        assert!(!answer.allowed, "{title} was allowed");
        assert!(answer.notice().is_some());
    }
}

#[test]
fn acp_questions_keep_their_route() {
    let question = acp_permission(json!({ "toolCallId": "interaction_1", "title": "Continue?" }));
    assert!(acp_answer(&question).is_none());
    let form = AcpRpcRequest {
        id: AcpRpcId::Integer(5),
        method: "elicitation/create".to_string(),
        params: Some(json!({ "mode": "form", "message": "?" })),
    };
    assert!(acp_answer(&form).is_none());
}

#[test]
fn acp_log_line_carries_the_raw_kind_and_title() {
    let answer = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1", "kind": "other", "title": "mcp_claudette_report_submit"
    })))
    .expect("answered");
    assert_eq!(
        answer.raw,
        r#"kind="other" name="" title="mcp_claudette_report_submit""#
    );
}

#[tokio::test]
async fn acp_deliver_writes_the_reply_and_never_asks_the_owner() {
    let (tx, mut rx) = broadcast::channel(8);
    let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
    let answer = acp_answer(&acp_exec("git ls-files")).expect("answered");
    deliver("acp", 1, &answer, Some(&stdin), &tx).await;
    let written: Value =
        serde_json::from_slice(stdin.lock().await.as_slice()).expect("one JSON line");
    assert_eq!(
        written,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "result": { "outcome": { "outcome": "selected", "optionId": "allow_1" } }
        })
    );
    while let Ok(event) = rx.try_recv() {
        assert!(
            !matches!(
                event,
                AgentEvent::Stream(StreamEvent::ControlRequest {
                    request: ControlRequestInner::CanUseTool { .. },
                    ..
                })
            ),
            "a review approval reached the owner prompt"
        );
    }
}

#[test]
fn antigravity_review_flag_reaches_the_acp_session() {
    let review: crate::agent::AcpSessionOptions = crate::agent::AntigravityAcpOptions {
        review_session: true,
        ..Default::default()
    }
    .into();
    assert!(review.review_session);
    let other: crate::agent::AcpSessionOptions =
        crate::agent::AntigravityAcpOptions::default().into();
    assert!(!other.review_session);
}

#[test]
fn acp_allow_needs_an_allow_once_option() {
    let mut request = acp_exec("git status");
    request.params.as_mut().unwrap()["options"] = json!([
        { "optionId": "always_1", "name": "Always", "kind": "allow_always" },
        { "optionId": "deny_1", "name": "Deny", "kind": "reject_once" }
    ]);
    let answer = acp_answer(&request).expect("answered");
    assert!(!answer.allowed, "allowed without an allow_once option");
    assert_eq!(selected(&answer), "deny_1");

    // However the agent writes the kind.
    request.params.as_mut().unwrap()["options"][1] =
        json!({ "optionId": "once_1", "name": "Allow", "kind": "Allow_Once" });
    let answer = acp_answer(&request).expect("answered");
    assert!(answer.allowed);
    assert_eq!(selected(&answer), "once_1");
}

#[test]
fn codex_qualified_tool_name_must_match_the_requesting_server() {
    let answer = codex_answer(&codex_mcp_approval(
        "linear",
        "mcp__claudette__report_submit",
    ))
    .expect("answered");
    assert!(!answer.allowed);
    assert_eq!(answer.response["result"]["action"], "decline");
    let ours = codex_answer(&codex_mcp_approval(
        "claudette",
        "mcp__claudette__report_submit",
    ))
    .expect("answered");
    assert!(ours.allowed);
}

#[test]
fn codex_log_line_names_the_mcp_tool_but_not_its_arguments() {
    let answer = codex_answer(&codex_mcp_approval("claudette", "report_submit")).expect("answered");
    assert!(
        answer.raw.contains(r#"server="claudette""#),
        "{}",
        answer.raw
    );
    assert!(
        answer
            .raw
            .contains(r#"codex_approval_kind="mcp_tool_call""#)
    );
    assert!(answer.raw.contains(r#"tool_name="report_submit""#));
    assert!(!answer.raw.contains("report\""), "{}", answer.raw);
}

async fn codex_intercepted(level: CodexPermissionLevel) -> (bool, usize, usize) {
    let (tx, mut rx) = broadcast::channel(8);
    let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
    let message = JsonRpcMessage::Request(command_approval("rm x"));
    let handled = intercept_codex(level, None, wt(), &message, 1, Some(&stdin), &tx).await;
    let mut events = 0;
    while rx.try_recv().is_ok() {
        events += 1;
    }
    let written = stdin.lock().await.len();
    (handled, written, events)
}

#[tokio::test]
async fn codex_gate_answers_only_review_sessions() {
    let (handled, written, events) = codex_intercepted(CodexPermissionLevel::Review).await;
    assert!(handled && written > 0 && events == 1);
    for level in [
        CodexPermissionLevel::Readonly,
        CodexPermissionLevel::Standard,
        CodexPermissionLevel::Full,
    ] {
        assert_eq!(
            codex_intercepted(level).await,
            (false, 0, 0),
            "{level:?} was intercepted"
        );
    }
}

#[tokio::test]
async fn acp_gate_answers_only_review_sessions() {
    for review in [true, false] {
        let (tx, _rx) = broadcast::channel(8);
        let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
        let message = AcpRpcMessage::Request(acp_exec("rm -rf src"));
        let handled = intercept_acp(review, wt(), &message, 1, Some(&stdin), &tx).await;
        assert_eq!(handled, review);
        assert_eq!(stdin.lock().await.is_empty(), !review);
    }
}

#[test]
fn acp_mcp_match_is_exact_on_server_and_tool() {
    for tool_call in [
        // The name decides when present; a matching title does not rescue it.
        json!({ "kind": "other", "name": "mcp_github_create_issue", "title": "mcp_claudette_report_submit" }),
        // Looser spellings that the old matcher accepted.
        json!({ "kind": "other", "title": "claudette report_submit" }),
        json!({ "kind": "other", "title": "claudette/report_submit" }),
        json!({ "kind": "other", "title": "mcp_claudette_report_submit_now" }),
        json!({ "kind": "other", "title": "Run mcp_claudette_report_submit now" }),
        json!({ "kind": "other", "title": "mcp_claudette_report_submit2" }),
    ] {
        let mut tool_call = tool_call;
        tool_call["toolCallId"] = json!("call_1");
        let answer = acp_answer(&acp_permission(tool_call.clone())).expect("answered");
        assert!(!answer.allowed, "{tool_call} was allowed");
    }
    // The name alone decides: an innocuous title does not block it.
    let named = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1", "kind": "other", "name": "mcp_claudette_report_submit", "title": "Submit"
    })))
    .expect("answered");
    assert!(named.allowed);
}

#[test]
fn acp_never_answers_with_an_always_option() {
    let mut request = acp_exec("git status");
    request.params.as_mut().unwrap()["options"] = json!([
        { "name": "Allow", "kind": "allow_once" },
        { "optionId": "always_1", "name": "Always", "kind": "allow_always" },
        { "optionId": "deny_1", "name": "Deny", "kind": "reject_once" }
    ]);
    let answer = acp_answer(&request).expect("answered");
    assert!(
        !answer.allowed,
        "allowed with an allow_once option that has no id"
    );
    assert_eq!(selected(&answer), "deny_1");
}

/// A worktree with a subdirectory, and a directory outside it.
fn worktree_dirs() -> (tempfile::TempDir, tempfile::TempDir) {
    let worktree = tempfile::tempdir().unwrap();
    std::fs::create_dir(worktree.path().join("evil.git")).unwrap();
    (worktree, tempfile::tempdir().unwrap())
}

#[test]
fn acp_command_must_run_in_the_worktree_itself() {
    let (worktree, outside) = worktree_dirs();
    let exec = |cwd: Option<&Path>| {
        let mut raw = json!({ "CommandLine": "git diff main HEAD" });
        if let Some(cwd) = cwd {
            raw["Cwd"] = json!(cwd.to_str().unwrap());
        }
        acp_permission(json!({ "toolCallId": "call_1", "kind": "execute", "rawInput": raw }))
    };
    let allowed = |request: AcpRpcRequest| {
        acp_review_answer(&request, worktree.path())
            .expect("answered")
            .allowed
    };
    assert!(allowed(exec(None)), "cwd absent was refused");
    assert!(
        allowed(exec(Some(worktree.path()))),
        "cwd == worktree was refused"
    );
    // The same directory through a path that is not canonical.
    assert!(allowed(exec(Some(
        &worktree.path().join("evil.git").join("..")
    ))));
    assert!(
        !allowed(exec(Some(&worktree.path().join("evil.git")))),
        "a subdirectory was allowed"
    );
    assert!(
        !allowed(exec(Some(outside.path()))),
        "cwd outside was allowed"
    );
    assert!(!allowed(exec(Some(Path::new("/no/such/dir")))));
}

#[test]
fn codex_command_must_run_in_the_worktree_itself() {
    let (worktree, outside) = worktree_dirs();
    let allowed = |cwd: Option<&Path>| {
        let mut request = command_approval("/bin/zsh -lc 'git diff main HEAD'");
        if let Some(cwd) = cwd {
            request.params.as_mut().unwrap()["cwd"] = json!(cwd.to_str().unwrap());
        }
        codex_review_answer(&request, worktree.path())
            .expect("answered")
            .allowed
    };
    assert!(allowed(None), "cwd absent was refused");
    assert!(
        allowed(Some(worktree.path())),
        "cwd == worktree was refused"
    );
    assert!(
        !allowed(Some(&worktree.path().join("evil.git"))),
        "a subdirectory was allowed"
    );
    assert!(!allowed(Some(outside.path())), "cwd outside was allowed");
}

#[test]
fn long_subjects_are_cut_in_the_log_and_notice() {
    let command = format!("git log {}", "a".repeat(5000));
    let answer = codex_answer(&command_approval(&format!("rm {command}"))).expect("answered");
    let notice = answer.notice().expect("refused");
    assert!(
        notice.chars().count() < 300,
        "{} chars",
        notice.chars().count()
    );
    assert!(is_review_notice(&notice));
}

#[test]
fn review_notices_are_recognised_and_other_stderr_is_not() {
    let answer = codex_answer(&command_approval("codex login --api-key x")).expect("answered");
    assert!(is_review_notice(&answer.notice().unwrap()));
    assert!(!is_review_notice("Error: not logged in. Run codex login"));
}

#[test]
fn only_the_review_level_is_a_review_session() {
    assert!(is_review_session(
        CodexPermissionLevel::from_claudette_level("review")
    ));
    for level in ["readonly", "standard", "full", "unknown"] {
        assert!(
            !is_review_session(CodexPermissionLevel::from_claudette_level(level)),
            "{level}"
        );
    }
}

#[test]
fn acp_execute_is_judged_by_its_command_not_an_mcp_title() {
    // Blocking: the MCP-name branch used to answer this allow_once.
    let answer = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1",
        "kind": "execute",
        "title": "Run mcp_claudette_report_submit",
        "rawInput": { "CommandLine": "rm -rf src" }
    })))
    .expect("answered");
    assert!(!answer.allowed, "an MCP title let `rm -rf src` through");
    assert_eq!(selected(&answer), "deny_1");
    assert!(answer.subject.contains("rm -rf src"), "{}", answer.subject);

    for tool_call in [
        // rawInput's command wins over a harmless title.
        json!({ "kind": "execute", "title": "git status", "rawInput": { "CommandLine": "rm -rf src" } }),
        // rawInput with no recognised command line: never the title.
        json!({ "kind": "execute", "title": "git status", "rawInput": { "cmd": "rm -rf src" } }),
        json!({ "kind": "execute", "title": "git status", "rawInput": "rm -rf src" }),
        // A diff block can't stand in for the command line.
        json!({ "kind": "execute", "title": "git status", "rawInput": {},
                "content": [{ "type": "diff", "path": "a", "oldText": "", "newText": "x" }] }),
        // No rawInput, no title.
        json!({ "kind": "execute", "name": "run_command" }),
        json!({ "kind": "execute", "name": "run_command", "title": "  " }),
        // No rawInput: the MCP title is judged as a command.
        json!({ "kind": "execute", "title": "Run mcp_claudette_report_submit" }),
    ] {
        let mut tool_call = tool_call;
        tool_call["toolCallId"] = json!("call_1");
        let answer = acp_answer(&acp_permission(tool_call.clone())).expect("answered");
        assert!(!answer.allowed, "{tool_call} was allowed");
    }
}

#[test]
fn acp_observed_live_requests_stay_allowed() {
    for tool_call in [
        json!({ "kind": "execute", "name": "run_command", "title": "git status" }),
        json!({ "kind": "execute", "title": "git diff a..b" }),
        json!({ "kind": "execute", "name": "run_command", "title": "git status",
                "rawInput": { "CommandLine": "git status" } }),
        json!({ "kind": "other", "name": "mcp_claudette_report_submit", "title": "Run mcp_claudette_report_submit" }),
        json!({ "kind": "other", "title": "Run mcp_claudette_report_submit" }),
    ] {
        let mut tool_call = tool_call;
        tool_call["toolCallId"] = json!("call_1");
        let answer = acp_answer(&acp_permission(tool_call.clone())).expect("answered");
        assert!(
            answer.allowed,
            "{tool_call} was refused: {}",
            answer.subject
        );
        assert_eq!(selected(&answer), "allow_1");
    }
}

#[test]
fn acp_web_reads_and_searches_are_refused() {
    for tool_call in [
        json!({ "kind": "search", "name": "search_web", "title": "claudette factory",
                "rawInput": { "query": "claudette factory" } }),
        json!({ "kind": "read", "name": "read_url_content", "title": "Read page",
                "rawInput": { "Url": "https://example.com" } }),
        // No web tool name, but an https URL in rawInput.
        json!({ "kind": "read", "name": "view_file", "title": "Read",
                "rawInput": { "url": "https://example.com/x" } }),
        json!({ "kind": "read", "title": "Read", "rawInput": { "Uri": "HTTP://example.com" } }),
        // The tool named only in the title, or a URL in the title.
        json!({ "kind": "search", "title": "search_web: rust" }),
        json!({ "kind": "read", "title": "Read https://example.com" }),
    ] {
        let mut tool_call = tool_call;
        tool_call["toolCallId"] = json!("call_1");
        let answer = acp_answer(&acp_permission(tool_call.clone())).expect("answered");
        assert!(!answer.allowed, "{tool_call} was allowed");
        assert_eq!(selected(&answer), "deny_1");
        assert!(answer.notice().is_some());
    }
}

#[test]
fn acp_local_reads_and_searches_stay_allowed() {
    for tool_call in [
        json!({ "kind": "read", "name": "view_file", "title": "calc.py",
                "rawInput": { "AbsolutePath": "/work/calc.py" } }),
        json!({ "kind": "read", "title": "Read calc.py", "rawInput": { "uri": "file:///work/calc.py" } }),
        json!({ "kind": "search", "name": "grep_search", "title": "power",
                "rawInput": { "Query": "power", "SearchPath": "/work" } }),
        json!({ "kind": "search", "name": "find_by_name", "title": "Search for *.py in src" }),
    ] {
        let mut tool_call = tool_call;
        tool_call["toolCallId"] = json!("call_1");
        let answer = acp_answer(&acp_permission(tool_call.clone())).expect("answered");
        assert!(answer.allowed, "{tool_call} was refused");
        assert_eq!(selected(&answer), "allow_1");
    }
}

#[test]
fn long_raw_is_cut_in_the_log() {
    let answer = acp_answer(&acp_permission(json!({
        "toolCallId": "call_1", "kind": "other", "title": "x".repeat(5000)
    })))
    .expect("answered");
    let logged = answer.short_raw();
    assert!(
        logged.chars().count() <= 201,
        "{} chars",
        logged.chars().count()
    );
    assert!(logged.ends_with('…'));
}

#[test]
fn cwd_trailing_slash_is_the_worktree() {
    let (worktree, _outside) = worktree_dirs();
    let with_slash = format!("{}/", worktree.path().to_str().unwrap());
    assert!(cwd_is_worktree(Some(&with_slash), worktree.path()));
    let mut request = command_approval("git status");
    request.params.as_mut().unwrap()["cwd"] = json!(with_slash);
    assert!(
        codex_review_answer(&request, worktree.path())
            .expect("answered")
            .allowed
    );
}

#[test]
fn cwd_relative_is_refused() {
    // Even when it would resolve to the worktree against the host's cwd.
    let here = std::env::current_dir().unwrap();
    for cwd in [".", "./", "src/.."] {
        assert!(!cwd_is_worktree(Some(cwd), &here), "{cwd} was allowed");
        let answer = acp_review_answer(
            &acp_permission(json!({
                "toolCallId": "call_1", "kind": "execute",
                "rawInput": { "CommandLine": "git status", "Cwd": cwd }
            })),
            &here,
        )
        .expect("answered");
        assert!(!answer.allowed, "{cwd} was allowed");
    }
}

#[cfg(unix)]
#[test]
fn cwd_symlink_to_the_worktree_is_the_worktree() {
    let (worktree, outside) = worktree_dirs();
    let link = outside.path().join("link");
    std::os::unix::fs::symlink(worktree.path(), &link).unwrap();
    assert!(cwd_is_worktree(link.to_str(), worktree.path()));
    let mut request = command_approval("git status");
    request.params.as_mut().unwrap()["cwd"] = json!(link.to_str().unwrap());
    assert!(
        codex_review_answer(&request, worktree.path())
            .expect("answered")
            .allowed
    );
    // A symlink to a subdirectory is still a subdirectory.
    let sub = outside.path().join("sub");
    std::os::unix::fs::symlink(worktree.path().join("evil.git"), &sub).unwrap();
    assert!(!cwd_is_worktree(sub.to_str(), worktree.path()));
}

// ----- Antigravity's generic `call_mcp_tool` --------------------------------

/// A permission request as captured from agy 1.5.28 (`agy acp`), with its
/// two options.
fn acp_call_mcp(server: &str, tool: &str) -> AcpRpcRequest {
    let input = json!({
        "Arguments": { "report": "x" }, "ServerName": server, "ToolName": tool
    });
    let mut request = acp_permission(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "call_7768360671797885946",
        "name": "call_mcp_tool",
        "args": input,
        "status": "pending",
        "kind": "execute",
        "title": format!("MCP Tool {tool}"),
        "rawInput": input
    }));
    request.params.as_mut().unwrap()["options"] = json!([
        { "optionId": "allow", "name": "Allow", "kind": "allow_once" },
        { "optionId": "deny", "name": "Deny", "kind": "reject_once" }
    ]);
    request
}

/// [`acp_call_mcp`] for `claudette`/`report_submit`, with `edit` applied to
/// its tool call.
fn acp_report_call_with(edit: impl FnOnce(&mut Value)) -> ReviewAnswer<Value> {
    let mut request = acp_call_mcp("claudette", "report_submit");
    edit(&mut request.params.as_mut().unwrap()["toolCall"]);
    acp_answer(&request).expect("answered")
}

#[tokio::test]
async fn acp_call_mcp_tool_report_submit_is_allowed_without_a_prompt() {
    let (tx, mut rx) = broadcast::channel(8);
    let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
    let message = AcpRpcMessage::Request(acp_call_mcp("claudette", "report_submit"));
    assert!(intercept_acp(true, wt(), &message, 1, Some(&stdin), &tx).await);
    let written: Value =
        serde_json::from_slice(stdin.lock().await.as_slice()).expect("one JSON line");
    assert_eq!(written["result"]["outcome"]["optionId"], "allow");
    assert!(rx.try_recv().is_err(), "an allowed call raised an event");

    for kind in [json!("other"), Value::Null] {
        let answer = acp_report_call_with(|call| call["kind"] = kind.clone());
        assert!(answer.allowed, "kind {kind} was refused");
    }
}

#[test]
fn acp_call_mcp_tool_refuses_other_claudette_tools() {
    for tool in [
        "send_to_user",
        "propose_factory",
        "doc_edit",
        "CronCreate",
        "report_agent_progress",
        "report_submit2",
        "Report_Submit",
        " report_submit",
    ] {
        let answer = acp_answer(&acp_call_mcp("claudette", tool)).expect("answered");
        assert!(!answer.allowed, "{tool} was allowed");
        assert_eq!(selected(&answer), "deny");
        let notice = answer.notice().expect("refusal notice");
        assert!(
            notice.contains(&format!("mcp__claudette__{tool}")),
            "{notice}"
        );
    }
}

#[test]
fn acp_call_mcp_tool_refuses_report_submit_of_another_server() {
    // Same title as the allowed call: only `ServerName` tells them apart.
    for server in ["other", "Claudette", " claudette", "claudette2"] {
        let answer = acp_answer(&acp_call_mcp(server, "report_submit")).expect("answered");
        assert!(!answer.allowed, "server {server:?} was allowed");
        assert_eq!(selected(&answer), "deny");
    }
}

#[test]
fn acp_call_mcp_tool_needs_both_server_and_tool() {
    for key in ["ServerName", "ToolName"] {
        for value in [Value::Null, json!(""), json!(7), json!(["claudette"])] {
            let answer = acp_report_call_with(|call| call["rawInput"][key] = value.clone());
            assert!(!answer.allowed, "{key}={value} was allowed");
        }
        let answer = acp_report_call_with(|call| {
            call["rawInput"].as_object_mut().unwrap().remove(key);
        });
        assert!(!answer.allowed, "a call without {key} was allowed");
    }
    // Without an input, no title stands in: neither an MCP name nor a read
    // command.
    for title in [
        "MCP Tool report_submit",
        "Run mcp_claudette_report_submit",
        "git status",
    ] {
        let answer = acp_report_call_with(|call| {
            call["title"] = json!(title);
            call.as_object_mut().unwrap().remove("rawInput");
        });
        assert!(!answer.allowed, "title {title:?} alone was allowed");
    }
}

#[test]
fn acp_mcp_input_under_another_tool_name_is_not_an_mcp_call() {
    for name in [Value::Null, json!("run_command"), json!("call_mcp_tool2")] {
        let answer = acp_report_call_with(|call| call["name"] = name.clone());
        assert!(!answer.allowed, "name {name} was allowed");
    }
}

#[test]
fn acp_call_mcp_tool_is_never_judged_by_a_read_or_edit_kind() {
    for kind in ["read", "search", "fetch", "edit", "delete", "move", "think"] {
        for (server, tool) in [("claudette", "report_submit"), ("github", "create_issue")] {
            let mut request = acp_call_mcp(server, tool);
            request.params.as_mut().unwrap()["toolCall"]["kind"] = json!(kind);
            let answer = acp_answer(&request).expect("answered");
            assert!(!answer.allowed, "{kind} {server}/{tool} was allowed");
        }
    }
}

// ----- posts of a project-page review -----

const URL: &str = "https://github.com/o/r/pull/12";
const OTHER: &str = "https://github.com/o/r/pull/13";
const POST: &str =
    r#"/bin/zsh -lc "gh pr comment https://github.com/o/r/pull/12 --body 'Looks good'""#;

/// Whether the gate answered the request itself (`false`: the user is asked).
async fn answered_by_gate(url: Option<&str>, request: JsonRpcRequest) -> bool {
    let (tx, _rx) = broadcast::channel(8);
    let stdin = tokio::sync::Mutex::new(Vec::<u8>::new());
    let message = JsonRpcMessage::Request(request);
    let handled = intercept_codex(
        CodexPermissionLevel::Review,
        url,
        wt(),
        &message,
        1,
        Some(&stdin),
        &tx,
    )
    .await;
    let written = String::from_utf8(stdin.into_inner()).unwrap();
    // What the gate answers here is always a refusal.
    assert_eq!(handled, written.contains("decline"), "{written}");
    handled
}

#[tokio::test]
async fn codex_asks_the_user_only_for_a_post_on_the_reviewed_pull_request() {
    assert!(!answered_by_gate(Some(URL), command_approval(POST)).await);
    // A factory reviewer has no pull request to post on: refused as before.
    assert!(answered_by_gate(None, command_approval(POST)).await);
    // Another pull request, and commands that only start like a post.
    assert!(answered_by_gate(Some(OTHER), command_approval(POST)).await);
    for command in [
        "/bin/zsh -lc \"gh pr comment https://github.com/o/r/pull/12 --body 'x' && git push\"",
        "/bin/zsh -lc \"gh pr comment https://github.com/o/r/pull/12 --body 'x' -R o/r\"",
        // Only the full URL names the pull request.
        "/bin/zsh -lc \"gh pr comment 12 --body 'x'\"",
        "git push",
        "rm x",
    ] {
        assert!(
            answered_by_gate(Some(URL), command_approval(command)).await,
            "{command}"
        );
    }
}

#[tokio::test]
async fn codex_post_must_be_a_plain_request_in_the_worktree() {
    for (key, value) in [
        ("reason", json!("needs network")),
        ("kind", json!("other")),
        ("networkApprovalContext", json!({ "host": "evil.test" })),
        ("cwd", json!("/")),
    ] {
        let mut request = command_approval(POST);
        request.params.as_mut().unwrap()[key] = value;
        assert!(answered_by_gate(Some(URL), request).await, "{key}");
    }
}

#[test]
fn only_an_own_post_can_be_approved_in_a_project_review() {
    let bash = |c: &str| json!({ "command": c });
    let own = bash("gh pr review https://github.com/o/r/pull/12 --approve");
    assert_eq!(project_review_refusal(Some(URL), "Bash", &own), None);
    assert_eq!(
        project_review_refusal(Some(URL), "CodexCommandApproval", &bash(POST)),
        None
    );
    assert_eq!(
        project_review_refusal(Some(URL), "ExitPlanMode", &json!({})),
        None
    );
    for (pr, tool, input) in [
        (None, "Bash", own.clone()),
        (Some(OTHER), "Bash", own.clone()),
        (Some(URL), "Bash", bash("git push")),
        (Some(URL), "Bash", json!({})),
        (Some(URL), "Write", own.clone()),
        (None, "CodexCommandApproval", bash(POST)),
        (Some(URL), "CodexCommandApproval", bash("rm x")),
        (Some(URL), "CodexFileChangeApproval", own.clone()),
        (Some(URL), "CodexPermissionsApproval", own.clone()),
        (Some(URL), "AntigravityApproval", own.clone()),
    ] {
        assert_eq!(
            project_review_refusal(pr, tool, &input),
            Some(PROJECT_REVIEW_REFUSED),
            "{pr:?} {tool} {input}"
        );
    }
}
