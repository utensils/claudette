use std::collections::HashSet;

use claudette::agent::{AgentEvent, StreamEvent};
use claudette::permissions::{review_read_refusal, tools_for_level};

use super::*;
use crate::backend::agent_runtime::PromptKind;
use crate::backend::mcp_bridge::{AnswerError, answer_result, register};
use crate::backend::turn::route_control;
use crate::backend::turn::test_live::{Fixture, PR_URL, Process};

const POST: &str = "gh pr comment https://github.com/o/r/pull/7 --body 'Looks good'";

fn request(id: &str, tool: &str, input: Value) -> StreamEvent {
    serde_json::from_value(json!({
        "type": "control_request",
        "request_id": format!("req-{id}"),
        "request": {
            "subtype": "can_use_tool", "tool_name": tool, "tool_use_id": id, "input": input,
        },
    }))
    .unwrap()
}

/// Route one request; whether it was put to the user, else the reply.
async fn route(
    f: &Fixture,
    chat: &str,
    process: &mut Process,
    child: Option<i64>,
    (id, tool, command): (&str, &str, &str),
) -> Option<Value> {
    let session = f.w.runtime.sessions.lock().await[chat].session.clone();
    // An earlier "Always allow" never answers for a reviewer.
    let always = HashSet::from(["Bash".to_string()]);
    let mut input = json!({ "command": command });
    if child.is_some() {
        input["subagent_run_id"] = "worker-1".into();
    }
    let event = request(id, tool, input);
    route_control(&f.w, chat, &session, &event, &always, child).await;
    if f.w.runtime.pending_ids(chat).iter().any(|p| p == id) {
        return None;
    }
    Some(process.line().await["response"]["response"].clone())
}

/// A project-page reviewer's post on its own pull request waits for the user,
/// also when nobody watches the turn or a child agent asks. Everything else it
/// runs, and the same post from a factory reviewer, is refused without asking.
#[tokio::test]
async fn only_a_post_on_the_reviewed_pull_request_is_put_to_the_user() {
    for child in [None, Some(1)] {
        let f = Fixture::new();
        let review = f.review_workspace("pr");
        let factory = f.workspace("w");
        let mut own = f.live("pr", &review, "review", 0).await;
        let mut other = f.live("w", &factory, "review", 0).await;
        f.w.runtime.unattended.turn_started(&review, false);

        let asked = route(&f, &review, &mut own, child, ("post", "Bash", POST)).await;
        assert_eq!(asked, None);
        let card = f.events.try_iter().find_map(|event| match event {
            crate::backend::Event::Prompt { prompt, .. } => Some(prompt),
            _ => None,
        });
        let card = card.unwrap();
        assert_eq!(card.kind, PromptKind::Permission);
        assert_eq!(card.input["command"], POST);

        for (tool, command, says) in [
            ("Bash", "git push", review_read_refusal()),
            ("Bash", "gh pr merge 7", review_read_refusal()),
            ("Write", POST, "Write is not available to reviewers.".into()),
        ] {
            let reply = route(&f, &review, &mut own, child, ("no", tool, command)).await;
            let reply = reply.unwrap_or_else(|| panic!("{tool} `{command}` was asked"));
            assert_eq!(reply["behavior"], "deny", "{command}");
            assert_eq!(reply["message"].as_str(), Some(says.as_str()), "{command}");
        }
        for command in [
            "gh pr comment 7 --body 'x'",
            &POST.replace("pull/7", "pull/8"),
            &format!("{POST} && git push"),
            &format!("{POST} -R evil/repo"),
        ] {
            let reply = route(&f, &review, &mut own, child, ("no", "Bash", command)).await;
            let reply = reply.unwrap_or_else(|| panic!("`{command}` was asked"));
            assert_eq!(reply["behavior"], "deny", "{command}");
        }
        // A factory reviewer has no pull request to post on.
        let reply = route(&f, &factory, &mut other, child, ("no", "Bash", POST)).await;
        assert_eq!(reply.unwrap()["behavior"], "deny");
    }
}

