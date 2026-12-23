//! The System group: General and updates,
//! Apps, Command line, Plugins, Claude Code plugins, Community,
//! Diagnostics and Help. One file per section; this module owns the
//! group state, the actions other code (confirm dialogs, tests) dispatch,
//! and the backend update routing.

pub(crate) mod apps;
mod claude_plugins;
pub(crate) use claude_plugins::open_shortcut as plugin_shortcut;
mod cli;
mod community;
mod community_browse;
mod diagnostics;
mod general;
pub(crate) use general::ask_nightly;
mod help;
pub(super) mod kit;
mod plugins;
#[cfg(test)]
mod tests;

use egui::Ui;

use crate::backend::Command;
use crate::backend::settings::SettingsCmd;
use crate::backend::settings::system::{self as backend, Cmd};
use crate::state::AppState;
use crate::views::Cx;

/// Section-local state (loaded lists, form buffers).
#[derive(Debug, Default)]
pub struct State {
    /// The section drawn last, and on which frame: a different section or
    /// a gap in frames means it was (re)opened, which triggers its load.
    last_section: String,
    last_frame: u64,
    pub general: general::State,
    pub apps: apps::State,
    pub cli: cli::State,
    pub plugins: plugins::State,
    pub claude_plugins: claude_plugins::State,
    pub community: community::State,
    pub diagnostics: diagnostics::State,
}

#[derive(Debug, Clone)]
pub enum Action {
    /// General › Language: persist `language` and switch the UI now.
    SetLanguage(String),
    /// General › Update channel (nightly arrives here after its confirm).
    SetUpdateChannel(String),
    /// Community › Uninstall (after its confirm).
    CommunityUninstall { kind: String, ident: String },
    /// Captured before showing the destructive confirmation.
    ConfirmPlugin {
        repo: Option<String>,
        task: backend::claude_plugins::Task,
    },
}

pub(super) fn send(s: &mut AppState, cmd: Cmd) {
    s.send(Command::Settings(SettingsCmd::System(cmd)));
}

/// `handleLanguageChange`: unknown codes resolve to English, as
/// `isSupportedLanguage` guards in React.
pub fn set_language(s: &mut AppState, code: &str) {
    crate::i18n::set_language(code);
    let resolved = crate::i18n::language();
    s.set_setting("language", resolved);
}

pub fn apply(s: &mut AppState, a: Action) {
    match a {
        Action::SetLanguage(code) => set_language(s, &code),
        Action::SetUpdateChannel(ch) => {
            let ch = if ch == "nightly" { "nightly" } else { "stable" };
            s.set_setting("update_channel", ch);
        }
        Action::CommunityUninstall { kind, ident } => {
            s.settings_ui.system.community.busy = Some(format!("{kind}:{ident}"));
            if kind.starts_with("plugin:") {
                let prefix = format!("plugin:{ident}:");
                s.settings.retain(|k, _| !k.starts_with(&prefix));
            }
            send(s, Cmd::CommunityUninstall { kind, ident });
        }
        Action::ConfirmPlugin { repo, task } => {
            let st = &mut s.settings_ui.system.claude_plugins;
            if st.repo == repo
                && let Some(cmd) = st.start(task)
            {
                send(s, cmd);
            }
        }
    }
}

pub fn apply_update(s: &mut AppState, u: backend::Update) {
    use backend::Update as U;
    let st = &mut s.settings_ui.system;
    match u {
        U::WorktreeDirPicked(p) => {
            let p = p.to_string_lossy().into_owned();
            st.general.worktree = p.clone();
            s.set_setting("worktree_base_dir", p);
        }
        U::Apps(found) => st.apps.detected = Some(found),
        U::Cli(r) => {
            st.cli.busy = None;
            match r {
                Ok(status) => st.cli.status = Some(status),
                Err(e) => st.cli.error = Some(e),
            }
        }
        U::CliInstalled(r) => {
            st.cli.busy = None;
            match r {
                Ok(res) => st.cli.last = Some(res),
                Err(e) => st.cli.error = Some(e),
            }
            send(s, Cmd::CliStatus);
        }
        U::CliUninstalled(r) => {
            st.cli.busy = None;
            st.cli.last = None;
            if let Err(e) = r {
                st.cli.error = Some(e);
            }
            send(s, Cmd::CliStatus);
        }
        U::Plugins { lua, builtins } => {
            st.plugins.loading = false;
            st.plugins.lua = Some(lua);
            st.plugins.builtins = Some(builtins);
        }
        U::PluginActionFailed(e) => st.plugins.error = Some(e),
        U::Reseeded(warnings) => {
            st.plugins.reseed_message = Some(plugins::reseed_message(&warnings));
        }
        U::ClaudePlugins { serial, result } => {
            let refresh = matches!(&result, Ok(backend::claude_plugins::Reply::Changed))
                || matches!(&result,Ok(backend::claude_plugins::Reply::Bulk(r)) if r.succeeded>0);
            if let Some(cmd) = st.claude_plugins.finish(serial, result) {
                send(s, cmd);
            }
            if refresh {
                s.agents.slash.clear();
                if let Some(ws) = s.selected_workspace.clone() {
                    s.ensure_workspace_loaded(&ws);
                }
            }
        }
        U::Community { installed, pending } => {
            st.community.loading = false;
            st.community.busy = None;
            match installed {
                Ok(list) => st.community.installed = Some(list),
                Err(e) => st.community.error = Some(e),
            }
            st.community.pending = pending;
        }
        U::CommunityActionFailed(e) => {
            st.community.busy = None;
            st.community.error = Some(e);
        }
        U::CommunityRegistry(r) => {
            st.community.browse.fetching = false;
            st.community.browse.registry = Some(r);
        }
    }
}

/// Draw `section` (one of [`SECTIONS`]).
pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, section: &str) {
    let frame = ui.ctx().cumulative_frame_nr();
    let st = &mut s.settings_ui.system;
    let opened = st.last_section != section || frame > st.last_frame + 1;
    st.last_section = section.to_string();
    st.last_frame = frame;
    match section {
        "apps" => apps::show(ui, s, cx, opened),
        "cli" => cli::show(ui, s, cx, opened),
        "plugins" => plugins::show(ui, s, cx, opened),
        "claude-code-plugins" => claude_plugins::show(ui, s, cx, opened),
        "community" => community::show(ui, s, cx, opened),
        "diagnostics" => diagnostics::show(ui, s, cx, opened),
        "help" => help::show(ui, s, cx),
        _ => general::show(ui, s, cx, opened),
    }
}

/// Side effects after a registry reset of one of this group's settings.
/// The keys are already written; only `default-terminal` (stored as an
/// absent key, not "") needs tidying.
pub fn after_reset(s: &mut AppState, setting_id: &str) {
    if setting_id == "default-terminal" {
        s.delete_setting("default_terminal_app_id");
    }
}
