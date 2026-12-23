//! What an agent proposed with `propose_factory`, as a card in its chat. "Set up factory" only
//! opens the setup sheet; nothing here starts anything.

use std::collections::{HashMap, HashSet};

use claudette::model::factory_proposal::ProposalStatus;
use claudette::model::{ChatMessage, ChatRole, TaskRisk};
use egui::{Frame, Id, Margin, Stroke, Ui, vec2};

use crate::backend::Command;
use crate::backend::factory::FactoryCmd;
use crate::backend::factory::chat_proposals::ChatProposal;
use crate::factory_state::{FactoryAction, FactoryTab};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::primitives::{Button, label, radius, text, text_font};

const NS: &str = "factoryStart";
const SHOWN: usize = 4;

#[derive(Debug, Clone, Default)]
pub struct Proposals {
    /// Chat session → its proposals, oldest first.
    pub lists: HashMap<String, Vec<ChatProposal>>,
    /// Sessions whose list is current or being read.
    pub requested: HashSet<String>,
}

#[derive(Debug, Clone)]
enum Intent {
    Load(String),
    Act(Box<FactoryAction>),
}

fn outbox() -> Id {
    Id::unique("proposal-card-intents")
}

fn push(ui: &Ui, intent: Intent) {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Intent>>(outbox())
            .push(intent)
    });
}

/// Ask for `session`'s proposals unless they are current.
pub fn ensure(ui: &Ui, proposals: &Proposals, session: &str) {
    if !proposals.requested.contains(session) {
        push(ui, Intent::Load(session.to_owned()));
    }
}

pub fn drain(s: &mut AppState, ctx: &egui::Context) {
    let intents = ctx
        .data_mut(|d| d.remove_temp::<Vec<Intent>>(outbox()))
        .unwrap_or_default();
    for intent in intents {
        match intent {
            Intent::Load(chat_session_id) => {
                if s.factory.chat.requested.insert(chat_session_id.clone()) {
                    s.send(Command::Factory(FactoryCmd::ChatProposals {
                        chat_session_id,
                    }));
                }
            }
            Intent::Act(a) => s.act(Action::Factory(*a)),
        }
    }
}

fn seconds(ts: &str) -> Option<i64> {
    crate::format::parse_timestamp(ts).map(|d| d.timestamp())
}

/// The message a proposal's card follows: the first reply saved at or after
/// it was made; `None` while no loaded reply is that new (the tail).
pub fn placement<'a>(messages: &'a [ChatMessage], made_at: &str) -> Option<&'a str> {
    let made = seconds(made_at)?;
    messages
        .iter()
        .filter(|m| m.role == ChatRole::Assistant)
        .find(|m| seconds(&m.created_at).is_some_and(|at| at >= made))
        .map(|m| m.id.as_str())
}

/// The cards that follow `message` (`None`: the tail).
pub fn show_at(
    ui: &mut Ui,
    t: &ThemeTokens,
    list: Option<&Vec<ChatProposal>>,
    messages: &[ChatMessage],
    message: Option<&str>,
) {
    for p in list.into_iter().flatten() {
        if placement(messages, &p.proposal.created_at) == message {
            ui.push_id(("proposal", &p.proposal.id), |ui| card(ui, t, p));
        }
    }
}

fn usd(v: f64) -> String {
    format!("${v:.0}")
}

fn line(ui: &mut Ui, t: &ThemeTokens, value: impl Into<String>, kind: Type, muted: bool) {
    let color = if muted {
        t.c.text_muted
    } else {
        t.c.text_primary
    };
    ui.add(egui::Label::new(text(value.into(), kind, color)).wrap());
}

/// One of the card's parts, as wide as the card, over a hairline.
fn part(ui: &mut Ui, t: &ThemeTokens, pad: Margin, rule: bool, body: impl FnOnce(&mut Ui)) {
    if rule {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), egui::Sense::hover());
        ui.painter().rect_filled(r, 0., t.c.border_subtle);
    }
    Frame::NONE.inner_margin(pad).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(8., 0.);
        ui.spacing_mut().interact_size.y = 20.;
        body(ui);
    });
}

