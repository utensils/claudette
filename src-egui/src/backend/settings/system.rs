//! Backend reads/writes for the System settings group: General's folder
//! picker, Apps detection, the CLI installer, Lua and built-in plugins,
//! Claude Code plugins and the Community installs. Every DB op opens a
//! fresh connection through [`with_db`].

pub mod app_icons;
pub mod apps;
pub mod claude_plugins;
pub mod cli;
pub mod community;
pub mod community_net;
#[cfg(test)]
mod community_net_tests;
pub mod plugins;
#[cfg(test)]
mod tests;

use std::path::PathBuf;

#[cfg(test)]
use claudette::plugin::PluginScope;
use serde_json::Value;

use super::super::{Event, Worker, with_db};
use super::SettingsUpdate;

#[derive(Debug, Clone)]
pub enum Cmd {
    /// General › Worktree base directory › Browse.
    PickWorktreeDir,
    /// Apps: probe installed apps (on opening the section).
    DetectApps,
    CliStatus,
    InstallCli,
    UninstallCli,
    /// Lua plugins + built-ins.
    LoadPlugins,
    SetPluginEnabled {
        name: String,
        enabled: bool,
    },
    /// `None` clears the override.
    SetPluginSetting {
        name: String,
        key: String,
        value: Option<Value>,
    },
    SetBuiltinEnabled {
        name: String,
        enabled: bool,
    },
    ReseedPlugins,
    ClaudePlugins(claude_plugins::Request),
    LoadCommunity,
    CommunityUninstall {
        kind: String,
        ident: String,
    },
    CommunityApprove {
        ident: String,
    },
    /// Fetch and verify the signed registry (Browse).
    CommunityRegistry,
    /// `community_install`.
    CommunityInstall {
        kind: String,
        ident: String,
    },
}

#[derive(Debug, Clone)]
pub enum Update {
    WorktreeDirPicked(PathBuf),
    Apps(Vec<apps::DetectedApp>),
    Cli(Result<cli::CliStatus, String>),
    CliInstalled(Result<cli::InstallResult, String>),
    CliUninstalled(Result<(), String>),
    Plugins {
        lua: Result<Vec<plugins::PluginInfo>, String>,
        builtins: Result<Vec<plugins::BuiltinInfo>, String>,
    },
    PluginActionFailed(String),
    Reseeded(Vec<String>),
    ClaudePlugins {
        serial: u64,
        result: Result<claude_plugins::Reply, String>,
    },
    Community {
        installed: Result<Vec<community::Installed>, String>,
        pending: Vec<community::PendingReconsent>,
    },
    CommunityActionFailed(String),
    /// The verified registry, flattened, and its `source.sha`.
    CommunityRegistry(Result<(Vec<community_net::BrowseEntry>, String), String>),
}

fn emit(w: &Worker, u: Update) {
    w.emitter
        .emit(Event::Settings(Box::new(SettingsUpdate::System(u))));
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    crate::backend::blocking(f).await.ok()
}

type PluginLists = (
    Result<Vec<plugins::PluginInfo>, String>,
    Result<Vec<plugins::BuiltinInfo>, String>,
);

/// A slow startup scan must never undo a more recent disable or removal.
fn publish_grammars(
    w: &Worker,
) -> impl FnOnce(&claudette::plugin_runtime::PluginRegistry) + Send + 'static {
    use std::sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let generation = NEXT.fetch_add(1, Ordering::Relaxed);
    let emitter = w.emitter.clone();
    move |registry| {
        let snapshot = crate::ui::syntax::grammars::Catalog::load(registry, generation);
        emitter.emit(Event::Grammars(Arc::new(snapshot)));
    }
}

pub(super) async fn load_grammars(w: &Worker) {
    let publish = publish_grammars(w);
    if let Err(e) = with_db(w, move |db| {
        let dir = plugins::plugin_dir();
        plugins::seed_once(&dir);
        publish(&plugins::registry_for(&dir, db));
        Ok(())
    })
    .await
    {
        tracing::warn!(target:"claudette::egui",error=%e,"could not load language grammars")
    }
}

async fn load_plugins(w: &Worker, grammars_changed: bool) {
    let dir = plugins::plugin_dir();
    let publish = grammars_changed.then(|| publish_grammars(w));
    let (lua, builtins): PluginLists = with_db(w, move |db| {
        plugins::seed_once(&dir);
        let registry = plugins::registry_for(&dir, db);
        if let Some(publish) = publish {
            publish(&registry);
        }
        Ok((Ok(plugins::list(&registry)), Ok(plugins::builtins(db))))
    })
    .await
    .unwrap_or_else(|e| (Err(e.clone()), Err(e)));
    emit(w, Update::Plugins { lua, builtins });
}

