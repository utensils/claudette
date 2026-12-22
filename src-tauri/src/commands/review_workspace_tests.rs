use super::*;

fn system_event(subtype: &str, task: &str, status: Option<&str>) -> AgentEvent {
    let mut event = json!({ "type": "system", "subtype": subtype, "task_id": task });
    if let Some(status) = status {
        event["status"] = json!(status);
    }
    AgentEvent::Stream(serde_json::from_value(event).unwrap())
}

/// A turn that ends on a plan to approve or a question to answer has only
/// paused, however its `Result` reads.
#[test]
fn a_session_with_an_open_question_waits_on_the_user() {
    let waits_on_user = |agent: Option<&AgentSessionState>| waits_on(agent) == WaitsOn::User;
    use crate::state::AttentionKind;
    let mut agent = crate::ipc::tests::fresh_agent_state("s", None);
    assert!(!waits_on_user(Some(&agent)) && !waits_on_user(None));
    for kind in [AttentionKind::Plan, AttentionKind::Ask] {
        agent.needs_attention = true;
        agent.attention_kind = Some(kind);
        assert!(waits_on_user(Some(&agent)));
    }
    // Looking at the chat clears the badge, not the open request.
    agent.reset_attention();
    assert!(!waits_on_user(Some(&agent)));
    let plan = crate::state::PendingPermission {
        child_owned: false,
        request_id: "r".into(),
        tool_name: "ExitPlanMode".into(),
        original_input: json!({}),
    };
    agent.pending_permissions.insert("t".into(), plan);
    assert!(waits_on_user(Some(&agent)));
    // A child's request raises the badge too, but the child goes on by itself.
    agent.pending_permissions.get_mut("t").unwrap().child_owned = true;
    agent.needs_attention = true;
    assert_eq!(waits_on(Some(&agent)), WaitsOn::ChildRequest);
}

/// A re-review would move the worktree under a child agent that outlived its
/// turn: such a session has no turn and no background task on record.
#[test]
fn a_live_child_agent_keeps_the_workspace_busy() {
    let session = uuid::Uuid::new_v4().to_string();
    let mut agent = crate::ipc::tests::fresh_agent_state("w", None);
    agent.active_pid = None;
    assert!(!session_is_busy(&session, &agent));

    let started = system_event("task_started", "c", None);
    observe_process(&session, 1, &started);
    assert!(session_is_busy(&session, &agent));
    observe_process(
        &session,
        1,
        &system_event("task_notification", "c", Some("completed")),
    );
    assert!(!session_is_busy(&session, &agent));

    observe_process(&session, 1, &started);
    process_gone(&session, 1);
    assert!(!session_is_busy(&session, &agent));

    agent.active_pid = Some(1);
    assert!(session_is_busy(&session, &agent));
}

/// Setup runs unasked only when the repository is set to; what was left out is
/// reported by whether there is a script at all.
#[test]
fn setup_runs_only_when_it_may_run_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = Repository {
        id: "r".into(),
        name: "r".into(),
        path: dir.path().to_string_lossy().into_owned(),
        path_slug: "r".into(),
        icon: None,
        setup_script: Some("make".into()),
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
        created_at: String::new(),
    };
    let mut request = ReviewRequest::default();
    assert!(!runs_setup(&repo, CodeTrust::Trusted, &request));
    repo.setup_script_auto_run = true;
    assert!(runs_setup(&repo, CodeTrust::Trusted, &request));
    assert!(!runs_setup(&repo, CodeTrust::Untrusted, &request));
    request.skip_setup = true;
    assert!(!runs_setup(&repo, CodeTrust::Trusted, &request));

    assert!(has_setup_script(dir.path(), Some("make")));
    assert!(!has_setup_script(dir.path(), None));
    std::fs::write(
        dir.path().join(".claudette.json"),
        r#"{ "scripts": { "setup": "make" } }"#,
    )
    .unwrap();
    assert!(has_setup_script(dir.path(), None));
}

/// A turn that got stuck is dropped, not finished. Its review must not stay
/// "running" for good.
#[test]
fn a_turn_dropped_before_its_end_gives_the_review_up() {
    let (session, workspace) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    REVIEWS.begin(&session, &workspace, "sha");
    drop(ReviewTurn::claim(&session).unwrap());
    assert!(ReviewTurn::claim(&session).is_none());
}

/// The parts of a launch that need a running app, checked in the source: the
/// listener is in place before a review shows as running, and an unusable
/// model is refused before that.
#[test]
fn a_launch_is_watched_and_comes_after_every_refusal() {
    let src = include_str!("review_workspace.rs");
    let body = src.split_once("async fn create_inner(").unwrap().1;
    let body = body.split_once("\n}\n").unwrap().0;
    let at = |what: &str| body.find(what).unwrap_or_else(|| panic!("no {what}"));
    let launch = at("REVIEWS.launch(");
    assert!(at("super::review_state::watch(app);") < launch);
    assert!(at("resolve_agent(state, ") < launch);
    assert!(at("op::create_review_workspace(") < launch);
    // Until here an early return drops the guard, which ends the review.
    assert!(at("put_on_agent(") > launch && at(".prompt(") > launch);
    assert!(at("launch.launched();") > at("dispatch_prompt_with("));
    assert!(!body.contains("emit("), "a bare link has no `review_run`");
}

#[test]
fn a_stopped_review_is_no_longer_claimable() {
    let session = uuid::Uuid::new_v4().to_string();
    REVIEWS.begin(&session, "w", "sha");
    on_user_stop(&session);
    assert!(ReviewTurn::claim(&session).is_none());
}

/// A reload of the window finds a running review again, and with it since when.
#[test]
fn the_initial_load_carries_the_running_review() {
    use crate::ipc::tests::{make_repo, make_workspace};
    use claudette::db::NewReviewLink;
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1")).unwrap();
    let workspace = uuid::Uuid::new_v4().to_string();
    let link = NewReviewLink {
        number: 7,
        url: "u",
        title: "t",
        head_sha: "sha",
    };
    db.insert_review_workspace(&make_workspace(&workspace, "r1"), link)
        .unwrap();
    let run = || {
        crate::commands::review_state::links(&db).unwrap()[0]
            .review_run
            .clone()
    };
    assert!(run().is_none());
    let session = uuid::Uuid::new_v4().to_string();
    REVIEWS.launch(&session, &workspace, "sha").launched();
    assert_eq!(run().unwrap().chat_session_id, session);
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
        code_trust: None,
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
