//! System settings backend against throwaway SQLite databases and plugin
//! folders (never the real `~/.claudette`).

use claudette::community::InstallRoots;
use claudette::db::Database;
use claudette::plugin_runtime::manifest::PluginKind;
use serde_json::json;

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
    plugins: std::path::PathBuf,
    themes: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        let plugins = dir.path().join("plugins");
        let themes = dir.path().join("themes");
        std::fs::create_dir_all(&plugins).unwrap();
        claudette::plugin_runtime::seed::seed_bundled_plugins(&plugins);
        Self {
            _dir: dir,
            db,
            plugins,
            themes,
        }
    }

    fn list(&self) -> Vec<plugins::PluginInfo> {
        plugins::list(&plugins::registry_for(&self.plugins, &self.db))
    }

    fn roots(&self) -> InstallRoots {
        InstallRoots {
            plugins_dir: self.plugins.clone(),
            themes_dir: self.themes.clone(),
        }
    }
}

#[test]
fn plugin_list_maps_kinds_order_enabled_and_settings() {
    let f = Fixture::new();
    let all = f.list();
    assert!(all.iter().any(|p| p.name == "github"));
    // Sorted by kind (SCM before env providers), then name.
    let kinds: Vec<u8> = all
        .iter()
        .map(|p| match p.kind {
            PluginKind::Scm => 0,
            PluginKind::EnvProvider => 1,
            PluginKind::LanguageGrammar => 2,
        })
        .collect();
    assert!(kinds.windows(2).all(|w| w[0] <= w[1]));
    let scm: Vec<&str> = all
        .iter()
        .filter(|p| p.kind == PluginKind::Scm)
        .map(|p| p.name.as_str())
        .collect();
    let mut sorted = scm.clone();
    sorted.sort_unstable();
    assert_eq!(scm, sorted);
    assert!(all.iter().all(|p| p.enabled));

    // Manifest default surfaces as the effective value.
    let direnv = all.iter().find(|p| p.name == "env-direnv").unwrap();
    assert_eq!(direnv.setting_values["timeout_seconds"], json!(120.0));
    assert_eq!(direnv.settings_schema.len(), 1);

    // Disable + override through the backend writers, then re-list.
    plugins::set_enabled(&f.db, &f.plugins, "env-direnv", false).unwrap();
    plugins::set_setting(&f.db, "env-direnv", "timeout_seconds", Some(&json!(300))).unwrap();
    assert_eq!(
        f.db.get_app_setting("plugin:env-direnv:enabled")
            .unwrap()
            .as_deref(),
        Some("false")
    );
    let direnv = f
        .list()
        .into_iter()
        .find(|p| p.name == "env-direnv")
        .unwrap();
    assert!(!direnv.enabled);
    assert_eq!(direnv.setting_values["timeout_seconds"], json!(300));

    // Re-enabling deletes the key; clearing the override restores the default.
    plugins::set_enabled(&f.db, &f.plugins, "env-direnv", true).unwrap();
    plugins::set_setting(&f.db, "env-direnv", "timeout_seconds", None).unwrap();
    assert_eq!(
        f.db.get_app_setting("plugin:env-direnv:enabled").unwrap(),
        None
    );
    let direnv = f
        .list()
        .into_iter()
        .find(|p| p.name == "env-direnv")
        .unwrap();
    assert!(direnv.enabled);
    assert_eq!(direnv.setting_values["timeout_seconds"], json!(120.0));

    // Unknown plugins never leave stray rows.
    assert!(plugins::set_enabled(&f.db, &f.plugins, "nope", false).is_err());
    assert_eq!(f.db.get_app_setting("plugin:nope:enabled").unwrap(), None);
}

#[test]
fn builtin_plugins_toggle_through_their_own_keys() {
    let f = Fixture::new();
    let name = claudette::agent_mcp::BUILTIN_PLUGINS[0].name;
    assert!(plugins::builtins(&f.db).iter().all(|b| b.enabled));
    plugins::set_builtin_enabled(&f.db, name, false).unwrap();
    assert_eq!(
        f.db.get_app_setting(&format!("builtin_plugin:{name}:enabled"))
            .unwrap()
            .as_deref(),
        Some("false")
    );
    assert!(!plugins::builtins(&f.db)[0].enabled);
    plugins::set_builtin_enabled(&f.db, name, true).unwrap();
    assert!(plugins::builtins(&f.db)[0].enabled);
    assert!(plugins::set_builtin_enabled(&f.db, "nope", false).is_err());
}

