//! Agents and task lists inside the real transcript.
use super::*;
use crate::backend::Command;
use crate::state::ToolCall;
use serde_json::json;

fn tool(id: &str, name: &str, input: serde_json::Value, result: &str) -> ToolCall {
    crate::tasks::tests::call(id, name, input, result)
}

fn saved(message: &str, calls: &[ToolCall]) -> claudette::model::CompletedTurnData {
    let mut out = turn(message, calls.len());
    out.checkpoint_id = format!("cp-{message}");
    for (a, c) in out.activities.iter_mut().zip(calls) {
        a.tool_use_id = c.id.clone();
        a.tool_name = c.name.clone();
        a.input_json = c.input.clone();
        a.result_text = c.result.clone().unwrap_or_default();
    }
    out
}

fn texts(out: &egui::FullOutput) -> Vec<(String, Rect)> {
    fn walk(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect)>) {
        match s {
            egui::Shape::Text(t) => {
                let r = t.galley.rect.translate(t.pos.to_vec2());
                if clip.intersects(r) {
                    out.push((t.galley.job.text.clone(), r));
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for s in &out.shapes {
        walk(&s.shape, s.clip_rect, &mut found);
    }
    found
}

fn at(out: &egui::FullOutput, text: &str) -> Rect {
    let all = texts(out);
    let found = all.iter().find(|(t, _)| t == text);
    found.unwrap_or_else(|| panic!("no {text} in {all:?}")).1
}

fn click(h: &mut Harness, pos: egui::Pos2) {
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    h.frame(vec![egui::Event::PointerMoved(pos)]);
    h.frame(vec![press(true)]);
    h.frame(vec![press(false)]);
}

fn create(id: &str) -> ToolCall {
    tool(
        id,
        "TaskCreate",
        json!({"subject": id}),
        &format!("task {id}"),
    )
}

fn finish(id: &str) -> ToolCall {
    let input = json!({"taskId": id, "status": "completed"});
    tool(&format!("u{id}"), "TaskUpdate", input, "")
}

#[test]
fn turns_show_the_task_count_as_it_stood_then() {
    let mut messages = chat(8);
    for m in &mut messages {
        m.content = "short".into();
    }
    let mut h = Harness::new(messages);
    let tr = h.s.transcripts.get_mut("cs").unwrap();
    tr.turns = vec![
        saved("m1", &[tool("r", "Read", json!({}), "")]),
        saved("m3", &[create("1"), create("2")]),
        saved("m5", &[finish("1")]),
    ];
    h.settle();
    let out = h.frame(vec![]);
    let bars: Vec<String> = texts(&out)
        .into_iter()
        .map(|(t, _)| t)
        .filter(|t| t.ends_with(" tasks"))
        .collect();
    assert_eq!(bars, ["0/2 tasks", "1/2 tasks"]);
    // The live turn has one of its own once it touches the list.
    let mut live = LiveTurn::new("w".into());
    live.segments
        .push(LiveSegment::Tool(tool("x", "Read", json!({}), "")));
    h.s.live.insert("cs".into(), live);
    let out = h.frame(vec![]);
    assert!(!texts(&out).iter().any(|(t, _)| t == "2/2 tasks"));
    let live = h.s.live.get_mut("cs").unwrap();
    live.segments.push(LiveSegment::Tool(finish("2")));
    h.frame(vec![]);
    let out = h.frame(vec![]);
    at(&out, "2/2 tasks");
}

fn agents(h: &mut Harness, message: &str) {
    let agent = |id: &str| {
        let input = json!({"description": format!("Agent {id}"), "prompt": "needle here"});
        tool(id, "Agent", input, "")
    };
    let tr = h.s.transcripts.get_mut("cs").unwrap();
    tr.turns = vec![saved(message, &[agent("a"), agent("b")])];
    for id in ["a", "b"] {
        let card = crate::backend::turn::progress::Card {
            task: Some(format!("task-{id}")),
            meta: claudette::db::AgentActivityUpdate {
                agent_status: Some("running".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let cards = h.s.agents.cards.entry("cs".into()).or_default();
        cards.insert(id.into(), card);
    }
}

#[test]
fn an_agent_picked_in_the_sidebar_scrolls_into_view_open_and_lit() {
    let mut h = Harness::new(chat(60));
    agents(&mut h, "m1");
    for _ in 0..10 {
        h.frame(vec![]);
    }
    let out = h.frame(vec![]);
    assert!(
        !texts(&out).iter().any(|(t, _)| t == "Agent b"),
        "far above"
    );
    crate::views::chat::subagents::reveal(&h.ctx, "cs", "b");
    for _ in 0..6 {
        h.frame(vec![]);
    }
    let out = h.frame(vec![]);
    let row = at(&out, "Agent b");
    assert!(row.top() > 0. && row.bottom() < h.size.y);
    at(&out, "needle here");
    let ring = |out: &egui::FullOutput, h: &Harness| {
        let want = h.tokens.c.accent_primary;
        out.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Rect(r)
                if r.stroke.color == want && r.rect.contains_rect(row))
        })
    };
    assert!(ring(&out, &h));
    for _ in 0..90 {
        h.frame(vec![]);
    }
    let out = h.frame(vec![]);
    assert!(!ring(&out, &h), "only for a moment");
}

#[test]
fn stop_all_and_stop_reach_the_backend() {
    let mut messages = chat(2);
    messages[1].content = "ok".into();
    let mut h = Harness::new(messages);
    agents(&mut h, "m1");
    h.frame(vec![]);
    let out = h.frame(vec![]);
    at(&out, "2 running");
    let one = at(&out, "Stop").center();
    click(&mut h, one);
    let sent = |h: &Harness| -> Vec<Vec<String>> {
        let ids = |c: &Command| match c {
            Command::StopAgents { task_ids, .. } => Some(task_ids.clone()),
            _ => None,
        };
        h.s.outbox.iter().filter_map(ids).collect()
    };
    assert_eq!(sent(&h), [["task-a"]]);
    let all = at(&out, "Stop all").center();
    click(&mut h, all);
    assert_eq!(sent(&h)[1], ["task-a", "task-b"]);
}

#[test]
fn searching_opens_the_agent_that_has_the_words() {
    let mut messages = chat(2);
    messages[1].content = "ok".into();
    let mut h = Harness::new(messages);
    agents(&mut h, "m1");
    h.frame(vec![]);
    let out = h.frame(vec![]);
    assert!(!texts(&out).iter().any(|(t, _)| t == "needle here"));
    h.s.agents.find.entry("w".into()).or_default().open();
    for _ in 0..3 {
        h.frame(vec![]);
    }
    h.frame(vec![egui::Event::Text("needle".into())]);
    for _ in 0..90 {
        h.frame(vec![]);
    }
    assert_eq!(h.s.agents.find["w"].total, 2);
    let out = h.frame(vec![]);
    at(&out, "needle here");
}

#[test]
fn opening_an_agent_at_the_end_of_the_chat_keeps_it_under_the_pointer() {
    let mut messages = chat(9);
    messages.push(msg("end", ChatRole::Assistant, "Both agents are done."));
    let mut h = Harness::new(messages);
    let agent = |id: &str, name: &str| {
        let input =
            json!({"description": name, "subagent_type": "Explore", "prompt": "line\n".repeat(20)});
        tool(id, "Agent", input, "Found two places.")
    };
    let calls = [
        agent("a1", "Check the login"),
        agent("a2", "Check the store"),
    ];
    let transcript = h.s.transcripts.get_mut("cs").unwrap();
    transcript.turns = vec![saved("end", &calls)];
    h.settle();
    let before = at(&h.frame(vec![]), "Check the login");
    assert!(h.with_layout(|lay| lay.at_bottom && lay.offset > 0.));
    click(&mut h, before.center());
    h.settle();
    let out = h.frame(vec![]);
    at(&out, "Prompt");
    let after = at(&out, "Check the login");
    assert!(
        (after.top() - before.top()).abs() <= 1.,
        "{before:?} {after:?}"
    );
}