/// At any other level a request is answered as before.
#[test]
fn a_post_is_only_a_reviewers() {
    let input = json!({ "command": POST });
    let review = tools_for_level("review");
    assert_eq!(judge(&review, Some(PR_URL), &input), Post::Ask);
    assert_eq!(judge(&review, None, &input), Post::No);
    let full = tools_for_level("full");
    assert_eq!(judge(&full, Some(PR_URL), &input), Post::No);
    let short = json!({ "command": "gh pr comment 7 --body 'x'" });
    assert_eq!(judge(&review, Some(PR_URL), &short), Post::Malformed);
    let hint = malformed_response(PR_URL)["message"].to_string();
    assert!(hint.contains("This post was refused.") && hint.contains(PR_URL));
}

/// The run of a child agent whose post waits for the user says so.
#[tokio::test]
async fn a_child_agents_post_shows_its_run_as_needing_approval() {
    let f = Fixture::new();
    let chat = f.review_workspace("pr");
    let process = f.live("pr", &chat, "review", 0).await;
    let session = f.w.runtime.sessions.lock().await[&chat].session.clone();
    let mut events = session.subscribe();
    for (id, command, waits) in [("status", "git status", false), ("post", POST, true)] {
        let mut raw = json!({
            "type": "control_request",
            "request_id": id,
            "request": {
                "subtype": "can_use_tool", "tool_name": "Bash", "tool_use_id": id,
                "agent_id": "worker-1", "input": { "command": command },
            },
        });
        let event: StreamEvent = serde_json::from_value(raw.clone()).unwrap();
        process.output.send(AgentEvent::Stream(event)).unwrap();
        while !matches!(events.recv().await.unwrap(), AgentEvent::SubagentControl(_)) {}
        raw["request"]["input"]["subagent_run_id"] = "worker-1".into();
        let event = serde_json::from_value(raw).unwrap();
        route_control(&f.w, &chat, &session, &event, &HashSet::new(), Some(1)).await;
        let shown = std::iter::from_fn(|| events.try_recv().ok())
            .find_map(|event| match event {
                AgentEvent::SubagentRun(run) => run.status,
                _ => None,
            })
            .filter(|status| status == "needs_approval");
        assert_eq!(shown.is_some(), waits, "{id}");
    }
}

fn pend(f: &Fixture, chat: &str, id: &str, tool: &str, input: Value, child: Option<i64>) {
    register(
        &f.w,
        id.into(),
        Pending {
            chat_session_id: chat.into(),
            workspace_id: "pr".into(),
            tool_name: tool.into(),
            input,
            kind: PromptKind::Permission,
            reply_to: ReplyTo::Control {
                request_id: format!("req-{id}"),
                child_generation: child,
            },
        },
    );
}

/// The command is judged again when it is approved, whatever put it in the
/// queue, and a refused approval leaves the prompt and writes nothing.
#[tokio::test]
async fn only_the_own_post_can_be_approved_in_a_project_review() {
    let f = Fixture::new();
    let chat = f.review_workspace("pr");
    let allow = Reply::Permission(PermissionChoice::AllowOnce);
    for (tool, command, refused) in [
        ("Bash", POST, false),
        (
            "Bash",
            "gh pr comment https://github.com/o/r/pull/8 --body 'ok'",
            true,
        ),
        (
            "Bash",
            "gh pr comment https://github.com/o/r/pull/7 --body 'ok'; git push",
            true,
        ),
        ("Bash", "gh pr comment 7 --body 'ok'", true),
        ("Bash", "git push", true),
        (
            "CodexCommandApproval",
            "/bin/zsh -lc 'gh pr review https://github.com/o/r/pull/7 --approve'",
            false,
        ),
        ("CodexCommandApproval", "/bin/zsh -lc 'git push'", true),
        ("CodexFileChangeApproval", "", true),
        ("CodexPermissionsApproval", "", true),
    ] {
        pend(&f, &chat, "t", tool, json!({ "command": command }), None);
        let result = answer_result(&f.w, &chat, "t", allow.clone()).await;
        let Err(AnswerError::Failed(error)) = result else {
            panic!("{tool} `{command}`: {result:?}");
        };
        // An allowed one gets as far as the agent, which isn't running.
        assert_eq!(
            error.contains("review_permission_ceiling"),
            refused,
            "{error}"
        );
        if refused || tool == "Bash" {
            let left = f.w.runtime.pending_ids(&chat).len();
            assert_eq!(left, usize::from(refused), "{tool} `{command}`");
        }
        f.w.runtime.drain_pending(&chat);
    }
}

