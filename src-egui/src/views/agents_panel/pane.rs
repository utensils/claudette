//! The Agents tab pane: the agents the chat is waiting on, with totals, then
//! one item per agent. Selecting one goes to its row in the chat.
use super::{age_secs, tasks};
use crate::chat_state::{run_state, steps};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::tasks::{Agent, Run, is_live};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::primitives::{Button, icon_button_sized, radius, text, truncated};
use crate::views::chat::subagents;
use egui::{Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

/// `subagentStatusKey`.
fn word(status: &str) -> &'static str {
    tr(
        "sidebar",
        match status {
            "starting" | "delegated" => "agent_delegated",
            "running" => "agent_running",
            "needs_approval" => "agent_approval",
            "completed" => "agent_completed",
            "failed" | "error" => "agent_failed",
            "stopped" | "killed" => "agent_stopped",
            "disconnected" => "agent_disconnected",
            _ => "agent_unknown",
        },
    )
}

/// `subagentStatusState`: unlike a live row, an unknown status is idle.
fn state(status: &str) -> AgentState {
    match status {
        "delegated" => AgentState::Running,
        s => run_state(Some(s)),
    }
}

/// `.agentStatus` is caption sized at the body's weight.
fn word_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Regular)
}

/// Glyph and status word, ending at `end`. Returns its left edge.
pub(super) fn status_at(ui: &Ui, t: &ThemeTokens, status: &str, end: egui::Pos2) -> f32 {
    let p = ui.painter();
    let g = p.layout_no_wrap(word(status).into(), word_font(), t.c.text_muted);
    let x = end.x - g.size().x;
    p.galley(pos2(x, end.y - g.size().y / 2.), g, t.c.text_muted);
    let size = GlyphSize::X1;
    let left = x - 6. - size.side();
    let r = Rect::from_min_size(
        pos2(left, end.y - size.side() / 2.),
        Vec2::splat(size.side()),
    );
    agent_status::paint(ui, r, t, state(status), size, true);
    left
}

pub(super) fn status(ui: &mut Ui, t: &ThemeTokens, status: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
    let g = ui
        .painter()
        .layout_no_wrap(word(status).into(), word_font(), t.c.text_muted);
    let x = r.left() + 14. + GlyphSize::X1.side() + g.size().x;
    status_at(ui, t, status, pos2(x, r.center().y));
}

/// `agentRecency`, and whether a running agent has gone quiet.
fn recency(updated: Option<&str>, running: bool) -> Option<(String, bool)> {
    let secs = age_secs(updated?)?;
    Some(steps::recency(secs as i64 * 1000, running, false))
}

/// Parent, report, summary, the teammate's tab, and when it last spoke.
pub(super) fn details(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    ws: &str,
    agent: &Agent,
    full: bool,
) {
    let linked = agent.linked.as_ref().filter(|id| {
        let rows = s.sessions.get(ws).into_iter().flatten();
        rows.into_iter().any(|c| &c.id == *id)
    });
    let seen = agent.updated.as_deref().filter(|_| full);
    let summary = agent.summary.as_deref().filter(|s| full && !s.is_empty());
    if agent.parent.is_none()
        && agent.report.is_none()
        && linked.is_none()
        && seen.is_none()
        && summary.is_none()
    {
        return;
    }
    let mut open = None;
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.;
            let line = |ui: &mut Ui, s: &str, color| {
                ui.add(egui::Label::new(text(s, Type::Caption, color)).wrap())
            };
            if let Some(name) = &agent.parent {
                line(
                    ui,
                    &tf("sidebar", "agent_parent", &[("name", name)]),
                    t.c.text_muted,
                );
            }
            if let Some((kind, body)) = &agent.report {
                let kind = match kind.as_str() {
                    "result" => "agent_report_result",
                    "blocked" => "agent_report_blocked",
                    _ => "agent_report_milestone",
                };
                let mut job = egui::text::LayoutJob::default();
                let bold = crate::theme::fonts::sans(12., Weight::Bold);
                for (s, font) in [
                    (format!("{} ", tr("sidebar", kind)), bold),
                    (body.clone(), Type::Body.font()),
                ] {
                    job.append(&s, 0., egui::TextFormat::simple(font, t.c.text_muted));
                }
                // `.agentDetails p`: body text with a 2px margin.
                ui.add_space(2.);
                ui.add(egui::Label::new(job).wrap());
                ui.add_space(2.);
            }
            if let Some(summary) = summary {
                ui.add_space(2.);
                ui.add(egui::Label::new(text(summary, Type::Body, t.c.text_muted)).wrap());
                ui.add_space(2.);
            }
            if let Some(id) = linked {
                let go = Button::ghost(tr("sidebar", "agent_open_tab")).small();
                if go.show(ui, t).clicked() {
                    open = Some(id.clone());
                }
            }
            if let Some((when, _)) = recency(seen, false) {
                line(
                    ui,
                    &tf("sidebar", "agent_last_seen", &[("when", &when)]),
                    t.c.text_dim,
                )
                .on_hover_text(crate::format::format_timestamp_short(
                    seen.unwrap_or_default(),
                ));
            }
        });
    if let Some(id) = open {
        s.act(Action::JumpToPrompt {
            workspace_id: ws.into(),
            chat_session_id: id,
        });
    }
}

