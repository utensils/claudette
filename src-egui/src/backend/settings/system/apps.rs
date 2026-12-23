//! Installed-app detection for Settings › Apps. Filesystem probes only: `apps.json` entries are
//! matched against PATH binaries and, on macOS, `.app` bundles. Icons are
//! loaded by [`super::app_icons`].

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The desktop's embedded default (`src-egui/assets/default-apps.json`).
const DEFAULT_APPS_JSON: &str = include_str!("../../../../assets/default-apps.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppCategory {
    Editor,
    FileManager,
    Terminal,
    Ide,
}

impl AppCategory {
    /// `CATEGORY_ORDER`.
    pub fn order(self) -> u8 {
        match self {
            Self::Editor => 0,
            Self::FileManager => 1,
            Self::Terminal => 2,
            Self::Ide => 3,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Editor | Self::Ide => "code",
            Self::FileManager => "folder-open",
            Self::Terminal => "terminal",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub category: AppCategory,
    #[serde(default)]
    pub(super) bin_names: Vec<String>,
    #[serde(default)]
    pub(super) mac_app_names: Vec<String>,
    /// Launch arguments (`{}` is the worktree path), or a macOS sentinel:
    /// `__applescript__`, `__open__`, `__open_a__` (`backend::open_terminal`).
    #[serde(default)]
    pub open_args: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppsConfig {
    pub apps: Vec<AppEntry>,
}

/// An app that passed detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedApp {
    pub id: String,
    pub name: String,
    pub category: AppCategory,
    pub detected_path: String,
}

pub(crate) fn embedded() -> AppsConfig {
    serde_json::from_str(DEFAULT_APPS_JSON).unwrap_or(AppsConfig { apps: Vec::new() })
}

/// `merge_missing_default_entries`: append embedded apps the user's file
/// lacks and backfill an empty `mac_app_names`.
fn merge(mut user: AppsConfig, defaults: AppsConfig) -> AppsConfig {
    let ids: std::collections::HashSet<String> = user.apps.iter().map(|a| a.id.clone()).collect();
    for app in &mut user.apps {
        if app.mac_app_names.is_empty()
            && let Some(d) = defaults.apps.iter().find(|d| d.id == app.id)
        {
            app.mac_app_names = d.mac_app_names.clone();
        }
    }
    user.apps
        .extend(defaults.apps.into_iter().filter(|d| !ids.contains(&d.id)));
    user
}

/// `~/.claudette/apps.json` merged over the default; the default when the
/// file is missing or malformed. Read-only (the desktop writes the file).
fn load_config(path: &Path) -> AppsConfig {
    let defaults = embedded();
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<AppsConfig>(&text) {
            Ok(user) => merge(user, defaults),
            Err(e) => {
                tracing::warn!(target: "claudette::apps", path = %path.display(), error = %e, "failed to parse apps config");
                defaults
            }
        },
        Err(_) => defaults,
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn path_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/sbin"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(home) = home_dir() {
        dirs.push(home.join(".local/bin"));
        if cfg!(target_os = "macos") {
            dirs.push(home.join("Library/Application Support/JetBrains/Toolbox/scripts"));
        }
    }
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

fn find_binary(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat", ""]
    } else {
        &[""]
    };
    for dir in dirs {
        for ext in exts {
            let candidate = dir.join(format!("{name}{ext}"));
            let Ok(meta) = std::fs::metadata(&candidate) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            return Some(candidate);
        }
    }
    None
}

pub(super) fn find_mac_app(name: &str) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    if name == "__always__" {
        return Some(PathBuf::from("/System/Applications/Utilities/Terminal.app"));
    }
    let mut roots: Vec<PathBuf> = [
        "/Applications",
        "/Applications/Utilities",
        "/System/Applications",
        "/System/Applications/Utilities",
        "/System/Library/CoreServices",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = home_dir() {
        roots.push(home.join("Applications"));
    }
    roots.into_iter().map(|r| r.join(name)).find(|p| p.exists())
}

fn detect_with(config: &AppsConfig, dirs: &[PathBuf]) -> Vec<DetectedApp> {
    let mut out: Vec<(usize, DetectedApp)> = Vec::new();
    for (i, e) in config.apps.iter().enumerate() {
        let found = e
            .bin_names
            .iter()
            .find_map(|n| find_binary(n, dirs))
            .or_else(|| e.mac_app_names.iter().find_map(|n| find_mac_app(n)));
        if let Some(path) = found {
            out.push((
                i,
                DetectedApp {
                    id: e.id.clone(),
                    name: e.name.clone(),
                    category: e.category,
                    detected_path: path.to_string_lossy().into_owned(),
                },
            ));
        }
    }
    out.sort_by_key(|(i, a)| (a.category.order(), *i));
    out.into_iter().map(|(_, a)| a).collect()
}

/// `~/.claudette/apps.json` over the embedded default (`load_apps_config`).
pub fn config() -> AppsConfig {
    load_config(&claudette::path::claudette_home().join("apps.json"))
}

/// `detect_installed_apps` for an already-loaded config.
pub fn detect_in(config: &AppsConfig) -> Vec<DetectedApp> {
    detect_with(config, &path_dirs())
}

/// `detect_installed_apps`.
pub fn detect() -> Vec<DetectedApp> {
    detect_in(&config())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_default_parses() {
        assert!(embedded().apps.iter().any(|a| a.id == "vscode"));
    }

    #[test]
    fn user_config_merges_over_default_and_detects_from_path() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("apps.json");
        std::fs::write(
            &cfg,
            r#"{"apps":[{"id":"mytool","name":"My Tool","category":"terminal","bin_names":["mytool"],"open_args":[]}]}"#,
        )
        .unwrap();
        let config = load_config(&cfg);
        assert_eq!(config.apps[0].id, "mytool");
        assert!(
            config.apps.iter().any(|a| a.id == "vscode"),
            "defaults appended"
        );

        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let tool = bin.join(if cfg!(windows) {
            "mytool.exe"
        } else {
            "mytool"
        });
        std::fs::write(&tool, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let only_mine = AppsConfig {
            apps: config
                .apps
                .into_iter()
                .filter(|a| a.id == "mytool")
                .collect(),
        };
        let found = detect_with(&only_mine, &[bin]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].category, AppCategory::Terminal);

        // Malformed file: the embedded default.
        std::fs::write(&cfg, "{nope").unwrap();
        assert_eq!(load_config(&cfg).apps.len(), embedded().apps.len());
    }
}
