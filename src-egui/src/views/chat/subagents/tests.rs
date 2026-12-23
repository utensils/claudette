use super::model::{Input, TaskState};
use super::*;

fn call<'a>(input: &'a str, result: Option<&'a str>, live: bool) -> Call<'a> {
    Call {
        id: "tool-1",
        name: "Agent",
        input,
        result,
        nested: "",
        thinking: "",
        live,
    }
}

#[test]
fn card_data_prefers_the_run_table_then_live_progress() {
    let mut agents = AgentUi::default();
    let json = r#"{"description":"Audit deps","model":"haiku"}"#;
    let input = Input::parse(json);
    let d = card_data(&agents, "cs", &call(json, None, true), &input);
    assert_eq!(d.title, "Audit deps");
    assert_eq!(d.state, TaskState::Progress);
    assert_eq!(d.model, Some("haiku"));
    agents
        .cards
        .entry("cs".into())
        .or_default()
        .entry("tool-1".into())
        .or_default()
        .last_tool = Some("Read".into());
    let input = Input::default();
    let d = card_data(&agents, "cs", &call("{}", None, true), &input);
    assert_eq!(d.line(None), Some(("Read".into(), false)));
    agents.upsert_subagent(claudette::model::SubagentRun {
        session_id: "cs".into(),
        native: claudette::model::SubagentRunUpdate {
            harness: "claude".into(),
            run_id: "r1".into(),
            assignment: Some("Run the audit".into()),
            status: Some("completed".into()),
            summary: Some("No issues".into()),
            tool_use_id: Some("tool-1".into()),
            model: Some("claude-haiku".into()),
            ..Default::default()
        },
        linked_session_id: None,
        report_kind: None,
        report_summary: None,
        updated_at: String::new(),
        revision: 1,
    });
    let d = card_data(&agents, "cs", &call("{}", None, false), &input);
    assert_eq!(d.title, "Run the audit");
    assert_eq!(d.state, TaskState::Done);
    assert_eq!(d.line(None), Some(("No issues".into(), true)));
    assert_eq!(d.model, Some("claude-haiku"));
    // What the call returned comes before the run's summary.
    let d = card_data(&agents, "cs", &call("{}", Some("**done**"), false), &input);
    assert_eq!(d.line(None), Some(("done".into(), true)));
    assert!(is_subagent_tool("Task") && is_advisor_tool("advisor"));
}

use crate::backend::turn::progress::Card;
use crate::chat_state::steps::Step;
use crate::ui::testing::Stage;
use claudette::db::AgentActivityUpdate;
use serde_json::json;
use std::sync::Arc;

fn theme() -> Arc<ThemeTokens> {
    crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK)
}

