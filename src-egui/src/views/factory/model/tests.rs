use claudette::factory::recipe::RecipeIssue;
use claudette::model::factory_overview::{
    FactoryHealth, HealthDetail, HealthKind, NextStepKind, TaskRef, WaitsOn,
};
use claudette::model::{
    FactoryStatus, LastRunEnd, RoleKind, RunStatus, RunSummary, StageColumn, StallCause,
    StallDetail, StallInfo, TaskRisk, TaskStage, TaskSummary,
};

use super::*;

fn health(kind: HealthKind, detail: HealthDetail) -> FactoryHealth {
    FactoryHealth { kind, detail }
}

fn stall(cause: StallCause, seconds: i64, detail: StallDetail) -> StallInfo {
    StallInfo {
        cause,
        since: String::new(),
        seconds,
        detail,
        actions: Vec::new(),
    }
}

fn task(id: &str) -> TaskSummary {
    TaskSummary {
        id: id.into(),
        title: id.into(),
        risk: TaskRisk::Routine,
        blocked: false,
        blocked_reason: None,
        workspace_id: None,
        issue_number: None,
        issue_url: None,
        pr_number: None,
        pr_url: None,
        waiting_on: Vec::new(),
        fix_rounds: 0,
        latest_review_verdict: None,
        stalled: false,
        pending_approval_action_id: None,
        changes_requested: None,
        stall: None,
        review_round: None,
        review_loop_state: None,
    }
}

fn run(task: &str, status: RunStatus, kind: RoleKind) -> RunSummary {
    RunSummary {
        id: format!("run-{task}"),
        task_id: Some(task.into()),
        role: kind.as_str().into(),
        role_kind: kind,
        backend_id: Some("claude".into()),
        model: Some("opus".into()),
        status,
        workspace_id: None,
        chat_session_id: None,
        age_seconds: 125,
        deadline_at: None,
        overdue: false,
        last_activity_at: None,
        silent_seconds: None,
        silent: false,
    }
}

#[test]
fn durations_and_money_read_like_the_react_formatters() {
    assert_eq!(duration(42, false), "42 s");
    assert_eq!(duration(600, false), "10 min");
    assert_eq!(duration(3600 + 300, false), "1 h 5 min");
    assert_eq!(duration(30 * 3600, false), "30 h");
    assert_eq!(duration(50 * 3600, true), "2 days");
    assert_eq!(usd(0.0), "—");
    assert_eq!(usd(3.456), "$3.46");
    assert_eq!(usd(123.4), "$123");
    assert_eq!(budget(60.0), "$60");
    assert_eq!(budget(12.5), "$12.50");
    assert_eq!(age(30), "now");
    assert_eq!(age(10 * 60), "10 min. ago");
    assert_eq!(age(3 * 3600), "3 hr. ago");
    assert_eq!(plural(1, "task", "tasks"), "1 task");
    assert_eq!(plural(2, "task", "tasks"), "2 tasks");
}

#[test]
fn ages_and_days_follow_the_language() {
    let read = |code| {
        crate::i18n::set_language(code);
        let out = [
            duration(24 * 3600, true),
            duration(50 * 3600, true),
            age(30),
            age(10 * 60),
            age(3 * 3600),
            age(2 * 86_400),
            age(5 * 86_400),
        ];
        crate::i18n::set_language("en");
        out
    };
    let want = [
        (
            "en",
            [
                "1 day",
                "2 days",
                "now",
                "10 min. ago",
                "3 hr. ago",
                "2 days ago",
                "5 days ago",
            ],
        ),
        (
            "fr",
            [
                "1 jour",
                "2 jours",
                "maintenant",
                "il y a 10 min",
                "il y a 3 h",
                "avant-hier",
                "il y a 5 jours",
            ],
        ),
        (
            "de",
            [
                "1 Tag",
                "2 Tage",
                "jetzt",
                "vor 10 Min.",
                "vor 3 Std.",
                "vorgestern",
                "vor 5 Tagen",
            ],
        ),
        (
            "ja",
            [
                "1 日",
                "2 日",
                "現在",
                "10 分前",
                "3 時間前",
                "一昨日",
                "5 日前",
            ],
        ),
    ];
    for (code, want) in want {
        assert_eq!(read(code), want, "{code}");
    }
}

