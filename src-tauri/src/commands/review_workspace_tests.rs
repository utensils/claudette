use super::*;

pub(crate) fn system_event(subtype: &str, task: &str, status: Option<&str>) -> AgentEvent {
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
    use claudette::ops::review_runs::ReviewRunState;
    let (session, workspace) = (
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    );
    REVIEWS.begin(&session, &workspace, "sha");
    let state = || {
        let link = serde_json::from_value(json!({
            "workspace_id": workspace, "repo_id": "r1", "kind": "pr", "number": 7,
            "url": "u", "title": "t", "created_at": "",
        }));
        REVIEWS.view(link.unwrap()).review_run.unwrap().state
    };
    let turn = ReviewTurn::claim(&session).unwrap();
    assert_eq!(state(), ReviewRunState::Running);
    drop(turn);
    assert_eq!(state(), ReviewRunState::Failed);
}

/// The review's prompt is recorded as sent by the device that asked for it,
/// and a review that did not start leaves nothing behind.
#[tokio::test]
async fn a_review_another_device_starts_is_recorded_as_its_own() {
    use crate::commands::factory::orchestrator::as_remote_caller;
    use claudette::remote_access::{CallerContext, Role};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    let repo = crate::ipc::tests::make_repo("r");
    db.insert_repository(&repo).unwrap();
    let workspace = crate::ipc::tests::make_workspace("w", "r");
    db.insert_workspace(&workspace).unwrap();
    let chat = &db.create_chat_session("w").unwrap().id;
    let phone = CallerContext::paired_session("pairing", "Phone", Role::Owner);
    let start =
        |sent: Result<(), String>| sent_for_caller(&path, chat, move |_| async move { sent });
    // The local user's has no row.
    start(Ok(())).await.unwrap();
    as_remote_caller(&phone, start(Err("no agent".into())))
        .await
        .unwrap_err();
    assert!(db.chat_attributions(chat).unwrap().is_empty());
    as_remote_caller(&phone, start(Ok(()))).await.unwrap();
    let rows = db.chat_attributions(chat).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&*rows[0].action, &*rows[0].device_name),
        ("prompt", "Phone")
    );
    assert!(rows[0].owner_acting && rows[0].message_id.is_some());
    // `create_inner` needs a running app.
    let src = include_str!("review_workspace.rs");
    let sends = src.matches("dispatch_prompt_with(").count();
    assert_eq!(
        (sends, src.matches("sent_for_caller(&state.db_path").count()),
        (1, 1)
    );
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

/// The process watcher needs a running app, so its calls are checked in the
/// source: requests reach the review, or a child that waits for an approval
/// is taken for a silent one, and a child's end is followed up without a page.
#[test]
fn the_process_watcher_reports_to_the_review() {
    let src = include_str!("chat/subagents.rs");
    let (watcher, controls) = src.split_once("async fn sync_controls(").unwrap();
    let observe = "crate::commands::review_workspace::observe_process(";
    assert!(watcher.contains(observe) && controls.contains(observe));
    assert!(watcher.contains("crate::commands::review_state::on_child_event("));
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

fn repository(dir: &std::path::Path) -> Repository {
    Repository {
        id: "r".into(),
        name: "r".into(),
        path: dir.to_string_lossy().into_owned(),
        path_slug: "r".into(),
        icon: None,
        setup_script: None,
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
    }
}

fn settings_db(config: &str) -> (Database, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".claudette.json"), config).unwrap();
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&repository(dir.path())).unwrap();
    (db, dir)
}

