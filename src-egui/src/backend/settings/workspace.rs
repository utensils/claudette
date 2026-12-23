//! Backend reads/writes for the Workspaces group (Git, Factories, Storage,
//! Environment) and Interface's Editor / Keyboard / Notifications. Plain
//! `app_settings` keys are written by the UI through `Action::SetSetting`;
//! this module covers what needs the core crate or the filesystem.

mod env;
pub mod peon;
#[cfg(test)]
mod peon_tests;
pub(crate) mod providers;
pub(crate) mod sounds;
mod storage;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use claudette::factory::recipe::RecipeTemplate;
use claudette::model::Recipe;
use claudette::model::cesp::{InstalledPack, RegistryPack};

use super::super::{Event, Worker, with_db};
use super::SettingsUpdate;

pub use env::{EnvPluginInfo, EnvSourceInfo, ShellEnvSnapshot, ShellVar};
pub use storage::directory_size_bytes;
pub use storage::{OrphanedWorktree, RepoStorageStats, WorkspaceStorageEntry};

#[derive(Debug, Clone)]
pub enum Cmd {
    /// `get_git_username`, branch-safe.
    GitUsername,
    /// Factory recipe templates (`list_factory_recipe_templates`).
    ListTemplates,
    /// Start a new template from the built-in default recipe.
    DefaultRecipe,
    SaveTemplate {
        name: String,
        recipe: Box<Recipe>,
    },
    DeleteTemplate(String),
    /// `compute_storage_stats` + `scan_orphaned_worktrees`.
    ScanStorage,
    /// Write `checkpoint_retention_count` and report back, unlike
    /// `SaveSetting`, so the row can show the save in flight.
    SaveRetention(String),
    /// Delete orphaned worktree dirs one at a time (`useOrphanBulkPurge`);
    /// `cancel` stops before the next path.
    PurgeOrphans {
        paths: Vec<String>,
        cancel: Arc<AtomicBool>,
    },
    /// `list_shell_env`.
    ShellEnv,
    /// `reload_shell_env`, then the fresh snapshot.
    ReloadShellEnv,
    SetShellEnvDenylist(Vec<String>),
    SetShellEnvDisabled(bool),
    /// The registry's env providers and the repo's disabled set: the
    /// placeholder rows shown before the (slow) resolve returns.
    EnvPlaceholders {
        repo_id: String,
    },
    /// Prepare or refresh the main checkout or a specific workspace.
    Environment(providers::Request),
    /// `get_claudette_plugin_repo_settings`.
    EnvRepoOverrides {
        repo_id: String,
        plugin: String,
    },
    /// `set_claudette_plugin_repo_setting` (`None` clears the override).
    SetEnvRepoOverride {
        repo_id: String,
        plugin: String,
        key: String,
        value: Option<serde_json::Value>,
    },
    /// `list_notification_sounds` + `cesp_list_installed`.
    LoadSounds,
    /// `play_notification_sound` (settings preview).
    PlaySound {
        sound: String,
        volume: f64,
    },
    /// `cesp_preview_sound`.
    PreviewPack {
        pack: String,
        category: String,
    },
    /// `run_notification_command` with the test workspace's variables.
    TestNotificationCommand(String),
    /// `cesp_fetch_registry` (the OpenPeon browser).
    PeonRegistry,
    /// `cesp_install_pack` / `cesp_update_pack`.
    PeonInstall(Box<RegistryPack>),
    /// `cesp_delete_pack`.
    PeonDelete(String),
}