fn card(ui: &mut Ui, t: &ThemeTokens, p: &ChatProposal) {
    let proposal = &p.proposal;
    let width = ui.available_width();
    ui.add_space(12.);
    Frame::NONE
        .fill(t.c.surface_raised)
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.md))
        .show(ui, |ui| {
            ui.set_width((width - 2.).max(0.));
            ui.spacing_mut().item_spacing = vec2(8., 0.);
            part(ui, t, Margin::symmetric(12, 8), false, |ui| {
                ui.horizontal(|ui| {
                    crate::ui::icons::icon(ui, "fork", 14.0, t.c.text_primary);
                    label(
                        ui,
                        text(tr(NS, "proposal.label"), Type::BodyStrong, t.c.text_primary),
                    );
                    label(
                        ui,
                        text(tr(NS, "proposal.from_chat"), Type::Body, t.c.text_muted),
                    );
                });
            });
            match proposal.status {
                ProposalStatus::Dismissed => part(ui, t, Margin::same(12), true, |ui| {
                    line(ui, t, tr(NS, "proposal.kept"), Type::Body, true);
                }),
                ProposalStatus::Accepted => part(ui, t, Margin::symmetric(12, 8), true, |ui| {
                    accepted(ui, t, p);
                }),
                ProposalStatus::Open => open(ui, t, p),
            }
        });
    ui.add_space(12.);
}

fn accepted(ui: &mut Ui, t: &ThemeTokens, p: &ChatProposal) {
    let summary = p.accepted.as_ref().map_or_else(
        || tr(NS, "proposal.accepted").to_owned(),
        |a| {
            let key = if a.draft {
                "proposal.saved_draft"
            } else {
                "proposal.started"
            };
            let mut parts = vec![
                tf(NS, key, &[("name", &a.name)]),
                tf(NS, "proposal.summary_tasks", &[("count", &a.tasks)]),
                tf(NS, "proposal.facts_workers", &[("count", &a.workers)]),
            ];
            if let Some(b) = a.budget_usd {
                parts.push(tf(NS, "proposal.summary_budget", &[("amount", &usd(b))]));
            }
            parts.join(" · ")
        },
    );
    ui.horizontal_wrapped(|ui| {
        line(ui, t, summary, Type::Body, false);
        if let Some(a) = &p.accepted
            && Button::new(tr(NS, "proposal.open_factory"))
                .small()
                .show(ui, t)
                .clicked()
        {
            push(
                ui,
                Intent::Act(Box::new(FactoryAction::OpenFactory {
                    factory_id: a.factory_id.clone(),
                    lead_workspace_id: a.lead_workspace_id.clone(),
                    tab: FactoryTab::Board,
                })),
            );
        }
    });
}

fn open(ui: &mut Ui, t: &ThemeTokens, p: &ChatProposal) {
    let proposal = &p.proposal;
    part(ui, t, Margin::same(12), true, |ui| draft(ui, t, p));
    part(ui, t, Margin::symmetric(12, 8), true, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = 6.;
            if Button::primary(tr(NS, "proposal.set_up"))
                .small()
                .show(ui, t)
                .clicked()
            {
                let accept = FactoryAction::AcceptProposal(Box::new(proposal.clone()));
                push(ui, Intent::Act(Box::new(accept)));
            }
            if Button::new(tr(NS, "proposal.keep"))
                .small()
                .show(ui, t)
                .clicked()
            {
                let dismiss = FactoryAction::Run(FactoryCmd::DismissProposal {
                    id: proposal.id.clone(),
                    repo_id: proposal.repository_id.clone(),
                });
                push(ui, Intent::Act(Box::new(dismiss)));
            }
            // `margin-left: auto` while it fits beside the buttons.
            let note = text(
                tr(NS, "proposal.nothing_starts"),
                Type::Caption,
                t.c.text_muted,
            );
            let g = egui::WidgetText::from(note.clone()).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Body,
            );
            let spare = ui.available_size_before_wrap().x - g.size().x - 8.;
            if spare > 0. {
                ui.add_space(spare);
            }
            label(ui, note);
        });
    });
}

