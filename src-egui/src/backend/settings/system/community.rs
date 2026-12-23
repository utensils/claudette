//! Settings › Community, local half: installed contributions, capability
//! re-consent and uninstall. Browsing and installing (the
//! signed registry over HTTPS) are in `community_net`.

use std::path::Path;

use claudette::community::{self, ContributionKind, InstallRoots, PluginKindWire};
use claudette::db::Database;
use claudette::plugin_runtime::manifest::PluginKind;
use claudette::plugin_runtime::{PluginRegistry, PluginTrust};
use serde::Deserialize;

/// `InstalledContribution`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// Wire kind: `theme` / `plugin:scm` / `plugin:env-provider` /
    /// `plugin:language-grammar`.
    pub kind: String,
    pub ident: String,
    pub display_name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub sha256: String,
    pub installed_at: String,
}

/// `PendingReconsent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReconsent {
    pub kind: String,
    pub ident: String,
    pub display_name: String,
    pub granted: Vec<String>,
    pub missing: Vec<String>,
}

/// `PluginManifestLite` / `ThemeManifestLite`: plugins show
/// `display_name`, themes `name`.
#[derive(Deserialize)]
struct Lite {
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    author: String,
    #[serde(default)]
    license: String,
    #[serde(default)]
    kind: Option<PluginKind>,
}

fn read_lite(dir: &Path, file: &str) -> Option<Lite> {
    serde_json::from_slice(&std::fs::read(dir.join(file)).ok()?).ok()
}

fn kind_wire(k: PluginKind) -> PluginKindWire {
    match k {
        PluginKind::Scm => PluginKindWire::Scm,
        PluginKind::EnvProvider => PluginKindWire::EnvProvider,
        PluginKind::LanguageGrammar => PluginKindWire::LanguageGrammar,
    }
}

fn scan(root: &Path, theme: bool, out: &mut Vec<Installed>) -> Result<(), String> {
    if !root.exists() {
        return Ok(());
    }
    let what = if theme { "themes" } else { "plugins" };
    let entries = std::fs::read_dir(root).map_err(|e| format!("read {what} dir: {e}"))?;
    for ent in entries.flatten() {
        let path = ent.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(Some(meta)) = community::read_install_meta(&path) else {
            continue;
        };
        let ident = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        let lite = read_lite(&path, if theme { "theme.json" } else { "plugin.json" });
        let kind = if !meta.kind.is_empty() {
            meta.kind.clone()
        } else if theme {
            ContributionKind::Theme.wire()
        } else {
            let k = lite.as_ref().and_then(|l| l.kind).unwrap_or_default();
            ContributionKind::Plugin(kind_wire(k)).wire()
        };
        out.push(Installed {
            kind,
            display_name: lite
                .as_ref()
                .and_then(|l| {
                    if theme {
                        l.name.clone()
                    } else {
                        l.display_name.clone()
                    }
                })
                .unwrap_or_else(|| ident.clone()),
            author: lite.as_ref().map(|l| l.author.clone()).unwrap_or_default(),
            license: lite.as_ref().map(|l| l.license.clone()).unwrap_or_default(),
            ident,
            version: meta.version,
            sha256: meta.sha256,
            installed_at: meta.installed_at,
        });
    }
    Ok(())
}

/// `community_list_installed`: directories carrying our
/// `.install_meta.json`, by kind then ident.
pub fn list_installed(roots: &InstallRoots) -> Result<Vec<Installed>, String> {
    let mut out = Vec::new();
    scan(&roots.plugins_dir, false, &mut out)?;
    scan(&roots.themes_dir, true, &mut out)?;
    out.sort_by(|a, b| {
        (a.kind.as_str(), a.ident.as_str()).cmp(&(b.kind.as_str(), b.ident.as_str()))
    });
    Ok(out)
}

/// `community_pending_reconsent`.
pub fn pending_reconsent(registry: &PluginRegistry) -> Vec<PendingReconsent> {
    let mut out: Vec<PendingReconsent> = registry
        .plugins
        .iter()
        .filter_map(|(name, p)| {
            let PluginTrust::Community { granted } = &p.trust else {
                return None;
            };
            let missing: Vec<String> = p
                .manifest
                .required_clis
                .iter()
                .filter(|c| !granted.contains(c))
                .cloned()
                .collect();
            (!missing.is_empty()).then(|| PendingReconsent {
                kind: ContributionKind::Plugin(kind_wire(p.manifest.kind)).wire(),
                ident: name.clone(),
                display_name: p.manifest.display_name.clone(),
                granted: granted.clone(),
                missing,
            })
        })
        .collect();
    out.sort_by(|a, b| a.ident.cmp(&b.ident));
    out
}

/// `community_grant_capabilities`.
pub fn grant(registry: &PluginRegistry, ident: &str) -> Result<(), String> {
    let plugin = registry
        .plugins
        .get(ident)
        .ok_or_else(|| format!("unknown plugin: {ident}"))?;
    if !matches!(plugin.trust, PluginTrust::Community { .. }) {
        return Err(format!(
            "plugin '{ident}' is not a community install — refusing to mutate grants"
        ));
    }
    let manifest =
        claudette::plugin_runtime::manifest::parse_manifest(&plugin.dir.join("plugin.json"))
            .map_err(|e| format!("read plugin.json: {e}"))?;
    community::update_granted_capabilities(&plugin.dir, &manifest.required_clis)
        .map_err(|e| format!("write grants: {e}"))
}

/// `community_uninstall`: remove the directory; a plugin's
/// `plugin:{ident}:*` settings go with it.
pub fn uninstall(
    db: &Database,
    roots: &InstallRoots,
    kind: &str,
    ident: &str,
) -> Result<(), String> {
    let k = ContributionKind::from_wire(kind)
        .ok_or_else(|| format!("unknown contribution kind: {kind}"))?;
    community::uninstall(k, ident, roots).map_err(|e| format!("uninstall: {e}"))?;
    if matches!(k, ContributionKind::Plugin(_))
        && let Ok(entries) = db.list_app_settings_with_prefix(&format!("plugin:{ident}:"))
    {
        for (key, _) in entries {
            let _ = db.delete_app_setting(&key);
        }
    }
    Ok(())
}

/// `<claudette_home>/plugins` and `/themes`.
pub fn roots() -> InstallRoots {
    InstallRoots::from_home().unwrap_or_else(|| {
        let base = claudette::path::claudette_home();
        InstallRoots {
            plugins_dir: base.join("plugins"),
            themes_dir: base.join("themes"),
        }
    })
}