#[derive(Debug, Clone)]
pub enum Update {
    GitUsername(Option<String>),
    Templates(Result<Vec<RecipeTemplate>, String>),
    /// A template saved or deleted: the new list, or the error.
    TemplatesChanged {
        saved: bool,
        result: Result<Vec<RecipeTemplate>, String>,
    },
    DefaultRecipe(Box<Recipe>),
    Storage(Result<(Vec<RepoStorageStats>, Vec<OrphanedWorktree>), String>),
    StorageStats(Vec<RepoStorageStats>),
    RetentionSaved(Result<String, String>),
    OrphanPurged(String),
    PurgeProgress {
        done: usize,
        total: usize,
    },
    PurgeDone {
        failures: Vec<(String, String)>,
        skipped: usize,
        total: usize,
    },
    ShellEnv(Box<ShellEnvSnapshot>),
    EnvPlaceholders {
        repo_id: String,
        plugins: Vec<EnvPluginInfo>,
        disabled: Vec<String>,
    },
    EnvSources {
        repo_id: String,
        result: Result<Vec<EnvSourceInfo>, String>,
    },
    /// The enable write failed: roll the row back.
    EnvToggleFailed {
        repo_id: String,
        plugin: String,
        enabled: bool,
    },
    EnvOverrides {
        repo_id: String,
        plugin: String,
        values: std::collections::HashMap<String, serde_json::Value>,
    },
    EnvError {
        repo_id: String,
        error: String,
    },
    Sounds(Vec<String>),
    Packs(Vec<InstalledPack>),
    /// A preview / test failed (`setError(String(e))`).
    SoundError(String),
    PeonRegistry(Result<Vec<RegistryPack>, String>),
    /// An install / update / delete finished (the pack list reloads).
    PeonDone {
        name: String,
        result: Result<(), String>,
    },
}

fn emit(w: &Worker, u: Update) {
    w.emitter
        .emit(Event::Settings(Box::new(SettingsUpdate::Workspace(u))));
}

/// Read the authoritative snapshot after a write or a probe. A failed
/// write must not leave the optimistic toggle looking like it succeeded.
async fn shell_response(w: &Worker, result: Result<(), String>) {
    if let Err(error) = result {
        w.emitter.toast(crate::backend::ToastKind::Error, error);
    }
    claudette::env::wait_for_shell_env_probe().await;
    let snapshot = with_db(w, |db| Ok(env::shell_env_snapshot(db)))
        .await
        .unwrap_or_else(|error| ShellEnvSnapshot {
            error: Some(error),
            ..Default::default()
        });
    emit(w, Update::ShellEnv(Box::new(snapshot)));
}

