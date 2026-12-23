//! Settings reads and writes beyond plain `app_settings` keys (user themes,
//! accounts, servers, plugins, storage), one sub-module per section group.

pub mod agents;
#[cfg(test)]
pub(crate) mod fake_http;
pub mod system;
pub mod workspace;

use super::Worker;

#[derive(Debug, Clone)]
pub enum SettingsCmd {
    /// `~/.claudette/themes/*.json` (Claudette or Base16 shape).
    LoadUserThemes,
    LoadGrammars,
    /// Models and providers, new chat defaults, pinned prompts, CLI flags,
    /// documents, automation, experimental (`settings::agents`).
    Agents(agents::Cmd),
    /// Workspaces group + Interface's editor / keyboard / notifications
    /// (`settings::workspace`).
    Workspace(workspace::Cmd),
    /// System group (`settings::system`).
    System(system::Cmd),
}

#[derive(Debug, Clone)]
pub enum SettingsUpdate {
    UserThemes(Vec<crate::theme::user::UserTheme>),
    Agents(agents::Update),
    Workspace(workspace::Update),
    System(system::Update),
}

pub async fn dispatch(w: &Worker, cmd: SettingsCmd) {
    match cmd {
        SettingsCmd::LoadGrammars => system::load_grammars(w).await,
        SettingsCmd::LoadUserThemes => {
            let themes = crate::backend::blocking(crate::theme::user::load_dir_default)
                .await
                .unwrap_or_default();
            w.emitter.emit(super::Event::Settings(Box::new(
                SettingsUpdate::UserThemes(themes),
            )));
        }
        SettingsCmd::Agents(c) => agents::dispatch(w, c).await,
        SettingsCmd::Workspace(c) => workspace::dispatch(w, c).await,
        SettingsCmd::System(c) => system::dispatch(w, c).await,
    }
}