/// What one item shows, from its run and the call's live card.
struct Item<'a> {
    run: &'a Run,
    agent: &'a Agent,
    model: Option<(String, bool)>,
    ms: Option<i64>,
    action: Option<String>,
    /// Milliseconds since it was last heard from.
    silent: Option<i64>,
}

fn item<'a>(s: &AppState, root: Option<&str>, cs: &str, run: &'a Run) -> Option<Item<'a>> {
    let agent = run.agent.as_ref()?;
    let card = agent.tool.as_deref().and_then(|id| s.agents.card(cs, id));
    let meta = card.map(|c| &c.meta);
    let model = agent.model.clone().map(|m| (m, false)).or_else(|| {
        let meta = meta?;
        let inherited = meta.agent_model_source.as_deref() == Some("parent");
        Some((meta.agent_model.clone()?, inherited))
    });
    // `agentPaneAction`: a running agent's newest report, a finished one's
    // answer.
    let running = is_live(&agent.status);
    let said = |s: &String| !s.trim().is_empty();
    let summary = agent.summary.clone().filter(said);
    let about = card
        .and_then(|c| c.description.clone())
        .filter(|d| said(d) && Some(d) != run.label.as_ref());
    let latest = card.and_then(|c| match c.steps.last() {
        Some(step) => Some(step.action(root)),
        None => c.last_tool.clone(),
    });
    let answer = meta
        .and_then(|m| m.agent_result_text.as_deref())
        .map(steps::result_line)
        .filter(|line| !running && !line.is_empty());
    let action = answer.or(summary).or(about).or(latest);
    let now = chrono::Utc::now().timestamp_millis();
    let took = meta.and_then(|m| m.agent_duration_ms).filter(|ms| *ms > 0);
    let since = card.and_then(|c| c.started).filter(|_| running);
    let heard = agent.updated.as_deref().and_then(steps::millis);
    Some(Item {
        run,
        agent,
        model,
        ms: took.max(since.map(|at| now - at)),
        action,
        silent: card.and_then(|c| c.seen).or(heard).map(|at| now - at),
    })
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, runs: &[Run]) {
    let Some(cs) = s.active_session_id(ws).map(str::to_owned) else {
        return;
    };
    let root = s.workspace(ws).and_then(|w| w.worktree_path.as_deref());
    let items: Vec<Item> = runs.iter().filter_map(|r| item(s, root, &cs, r)).collect();
    if items.is_empty() {
        return;
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    let tokens: Option<i64> = items
        .iter()
        .filter_map(|i| {
            let card = s.agents.card(&cs, i.agent.tool.as_deref()?)?;
            card.meta.agent_total_tokens
        })
        .fold(None, |sum, n| Some(sum.unwrap_or(0) + n));
    let edge = Stroke::new(1., t.c.border_subtle);
    let shape = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(width, 33.), Sense::hover());
    let count = |want: fn(&str) -> bool| items.iter().filter(|i| want(&i.agent.status)).count();
    let running = count(is_live);
    let failed = count(|s| matches!(s, "failed" | "error"));
    let stopped = count(|s| matches!(s, "stopped" | "killed" | "disconnected"));
    let (n, one, other) = if running > 0 {
        (running, "agent_waiting_on_one", "agent_waiting_on_other")
    } else {
        (items.len(), "agent_count_one", "agent_count_other")
    };
    let key = if n == 1 { one } else { other };
    let title = tf("sidebar", key, &[("count", &n)]);
    let g = truncated(
        ui,
        &title,
        Type::Caption.font(),
        t.c.text_primary,
        width - 24.,
    );
    ui.painter().galley(
        pos2(r.left() + 12., r.center().y - g.size().y / 2.),
        g,
        t.c.text_primary,
    );
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, edge);
    let done = items.len() - running - failed - stopped;
    // `.totals`: figure and word pairs that wrap, 16px apart.
    let mono_text = |s: String, c| ui.painter().layout_no_wrap(s, Type::Meta.font(), c);
    let mut parts = Vec::new();
    for (n, name, always) in [
        (running, "agent_totals_running", true),
        (done, "agent_totals_done", true),
        (failed, "agent_totals_failed", false),
        (stopped, "agent_totals_stopped", false),
    ] {
        if n > 0 || always {
            parts.push(vec![
                mono_text(n.to_string(), t.c.text_primary),
                mono_text(tr("sidebar", name).to_owned(), t.c.text_dim),
            ]);
        }
    }
    if let Some(n) = tokens {
        let n = crate::format::format_count(n as f64);
        let s = tf("chat", "agent_tokens", &[("tokens", &n)]);
        parts.push(vec![mono_text(s, t.c.text_dim)]);
    }
    let size = |part: &[std::sync::Arc<egui::Galley>]| {
        part.iter().map(|g| g.size().x).sum::<f32>() + 6. * (part.len() - 1) as f32
    };
    let mut lines = 1;
    let mut x = 0.;
    let places: Vec<_> = parts
        .into_iter()
        .map(|part| {
            let w = size(&part);
            if x > 0. && x + w > width - 24. {
                lines += 1;
                x = 0.;
            }
            let at = vec2(x, (lines - 1) as f32 * 23.);
            x += w + 16.;
            (at, part)
        })
        .collect();
    let height = 33. + (lines - 1) as f32 * 23.;
    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    for (at, part) in places {
        let mut pos = r.left_top() + vec2(12., 16.5) + at;
        for g in part {
            let w = g.size().x;
            ui.painter()
                .galley(pos2(pos.x, pos.y - g.size().y / 2.), g, t.c.text_dim);
            pos.x += w + 6.;
        }
    }
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, edge);
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            let y = ui.cursor().top();
            ui.painter().hline(r.x_range(), y + 0.5, edge);
        }
        row(ui, s, t, ws, &cs, item);
    }
    let all = Rect::from_min_max(top, pos2(r.right(), ui.cursor().top()));
    ui.painter().set(
        shape,
        egui::Shape::Rect(egui::epaint::RectShape::stroke(
            all,
            radius(t.radii.lg),
            Stroke::new(1., t.c.sidebar_border),
            StrokeKind::Inside,
        )),
    );
    ui.add_space(12.);
}