/// The click runs on the repository's model unless it names its own, and an
/// unusable one stops it with the reason instead of running on another.
#[test]
fn a_click_uses_the_setting_or_its_own_choice_or_fails() {
    let (db, _dir) = settings_db(r#"{"review": {"model": "m", "backend_id": "gone"}}"#);
    let settings = claudette::pr_review::settings::review_settings(&db, "r").unwrap();
    let mut request = ReviewRequest::default();
    let refused = choose_agent(&db, &settings, &request).unwrap_err();
    assert!(refused.contains("gone"), "{refused}");

    request.model = Some("opus".into());
    request.backend_id = Some("anthropic".into());
    assert_eq!(
        choose_agent(&db, &settings, &request),
        Ok((Some("anthropic".into()), Some("opus".into())))
    );
    request.backend_id = Some("antigravity".into());
    assert!(choose_agent(&db, &settings, &request).is_err());
}

/// An app with a review session that has one review behind it, on the agent
/// `settings` name, and as its usage row tells, on `harness`.
fn reviewed_with(
    harness: Option<&str>,
    settings: &[(&str, &str)],
) -> (tempfile::TempDir, AppState, String) {
    let dir = tempfile::tempdir().unwrap();
    let state = AppState::new(
        dir.path().join("test.db"),
        dir.path().join("worktrees"),
        PluginRegistry::discover(dir.path()),
    );
    let db = Database::open(&state.db_path).unwrap();
    db.insert_repository(&repository(dir.path())).unwrap();
    let workspace = Workspace {
        id: "w".into(),
        repository_id: "r".into(),
        name: "review-7".into(),
        branch_name: "review-7".into(),
        worktree_path: None,
        status: claudette::model::WorkspaceStatus::Active,
        agent_status: claudette::model::AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: CodeTrust::Trusted,
    };
    db.insert_workspace(&workspace).unwrap();
    let session = db.default_session_id_for_workspace("w").unwrap().unwrap();
    db.save_chat_session_state(&session, "old-id", 1).unwrap();
    db.insert_chat_message(&claudette::model::ChatMessage {
        id: "m".into(),
        workspace_id: "w".into(),
        chat_session_id: session.clone(),
        role: claudette::model::ChatRole::Assistant,
        content: "The parser drops tabs.".into(),
        cost_usd: None,
        duration_ms: None,
        created_at: String::new(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    })
    .unwrap();
    if let Some(harness) = harness {
        let usage = json!({
            "message_id": "m", "chat_session_id": session, "workspace_id": "w",
            "harness": harness, "created_at": "2026-12-22T00:00:00Z",
        });
        db.upsert_turn_usage(&serde_json::from_value(usage).unwrap())
            .unwrap();
    }
    for (key, value) in settings {
        db.set_app_setting(&format!("{key}:{session}"), value)
            .unwrap();
    }
    (dir, state, session)
}

const CLAUDE: [(&str, &str); 2] = [("model", "opus"), ("model_provider", "anthropic")];
const CODEX: [(&str, &str); 2] = [("model", "gpt-6.2-sol"), ("model_provider", "codex")];

/// A harness can't resume another's conversation, so the next review starts a
/// new one there and is given the earlier one as text.
#[tokio::test]
async fn a_review_on_another_harness_never_resumes_the_old_session() {
    for (what, harness, stored, backend, model) in [
        ("to Claude", None, &CODEX[..], "anthropic", "sonnet"),
        ("to Codex", None, &CLAUDE[..], "codex", "gpt-6-luna"),
        // Reviewed on the app's default, which was another one then.
        (
            "default",
            Some("codex_app_server"),
            &[],
            "anthropic",
            "opus",
        ),
        // The backend it ran on is gone.
        (
            "gone",
            None,
            &[("model_provider", "gone")],
            "anthropic",
            "opus",
        ),
        // Set to this one since, but not run on it.
        (
            "unused",
            Some("codex_app_server"),
            &CLAUDE,
            "anthropic",
            "opus",
        ),
    ] {
        let (_dir, state, session) = reviewed_with(harness, stored);
        put_on_agent(&state, "w", &session, Some(backend), Some(model))
            .await
            .unwrap();
        let db = Database::open(&state.db_path).unwrap();
        let chat = db.get_chat_session(&session).unwrap().unwrap();
        assert_ne!(chat.session_id.as_deref(), Some("old-id"), "{what}");
        assert_eq!(chat.turn_count, 0, "{what}");
        let agents = state.agents.read().await;
        let prelude = agents[&session].pending_history_prelude.as_deref();
        assert!(prelude.unwrap().contains("The parser drops tabs."));
        let stored = |key| db.get_app_setting(&format!("{key}:{session}")).unwrap();
        assert_eq!(stored("model").as_deref(), Some(model));
        assert_eq!(stored("model_provider").as_deref(), Some(backend));
    }
}

#[tokio::test]
async fn a_review_on_the_same_harness_resumes_its_session() {
    for (harness, stored, backend, model) in [
        (
            "claude_code",
            &CLAUDE[..],
            Some("anthropic"),
            Some("sonnet"),
        ),
        (
            "codex_app_server",
            &CODEX[..],
            Some("codex"),
            Some("gpt-6-luna"),
        ),
        ("claude_code", &[], None, None),
    ] {
        let (_dir, state, session) = reviewed_with(Some(harness), stored);
        put_on_agent(&state, "w", &session, backend, model)
            .await
            .unwrap();
        let db = Database::open(&state.db_path).unwrap();
        let chat = db.get_chat_session(&session).unwrap().unwrap();
        assert_eq!(chat.session_id.as_deref(), Some("old-id"));
        assert!(state.agents.read().await.is_empty());
    }
}

/// Otherwise the last review's model would come back as the session's own.
#[tokio::test]
async fn going_back_to_the_default_model_forgets_the_old_one() {
    let (_dir, state, session) = reviewed_with(Some("claude_code"), &CLAUDE);
    put_on_agent(&state, "w", &session, None, None)
        .await
        .unwrap();
    let db = Database::open(&state.db_path).unwrap();
    for key in ["model", "model_provider"] {
        let stored = db.get_app_setting(&format!("{key}:{session}")).unwrap();
        assert_eq!(stored, None, "{key}");
    }
}

/// The old agent may sit idle between reviews. It is stopped before the
/// session moves on, not left running with nothing that knows it.
#[cfg(unix)]
#[tokio::test]
async fn changing_the_harness_stops_the_idle_agent_first() {
    let (_dir, state, session) = reviewed_with(None, &CODEX);
    let mut child = claudette::process::std_command("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (ps, _stdin, _events) =
        claudette::agent::PersistentSession::new_in_memory_for_test(child.id());
    let mut agent = crate::ipc::tests::fresh_agent_state("old-id", None);
    agent.workspace_id = "w".into();
    agent.persistent_session = Some(std::sync::Arc::new(
        claudette::agent::AgentSession::from_claude_code(ps),
    ));
    state.agents.write().await.insert(session.clone(), agent);

    put_on_agent(&state, "w", &session, Some("anthropic"), Some("opus"))
        .await
        .unwrap();
    let mut stopped = false;
    for _ in 0..100 {
        stopped = child.try_wait().unwrap().is_some();
        if stopped {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let _ = child.kill();
    assert!(stopped);
    let agents = state.agents.read().await;
    assert!(agents[&session].persistent_session.is_none());
    assert!(agents[&session].pending_history_prelude.is_some());
}