fn draft(ui: &mut Ui, t: &ThemeTokens, p: &ChatProposal) {
    let payload = &p.proposal.payload;
    let caption = |ui: &mut Ui, value: &str| {
        label(ui, text(value, Type::Caption, t.c.text_muted));
        ui.add_space(4.);
    };
    caption(ui, tr(NS, "proposal.goal"));
    line(ui, t, payload.goal.clone(), Type::Body, false);
    ui.add_space(12.);
    if !payload.tasks.is_empty() {
        let count = payload.tasks.len();
        caption(ui, &tf(NS, "proposal.tasks_count", &[("count", &count)]));
        let id = ui.scope_id().with("expanded");
        let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let shown = if expanded { usize::MAX } else { SHOWN };
        for (i, task) in payload.tasks.iter().take(shown).enumerate() {
            if i > 0 {
                ui.add_space(4.);
            }
            ui.horizontal(|ui| {
                crate::ui::icons::icon(ui, "check", 14.0, t.c.text_primary);
                line(ui, t, task.title.clone(), Type::Body, false);
                if task.risk == Some(TaskRisk::Risky) {
                    crate::ui::icons::icon(ui, "warning", 14.0, t.c.accent_warning);
                    ui.add_space(-4.);
                    let risky = tr(NS, "proposal.task_risky");
                    label(ui, text(risky, Type::Caption, t.c.accent_warning));
                }
            });
        }
        if payload.tasks.len() > SHOWN {
            let toggle = if expanded {
                tr(NS, "proposal.show_fewer").to_owned()
            } else {
                let more = payload.tasks.len() - SHOWN;
                format!(
                    "{} · {}",
                    tf(NS, "proposal.more", &[("count", &more)]),
                    tr(NS, "proposal.see_all")
                )
            };
            ui.add_space(3.);
            let link = text(toggle, Type::Caption, t.c.text_muted).underline();
            let resp = ui
                .add(egui::Label::new(link).sense(egui::Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                expanded = !expanded;
                super::transcript::hold::hold(ui);
                ui.data_mut(|d| d.insert_temp(id, expanded));
            }
        }
        ui.add_space(12.);
    }
    let fact = |value: String| {
        let font = mono(Type::Caption.size(), Weight::Regular);
        egui::Label::new(text_font(value, font, t.c.text_muted)).wrap()
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        if let Some(n) = payload.max_workers {
            ui.add(fact(tf(NS, "proposal.facts_workers", &[("count", &n)])));
        }
        if let Some(e) = &p.estimate {
            let hours = format!("{:.0}–{:.0}", e.low_hours, e.high_hours);
            ui.add(fact(tf(
                NS,
                "proposal.facts_estimate",
                &[
                    ("low", &usd(e.low_usd)),
                    ("high", &usd(e.high_usd)),
                    ("hours", &hours),
                ],
            )));
        }
        ui.add(fact(tr(NS, "proposal.facts_recipe").to_owned()));
    });
    if !payload.reason.is_empty() {
        ui.add_space(12.);
        let why = tf(NS, "proposal.why", &[("reason", &payload.reason)]);
        line(ui, t, why, Type::Caption, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, role: ChatRole, at: &str) -> ChatMessage {
        serde_json::from_value(serde_json::json!({
            "id": id, "workspace_id": "w", "chat_session_id": "cs", "role": role,
            "content": "", "cost_usd": null, "duration_ms": null, "created_at": at,
        }))
        .unwrap()
    }

    #[test]
    fn a_card_follows_the_first_reply_saved_at_or_after_the_proposal() {
        let messages = [
            message("u", ChatRole::User, "2026-12-01 10:00:05"),
            message("old", ChatRole::Assistant, "2026-12-01 10:00:00"),
            message("reply", ChatRole::Assistant, "2026-12-01 10:00:09"),
        ];
        assert_eq!(
            placement(&messages, "2026-12-01T10:00:09.700Z"),
            Some("reply")
        );
        assert_eq!(placement(&messages, "2026-12-01T10:01:00Z"), None);
    }
}