fn nested(n: usize) -> serde_json::Value {
    let at = |secs| (chrono::Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339();
    (0..n)
        .map(|i| {
            let (tool, input) = match i {
                0 => (
                    "Edit",
                    json!({"file_path": "a.rs", "old_string": "x", "new_string": "y\nz"}),
                ),
                _ => ("Read", json!({"file_path": format!("f{i}.rs")})),
            };
            json!({
                "toolUseId": format!("c{i}"), "toolName": tool, "input": input,
                "status": if i == 1 { "failed" } else { "completed" },
                "startedAt": at(if i + 1 == n { 90 } else { 200 }),
            })
        })
        .collect()
}

fn running(steps: usize) -> Card {
    let now = chrono::Utc::now().timestamp_millis();
    Card {
        meta: AgentActivityUpdate {
            agent_status: Some("running".into()),
            agent_tool_use_count: Some(steps as i32),
            agent_total_tokens: Some(12_300),
            agent_model: Some("claude-haiku-5-5".into()),
            agent_model_source: Some("parent".into()),
            agent_context_window: Some(200_000),
            ..Default::default()
        },
        task: Some("a1".into()),
        started: Some(now - 200_500),
        seen: Some(now - 90_500),
        steps: Step::list(&nested(steps).to_string()).into(),
        ..Default::default()
    }
}

fn put(agents: &mut AgentUi, id: &str, card: Card) {
    let cards = agents.cards.entry("cs".into()).or_default();
    cards.insert(id.into(), card);
}

#[test]
fn a_running_row_counts_ages_and_stops_its_agent() {
    let t = theme();
    let mut agents = AgentUi::default();
    put(&mut agents, "tool-1", running(3));
    let input = r#"{"description":"Audit deps","subagent_type":"Explore"}"#;
    let call = call(input, None, true);
    let mut stage = Stage::new(700., 300.);
    let mut stop = None;
    let mut draw = |ui: &mut Ui| {
        let task = subagent_card(ui, &t, &agents, "cs", &call, Place::Boxed);
        stop = stop.take().or(task);
    };
    stage.frame(vec![], Default::default(), &mut draw);
    for text in [
        "Audit deps",
        "3 calls",
        "12k",
        "3m 20s",
        "Haiku 5.5",
        "Explore",
        "Read · f2.rs",
        "quiet 90s",
        "Stop",
    ] {
        assert!(stage.has(text), "{text} in {:?}", stage.texts);
    }
    let at = stage.at("Stop").center();
    stage.click(at, &mut draw);
    assert_eq!(stop.as_deref(), Some("a1"));
    // Asked: the button waits.
    agents.stop("cs", vec!["a1".into()]);
    let mut stop = None;
    stage.wait();
    stage.click(at, |ui| {
        stop = subagent_card(ui, &t, &agents, "cs", &call, Place::Boxed);
    });
    assert_eq!(stop, None);
}

#[test]
fn an_open_card_shows_facts_prompt_thinking_calls_and_result() {
    let t = theme();
    let mut agents = AgentUi::default();
    let mut card = running(0);
    card.meta.agent_status = Some("completed".into());
    card.meta.agent_duration_ms = Some(61_000);
    let answer = "word ".repeat(400);
    card.meta.agent_result_text = Some(format!("# Found it\n\n{answer}"));
    put(&mut agents, "tool-1", card);
    let calls = nested(10).to_string();
    let mut call = call(
        r#"{"description":"Audit","prompt":"Look hard"}"#,
        Some("x"),
        false,
    );
    call.nested = &calls;
    call.thinking = r#"["hm"]"#;
    let mut stage = Stage::new(700., 1200.);
    let mut draw = |ui: &mut Ui| {
        subagent_card(ui, &t, &agents, "cs", &call, Place::Boxed);
    };
    stage.frame(vec![], Default::default(), &mut draw);
    assert!(stage.has("Found it") && !stage.has("Prompt") && !stage.has("Stop"));
    let title = stage.at("Audit").center();
    stage.click(title, &mut draw);
    stage.frame(vec![], Default::default(), &mut draw);
    for text in [
        "Model",
        "Why this model",
        "Inherited from the parent session",
        "Total tokens",
        "Context window",
        "200k",
        "Prompt",
        "Look hard",
        "Thinking",
        "Latest of 10 tool calls",
        "f2.rs",
        "f9.rs",
        "Show all 10 calls",
        "Result",
        "Show full result",
    ] {
        assert!(stage.has(text), "{text} in {:?}", stage.texts);
    }
    assert!(
        !stage.has("f1.rs") && !stage.has("90s"),
        "only while it runs"
    );
    let clamped = stage.at("Show full result").top();
    let more = stage.at("Show all 10 calls").center();
    stage.wait();
    stage.click(more, &mut draw);
    stage.frame(vec![], Default::default(), &mut draw);
    // The first call was an edit: its file and counts, not its input.
    for text in [
        "Tool calls",
        "Editing",
        "a.rs",
        "+2\u{2212}1",
        "f1.rs",
        "Show fewer",
    ] {
        assert!(stage.has(text), "{text} in {:?}", stage.texts);
    }
    let full = stage.at("Show full result");
    stage.wait();
    stage.click(full.center(), &mut draw);
    stage.frame(vec![], Default::default(), &mut draw);
    assert!(stage.at("Show less").top() > clamped);
}

#[test]
fn the_group_header_sums_its_agents_and_stops_those_running() {
    let t = theme();
    let brief = |state, tokens, elapsed, task: Option<&str>| Brief {
        state,
        tokens,
        elapsed,
        task: task.map(str::to_owned),
        busy: false,
    };
    let mut briefs = vec![
        brief(TaskState::Done, Some(1_000), Some(5_000), None),
        brief(TaskState::Progress, Some(500), Some(65_000), Some("a")),
        brief(TaskState::Progress, None, None, Some("b")),
    ];
    briefs.resize(10, brief(TaskState::Error, None, None, None));
    let mut stage = Stage::new(700., 60.);
    let mut out = (false, Vec::new());
    let mut draw = |ui: &mut Ui| {
        let id = egui::Id::unique("group");
        let (clicked, stop) = group_header(ui, &t, id, "10 agents", true, &briefs);
        out.0 |= clicked;
        out.1.extend(stop);
    };
    stage.frame(vec![], Default::default(), &mut draw);
    for text in [
        "+2",
        "10 agents",
        "2 running · 1 done · 7 failed",
        "1.5k tokens",
        "1m 5s",
    ] {
        assert!(stage.has(text), "{text} in {:?}", stage.texts);
    }
    let at = stage.at("Stop all").center();
    stage.click(at, &mut draw);
    let label = stage.at("10 agents").center();
    stage.wait();
    stage.click(label, &mut draw);
    assert_eq!(out, (true, vec!["a".to_owned(), "b".to_owned()]));
}

#[test]
fn a_state_the_app_saw_end_wins_over_the_run_table() {
    let mut agents = AgentUi::default();
    let mut run = crate::tasks::tests::row("r", Some("tool-1"), "disconnected");
    run.session_id = "cs".into();
    agents.upsert_subagent(run);
    let state = |agents: &AgentUi, result, live| {
        let input = Input::default();
        card_data(agents, "cs", &call("{}", result, live), &input).state
    };
    put(&mut agents, "tool-1", running(0));
    assert_eq!(state(&agents, None, false), TaskState::Stopped);
    let mut card = running(0);
    card.meta.agent_status = Some("failed".into());
    put(&mut agents, "tool-1", card);
    assert_eq!(state(&agents, None, false), TaskState::Error);
    let agents = AgentUi::default();
    assert_eq!(state(&agents, None, true), TaskState::Progress);
    assert_eq!(state(&agents, None, false), TaskState::Queued);
    let launched = "Async agent launched successfully.";
    assert_eq!(state(&agents, Some(launched), false), TaskState::Queued);
}
