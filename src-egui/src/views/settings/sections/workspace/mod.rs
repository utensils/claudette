//! Settings sections owned by this group (see `sections/mod.rs`): Workspaces
//! (`git`, `factories`, `storage`, `environment`) and Interface's `editor`,
//! `keyboard`, `notifications`. `env_panel` is the per-repository
//! environment-providers panel the repository pages embed.

pub mod editor;
pub mod env_panel;
pub mod environment;
pub mod factories;
pub mod git;
pub mod hotkeys;
pub mod keyboard;
pub mod kit;
pub mod language_servers;
pub mod notifications;
mod orphan_confirm;
mod sound_packs;
pub mod storage;
pub mod storage_model;

use egui::Ui;

use crate::backend::Command;
use crate::backend::settings::SettingsCmd;
use crate::backend::settings::workspace::{self as backend, Cmd};
use crate::state::AppState;
use crate::views::Cx;

/// Section-local state (loaded lists, form buffers).
#[derive(Debug, Default)]
pub struct State {
    pub git: git::GitState,
    pub factories: factories::FactoriesState,
    pub storage: storage::StorageState,
    pub shell: environment::ShellState,
    pub env: env_panel::EnvPanels,
    pub keyboard: keyboard::KeyboardState,
    pub notifications: notifications::NotificationsState,
    pub servers: language_servers::ServersState,
}

/// Actions confirmed through `s.confirm` (the destructive ones).
#[derive(Debug, Clone)]
pub enum Action {
    /// Delete these orphaned worktree directories, one at a time.
    PurgeOrphans(Vec<String>),
}

pub(crate) fn send(s: &mut AppState, cmd: Cmd) {
    if let Cmd::Environment(request) = cmd {
        crate::env_state::start(s, request);
    } else {
        s.send(Command::Settings(SettingsCmd::Workspace(cmd)));
    }
}

pub fn apply(s: &mut AppState, a: Action) {
    match a {
        Action::PurgeOrphans(paths) => storage::start_purge(s, paths),
    }
}

pub fn apply_update(s: &mut AppState, u: backend::Update) {
    use backend::Update as U;
    match u {
        U::GitUsername(name) => s.settings_ui.workspace.git.username = Some(name),
        U::Templates(_) | U::TemplatesChanged { .. } | U::DefaultRecipe(_) => {
            factories::apply_update(s, u)
        }
        U::Storage(_)
        | U::StorageStats(_)
        | U::RetentionSaved(_)
        | U::OrphanPurged(_)
        | U::PurgeProgress { .. }
        | U::PurgeDone { .. } => storage::apply_update(s, u),
        U::ShellEnv(snap) => s.settings_ui.workspace.shell.loaded(*snap),
        U::EnvPlaceholders { .. }
        | U::EnvSources { .. }
        | U::EnvToggleFailed { .. }
        | U::EnvOverrides { .. }
        | U::EnvError { .. } => env_panel::apply_update(s, u),
        U::Sounds(_) | U::Packs(_) | U::SoundError(_) | U::PeonRegistry(_) | U::PeonDone { .. } => {
            notifications::apply_update(s, u)
        }
    }
}

/// Draw `section`.
pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, section: &str) {
    match section {
        "git" => git::show(ui, s, cx),
        "factories" => factories::show(ui, s, cx),
        "storage" => storage::show(ui, s, cx),
        "environment" => environment::show(ui, s, cx),
        "editor" => editor::show(ui, s, cx),
        "keyboard" => keyboard::show(ui, s, cx),
        "notifications" => notifications::show(ui, s, cx),
        _ => super::placeholder(ui, cx, section),
    }
}

/// Side effects after a registry reset of one of this group's settings:
/// the live editor preferences follow their keys.
pub fn after_reset(s: &mut AppState, setting_id: &str) {
    match setting_id {
        "editor-gutter-base" | "editor-minimap" => editor::sync_prefs(s),
        _ => {}
    }
}

/// A stored boolean, falling back to the registry default.
pub(crate) fn bool_setting(s: &AppState, key: &str) -> bool {
    match s.settings.get(key) {
        Some(v) => v == "true",
        None => crate::views::settings::registry::default_bool(key),
    }
}

/// A toggle row over a boolean key (the `SettingToggle` rows).
pub(crate) fn toggle_row(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    id: &str,
    key: &str,
    label: &str,
    desc: &str,
) -> bool {
    use crate::views::settings::registry::{default_bool, is_key_modified};
    use crate::views::settings::widgets::{Row, row, switch};
    let on = bool_setting(s, key);
    let mut flip = false;
    let out = row(
        ui,
        cx.t,
        Row::new(id, label).desc(desc).modified(is_key_modified(
            key,
            Some(if on { "true" } else { "false" }),
        )),
        |ui| {
            let name = match key {
                "git_delete_branch_on_archive" => {
                    crate::i18n::t("settings", "git_delete_branch_aria")
                }
                "project_view_issues_prs_enabled" => {
                    crate::i18n::t("settings", "git_project_view_issues_prs_aria")
                }
                _ => label,
            };
            flip = crate::views::settings::a11y::switch(ui, name, on, |ui| switch(ui, cx.t, on))
        },
    );
    if out.reset && on != default_bool(key) {
        flip = true;
    }
    if flip {
        s.set_setting(key, (!on).to_string());
    }
    flip
}
