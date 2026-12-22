use super::*;

fn result_event(subtype: &str, is_error: Option<bool>) -> AgentEvent {
    let mut event = json!({ "type": "result", "subtype": subtype });
    if let Some(is_error) = is_error {
        event["is_error"] = json!(is_error);
    }
    AgentEvent::Stream(serde_json::from_value(event).unwrap())
}

/// The review's own end, as the chat stream reports it.
#[test]
fn a_review_turn_succeeds_only_on_a_successful_first_result() {
    let outcome = |events: &[AgentEvent]| {
        let session = uuid::Uuid::new_v4().to_string();
        REVIEWS.begin(&session, "w", "sha");
        let mut turn = ReviewTurn::claim(&session).unwrap();
        for event in events {
            turn.observe(event);
        }
        REVIEWS.cancel(&session);
        turn.succeeded
    };
    assert_eq!(outcome(&[]), None);
    assert_eq!(outcome(&[result_event("success", None)]), Some(true));
    assert_eq!(outcome(&[result_event("success", Some(false))]), Some(true));
    // A usage limit or a failed login.
    assert_eq!(outcome(&[result_event("success", Some(true))]), Some(false));
    assert_eq!(
        outcome(&[
            result_event("error_during_execution", None),
            result_event("success", None)
        ]),
        Some(false)
    );
}

/// A turn that ends on a plan to approve or a question to answer has only
/// paused, however its `Result` reads.
#[test]
fn a_turn_that_ends_waiting_on_the_user_is_not_a_finished_review() {
    use crate::state::AttentionKind;
    let session = uuid::Uuid::new_v4().to_string();
    REVIEWS.begin(&session, "w", "sha");
    let mut turn = ReviewTurn::claim(&session).unwrap();
    REVIEWS.cancel(&session);
    let mut agent = crate::ipc::tests::fresh_agent_state("s", None);

    assert!(!turn.completed(Some(&agent)), "no result yet");
    turn.observe(&result_event("success", None));
    assert!(turn.completed(Some(&agent)) && turn.completed(None));
    for kind in [AttentionKind::Plan, AttentionKind::Ask] {
        agent.needs_attention = true;
        agent.attention_kind = Some(kind);
        assert!(!turn.completed(Some(&agent)));
    }
    // Looking at the chat clears the badge, not the open request.
    agent.reset_attention();
    let plan = crate::state::PendingPermission {
        child_owned: false,
        request_id: "r".into(),
        tool_name: "ExitPlanMode".into(),
        original_input: json!({}),
    };
    agent.pending_permissions.insert("t".into(), plan);
    assert!(!turn.completed(Some(&agent)));
}

#[test]
fn a_stopped_review_is_no_longer_claimable() {
    let session = uuid::Uuid::new_v4().to_string();
    REVIEWS.begin(&session, "w", "sha");
    on_user_stop(&session);
    assert!(ReviewTurn::claim(&session).is_none());
}

/// The IPC and remote form, as the CLI and older or newer clients send it.
#[test]
fn a_request_needs_only_the_repository_and_number() {
    let request: ReviewRequest =
        serde_json::from_value(json!({ "repo_id": "r", "number": 7, "unknown": 1 })).unwrap();
    assert_eq!((request.repo_id.as_str(), request.number), ("r", 7));
    assert!(request.prompt.is_none() && !request.skip_setup);
    // The frontend sends absent fields as null.
    let request: ReviewRequest = serde_json::from_value(json!({
        "repo_id": "r", "number": 7, "prompt": null, "model": null, "input_values": null,
    }))
    .unwrap();
    assert!(request.model.is_none() && request.input_values.is_none());
    for bad in [
        json!({ "repo_id": "r" }),
        json!({ "repo_id": "r", "number": -1 }),
    ] {
        assert!(serde_json::from_value::<ReviewRequest>(bad).is_err());
    }
}

/// A provider that records its calls and knows one pull request, #7.
fn provider(dir: &std::path::Path) -> PluginRegistry {
    let plugin = dir.join("demo");
    std::fs::create_dir(&plugin).unwrap();
    std::fs::write(
        plugin.join("plugin.json"),
        r#"{ "name": "demo", "display_name": "Demo", "version": "1.0.0", "description": "d",
             "operations": ["list_pull_requests", "get_pull_request", "ci_status"] }"#,
    )
    .unwrap();
    std::fs::write(
        plugin.join("init.lua"),
        r#"
        local M = {}
        function M.list_pull_requests(args)
            return { { number = 1, branch = args.branch } }
        end
        function M.get_pull_request(args)
            if args.number ~= 7 then error("not found") end
            return { number = 7, title = "T", state = "merged", url = "u", author = "a",
                     branch = "their-branch", base = "main", draft = false,
                     merged_at = "2026-12-22T10:00:00Z" }
        end
        function M.ci_status(args)
            return { { name = tostring(args.number) .. " " .. args.branch, status = "success" } }
        end
        return M
        "#,
    )
    .unwrap();
    PluginRegistry::discover(dir)
}

/// A review workspace's status is its pull request's, found by number: no
/// pull request has the workspace's own branch.
#[tokio::test]
async fn a_review_workspace_finds_its_pull_request_by_number() {
    let dir = tempfile::tempdir().unwrap();
    let registry = provider(dir.path());
    let semaphore = tokio::sync::Semaphore::new(1);
    let info = WorkspaceInfo {
        id: "w".into(),
        name: "review-7".into(),
        branch: "review-7".into(),
        worktree_path: dir.path().to_string_lossy().into_owned(),
        repo_path: dir.path().to_string_lossy().into_owned(),
        repo_id: None,
    };
    let fetch = async |review_pr| {
        fetch_scm_results(
            &registry,
            &semaphore,
            "demo",
            review_pr,
            "review-7",
            info.clone(),
        )
        .await
        .unwrap()
    };

    let (branch, prs, ci) = fetch(Some(7)).await;
    assert_eq!(branch, "their-branch");
    let prs = prs.unwrap();
    assert_eq!(prs[0]["branch"], "their-branch");
    // What archive-on-merge reads.
    assert_eq!(prs[0]["merged_at"], "2026-12-22T10:00:00Z");
    assert_eq!(ci.unwrap()[0]["name"], "7 their-branch");

    // A failed lookup is an error, so the last known status is kept.
    let (_, prs, _) = fetch(Some(8)).await;
    assert!(prs.is_err());

    // Any other workspace still goes by branch.
    let (branch, prs, _) = fetch(None).await;
    assert_eq!(branch, "review-7");
    assert_eq!(prs.unwrap()[0]["number"], 1);
}