pub async fn dispatch(w: &Worker, cmd: Cmd) {
    match cmd {
        Cmd::GitUsername => {
            let name = claudette::git::get_git_username()
                .await
                .ok()
                .flatten()
                .map(|n| claudette::agent::sanitize_branch_name(&n, 30));
            emit(w, Update::GitUsername(name));
        }
        Cmd::ListTemplates => {
            let r = with_db(w, |db| {
                claudette::factory::recipe::load_recipe_templates(db).map_err(|e| e.to_string())
            })
            .await;
            emit(w, Update::Templates(r));
        }
        Cmd::DefaultRecipe => emit(
            w,
            Update::DefaultRecipe(Box::new(claudette::factory::recipe::default_recipe())),
        ),
        Cmd::SaveTemplate { name, recipe } => {
            let r = with_db(w, move |db| {
                claudette::factory::templates::save_template(db, &name, *recipe)
                    .map_err(|e| e.to_string())
            })
            .await;
            emit(
                w,
                Update::TemplatesChanged {
                    saved: true,
                    result: r,
                },
            );
        }
        Cmd::DeleteTemplate(name) => {
            let r = with_db(w, move |db| {
                claudette::factory::templates::delete_template(db, &name).map_err(|e| e.to_string())
            })
            .await;
            emit(
                w,
                Update::TemplatesChanged {
                    saved: false,
                    result: r,
                },
            );
        }
        Cmd::ScanStorage => {
            let r = with_db(w, |db| {
                let stats = storage::compute_storage_stats(db)?;
                let orphans = storage::scan_orphaned_worktrees(db)?;
                Ok((stats, orphans))
            })
            .await;
            emit(w, Update::Storage(r));
        }
        Cmd::SaveRetention(value) => {
            let v = value.clone();
            let r = with_db(w, move |db| {
                db.set_app_setting("checkpoint_retention_count", &v)
                    .map_err(|e| e.to_string())
            })
            .await;
            emit(w, Update::RetentionSaved(r.map(|()| value)));
        }
        Cmd::PurgeOrphans { paths, cancel } => storage::purge_orphans(w, paths, cancel).await,
        Cmd::ShellEnv => shell_response(w, Ok(())).await,
        Cmd::ReloadShellEnv => {
            let r = with_db(w, |db| {
                env::reload_shell_env(db);
                Ok(())
            })
            .await;
            shell_response(w, r).await;
        }
        Cmd::SetShellEnvDenylist(patterns) => {
            let r = with_db(w, move |db| env::set_shell_env_denylist(db, patterns)).await;
            shell_response(w, r).await;
        }
        Cmd::SetShellEnvDisabled(disabled) => {
            let r = with_db(w, move |db| {
                db.set_app_setting(
                    "shell_env:disabled",
                    if disabled { "true" } else { "false" },
                )
                .map_err(|e| e.to_string())
            })
            .await;
            shell_response(w, r).await;
        }
        Cmd::EnvPlaceholders { repo_id } => {
            let id = repo_id.clone();
            if let Ok((plugins, disabled)) =
                with_db(w, move |db| Ok(env::placeholders(db, &id))).await
            {
                emit(
                    w,
                    Update::EnvPlaceholders {
                        repo_id,
                        plugins,
                        disabled,
                    },
                );
            }
        }
        Cmd::Environment(request) => providers::run(w, request).await,
        Cmd::EnvRepoOverrides { repo_id, plugin } => {
            let (id, p) = (repo_id.clone(), plugin.clone());
            if let Ok(values) = with_db(w, move |db| Ok(env::repo_overrides(db, &id, &p))).await {
                emit(
                    w,
                    Update::EnvOverrides {
                        repo_id,
                        plugin,
                        values,
                    },
                );
            }
        }
        Cmd::SetEnvRepoOverride {
            repo_id,
            plugin,
            key,
            value,
        } => {
            let id = repo_id.clone();
            let r = with_db(w, move |db| {
                env::set_repo_override(db, &id, &plugin, &key, value)
            })
            .await;
            if let Err(error) = r {
                emit(w, Update::EnvError { repo_id, error });
            }
        }
        Cmd::LoadSounds => {
            let list = crate::backend::blocking(sounds::list_notification_sounds)
                .await
                .unwrap_or_else(|_| vec!["Default".into(), "None".into()]);
            emit(w, Update::Sounds(list));
            if let Ok(Ok(packs)) = crate::backend::blocking(claudette::cesp::list_installed).await {
                emit(w, Update::Packs(packs));
            }
        }
        Cmd::PlaySound { sound, volume } => sounds::play_notification_sound(&sound, Some(volume)),
        Cmd::PreviewPack { pack, category } => {
            let r = with_db(w, move |db| sounds::preview_pack(db, &pack, &category)).await;
            if let Err(e) = r {
                emit(w, Update::SoundError(e));
            }
        }
        Cmd::TestNotificationCommand(cmd) => {
            let r = crate::backend::blocking(move || sounds::run_test_notification_command(&cmd))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            if let Err(e) = r {
                emit(w, Update::SoundError(e));
            }
        }
        Cmd::PeonRegistry => {
            let r = peon::fetch_registry(peon::REGISTRY_URL).await;
            emit(w, Update::PeonRegistry(r));
        }
        Cmd::PeonInstall(pack) => {
            let name = pack.name.clone();
            let result = peon::install(*pack).await.map(|_| ());
            peon_done(w, name, result).await;
        }
        Cmd::PeonDelete(name) => {
            let n = name.clone();
            let result = crate::backend::blocking(move || claudette::cesp::delete_pack(&n))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            peon_done(w, name, result).await;
        }
    }
}

async fn peon_done(w: &Worker, name: String, result: Result<(), String>) {
    emit(w, Update::PeonDone { name, result });
    if let Ok(Ok(packs)) = crate::backend::blocking(claudette::cesp::list_installed).await {
        emit(w, Update::Packs(packs));
    }
}