fn row(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, cs: &str, item: &Item) {
    let (run, agent) = (item.run, item.agent);
    let selected = s.tasks.selected.as_ref() == Some(&run.id);
    let back = ui.painter().add(egui::Shape::Noop);
    let top = ui.cursor().min;
    // Codex workers have no task of their own to stop.
    let running = is_live(&agent.status);
    let known = agent.tool.as_deref().and_then(|id| s.agents.card(cs, id));
    let task = known
        .and_then(|c| c.task.clone())
        .or_else(|| agent.native.clone())
        .filter(|_| running && agent.tool.is_some() && agent.harness.as_deref() != Some("codex"));
    let width = ui.available_width();
    let inner = width - 24. - if task.is_some() { 32. } else { 0. };
    let indent = GlyphSize::X1.side() + 8.;
    let action = item.action.as_ref().map(|a| {
        let a = crate::format::snippet(a, 400);
        ui.painter().layout(
            a,
            Type::Caption.font(),
            t.c.text_muted,
            (inner - indent).max(8.),
        )
    });
    let action_h = action.as_ref().map_or(0., |g| g.size().y + 4.);
    let (r, _) = ui.allocate_exact_size(vec2(width, 56. + action_h), Sense::hover());
    let mut hit = r;
    if task.is_some() {
        hit.max.x -= 36.;
    }
    let title = run.title();
    let resp = ui
        .interact(hit, ui.scope_id().with(("agent", &run.id)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        let name = tf("common", "tasks_subagent_aria", &[("label", &title)]);
        egui::WidgetInfo::selected(egui::Role::Button, true, selected, name)
    });
    if resp.hovered() {
        ui.painter().rect_filled(hit, 0., t.c.hover_bg_subtle);
    }
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), hit, 0., t);
    }
    let left = r.left() + 12.;
    let y = r.top() + 18.;
    let side = GlyphSize::X1.side();
    let glyph = Rect::from_min_size(pos2(left, y - side / 2.), Vec2::splat(side));
    // `taskStateGlyph`: with a transcript row, a stopped agent sleeps; only a
    // failure takes the red cross.
    let row_state = match agent.status.as_str() {
        "stopped" | "killed" | "disconnected" if known.is_some() => AgentState::Sleeping,
        status => state(status),
    };
    agent_status::paint(ui, glyph, t, row_state, GlyphSize::X1, true);
    let mut right = left + inner;
    let mut figure = |ui: &Ui, s: String, color| {
        let g = ui.painter().layout_no_wrap(s, Type::Meta.font(), color);
        right -= g.size().x;
        ui.painter()
            .galley(pos2(right, y - g.size().y / 2.), g, color);
        right -= 8.;
    };
    if let Some(ms) = item.ms {
        figure(ui, subagents::took(ms), t.c.text_primary);
    }
    if !run.list.tasks.is_empty() {
        let n = format!("{}/{}", run.list.done(), run.list.tasks.len());
        figure(ui, n, t.c.text_dim);
    }
    let x = left + indent;
    let g = truncated(
        ui,
        &title,
        Type::BodyStrong.font(),
        t.c.text_primary,
        (right - x).max(8.),
    );
    ui.painter()
        .galley(pos2(x, y - g.size().y / 2.), g, t.c.text_primary);
    // Model and type on the left, when it was last heard from on the right.
    let slot = Rect::from_min_max(pos2(x, r.top() + 32.), pos2(left + inner, r.top() + 48.));
    let when = if agent.status == "needs_approval" {
        Some((word(&agent.status).to_owned(), t.c.badge_ask))
    } else if !running {
        Some((word(&agent.status).to_owned(), t.c.text_faint))
    } else {
        let silent = item.silent.map(|ms| steps::recency(ms, true, false));
        silent.map(|(s, quiet)| {
            (
                s,
                if quiet {
                    t.c.accent_warning
                } else {
                    t.c.text_faint
                },
            )
        })
    };
    let mut end = slot.right();
    if let Some((s, color)) = when {
        let font = mono(Type::Micro.size(), Weight::Regular);
        let g = ui.painter().layout_no_wrap(s, font, color);
        end -= g.size().x;
        ui.painter()
            .galley(pos2(end, slot.center().y - g.size().y / 2.), g, color);
        end -= 8.;
    }
    let mut x = slot.left();
    if let Some((model, inherited)) = &item.model
        && end - x > 42.
    {
        let limit = if agent.kind.is_some() {
            (end - x) * 0.6
        } else {
            end - x
        };
        let slot = Rect::from_min_size(slot.min, vec2(limit, 16.));
        x = subagents::chip(ui, t, slot, model, *inherited) + 8.;
    }
    if let Some(kind) = &agent.kind
        && end - x > 20.
    {
        let slot = Rect::from_min_max(pos2(x, slot.top()), pos2(end, slot.bottom()));
        subagents::line(ui, slot, kind, Type::Micro, t.c.text_muted);
    }
    if let Some(g) = action {
        ui.painter()
            .galley(pos2(slot.left(), slot.bottom() + 4.), g, t.c.text_muted);
    }
    if resp
        .on_hover_text(run.tip.as_ref().unwrap_or(&title))
        .clicked()
    {
        s.tasks.selected = Some(run.id.clone());
        s.act(Action::JumpToPrompt {
            workspace_id: ws.into(),
            chat_session_id: cs.into(),
        });
        if let Some(tool) = &agent.tool {
            subagents::reveal(ui.ctx(), cs, tool);
        }
    }
    if let Some(task) = task {
        let r = Rect::from_min_size(pos2(r.right() - 32., r.top() + 4.), Vec2::splat(24.));
        let builder = egui::UiBuilder::new()
            .id_salt(("stop", &run.id))
            .max_rect(r);
        let mut child = ui.new_child(builder);
        if s.agents.stopping(&task) {
            child.disable();
        }
        let tip = tf("chat", "agent_stop_aria", &[("title", &title)]);
        if icon_button_sized(&mut child, t, "stop", &tip, false, 12., 6.).clicked() {
            let stop = s.agents.stop(cs, vec![task]);
            s.send(stop);
        }
    }
    details(ui, s, t, ws, agent, false);
    tasks::rows(ui, t, &run.list, None);
    if selected {
        let all = Rect::from_min_max(top, pos2(r.right(), ui.cursor().top()));
        let rule = Rect::from_min_size(all.min, vec2(2., all.height()));
        ui.painter().set(
            back,
            egui::Shape::Vec(vec![
                egui::Shape::rect_filled(all, 0., t.c.hover_bg_subtle),
                egui::Shape::rect_filled(rule, 0., t.c.text_primary),
            ]),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_and_quiet_agents_read_like_the_reference() {
        let at = |secs| (chrono::Utc::now() - chrono::Duration::seconds(secs)).to_rfc3339();
        assert_eq!(recency(Some(&at(0)), true).unwrap().0, "now");
        assert!(recency(Some(&at(90)), true).unwrap().1);
        assert!(!recency(Some(&at(90)), false).unwrap().1);
        assert!(recency(Some("bad"), true).is_none());
        assert_eq!(state("delegated"), AgentState::Running);
        assert_eq!(state("unknown"), AgentState::Idle);
    }
}
