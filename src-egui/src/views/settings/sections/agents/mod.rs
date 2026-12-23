//! Settings sections of the Agents group (see `sections/mod.rs`): Models
//! and providers, New chat defaults, Pinned prompts, Claude CLI flags,
//! Documents, Automation, Experimental, and the per-repository pages
//! (`repo:<id>`), one file each. Section state lives in [`State`]; DB work
//! goes through `backend::settings::agents`.

pub(crate) mod accounts;
pub(crate) mod automation;
mod backend_cards;
mod backend_errors;
mod backend_model_list;
pub(crate) mod claude_flags;
mod documents;
mod endpoint_cards;
mod endpoint_tabs;
mod experimental;
mod flags_logic;
pub(crate) mod kit;
mod models;
mod models_logic;
pub(crate) mod net_ui;
pub(crate) use net_ui::{
    Login, NetUi, cancel_default, cancel_from_chat, login_default, login_from_card,
    login_from_chat, mcp_selection, submit_code,
};
#[cfg(test)]
mod net_ui_tests;
mod new_chat;
mod pinned_editor;
mod pinned_logic;
mod pinned_prompts;
pub(crate) mod repo;
pub(crate) mod repo_icon;
pub mod required_inputs;
mod review;

use egui::Ui;

use crate::backend::settings::agents::{self as backend, Update};
use crate::state::AppState;
use crate::views::Cx;
use crate::views::settings::registry::REPO_SECTION_PREFIX;

/// Section-local state (loaded lists, form buffers).
#[derive(Debug, Default)]
pub struct State {
    /// The repository whose MCP servers were last detected (`mcp_follow`).
    pub(crate) followed_mcps: Option<String>,
    /// The section drawn last frame; a change is React's "mount", which
    /// reloads that section's data.
    pub mounted: String,
    pub accounts: accounts::Cache,
    pub models: models::ModelsUi,
    pub pinned: pinned_prompts::PinnedUi,
    pub flags: claude_flags::FlagsUi,
    pub docs: documents::DocsUi,
    pub tasks: automation::TasksUi,
    pub repo: repo::RepoUi,
    pub required: required_inputs::RequiredInputsUi,
    pub net: net_ui::NetUi,
}

#[derive(Debug, Clone)]
pub enum Action {
    /// A section opened: drop its cached reads so they load again.
    Mounted(String),
}

/// Save what a field still holds: leaving a page does not always report it
/// as having lost focus.
pub(in crate::views::settings) fn flush_prompt(s: &mut AppState) {
    if s.settings_ui.section == "factories" {
        super::workspace::factories::flush(s);
    }
    if s.settings_ui.agents.mounted != s.settings_ui.section {
        return;
    }
    let repo = s.settings_ui.section.starts_with(REPO_SECTION_PREFIX);
    if repo || s.settings_ui.section == "pinned-prompts" {
        pinned_prompts::flush(s);
    }
    if repo || s.settings_ui.section == "claude-flags" {
        claude_flags::flush(s);
    }
    if repo {
        repo::flush(s);
        required_inputs::flush(s);
    }
}

pub fn apply(s: &mut AppState, a: Action) {
    match a {
        Action::Mounted(section) => {
            let st = &mut s.settings_ui.agents;
            st.mounted = section.clone();
            match section.as_str() {
                "models" | "new-chat-defaults" => {
                    st.models.remount();
                    net_ui::remount(&mut st.net);
                }
                "pinned-prompts" => st.pinned.remount(),
                "claude-flags" => st.flags.remount(),
                "documents" => st.docs.remount(),
                "automation" => st.tasks.requested = false,
                _ if section.starts_with(REPO_SECTION_PREFIX) => {
                    st.repo.remount();
                    st.required.remount();
                    st.pinned.remount();
                    st.flags.remount();
                }
                _ => {}
            }
        }
    }
}

pub fn apply_update(s: &mut AppState, u: backend::Update) {
    if matches!(
        &u,
        Update::Accounts(Ok(_)) | Update::RepoAccounts { result: Ok(_), .. }
    ) {
        s.settings_ui.agents.accounts.invalidate();
    }
    match u {
        Update::WorkspaceAccount {
            workspace,
            request,
            result,
        } => accounts::received(s, workspace, request, result),
        Update::SwitchedOn(keys) => {
            let on = keys
                .into_iter()
                .map(|k| (k.to_string(), "true".to_string()));
            s.settings.extend(on);
        }
        Update::Detected => {
            if s.settings_ui.agents.models.requested {
                kit::send(s, backend::Cmd::LoadBackends);
            }
        }
        Update::Backends(_)
        | Update::BackendSaved { .. }
        | Update::Accounts(_)
        | Update::AccountError(_) => models::apply_update(s, u),
        Update::PromptCommands { .. }
        | Update::Pinned { .. }
        | Update::PinnedSaved { .. }
        | Update::PinnedError(_) => pinned_prompts::apply_update(s, u),
        Update::FlagDefs(_) | Update::FlagState { .. } => claude_flags::apply_update(s, u),
        Update::Docs(_) | Update::DocsError(_) => documents::apply_update(s, u),
        Update::Tasks(_) | Update::TaskError(_) => automation::apply_update(s, u),
        Update::Repo { .. }
        | Update::RepoSaved(_)
        | Update::RepoAccounts { .. }
        | Update::RepoError(_) => repo::apply_update(s, u),
        Update::Net(u) => net_ui::apply_update(s, *u),
    }
}

/// Draw `section` (one of the ids `sections/mod.rs` routes here).
pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, section: &str) {
    if s.settings_ui.agents.mounted != section {
        apply(s, Action::Mounted(section.to_string()));
    }
    match section {
        "models" => models::show(ui, s, cx),
        "new-chat-defaults" => new_chat::show(ui, s, cx),
        "pinned-prompts" => pinned_prompts::show_page(ui, s, cx),
        "claude-flags" => claude_flags::show_page(ui, s, cx),
        "documents" => documents::show(ui, s, cx),
        "automation" => automation::show(ui, s, cx),
        "experimental" => experimental::show(ui, s, cx),
        _ => match section.strip_prefix(REPO_SECTION_PREFIX) {
            Some(id) => repo::show(ui, s, cx, id),
            None => super::placeholder(ui, cx, section),
        },
    }
}

/// Side effects after a registry reset of one of this group's settings
/// (the reset already wrote every key's default).
pub fn after_reset(s: &mut AppState, setting_id: &str) {
    match setting_id {
        // `handleModelChange` keeps effort and fast mode valid for the model.
        "default-model" => new_chat::after_model_reset(s),
        // The documents view caches the stored values.
        "documents-enabled" | "documents-cdn-allowlist" | "documents-claude-artifacts" => {
            s.settings_ui.agents.docs.requested = false
        }
        _ => {}
    }
}