#[test]
fn health_sentences_cover_every_kind() {
    let d = HealthDetail::default;
    assert_eq!(health_sentence(None), "No health reading yet");
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::WaitingOnYou,
            HealthDetail {
                count: Some(1),
                ..d()
            }
        ))),
        "Waiting on you: 1 thing"
    );
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::Budget,
            HealthDetail {
                spent_usd: Some(61.2),
                budget_usd: Some(60.0),
                held: true,
                ..d()
            }
        ))),
        "Budget reached: $61.20 of $60, the lead is on hold"
    );
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::Stalled,
            HealthDetail {
                longest_seconds: Some(900),
                cause: Some(StallCause::RunSilent),
                ..d()
            }
        ))),
        "Stalled: no worker progress for 15 min"
    );
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::Stalled,
            HealthDetail {
                longest_seconds: Some(120),
                lead: true,
                ..d()
            }
        ))),
        "Stalled: the lead has been silent for 2 min"
    );
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::Capacity,
            HealthDetail {
                queued: Some(3),
                ..d()
            }
        ))),
        "All workers busy, 3 tasks queued"
    );
    assert_eq!(
        health_sentence(Some(&health(HealthKind::NeverStarted, d()))),
        "Not started yet"
    );
    assert_eq!(
        health_sentence(Some(&health(HealthKind::Done, d()))),
        "All tasks done"
    );
    assert_eq!(
        health_sentence(Some(&health(
            HealthKind::OnTrack,
            HealthDetail {
                eta_seconds: Some(7200),
                ..d()
            }
        ))),
        "On track, clears in 2 h"
    );
    assert!(health_warns(Some(&health(HealthKind::Stalled, d()))));
    assert!(!health_warns(Some(&health(HealthKind::OnTrack, d()))));
    assert!(health_rank(Some(&health(HealthKind::WaitingOnYou, d()))) < health_rank(None));
}

#[test]
fn stall_causes_format_with_their_details() {
    let silent = stall(
        StallCause::RunSilent,
        700,
        StallDetail {
            silent_seconds: Some(700),
            deadline_in_seconds: Some(-120),
            ..Default::default()
        },
    );
    assert_eq!(
        stall_sentence(&silent, None),
        "Looks stalled: no output for 11 min, past its timeout by 2 min."
    );
    let no_run = stall(
        StallCause::NoRun,
        300,
        StallDetail {
            last_run_end: Some(LastRunEnd::MissingReport),
            ..Default::default()
        },
    );
    assert_eq!(
        stall_sentence(&no_run, None),
        "Not running for 5 min: the last run ended without a report."
    );
    assert_eq!(
        card_exception(&no_run, None).as_deref(),
        Some("Not running: the last run ended without a report")
    );
    let gone = stall(
        StallCause::NoRun,
        60,
        StallDetail {
            workspace_gone: true,
            ..Default::default()
        },
    );
    assert_eq!(
        stall_sentence(&gone, None),
        "Not running for 1 min: its workspace is gone."
    );
    let lease = stall(
        StallCause::WaitingOnLease,
        90,
        StallDetail {
            lease_resource: Some("src/cart.rs".into()),
            ..Default::default()
        },
    );
    assert_eq!(
        stall_sentence(&lease, Some("Cart totals")),
        "Waiting for src/cart.rs, held by Cart totals, for 1 min."
    );
    assert_eq!(
        card_exception(&lease, None).as_deref(),
        Some("Waits for src/cart.rs")
    );
    let approval = stall(
        StallCause::WaitingOnOwner,
        3600,
        StallDetail {
            approval: true,
            ..Default::default()
        },
    );
    assert_eq!(
        stall_sentence(&approval, None),
        "Waiting for your approval for 1 h."
    );
    // The approval links are that card's line.
    assert_eq!(card_exception(&approval, None), None);
}

