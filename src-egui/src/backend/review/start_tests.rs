use super::*;
use crate::backend::agent_runtime::{Pending, PromptKind, ReplyTo, TurnKind};
use crate::backend::review::turn;
use crate::backend::turn::test_live::{Fixture, Start};
use claudette::agent::AgentEvent;

fn system_event(subtype: &str, task: &str, status: Option<&str>) -> AgentEvent {
    let mut event = json!({ "type": "system", "subtype": subtype, "task_id": task });
    if let Some(status) = status {
        event["status"] = json!(status);
    }
    AgentEvent::Stream(serde_json::from_value(event).unwrap())
}

/// A pid nothing runs under, for agents a test never stops.
const NO_PID: u32 = 0;

/// A re-review would move the worktree under a child agent that outlived its
/// turn: such a session has no turn and no background task on record.
#[tokio::test]
async fn a_live_child_agent_keeps_the_workspace_busy() {
    let f = Fixture::new();
    let session = f.workspace("w");
    let _agent = f.live("w", &session, "review", NO_PID).await;
    assert!(!is_busy(&f.w, "w").await);

    let started = system_event("task_started", "c", None);
    turn::observe_process(&f.w, &session, 1, &started);
    assert!(is_busy(&f.w, "w").await);
    assert!(!is_busy(&f.w, "other").await);
    let ended = system_event("task_notification", "c", Some("completed"));
    turn::observe_process(&f.w, &session, 1, &ended);
    assert!(!is_busy(&f.w, "w").await);

    turn::observe_process(&f.w, &session, 1, &started);
    turn::process_gone(&session, 1);
    assert!(!is_busy(&f.w, "w").await);

    f.w.running.lock().unwrap().insert(session, NO_PID);
    assert!(is_busy(&f.w, "w").await);
}

fn host(f: &Fixture) -> AppReviewHost {
    let repo = f.db().get_repository("r").unwrap().unwrap();
    AppReviewHost {
        w: f.w.clone(),
        registry: Arc::new(PluginRegistry::discover(f.dir.path())),
        provider: "demo".into(),
        repo,
        reserved: AtomicBool::new(false),
        workspace: std::sync::Mutex::default(),
    }
}

/// A turn that is still being prepared has no process yet, and one sent while
/// the files are replaced would run the old code's trust on the new code.
#[tokio::test]
async fn no_turn_starts_while_the_files_are_replaced() {
    let f = Fixture::new();
    let session = f.workspace("w");
    let reserve = |id| {
        let kind = TurnKind::Hosted;
        f.w.runtime.try_reserve_turn("w", &session, id, kind)
    };
    assert!(reserve(1).is_ok_and(|taken| taken));
    let first = host(&f);
    assert!(first.is_busy("w").await, "a turn is being prepared");
    drop(first);
    f.w.runtime.release_turn(&session, 1);

    let second = host(&f);
    // Asked before the fetch and again before the files are replaced.
    assert!(!second.is_busy("w").await && !second.is_busy("w").await);
    assert!(!reserve(2).is_ok_and(|taken| taken));
    drop(second);
    assert!(reserve(3).is_ok_and(|taken| taken));
}

/// A turn that ends on a plan to approve or a question to answer has only
/// paused, however its `Result` reads.
#[test]
fn a_session_with_an_open_question_waits_on_the_user() {
    let runtime = crate::backend::agent_runtime::Runtime::default();
    let ask = |id: &str, kind, child_generation| {
        let pending = Pending {
            chat_session_id: "s".into(),
            workspace_id: "w".into(),
            tool_name: "ExitPlanMode".into(),
            input: json!({}),
            kind,
            reply_to: ReplyTo::Control {
                request_id: "r".into(),
                child_generation,
            },
        };
        runtime.restore_pending(id.into(), pending);
    };
    assert_eq!(runtime.pending_owners("s"), (false, false));
    // A child's request raises the badge too, but the child goes on by itself.
    ask("child", PromptKind::Permission, Some(1));
    assert_eq!(runtime.pending_owners("s"), (false, true));
    for kind in [PromptKind::Plan, PromptKind::Question] {
        ask("own", kind, None);
        assert_eq!(runtime.pending_owners("s"), (true, true));
        runtime.take_pending("s", "own");
    }
    assert_eq!(runtime.pending_owners("other"), (false, false));
}

/// Setup runs unasked only when the repository is set to; what was left out is
/// reported by whether there is a script at all.
#[test]
fn setup_runs_only_when_it_may_run_unasked() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = crate::state::tests_support::repository("r");
    repo.setup_script = Some("make".into());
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
    let turn = turn::ReviewTurn::claim(&session).unwrap();
    assert_eq!(state(), ReviewRunState::Running);
    drop(turn);
    assert_eq!(state(), ReviewRunState::Failed);
}

