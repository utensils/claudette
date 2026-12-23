//! The right sidebar's Agents tab: the current checklist,
//! the agents at work, their processes, then the history.

use egui::{Rect, Sense, Ui, Vec2, pos2, vec2};

use crate::format::format_elapsed_compact;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::primitives::{radius, truncated};

use super::empty_state;

mod children;
mod pane;
#[cfg(test)]
#[path = "agents_panel/tests.rs"]
mod row_tests;
pub(super) mod tasks;

fn section(ui: &mut Ui, t: &ThemeTokens, title: &str, spoken: &str, meta: Option<String>) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.6), Sense::hover());
    resp.widget_info(|| {
        let name = meta
            .as_ref()
            .map_or_else(|| spoken.to_owned(), |m| format!("{spoken}, {m}"));
        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
    });
    let meta = meta.map(|m| {
        truncated(
            ui,
            &m,
            mono(Type::Micro.size(), Weight::Regular),
            t.c.text_dim,
            (r.width() * 0.45).max(8.),
        )
    });
    let width = r.width() - 16. - meta.as_ref().map_or(0., |m| m.size().x + 6.);
    let title = truncated(ui, title, Type::Caption.font(), t.c.text_muted, width);
    let left = r.left() + 8.;
    let x = left + title.size().x + 6.;
    ui.painter()
        .galley(pos2(left, r.top() + 2.), title, t.c.text_muted);
    if let Some(count) = meta {
        ui.painter()
            .galley(pos2(x, r.top() + 3.), count, t.c.text_dim);
    }
}