#[test]
fn board_columns_follow_board_order_and_count_workers() {
    let snap = FactoryStatusSnapshot {
        factory_id: "f".into(),
        name: "F".into(),
        status: FactoryStatus::Active,
        lead_workspace_id: "lead".into(),
        lead_session_id: None,
        // Deliberately out of order.
        stages: vec![
            StageColumn {
                stage: TaskStage::Done,
                tasks: vec![task("d")],
                total: 7,
            },
            StageColumn {
                stage: TaskStage::InFlight,
                tasks: vec![task("a"), task("b")],
                total: 2,
            },
            StageColumn {
                stage: TaskStage::Backlog,
                tasks: vec![task("c")],
                total: 1,
            },
        ],
        active_runs: vec![
            run("a", RunStatus::Running, RoleKind::Implement),
            run("b", RunStatus::Completed, RoleKind::Implement),
            run("c", RunStatus::Running, RoleKind::Implement),
        ],
        open_owner_actions: Vec::new(),
        open_owner_actions_total: 0,
        recent_decisions: Vec::new(),
        spend: claudette::model::SpawnDecision {
            allowed: true,
            blocked_by: None,
            status: FactoryStatus::Active,
            active_workers: 1,
            max_workers: 3,
            capacity_left: 2,
            spent_usd: 0.0,
            budget_usd: None,
        },
        lead_wakes_held: false,
        budget_wakes_held: false,
        lead_stall: None,
        silence_threshold_seconds: 600,
        never_started: true,
        pending_requests: Vec::new(),
        delivery_mode: Default::default(),
        integration_branch: None,
        pr_number: None,
        pr_url: None,
    };
    let cols = board_columns(&snap);
    let stages: Vec<_> = cols.iter().map(|c| c.stage).collect();
    assert_eq!(stages, BOARD_STAGES.to_vec());
    assert_eq!(cols[0].title, "Backlog");
    assert_eq!(cols[3].title, "Awaiting you");
    assert_eq!(cols[3].total, 0);
    // In flight: one active run (b's is settled); backlog never counts.
    assert_eq!(cols[1].workers, 1);
    assert_eq!(cols[0].workers, 0);
    // Done keeps the snapshot's total, beyond the listed newest.
    assert_eq!(cols[4].total, 7);
    // Lead line precedence: a never-started draft says so first.
    let overview: claudette::model::factory_overview::FactoryOverview =
        serde_json::from_value(serde_json::json!({
            "factory_id": "f", "name": "F", "status": "active",
            "health": {"kind": "never_started"},
            "lead": {"state": "working"}
        }))
        .unwrap();
    assert_eq!(lead_line(&snap, &overview).0, "not started");
    let started = FactoryStatusSnapshot {
        never_started: false,
        ..snap.clone()
    };
    assert_eq!(
        lead_line(&started, &overview),
        ("working", AgentState::Running)
    );
    let paused = FactoryStatusSnapshot {
        status: FactoryStatus::Paused,
        ..started
    };
    assert_eq!(lead_line(&paused, &overview).0, "paused");
}

