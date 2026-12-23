//! Section routing. Each section group lives in its own module with its
//! own state, actions and backend calls:
//!
//! - `agents`: models (providers, endpoints, naming model, Claude accounts),
//!   new-chat-defaults, pinned-prompts, claude-flags, documents, automation,
//!   experimental, and the per-repository pages (`repo:<id>`).
//! - `workspace`: git, factories, storage, environment, editor, keyboard,
//!   notifications.
//! - `system`: general (language, updates), apps, cli, plugins,
//!   claude-code-plugins, community, diagnostics, help.
//!
//! Appearance is `super::appearance`.

pub mod agents;
pub mod system;
pub mod workspace;

use egui::Ui;

use super::registry::{self, REPO_SECTION_PREFIX};
use super::widgets;
use crate::state::AppState;
use crate::views::Cx;

const AGENTS: &[&str] = &[
    "models",
    "new-chat-defaults",
    "pinned-prompts",
    "claude-flags",
    "documents",
    "automation",
    "experimental",
];
const WORKSPACE: &[&str] = &[
    "git",
    "factories",
    "storage",
    "environment",
    "editor",
    "keyboard",
    "notifications",
];

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, section: &str) {
    if section == "appearance" {
        super::appearance::show(ui, s, cx);
    } else if section.starts_with(REPO_SECTION_PREFIX) || AGENTS.contains(&section) {
        agents::show(ui, s, cx, section);
    } else if WORKSPACE.contains(&section) {
        workspace::show(ui, s, cx, section);
    } else {
        // `SectionContent` falls back to General for unknown ids.
        let section = if registry::find_section(section).is_some() {
            section
        } else {
            super::DEFAULT_SECTION
        };
        system::show(ui, s, cx, section);
    }
}

/// Side effects after a registry reset wrote the default keys.
pub fn after_reset(s: &mut AppState, setting_id: &str) {
    let Some(def) = registry::find_setting(setting_id) else {
        return;
    };
    match def.section {
        sec if AGENTS.contains(&sec) => agents::after_reset(s, setting_id),
        sec if WORKSPACE.contains(&sec) => workspace::after_reset(s, setting_id),
        _ => system::after_reset(s, setting_id),
    }
}

/// Title only, for a section that has no rows yet.
pub fn placeholder(ui: &mut Ui, cx: &Cx, section: &str) {
    let title = registry::find_section(section)
        .map(|s| crate::i18n::t("settings", s.label_key))
        .unwrap_or(section);
    widgets::section_title(ui, cx.t, title);
}
