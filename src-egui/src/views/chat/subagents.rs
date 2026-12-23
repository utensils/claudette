//! Inline transcript cards for spawned subagents (`Agent` / `Task` /
//! `Workflow` tool calls) and `advisor` consultations:
//! a compact collapsible row with the run's live status, model and latest
//! action, expanding to what the agent was asked, did and answered.

mod advisor;
mod body;
mod group;
mod header;
mod model;

use egui::{Frame, Margin, Rect, Stroke, Ui, vec2};
pub(super) use header::label as model_label;
pub(in crate::views) use header::{chip, text_row as line, took};

pub(super) use group::{Brief, header as group_header};
pub use model::Call;
use model::{card_data, input, saved};

use super::tool_chip::Place;
use crate::chat_state::AgentUi;
use crate::theme::ThemeTokens;
use crate::ui::icons;
use crate::ui::primitives::radius;
pub use advisor::advisor_card;

pub fn is_subagent_tool(name: &str) -> bool {
    matches!(name, "Agent" | "Task")
}

pub fn is_advisor_tool(name: &str) -> bool {
    name == "advisor"
}

fn target(cs: &str) -> egui::Id {
    egui::Id::unique(("reveal-agent", cs))
}

/// How long a revealed row stays lit (`HIGHLIGHT_MS`).
const LIT: f64 = 1.3;

/// Go to an agent's row from the sidebar: open it and its group, scroll it
/// into view and light it briefly.
pub fn reveal(ctx: &egui::Context, cs: &str, tool: &str) {
    super::workflow::jump_to(ctx, cs, tool);
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique(("subagent-card", cs, tool)), true);
        d.insert_temp(target(cs), (tool.to_owned(), None::<f64>));
    });
    ctx.request_repaint();
}

/// Whether a reveal is still on its way to one of these calls.
pub(super) fn revealing<'a>(ui: &Ui, cs: &str, mut ids: impl Iterator<Item = &'a str>) -> bool {
    ui.data(|d| d.get_temp::<(String, Option<f64>)>(target(cs)))
        .is_some_and(|(tool, at)| at.is_none() && ids.any(|id| id == tool))
}

fn light(ui: &Ui, t: &ThemeTokens, cs: &str, tool: &str, rect: Rect) {
    let Some((id, at)) = ui.data(|d| d.get_temp::<(String, Option<f64>)>(target(cs))) else {
        return;
    };
    if id != tool {
        return;
    }
    let now = ui.input(|i| i.time);
    if at.is_none() {
        ui.scroll_to_rect(rect, None);
        ui.data_mut(|d| d.insert_temp(target(cs), (id, Some(now))));
    } else if at.is_some_and(|at| now - at > LIT) {
        ui.data_mut(|d| d.remove::<(String, Option<f64>)>(target(cs)));
        return;
    }
    let ring = Stroke::new(1., t.c.accent_primary);
    let inside = egui::StrokeKind::Inside;
    ui.painter()
        .rect_stroke(rect, radius(t.radii.md), ring, inside);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

fn root(ui: &Ui) -> Option<String> {
    let host = crate::ui::blocks::current_host(ui.ctx())?;
    host.worktree?.to_str().map(str::to_owned)
}

/// Whether the search hits something an agent's card only shows open
/// (`activityMatchesSearch`).
pub(super) fn matches(ui: &Ui, agents: &AgentUi, cs: &str, call: &Call) -> bool {
    use crate::ui::text_search::{active, reveal};
    if !active() {
        return false;
    }
    let input = input(ui, call);
    let d = card_data(agents, cs, call, &input);
    let saved = saved(ui, call, &d);
    reveal(&d.title)
        || reveal(&input.prompt)
        || reveal(d.result)
        || saved.thinking(&d).iter().any(|t| reveal(t))
        || saved.steps(&d).iter().any(|s| reveal(&s.summary))
}

/// One agent of an "N agents" group, for its header.
pub(super) fn brief(ui: &Ui, agents: &AgentUi, cs: &str, call: &Call) -> Brief {
    let input = input(ui, call);
    let d = card_data(agents, cs, call, &input);
    Brief {
        state: d.state,
        tokens: d.tokens,
        elapsed: d.elapsed,
        busy: d.task.is_some_and(|t| agents.stopping(t)),
        task: d.task.map(str::to_owned),
    }
}

/// A button at the right end of `area`. Returns its left edge.
fn stop_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    area: Rect,
    salt: &str,
    button: crate::ui::primitives::Button,
    aria: &str,
) -> (f32, bool) {
    let builder = egui::UiBuilder::new()
        .id_salt(("stop", salt))
        .max_rect(area)
        .layout(egui::Layout::right_to_left(egui::Align::Center));
    let resp = button
        .icon("stop")
        .small()
        .show(&mut ui.new_child(builder), t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, resp.enabled(), aria));
    let left = resp.rect.left();
    (left, resp.on_hover_text(aria).clicked())
}

/// The card of one agent. Returns its task when Stop is pressed.
pub(super) fn subagent_card(
    ui: &mut Ui,
    t: &ThemeTokens,
    agents: &AgentUi,
    cs: &str,
    call: &Call,
    place: Place,
) -> Option<String> {
    let id = egui::Id::unique(("subagent-card", cs, call.id));
    let input = input(ui, call);
    let d = card_data(agents, cs, call, &input);
    // Inline calls have no chevron: they are always open.
    let fixed = place == Place::Inline;
    let found = matches(ui, agents, cs, call);
    let mut open = fixed || found || ui.data(|m| m.get_temp::<bool>(id)).unwrap_or(false);
    let grouped = matches!(place, Place::Group { .. });
    let boxed = place == Place::Boxed;
    if d.running() {
        let second = std::time::Duration::from_secs(1);
        ui.ctx().request_repaint_after(second);
    }
    let mut stopped = None;
    let mut frame = Frame::NONE.inner_margin(Margin::symmetric(12, 0));
    if boxed {
        ui.add_space(4.0);
        let edge = Stroke::new(1.0, t.c.divider);
        frame = frame.stroke(edge).corner_radius(radius(t.radii.md));
    }
    let card = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut width = ui.available_width();
            if let Some(task) = d.task {
                let height = header::height(&d);
                let area = Rect::from_min_size(ui.cursor().min, vec2(width + 4., height));
                let name = crate::i18n::t("chat", "agent_stop");
                let aria = crate::i18n::tf("chat", "agent_stop_aria", &[("title", &d.title)]);
                let button = crate::ui::primitives::Button::ghost(name);
                let button = button.enabled(!agents.stopping(task));
                let (left, clicked) = stop_button(ui, t, area, call.id, button, &aria);
                stopped = clicked.then(|| task.to_owned());
                width = left - area.left() - 8.;
            }
            let resp = header::header(ui, t, width, &d, (!fixed).then_some(open));
            if resp.clicked() && !fixed && !found {
                open = !open;
                super::transcript::hold::hold(ui);
                ui.data_mut(|m| m.insert_temp(id, open));
            }
            if open {
                let saved = saved(ui, call, &d);
                let fill = if grouped {
                    t.c.surface_raised
                } else {
                    t.c.app_bg
                };
                body::show(ui, t, cs, call, &d, &saved, fill);
            }
        })
        .response
        .rect;
    light(ui, t, cs, call.id, card);
    if boxed {
        ui.add_space(4.0);
    }
    stopped
}

#[cfg(test)]
mod tests;
