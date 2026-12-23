//! What the Agents tab says about each agent and process.
use super::*;
use crate::backend::background_tasks::Job;
use crate::backend::turn::progress::Card;
use crate::chat_state::steps::Step;
use crate::tasks::tests::{call, row, state};
use crate::ui::testing::Stage;
use claudette::db::AgentActivityUpdate;
use claudette::model::TerminalTab;
use serde_json::json;

fn draw(stage: &mut Stage, s: &mut AppState) {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    for _ in 0..2 {
        stage.frame(vec![], Default::default(), |ui| show(ui, s, &t, "w"));
    }
}

fn has(stage: &Stage, wanted: &[&str]) {
    for text in wanted {
        assert!(stage.has(text), "{text} in {:?}", stage.texts);
    }
}

fn launched(s: &mut AppState) {
    s.right_tab = crate::state::RightTab::Agents;
    s.workspaces[0].worktree_path = Some("/tree".into());
    let mut turn = crate::state::LiveTurn::new("w".into());
    for id in ["one", "two"] {
        let input = json!({"subagent_type": "Explore"});
        let c = crate::state::ToolCall {
            result: None,
            ..call(id, "Agent", input, "")
        };
        turn.segments.push(crate::state::LiveSegment::Tool(c));
    }
    s.live.insert("cs-w".into(), turn);
}

#[test]
fn an_agent_row_says_who_when_what_and_how_much() {
    let mut s = state();
    launched(&mut s);
    let now = chrono::Utc::now().timestamp_millis();
    let step = json!({"toolName": "Read", "input": {"file_path": "/tree/a.rs"}});
    let card = Card {
        meta: AgentActivityUpdate {
            agent_status: Some("running".into()),
            agent_total_tokens: Some(4_000),
            agent_model: Some("claude-haiku-5-5".into()),
            ..Default::default()
        },
        started: Some(now - 65_500),
        seen: Some(now - 90_500),
        steps: vec![std::sync::Arc::new(Step::read(&step).unwrap())].into(),
        ..Default::default()
    };
    s.agents
        .cards
        .insert("cs-w".into(), [("one".to_owned(), card)].into());
    let mut one = row("r1", Some("one"), "running");
    one.native.assignment = Some("Audit deps".into());
    one.native.parent_run_id = Some("lead".into());
    let mut two = row("r2", Some("two"), "needs_approval");
    two.native.assignment = Some("Fix it".into());
    two.report_kind = Some("blocked".into());
    two.report_summary = Some("Need a key".into());
    s.agents.subagents.insert("cs-w".into(), vec![one, two]);
    let mut stage = Stage::new(420., 900.);
    draw(&mut stage, &mut s);
    has(
        &stage,
        &[
            "Audit deps",
            "1m 5s",
            "Haiku 5.5",
            "Explore",
            "quiet 90s",
            "Read · a.rs",
            "From lead",
            "4.0k tokens",
            "Needs approval",
            "Blocked Need a key",
        ],
    );
}

#[test]
fn a_finished_agent_says_when_it_last_spoke_and_opens_its_tab() {
    let mut s = state();
    s.right_tab = crate::state::RightTab::Agents;
    let mate = crate::state::tests_support::session("mate", "w");
    s.sessions.entry("w".into()).or_default().push(mate);
    let mut run = row("r1", None, "running");
    run.native.assignment = Some("Pair up".into());
    run.linked_session_id = Some("mate".into());
    s.agents.subagents.insert("cs-w".into(), vec![run]);
    let mut stage = Stage::new(420., 700.);
    draw(&mut stage, &mut s);
    let at = stage.at("Open teammate tab").center();
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    stage.click(at, |ui| show(ui, &mut s, &t, "w"));
    assert!(s.actions.iter().any(|a| {
        matches!(a, Action::JumpToPrompt { chat_session_id, .. } if chat_session_id == "mate")
    }));
    let mut agent = crate::tasks::Agent {
        status: "completed".into(),
        summary: Some("All good".into()),
        updated: Some((chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339()),
        ..Default::default()
    };
    agent.parent = Some("lead".into());
    stage.frame(vec![], Default::default(), |ui| {
        pane::details(ui, &mut s, &t, "w", &agent, true);
    });
    has(&stage, &["From lead", "All good", "Last update 5m ago"]);
}

#[test]
fn processes_show_how_long_they_ran_and_how_they_ended() {
    let mut s = state();
    let ago = |secs| std::time::Instant::now() - std::time::Duration::from_secs(secs);
    s.terminals.jobs = vec![Job {
        workspace_id: "w".into(),
        chat_session_id: "cs-w".into(),
        task: Some("t".into()),
        command: "make watch".into(),
        started: ago(125),
    }];
    let mut stage = Stage::new(420., 500.);
    draw(&mut stage, &mut s);
    has(&stage, &["make watch", "2m"]);
    s.terminals.jobs.clear();
    let tab = TerminalTab {
        id: 1,
        workspace_id: "w".into(),
        title: "make test".into(),
        kind: Default::default(),
        is_script_output: false,
        sort_order: 0,
        created_at: String::new(),
        agent_chat_session_id: None,
        agent_tool_use_id: None,
        agent_task_id: Some("t".into()),
        output_path: None,
        task_status: Some("completed".into()),
        task_summary: Some("12 passed".into()),
    };
    s.terminals.transcripts.insert("w".into(), tab);
    draw(&mut stage, &mut s);
    has(&stage, &["make test", "12 passed"]);
}
