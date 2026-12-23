//! Phase tree, progress rail and script disclosure for the Workflow tool.
mod dock;
mod meta;
mod view;

use crate::backend::turn::progress::Card;
use crate::i18n::t as tr;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::primitives::radius;
use claudette::agent::WorkflowAgentProgress as Agent;
pub(super) use dock::{Pills, jump_to, take_reveal};
use egui::{Frame, Margin, Stroke, Ui};
use meta::Meta;

#[derive(Default)]
struct Counts {
    total: usize,
    done: usize,
    errors: usize,
    tokens: u64,
}
fn terminal(agent: &Agent) -> bool {
    matches!(agent.state.as_str(), "done" | "error" | "stopped")
}
fn counts(rows: &[Agent]) -> Counts {
    let mut n = Counts::default();
    for a in rows {
        n.total += 1;
        n.done += usize::from(terminal(a));
        n.errors += usize::from(a.state == "error");
        n.tokens = n.tokens.saturating_add(a.tokens.unwrap_or(0));
    }
    n
}

fn phase<'a>(card: &'a Card, a: &'a Agent) -> Option<&'a str> {
    a.phase_title
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let index = a.phase_index?;
            card.phases
                .iter()
                .find(|p| p.0 == index)
                .map(|p| p.1.as_str())
        })
}
fn grouped(card: &Card) -> Vec<(Option<&str>, Vec<&Agent>)> {
    let mut order = Vec::new();
    let mut sections = std::collections::HashMap::new();
    for (_, title) in &card.phases {
        let key = Some(title.as_str());
        if sections.insert(key, Vec::new()).is_none() {
            order.push(key);
        }
    }
    for a in &card.agents {
        let key = phase(card, a);
        sections
            .entry(key)
            .or_insert_with(|| {
                order.push(key);
                Vec::new()
            })
            .push(a);
    }
    order
        .into_iter()
        .filter_map(|key| {
            let rows = sections.remove(&key)?;
            (!rows.is_empty()).then_some((key, rows))
        })
        .collect()
}

fn open_id(cs: &str, tool: &str) -> egui::Id {
    egui::Id::unique(("workflow-open", cs, tool))
}

pub(super) struct Run<'a> {
    pub cs: &'a str,
    pub tool: &'a str,
    pub input: &'a str,
    pub result: Option<&'a str>,
    pub error: bool,
    pub card: Option<&'a Card>,
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, run: Run<'_>) {
    let pending = Card::default();
    let card = run.card.unwrap_or(&pending);
    let id = open_id(run.cs, run.tool);
    let top = ui.next_widget_position().y - ui.max_rect().top();
    ui.data_mut(|d| d.insert_temp(id.with("offset"), top));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    let meta = Meta::cached(ui.ctx(), run.input);
    let live = !run.error
        && !card.finished()
        && (card.meta.agent_status.is_some() || run.result.is_none());
    let n = counts(&card.agents);
    let note = |ui: &mut Ui, s: &str, color, italics| {
        let mut job = egui::text::LayoutJob::default();
        let format = egui::TextFormat {
            font_id: sans(11., Weight::Regular),
            color,
            italics,
            line_height: Some(15.4),
            ..Default::default()
        };
        job.append(s, 0., format);
        ui.add(egui::Label::new(job).wrap());
    };
    ui.add_space(8.);
    Frame::NONE
        .fill(t.c.chat_system_bg)
        .inner_margin(Margin::symmetric(view::PAD as i8, 0))
        .stroke(Stroke::new(1., t.c.divider))
        .corner_radius(radius(t.radii.md))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            if view::header(ui, t, &meta, card, open) {
                open = !open;
                super::transcript::hold::hold(ui);
                ui.data_mut(|d| d.insert_temp(id, open));
            }
            if n.total > 0 {
                view::rail(ui, t, &n, card.finished(), &meta.title);
            }
            if !open {
                return;
            }
            ui.add_space(8.);
            if let Some(desc) = meta.description.as_deref() {
                note(ui, desc, t.c.text_muted, false);
                ui.add_space(8.);
            }
            // A launch that failed has no agents to show, only its reason.
            let failure = run.result.filter(|s| run.error && !s.is_empty());
            if let Some(failure) = failure {
                note(ui, failure, t.c.accent_error, false);
                ui.add_space(8.);
            } else if card.agents.is_empty() {
                let key = if live {
                    "workflow_starting"
                } else {
                    "workflow_no_activity"
                };
                note(ui, tr("chat", key), t.c.text_faint, true);
                ui.add_space(8.);
            }
            for (phase, agents) in grouped(card) {
                if let Some(name) = phase {
                    view::phase(ui, t, name);
                    ui.add_space(4.);
                }
                for (i, a) in agents.into_iter().enumerate() {
                    if i > 0 {
                        ui.add_space(4.);
                    }
                    view::agent(ui, t, a, live);
                }
                ui.add_space(8.);
            }
            if let Some(script) = meta.script.as_deref() {
                view::script(ui, t, id.with("script"), script);
                ui.add_space(8.);
            }
            ui.add_space(4.);
        });
    ui.add_space(8.);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase_order_and_failures_match_the_workflow_tree() {
        let agent = |index, state: &str| Agent {
            index,
            state: state.into(),
            phase_index: Some(index),
            tokens: Some(13),
            ..Default::default()
        };
        let card = Card {
            agents: vec![
                agent(1, "done"),
                agent(2, "error"),
                agent(3, "stopped"),
                agent(4, "progress"),
            ],
            phases: vec![(2, "Review".into()), (1, "Build".into())],
            ..Default::default()
        };
        let rows = grouped(&card);
        assert_eq!(
            rows.iter().map(|r| r.0).collect::<Vec<_>>(),
            [Some("Review"), Some("Build"), None]
        );
        assert_eq!(rows[2].1.len(), 2);
        let n = counts(&card.agents);
        assert_eq!((n.done, n.total, n.errors, n.tokens), (3, 4, 1, 52));
    }
}
