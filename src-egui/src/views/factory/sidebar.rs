//! Factory grouping in the left sidebar: a
//! the lead shows its name and member counts. Workers follow it, titled by their
//! task and labelled with the task's stage.

use std::collections::HashMap;

use egui::{Rect, Ui};

pub mod pills;

use claudette::model::MembershipRole;

use crate::backend::factory::Member;
use crate::factory_state::FactoryUi;
use crate::theme::ThemeTokens;

use super::model;

/// What a factory workspace row shows instead of its own name / branch.
#[derive(Debug, Clone, PartialEq)]
pub struct Badge {
    pub lead: bool,
    pub name: String,
    pub line: String,
    pub indent: f32,
}

impl Badge {
    pub fn of(m: &Member) -> Self {
        match m.role {
            MembershipRole::Lead => {
                let mut parts = Vec::new();
                if m.running > 0 {
                    parts.push(crate::i18n::tf(
                        "factory",
                        "tile.row_agents",
                        &[("count", &(m.running))],
                    ));
                }
                if m.awaiting > 0 {
                    parts.push(crate::i18n::tf(
                        "factory",
                        "tile.row_approvals",
                        &[("count", &(m.awaiting))],
                    ));
                }
                if parts.is_empty() {
                    parts.push(format!("Factory · {}", model::status_label(m.status)));
                }
                Self {
                    lead: true,
                    name: m.factory_name.clone(),
                    line: parts.join(" · "),
                    indent: 0.0,
                }
            }
            MembershipRole::Worker => Self {
                lead: false,
                name: m.task_title.clone().unwrap_or_else(|| "Worker".into()),
                line: m
                    .stage
                    .map(model::stage_label)
                    .unwrap_or("Worker")
                    .to_string(),
                indent: 12.0,
            },
        }
    }
}

/// Row order within a repository: each lead, then its workers, in the
/// incoming order otherwise. Workers whose lead is not in the list keep
/// their place.
pub fn group_order(ids: &[String], f: &FactoryUi) -> HashMap<String, usize> {
    let mut children: HashMap<&str, Vec<&String>> = HashMap::new();
    let mut leads = std::collections::HashSet::new();
    for id in ids {
        if let Some(m) = f.member(id) {
            match m.role {
                MembershipRole::Lead => {
                    leads.insert(m.factory_id.as_str());
                }
                MembershipRole::Worker => children.entry(&m.factory_id).or_default().push(id),
            }
        }
    }
    let mut out = HashMap::with_capacity(ids.len());
    for id in ids {
        let m = f.member(id);
        if m.is_some_and(|m| {
            m.role == MembershipRole::Worker && leads.contains(m.factory_id.as_str())
        }) {
            continue;
        }
        out.insert(id.clone(), out.len());
        if let Some(m) = m
            && m.role == MembershipRole::Lead
            && let Some(workers) = children.remove(m.factory_id.as_str())
        {
            let mut workers = workers;
            workers.sort_by_cached_key(|w| {
                let task = f
                    .member(w)
                    .and_then(|m| m.order.clone().map(|o| (o, m.task_id.clone())));
                (task.is_none(), task)
            });
            for w in workers {
                out.insert(w.clone(), out.len());
            }
        }
    }
    out
}

/// Indentation guide for worker rows.
pub fn paint_guide(ui: &Ui, t: &ThemeTokens, row: Rect) {
    ui.painter().vline(
        row.left() - 6.0,
        row.y_range().shrink(6.0),
        egui::Stroke::new(1.0, t.c.divider),
    );
}