async fn load_community(w: &Worker, changed: bool) {
    let dir = plugins::plugin_dir();
    let publish = changed.then(|| publish_grammars(w));
    let r = with_db(w, move |db| {
        plugins::seed_once(&dir);
        let installed = community::list_installed(&community::roots());
        let registry = plugins::registry_for(&dir, db);
        if let Some(publish) = publish {
            publish(&registry);
        }
        let pending = community::pending_reconsent(&registry);
        Ok((installed, pending))
    })
    .await;
    let (installed, pending) = r.unwrap_or_else(|e| (Err(e), Vec::new()));
    emit(w, Update::Community { installed, pending });
}

fn cancelled<T>() -> Result<T, String> {
    Err("cancelled".into())
}

pub async fn dispatch(w: &Worker, cmd: Cmd) {
    use crate::backend::chat_ops::{PickKind, pick};
    match cmd {
        Cmd::PickWorktreeDir => match pick(PickKind::Folder).await {
            Ok(paths) => {
                if let Some(p) = paths.into_iter().next() {
                    emit(w, Update::WorktreeDirPicked(p));
                }
            }
            Err(e) => {
                tracing::warn!(target: "claudette::egui", error = %e, "folder picker failed");
                let message = crate::i18n::t("common", "file_picker_unavailable");
                w.emitter.toast(crate::backend::ToastKind::Error, message);
            }
        },
        Cmd::DetectApps => {
            let found = blocking(apps::detect).await.unwrap_or_default();
            emit(w, Update::Apps(found.clone()));
            let ctx = w.emitter.context().clone();
            let _ = blocking(move || {
                app_icons::load(&ctx, &apps::config(), &found);
                ctx.request_repaint();
            })
            .await;
        }
        Cmd::CliStatus => {
            let r = blocking(cli::status).await.unwrap_or_else(cancelled);
            emit(w, Update::Cli(r));
        }
        Cmd::InstallCli => {
            let r = blocking(cli::install).await.unwrap_or_else(cancelled);
            emit(w, Update::CliInstalled(r));
        }
        Cmd::UninstallCli => {
            let r = blocking(cli::uninstall).await.unwrap_or_else(cancelled);
            emit(w, Update::CliUninstalled(r));
        }
        Cmd::LoadPlugins => load_plugins(w, true).await,
        Cmd::SetPluginEnabled { name, enabled } => {
            let dir = plugins::plugin_dir();
            let r = with_db(w, move |db| plugins::set_enabled(db, &dir, &name, enabled)).await;
            if let Err(e) = r {
                emit(w, Update::PluginActionFailed(e));
            }
            load_plugins(w, true).await;
        }
        Cmd::SetPluginSetting { name, key, value } => {
            let r = with_db(w, move |db| {
                plugins::set_setting(db, &name, &key, value.as_ref())
            })
            .await;
            if let Err(e) = r {
                emit(w, Update::PluginActionFailed(e));
            }
            load_plugins(w, false).await;
        }
        Cmd::SetBuiltinEnabled { name, enabled } => {
            let r = with_db(w, move |db| {
                plugins::set_builtin_enabled(db, &name, enabled)
            })
            .await;
            if let Err(e) = r {
                emit(w, Update::PluginActionFailed(e));
            }
            load_plugins(w, true).await;
        }
        Cmd::ReseedPlugins => {
            let warnings = blocking(|| plugins::reseed(&plugins::plugin_dir()))
                .await
                .unwrap_or_default();
            emit(w, Update::Reseeded(warnings));
            load_plugins(w, true).await;
        }
        Cmd::ClaudePlugins(request) => {
            let serial = request.serial;
            let result = claude_plugins::run(w, request).await;
            emit(w, Update::ClaudePlugins { serial, result });
        }
        Cmd::LoadCommunity => load_community(w, false).await,
        Cmd::CommunityUninstall { kind, ident } => {
            let r = with_db(w, move |db| {
                community::uninstall(db, &community::roots(), &kind, &ident)
            })
            .await;
            if let Err(e) = r {
                emit(w, Update::CommunityActionFailed(e));
            }
            load_community(w, true).await;
        }
        Cmd::CommunityApprove { ident } => {
            let dir = plugins::plugin_dir();
            let r = with_db(w, move |db| {
                community::grant(&plugins::registry_for(&dir, db), &ident)
            })
            .await;
            if let Err(e) = r {
                emit(w, Update::CommunityActionFailed(e));
            }
            load_community(w, false).await;
        }
        Cmd::CommunityRegistry => {
            let r = community_net::fetch_registry()
                .await
                .map(|reg| (community_net::flatten(&reg), reg.source.sha));
            emit(w, Update::CommunityRegistry(r));
        }
        Cmd::CommunityInstall { kind, ident } => {
            if let Err(e) = community_net::install(&kind, &ident, community::roots()).await {
                emit(w, Update::CommunityActionFailed(e));
            }
            load_community(w, true).await;
        }
    }
}
