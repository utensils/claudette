//! The Proposals tab: factories agents proposed from this repository's
//! chats (`propose_factory`), each with "Set up factory" (opens the setup
//! sheet prefilled, claiming the proposal on create) and "Keep working
//! here" (`dismiss_factory_proposal`).

use egui::Ui;

use claudette::model::factory_proposal::FactoryProposal;

use crate::backend::factory::FactoryCmd;
use crate::factory_state::FactoryAction;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::primitives::{Button, label, text};
use crate::views::Cx;

use super::{act, meta, pane, panel, panel_empty, para, row};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    pane(ui, "proposals", 20.0, 16.0, |ui| {
        list(ui, s, t, &snap.factory.repository_id, &snap.proposals);
    });
}

/// The proposal queue panel (also on the Portfolio page).
pub fn list(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo_id: &str,
    items: &[FactoryProposal],
) {
    panel(
        ui,
        t,
        "Proposed factories",
        None,
        Some(items.len().to_string()),
        |ui| {
            label(
                ui,
                text("Agents propose, you start", Type::Caption, t.c.text_muted),
            );
        },
        |ui| {
            if items.is_empty() {
                panel_empty(ui, t, "No open proposals.");
            }
            for (i, p) in items.iter().enumerate() {
                row(ui, t, i == 0, |ui| card(ui, s, t, repo_id, p));
            }
        },
    );
}

fn card(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo_id: &str, p: &FactoryProposal) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let name = p
        .payload
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| crate::i18n::t("factoryStart", "proposal.label").into());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        label(ui, text(name, Type::BodyStrong, t.c.text_primary));
        meta(
            ui,
            crate::i18n::tf(
                "factoryStart",
                "proposal.summary_tasks",
                &[("count", &(p.payload.tasks.len()))],
            ),
            t.c.text_dim,
        );
        meta(
            ui,
            crate::format::format_timestamp_short(&p.created_at),
            t.c.text_faint,
        );
    });
    para(ui, p.payload.goal.clone(), Type::Body, t.c.text_primary);
    if !p.payload.reason.is_empty() {
        para(
            ui,
            crate::i18n::tf(
                "factoryStart",
                "proposal.why",
                &[("reason", &(p.payload.reason))],
            ),
            Type::Caption,
            t.c.text_muted,
        );
    }
    for (i, task) in p.payload.tasks.iter().take(6).enumerate() {
        para(
            ui,
            format!("{}. {}", i + 1, task.title),
            Type::Caption,
            t.c.text_muted,
        );
    }
    if p.payload.tasks.len() > 6 {
        para(
            ui,
            format!("and {} more", p.payload.tasks.len() - 6),
            Type::Caption,
            t.c.text_dim,
        );
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if Button::new(crate::i18n::t("factoryStart", "title"))
            .small()
            .icon("workflow")
            .show(ui, t)
            .clicked()
        {
            act(s, FactoryAction::AcceptProposal(Box::new(p.clone())));
        }
        if Button::ghost(crate::i18n::t("factoryStart", "proposal.keep"))
            .small()
            .show(ui, t)
            .clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::DismissProposal {
                    id: p.id.clone(),
                    repo_id: repo_id.to_string(),
                }),
            );
        }
        if super::link(ui, t, "Open source chat", t.c.text_muted, Type::Caption).clicked() {
            act(s, FactoryAction::OpenSessionById(p.chat_session_id.clone()));
        }
    });
}