/// `AgentProcessesSection`: the command in mono, how the task ended under
/// it, and the elapsed time at the right.
fn process(
    ui: &mut Ui,
    t: &ThemeTokens,
    salt: impl std::hash::Hash + std::fmt::Debug,
    state: AgentState,
    command: &str,
    summary: Option<&str>,
    elapsed: Option<&str>,
) -> egui::Response {
    let side = GlyphSize::X1.side();
    let width = ui.available_width();
    let p = ui.painter();
    let time = elapsed.map(|e| {
        let font = mono(Type::Micro.size(), Weight::Regular);
        p.layout_no_wrap(e.to_owned(), font, t.c.text_muted)
    });
    let room = width - 24. - side - time.as_ref().map_or(0., |g| g.size().x + 8.);
    let summary = summary.filter(|s| !s.is_empty()).map(|s| {
        let font = Type::Caption.font();
        p.layout(s.to_owned(), font, t.c.text_muted, room.max(8.))
    });
    let h = 28. + summary.as_ref().map_or(0., |g| g.size().y);
    let (r, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let resp = ui.interact(r, ui.scope_id().with(salt), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(r, radius(t.radii.md), t.c.hover_bg);
    }
    let at = r.min + vec2(8., 9.);
    let glyph = Rect::from_min_size(at, Vec2::splat(side));
    agent_status::paint(ui, glyph, t, state, GlyphSize::X1, true);
    let x = glyph.right() + 8.;
    let command = truncated(
        ui,
        command,
        Type::Meta.font(),
        t.c.text_primary,
        room.max(8.),
    );
    let y = r.top() + 14.;
    ui.painter().galley(
        pos2(x, y - command.size().y / 2.),
        command,
        t.c.text_primary,
    );
    if let Some(g) = time {
        let at = pos2(r.right() - 8. - g.size().x, y - g.size().y / 2.);
        ui.painter().galley(at, g, t.c.text_muted);
    }
    if let Some(g) = summary {
        ui.painter()
            .galley(pos2(x, r.top() + 22.), g, t.c.text_muted);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::t("chat", "rail_process_open"))
}

/// Seconds since an RFC 3339 timestamp.
fn age_secs(ts: &str) -> Option<u64> {
    let then = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    let d = chrono::Utc::now().signed_duration_since(then);
    u64::try_from(d.num_seconds()).ok()
}

pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws_id: &str) {
    let mut actions = Vec::new();
    let mut repaint = false;

    let active = s.active_session_id(ws_id).map(str::to_string);
    let tracked = crate::tasks::tracked(s, ws_id);
    let all = crate::tasks::workspace(s, ws_id);
    tasks::current(ui, s, t, &tracked.current);
    if let Some(cs) = active.as_deref()
        && let Some(runs) = s.agents.children.get_mut(cs)
        && let Some(id) = children::launched(ui, t, runs)
    {
        if let Some(r) = runs.iter_mut().find(|r| r.id == id) {
            r.stop_requested = true;
        }
        s.send(crate::backend::Command::StopChildRun {
            session: cs.to_owned(),
            id,
        });
    }

    pane::show(ui, s, t, ws_id, &tracked.group);
    tasks::lanes(ui, s, t, ws_id, &all);

    // Background commands the agents started here.
    let jobs: Vec<_> = s
        .terminals
        .jobs
        .iter()
        .rev()
        .filter(|j| j.workspace_id == ws_id)
        .collect();
    let last = s
        .terminals
        .transcripts
        .get(ws_id)
        .filter(|t| t.agent_task_id.is_some() && jobs.is_empty());
    let count = jobs.len() + usize::from(last.is_some());
    if count > 0 {
        let title = crate::i18n::t("chat", "rail_processes_title");
        section(ui, t, title, title, Some(count.to_string()));
        let mut stop = None;
        let mut open = false;
        for (i, job) in jobs.iter().enumerate() {
            let elapsed = format_elapsed_compact(job.started.elapsed().as_secs());
            let r = process(
                ui,
                t,
                ("shell-job", i),
                AgentState::Running,
                &job.command,
                None,
                Some(&elapsed),
            );
            repaint = true;
            open |= r.clicked();
            if job.task.is_some() {
                crate::ui::menu::context(&r, t, |ui| {
                    if ui
                        .button(crate::i18n::t("common", "terminal_stop_background_task"))
                        .clicked()
                    {
                        stop = Some((*job).clone());
                        ui.close();
                    }
                });
            }
        }
        if let Some(last) = last {
            let state = if last.task_status.as_deref() == Some("completed") {
                AgentState::Done
            } else {
                AgentState::Stopped
            };
            open |= process(
                ui,
                t,
                ("last-job", last.id),
                state,
                &last.title,
                last.task_summary.as_deref(),
                None,
            )
            .clicked();
        }
        if open {
            actions.push(Action::Terminal(
                crate::terminal::TermAction::ShowTranscript(ws_id.into()),
            ));
        }
        if let Some(job) = stop {
            crate::terminal::actions::confirm_stop(s, &job);
        }
        ui.add_space(8.);
    }
    if let Some(cs) = active.as_deref()
        && let Some(sample) = s.agents.descendants.get(cs)
    {
        let runs = s
            .agents
            .children
            .get(cs)
            .map(Vec::as_slice)
            .unwrap_or_default();
        children::processes(ui, t, cs, &sample.processes, runs);
    }
    let children = active.as_deref().is_some_and(|cs| {
        s.agents.children.get(cs).is_some_and(|r| !r.is_empty())
            || s.agents
                .descendants
                .get(cs)
                .is_some_and(|d| !d.processes.is_empty())
    });
    tasks::history(ui, s, t, ws_id, &all);
    let listed = !tracked.current.tasks.is_empty()
        || !tracked.group.is_empty()
        || !all.lanes.is_empty()
        || !all.history.is_empty();
    if !listed && all.loading {
        empty_state(ui, t, crate::i18n::t("common", "tasks_loading"));
    } else if !listed && count == 0 && !children {
        empty_state(ui, t, crate::i18n::t("common", "tasks_none"));
    }

    for a in actions {
        s.act(a);
    }
    if repaint || !s.live.is_empty() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_lists_tasks_then_agents_and_an_agent_row_goes_to_the_chat() {
        use crate::state::{LiveSegment, LiveTurn, RightTab, ToolCall};
        use crate::tasks::tests::{call, row, state};
        let mut s = state();
        s.right_tab = RightTab::Agents;
        let mut turn = LiveTurn::new("w".into());
        for c in [
            call(
                "1",
                "TaskCreate",
                serde_json::json!({"subject": "Build"}),
                "task 1",
            ),
            call(
                "2",
                "TaskUpdate",
                serde_json::json!({"taskId": "1", "status": "completed"}),
                "",
            ),
            ToolCall {
                result: None,
                ..call(
                    "tool",
                    "Agent",
                    serde_json::json!({"subagent_type": "Explore"}),
                    "",
                )
            },
        ] {
            turn.segments.push(LiveSegment::Tool(c));
        }
        s.live.insert("cs-w".into(), turn);
        let mut run = row("r1", Some("tool"), "running");
        run.native.assignment = Some("Audit deps".into());
        run.updated_at = chrono::Utc::now().to_rfc3339();
        s.agents.subagents.insert("cs-w".into(), vec![run]);
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut stage = crate::ui::testing::Stage::new(320., 700.);
        for _ in 0..2 {
            stage.frame(vec![], Default::default(), |ui| show(ui, &mut s, &t, "w"));
        }
        for text in [
            "Current",
            "1/1",
            "Build",
            "Waiting on 1 agent",
            "Audit deps",
            "Explore",
        ] {
            assert!(stage.has(text), "{text} in {:?}", stage.texts);
        }
        assert!(stage.at("Build").top() < stage.at("Audit deps").top());
        let title = stage.at("Audit deps");
        stage.click(title.center(), |ui| show(ui, &mut s, &t, "w"));
        assert!(matches!(
            s.actions.as_slice(),
            [Action::JumpToPrompt { chat_session_id, .. }] if chat_session_id == "cs-w"
        ));
        s.outbox.clear();
        let stop = pos2(304. + 4., title.center().y);
        stage.click(stop, |ui| show(ui, &mut s, &t, "w"));
        assert!(matches!(
            s.outbox.as_slice(),
            [crate::backend::Command::StopAgents { task_ids, .. }] if task_ids == &["r1"]
        ));
    }

    #[test]
    fn ages_parse_rfc3339() {
        let ts = (chrono::Utc::now() - chrono::Duration::seconds(90)).to_rfc3339();
        let age = age_secs(&ts).unwrap();
        assert!((89..=92).contains(&age));
        assert!(age_secs("nope").is_none());
    }
}