/// A question goes on being asked after its turn, but not after its agent died:
/// the app drops the card then, so nobody could ever answer.
#[tokio::test]
async fn a_review_whose_agent_died_on_a_question_did_not_finish() {
    use claudette::ops::review_runs::ReviewRunState;
    let f = Fixture::new();
    for (gone, expected) in [
        (false, ReviewRunState::Waiting),
        (true, ReviewRunState::Failed),
    ] {
        let (session, ws) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (session, ws) = (session.to_string(), ws.to_string());
        f.db()
            .insert_workspace(&crate::state::tests_support::workspace(&ws))
            .unwrap();
        REVIEWS.begin(&session, &ws, "sha");
        let turn = turn::ReviewTurn::claim(&session).unwrap();
        let pending = Pending {
            chat_session_id: session.clone(),
            workspace_id: ws.clone(),
            tool_name: "AskUserQuestion".into(),
            input: json!({}),
            kind: PromptKind::Question,
            reply_to: ReplyTo::Control {
                request_id: "r".into(),
                child_generation: None,
            },
        };
        f.w.runtime.restore_pending("q".into(), pending);
        turn.finish(&f.w, gone);
        // As the turn does next, before the review is settled.
        if gone {
            f.w.runtime.close(&session).await;
        }
        let state = || {
            let link = serde_json::from_value(json!({
                "workspace_id": ws, "repo_id": "r1", "kind": "pr", "number": 7,
                "url": "u", "title": "t", "created_at": "",
            }));
            REVIEWS.view(link.unwrap()).review_run.unwrap().state
        };
        for _ in 0..200 {
            if state() != ReviewRunState::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(state(), expected, "gone: {gone}");
    }
}

const CLAUDE: [(&str, &str); 2] = [("model", "opus"), ("model_provider", "anthropic")];
const CODEX: [(&str, &str); 2] = [("model", "gpt-6.2-sol"), ("model_provider", "codex")];

/// A session with one review behind it, on the agent `settings` name, and as
/// its usage row tells, on `harness`.
fn reviewed_with(harness: Option<&str>, settings: &[(&str, &str)]) -> (Fixture, String) {
    let f = Fixture::new();
    let session = f.workspace("w");
    let db = f.db();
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
    (f, session)
}

fn chosen(backend: Option<&str>, model: Option<&str>) -> TurnOptions {
    TurnOptions {
        backend_id: backend.map(String::from),
        model: model.map(String::from),
        permission_level: "review".into(),
        ..TurnOptions::default()
    }
}

/// A harness can't resume another's conversation, so the next review starts a
/// new one there and is given the earlier one as text.
#[tokio::test]
async fn a_review_on_another_harness_never_resumes_the_old_session() {
    let codex = Some("codex_app_server");
    for (what, harness, stored, backend, model) in [
        ("to Claude", None, &CODEX[..], "anthropic", "sonnet"),
        ("to Codex", None, &CLAUDE[..], "codex", "gpt-6-luna"),
        // Reviewed on the app's default, which was another one then.
        ("default", codex, &[], "anthropic", "opus"),
        // The backend it ran on is gone.
        (
            "gone",
            None,
            &[("model_provider", "gone")],
            "anthropic",
            "opus",
        ),
        // Set to this one since, but not run on it.
        ("unused", codex, &CLAUDE, "anthropic", "opus"),
    ] {
        let (f, session) = reviewed_with(harness, stored);
        put_on_agent(
            &f.w,
            "w",
            &session,
            Some(backend.into()),
            Some(model.into()),
        )
        .await
        .unwrap();
        let next = f
            .next_start("w", &session, &chosen(Some(backend), Some(model)))
            .await;
        assert_eq!((next.resume, next.turn_count), (None, 0), "{what}");
        assert!(next.prelude.expect(what).contains("The parser drops tabs."));
        let stored = |key| f.db().get_app_setting(&format!("{key}:{session}")).unwrap();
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
        let (f, session) = reviewed_with(Some(harness), stored);
        let options = chosen(backend, model);
        put_on_agent(
            &f.w,
            "w",
            &session,
            options.backend_id.clone(),
            options.model.clone(),
        )
        .await
        .unwrap();
        let next = f.next_start("w", &session, &options).await;
        let resumed = Start {
            resume: Some("old-id".into()),
            turn_count: 1,
            prelude: None,
        };
        assert_eq!(next, resumed, "{harness}");
    }
}

/// The old agent may sit idle between reviews. It is stopped before the
/// session moves on, but not when it is at work again by then.
#[cfg(unix)]
#[tokio::test]
async fn changing_the_harness_stops_the_idle_agent_first() {
    for (backend, model, working, stops) in [
        ("codex", "gpt-6-luna", false, true),
        ("codex", "gpt-6-luna", true, false),
        ("anthropic", "sonnet", false, false),
    ] {
        let (f, session) = reviewed_with(None, &CLAUDE);
        let mut child = claudette::process::std_command("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        let _agent = f.live("w", &session, "review", child.id()).await;
        if working {
            f.w.runtime.reserve_turn("w", &session, 1).unwrap();
        }
        put_on_agent(
            &f.w,
            "w",
            &session,
            Some(backend.into()),
            Some(model.into()),
        )
        .await
        .unwrap();
        let mut stopped = false;
        for _ in 0..if stops { 100 } else { 1 } {
            stopped = child.try_wait().unwrap().is_some();
            if stopped {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(stopped, stops, "{backend}, working: {working}");
        let live = f.w.runtime.sessions.lock().await;
        assert_eq!(live.contains_key(&session), !stops);
        drop(live);
        // Turns can start again.
        f.w.runtime.release_turn(&session, 1);
        assert!(f.w.runtime.reserve_turn("w", &session, 2).is_ok());
    }
}

/// The parts of a launch that need a running agent, checked in the source: the
/// listener is in place before a review shows as running, and an unusable
/// model is refused before that.
#[test]
fn a_launch_is_watched_and_comes_after_every_refusal() {
    let src = include_str!("start.rs").replace("\r\n", "\n");
    let body = src.split_once("async fn create(").unwrap().1;
    let body = body.split_once("\n}\n").unwrap().0;
    let at = |what: &str| body.find(what).unwrap_or_else(|| panic!("no {what}"));
    let launch = at("REVIEWS.launch(");
    assert!(at("super::state::watch(w);") < launch);
    assert!(at("resolve_agent(w, ") < launch);
    assert!(at("op::create_review_workspace(") < launch);
    // Until here an early return drops the guard, which ends the review.
    assert!(at("put_on_agent(") > launch && at(".prompt(") > launch);
    assert!(at("launch.launched();") > at("launch_turn("));
}

#[test]
fn a_stopped_review_is_no_longer_claimable() {
    let session = uuid::Uuid::new_v4().to_string();
    REVIEWS.begin(&session, "w", "sha");
    turn::on_user_stop(&session);
    assert!(turn::ReviewTurn::claim(&session).is_none());
}

/// A reload of the window finds a running review again, and with it since when.
#[test]
fn the_initial_load_carries_the_running_review() {
    let f = Fixture::new();
    let workspace = uuid::Uuid::new_v4().to_string();
    f.review_workspace(&workspace);
    let run = || {
        crate::backend::review::links(&f.db()).unwrap()[0]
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
    // Older clients send absent fields as null.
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

/// The click runs on the repository's model unless it names its own, and an
/// unusable one stops it with the reason instead of running on another.
#[test]
fn a_click_uses_the_setting_or_its_own_choice_or_fails() {
    let f = Fixture::new();
    std::fs::write(
        f.dir.path().join(".claudette.json"),
        r#"{"review": {"model": "m", "backend_id": "gone"}}"#,
    )
    .unwrap();
    let db = f.db();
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

/// Otherwise the last review's model would come back as the session's own.
/// The window hears of it, and an open conversation still knows its runtime.
#[tokio::test]
async fn going_back_to_the_default_model_forgets_the_old_one() {
    let f = Fixture::new();
    let session = f.workspace("w");
    let agent = |model: Option<&str>, backend: Option<&str>| {
        put_on_agent(
            &f.w,
            "w",
            &session,
            backend.map(String::from),
            model.map(String::from),
        )
    };
    let stored = |key: &str| {
        let key = format!("{key}:{session}");
        f.db().get_app_setting(&key).unwrap()
    };
    agent(Some("opus"), Some("anthropic")).await.unwrap();
    assert_eq!(stored("model").as_deref(), Some("opus"));
    f.db().save_chat_session_state(&session, "old", 1).unwrap();

    agent(None, None).await.unwrap();
    assert_eq!((stored("model"), stored("model_provider")), (None, None));
    let owner = stored("session_runtime").unwrap();
    assert!(
        owner.contains("old") && owner.contains("claude_code"),
        "{owner}"
    );
    let told: Vec<_> = f
        .events
        .try_iter()
        .filter_map(|event| match event {
            Event::SettingsWritten(changes) => Some(changes),
            _ => None,
        })
        .collect();
    assert_eq!(told[1][0], (format!("model:{session}"), None));
}