#[tokio::test]
async fn approving_a_child_owned_post_sends_exactly_that_post_once() {
    let f = Fixture::new();
    let chat = f.review_workspace("pr");
    let mut process = f.live("pr", &chat, "review", 0).await;
    for (id, command) in [("push", "git push"), ("post", POST)] {
        let input = json!({ "command": command, "subagent_run_id": "worker-1" });
        pend(&f, &chat, id, "Bash", input, Some(1));
    }
    let always = Reply::Permission(PermissionChoice::AlwaysAllow);
    assert!(
        answer_result(&f.w, &chat, "push", always.clone())
            .await
            .is_err()
    );
    answer_result(&f.w, &chat, "post", always).await.unwrap();

    // The refused approval wrote nothing: the first line answers the post.
    let sent = process.line().await;
    assert_eq!(sent["response"]["request_id"], "req-post");
    assert_eq!(
        sent["response"]["response"],
        json!({ "behavior": "allow", "updatedInput": { "command": POST } })
    );
    assert_eq!(f.w.runtime.pending_ids(&chat), ["push"]);
    // "Always allow" doesn't allow every later command.
    let key = format!("{}r", crate::backend::agent_runtime::ALWAYS_ALLOW_PREFIX);
    assert_eq!(f.db().get_app_setting(&key).unwrap(), None);
}

/// Declining a post answers the tool call as a declined post.
#[tokio::test]
async fn declining_a_post_tells_the_agent_why() {
    let f = Fixture::new();
    let chat = f.review_workspace("pr");
    let mut process = f.live("pr", &chat, "review", 0).await;
    for (reason, says) in [
        (Some("too harsh"), "Not posted: too harsh"),
        (
            None,
            "Not posted: the user declined. Don't try again unless they ask.",
        ),
    ] {
        pend(&f, &chat, "t", "Bash", json!({ "command": POST }), None);
        let reply = Reply::permission(PermissionChoice::Deny, reason);
        answer_result(&f.w, &chat, "t", reply).await.unwrap();
        let sent = process.line().await["response"]["response"].clone();
        assert_eq!(sent, json!({ "behavior": "deny", "message": says }));
    }
}

/// Approving a reviewer's plan, from the CLI or a paired client too, is no
/// permission to edit.
#[tokio::test]
async fn approving_a_plan_lets_no_reviewer_edit() {
    for (level, edits) in [("review", false), ("readonly", false), ("full", true)] {
        let f = Fixture::new();
        let chat = f.workspace("pr");
        let mut process = f.live("pr", &chat, level, 0).await;
        pend(&f, &chat, "t", "ExitPlanMode", json!({ "plan": "p" }), None);
        let mut pending = f.w.runtime.take_pending(&chat, "t").unwrap();
        pending.kind = PromptKind::Plan;
        f.w.runtime.restore_pending("t".into(), pending);
        let reply = Reply::Plan {
            approved: true,
            accept_edits: true,
            feedback: None,
        };
        answer_result(&f.w, &chat, "t", reply).await.unwrap();
        let sent = process.line().await["response"]["response"].clone();
        assert_eq!(sent["behavior"], "allow", "{level}");
        assert_eq!(sent.get("updatedPermissions").is_some(), edits, "{level}");
    }
}