#[test]
fn card_lines_and_glyphs() {
    let mut t = task("a");
    let r = run("a", RunStatus::Running, RoleKind::Implement);
    let runs = vec![&r];
    assert_eq!(
        card_line(&t, TaskStage::InFlight, &runs, false).as_deref(),
        Some("Implement · claude · opus · 2m")
    );
    assert_eq!(
        card_glyph(&t, TaskStage::InFlight, &runs, false),
        AgentState::Running
    );
    assert_eq!(
        card_glyph(&t, TaskStage::InFlight, &runs, true),
        AgentState::Sleeping
    );
    t.pending_approval_action_id = Some(9);
    t.latest_review_verdict = Some(claudette::model::ReviewVerdict::Approve);
    assert_eq!(
        card_line(&t, TaskStage::AwaitingApproval, &[], true).as_deref(),
        Some("Reviewers approved · merge after you approve")
    );
    assert_eq!(
        card_glyph(&t, TaskStage::AwaitingApproval, &[], false),
        AgentState::NeedsYou
    );
    t.changes_requested = Some("rename".into());
    assert_eq!(
        card_line(&t, TaskStage::AwaitingApproval, &[], false).as_deref(),
        Some("Changes requested by you")
    );
    let mut blocked = task("b");
    blocked.blocked = true;
    blocked.blocked_reason = Some("needs keys".into());
    assert_eq!(
        card_line(&blocked, TaskStage::InFlight, &[], false).as_deref(),
        Some("Blocked: needs keys")
    );
    let review = run("c", RunStatus::Queued, RoleKind::Review);
    assert_eq!(
        card_line(&task("c"), TaskStage::InReview, &[&review], false).as_deref(),
        Some("Review queued · waiting for a slot")
    );
    let mut stalled = task("s");
    stalled.stall = Some(stall(StallCause::NoRun, 60, StallDetail::default()));
    assert_eq!(
        card_glyph(&stalled, TaskStage::InFlight, &[], false),
        AgentState::Stopped
    );
    assert_eq!(card_line(&task("d"), TaskStage::Done, &[], false), None);
}

#[test]
fn waits_on_reasons() {
    assert_eq!(
        waits_on_text(&WaitsOn::Ready { position: 1 }, 2),
        "Ready · the lead starts it next"
    );
    assert_eq!(
        waits_on_text(&WaitsOn::Ready { position: 1 }, 0),
        "Ready · starts when a slot frees"
    );
    let dep = WaitsOn::Dependency {
        tasks: vec![
            TaskRef {
                id: "1".into(),
                title: "Tokens".into(),
            },
            TaskRef {
                id: "2".into(),
                title: "Theme".into(),
            },
        ],
    };
    assert_eq!(waits_on_text(&dep, 1), "Waits on Tokens, Theme");
    assert_eq!(
        backlog_line(&WaitsOn::Ready { position: 3 }),
        "Ready · number 3 in line"
    );
    assert_eq!(
        backlog_line(&WaitsOn::Owner { event_id: 1 }),
        "Waits for you"
    );
    assert_eq!(
        waits_on_text(
            &WaitsOn::Blocked {
                reason: "API key".into()
            },
            1
        ),
        "Blocked outside the factory: API key"
    );
    assert_eq!(
        next_step_text(NextStepKind::Approve, true, false),
        "Next: it waits for your approval, and the pull request is merged after."
    );
    assert_eq!(
        next_step_text(NextStepKind::Approve, true, true),
        "Next: it waits for your approval, then lands on the integration branch."
    );
}

#[test]
fn recipe_issue_wording_and_spend_stat() {
    assert_eq!(
        recipe_issue_text(&RecipeIssue::NoLeadRole),
        "The recipe has no lead role."
    );
    assert_eq!(
        recipe_issue_text(&RecipeIssue::MultipleAgentsOnNonReviewRole {
            role: "impl".into(),
            count: 2
        }),
        "Role impl has 2 agents; only review roles may have more than one."
    );
    assert_eq!(
        recipe_issue_text(&RecipeIssue::ZeroTimeout { role: "fix".into() }),
        "Role fix has a timeout of 0 minutes."
    );
    assert_eq!(spend_stat(0.0, None, false), "—");
    assert_eq!(spend_stat(4.5, Some(20.0), true), "$4.50 est. of $20.00");
    assert_eq!(agent_label(None, None), "default agent");
    assert_eq!(role_label("implement"), "Implement");
}