fn write_community_plugin(f: &Fixture, ident: &str, granted: &[&str], required: &[&str]) {
    let dir = f.plugins.join(ident);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.json"),
        json!({
            "name": ident,
            "display_name": "Fancy SCM",
            "version": "1.2.0",
            "description": "test",
            "author": "someone",
            "license": "MIT",
            "required_clis": required,
            "operations": [],
            "kind": "scm",
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(dir.join("init.lua"), "return {}").unwrap();
    std::fs::write(
        dir.join(".install_meta.json"),
        json!({
            "source": "community",
            "kind": "plugin:scm",
            "registry_sha": "r",
            "contribution_sha": "c",
            "sha256": "0123456789abcdef0123",
            "installed_at": "2026-01-02T03:04:05Z",
            "granted_capabilities": granted,
            "version": "1.2.0",
        })
        .to_string(),
    )
    .unwrap();
}

#[test]
fn community_lists_reconsents_and_uninstalls_installs() {
    let f = Fixture::new();
    write_community_plugin(&f, "fancy-scm", &["git"], &["git", "fancy"]);
    let installed = community::list_installed(&f.roots()).unwrap();
    // Bundled plugins carry no `.install_meta.json`: only ours is listed.
    assert_eq!(installed.len(), 1);
    let it = &installed[0];
    assert_eq!(
        (
            it.kind.as_str(),
            it.ident.as_str(),
            it.display_name.as_str()
        ),
        ("plugin:scm", "fancy-scm", "Fancy SCM")
    );
    assert_eq!(
        (it.author.as_str(), it.license.as_str()),
        ("someone", "MIT")
    );

    let pending = community::pending_reconsent(&plugins::registry_for(&f.plugins, &f.db));
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].missing, vec!["fancy".to_string()]);
    assert_eq!(pending[0].granted, vec!["git".to_string()]);

    community::grant(&plugins::registry_for(&f.plugins, &f.db), "fancy-scm").unwrap();
    assert!(community::pending_reconsent(&plugins::registry_for(&f.plugins, &f.db)).is_empty());
    assert!(community::grant(&plugins::registry_for(&f.plugins, &f.db), "github").is_err());

    f.db.set_app_setting("plugin:fancy-scm:enabled", "false")
        .unwrap();
    community::uninstall(&f.db, &f.roots(), "plugin:scm", "fancy-scm").unwrap();
    assert!(!f.plugins.join("fancy-scm").exists());
    assert_eq!(
        f.db.get_app_setting("plugin:fancy-scm:enabled").unwrap(),
        None
    );
    assert!(community::list_installed(&f.roots()).unwrap().is_empty());
    assert!(community::uninstall(&f.db, &f.roots(), "bogus", "x").is_err());
}

#[test]
fn claude_plugin_args_match_the_desktop() {
    use claude_plugins::{PluginOp, editable, op_args};
    assert_eq!(
        op_args(PluginOp::Disable, "a@m", PluginScope::User),
        ["plugin", "disable", "--scope", "user", "a@m"]
    );
    assert_eq!(
        op_args(PluginOp::Uninstall, "a@m", PluginScope::User)[1],
        "uninstall"
    );
    assert!(editable(PluginScope::User));
    assert!(!editable(PluginScope::Managed));
    assert!(!editable(PluginScope::Project));
}

#[test]
fn reseeding_repairs_a_missing_bundle_and_preserves_local_edits() {
    let f = Fixture::new();
    let github = f.plugins.join("github/init.lua");
    let gitlab = f.plugins.join("gitlab/init.lua");
    let original = std::fs::read(&github).unwrap();
    std::fs::remove_dir_all(f.plugins.join("github")).unwrap();
    std::fs::write(&gitlab, "-- local plugin changes\nreturn {}\n").unwrap();
    let messages = plugins::reseed(&f.plugins);
    assert_eq!(std::fs::read(github).unwrap(), original);
    assert_eq!(
        std::fs::read_to_string(gitlab).unwrap(),
        "-- local plugin changes\nreturn {}\n"
    );
    assert!(
        messages
            .iter()
            .any(|s| s.contains("gitlab") && s.contains("user modifications"))
    );
}

#[test]
fn a_global_plugin_setting_evicts_that_providers_exports() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("t.db")).unwrap();
    let cache = crate::terminal::launch::env_cache();
    let export = claudette::env_provider::types::ProviderExport {
        env: Default::default(),
        watched: vec![dir.path().join(".env")],
    };
    cache.put(dir.path(), "env-evict", &export);
    cache.put(dir.path(), "env-other", &export);
    plugins::set_setting(&db, "env-evict", "k", Some(&serde_json::json!(true))).unwrap();
    assert!(cache.watched_paths(dir.path(), "env-evict").is_empty());
    assert!(!cache.watched_paths(dir.path(), "env-other").is_empty());
}
