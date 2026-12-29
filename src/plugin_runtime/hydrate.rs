//! What the user chose for the plugins, from the database into a registry.

use super::PluginRegistry;
use crate::db::Database;

impl PluginRegistry {
    /// Load every stored choice: plugins turned off, settings, and the settings
    /// of single repositories. [`Self::discover`] knows none of them, so this
    /// follows wherever a registry is built.
    ///
    /// - `plugin:{name}:enabled` = `false`
    /// - `plugin:{name}:setting:{key}` = `<json>`
    /// - `repo:{repo_id}:plugin:{name}:setting:{key}` = `<json>`
    ///
    /// What cannot be read is passed over, and the plugin's default applies.
    pub fn hydrate_from_db(&self, db: &Database) {
        for (rest, value) in stored(db, "plugin:") {
            let Some((plugin, tail)) = rest.split_once(':') else {
                continue;
            };
            if tail == "enabled" && value == "false" {
                self.set_disabled(plugin, true);
            } else if let Some((key, value)) = setting(tail, &value) {
                self.set_setting(plugin, key, Some(value));
            }
        }
        for (rest, value) in stored(db, "repo:") {
            let Some((repo_id, tail)) = rest.split_once(':') else {
                continue;
            };
            let Some((plugin, tail)) = tail
                .strip_prefix("plugin:")
                .and_then(|rest| rest.split_once(':'))
            else {
                continue;
            };
            if let Some((key, value)) = setting(tail, &value) {
                self.set_repo_setting(repo_id, plugin, key, Some(value));
            }
        }
    }
}

/// The settings whose key begins with `prefix`, without it.
fn stored(db: &Database, prefix: &str) -> Vec<(String, String)> {
    let entries = db.list_app_settings_with_prefix(prefix).unwrap_or_default();
    let rest = |(key, value): (String, String)| Some((key.strip_prefix(prefix)?.into(), value));
    entries.into_iter().filter_map(rest).collect()
}

fn setting<'a>(tail: &'a str, value: &str) -> Option<(&'a str, serde_json::Value)> {
    let key = tail.strip_prefix("setting:")?;
    Some((key, serde_json::from_str(value).ok()?))
}

#[cfg(test)]
mod tests {
    use super::super::{host_api::WorkspaceInfo, seed::seed_bundled_plugins};
    use super::*;

    #[test]
    fn every_stored_choice_is_loaded_and_the_unreadable_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        assert!(seed_bundled_plugins(dir.path()).is_empty());
        let db = Database::open_in_memory().unwrap();
        for (key, value) in [
            ("plugin:env-mise:enabled", "false"),
            ("plugin:env-direnv:enabled", "true"),
            ("plugin:env-dotenv:enabled", "0"),
            ("plugin:odd", "false"),
            ("plugin:review-router:setting:risky_lines", "7"),
            ("plugin:review-router:setting:docs_bots", "not json"),
            ("repo:r1:plugin:review-router:setting:risky_lines", "9"),
            ("repo:r1:plugin:review-router:enabled", "false"),
            ("repo:r1:plugin:odd", "1"),
            ("repo:r1:name", "1"),
        ] {
            db.set_app_setting(key, value).unwrap();
        }
        let registry = PluginRegistry::discover(dir.path());
        registry.hydrate_from_db(&db);

        let disabled = |name: &&&str| registry.is_disabled(name);
        let names = ["env-mise", "env-direnv", "env-dotenv", "review-router"];
        let disabled: Vec<_> = names.iter().filter(disabled).collect();
        assert_eq!(disabled, [&"env-mise"]);
        for (repo, lines) in [(None, 7), (Some("r1"), 9), (Some("r2"), 7)] {
            let place = WorkspaceInfo {
                repo_id: repo.map(Into::into),
                ..Default::default()
            };
            let config = registry.effective_config_for_invocation("review-router", &place);
            assert_eq!(config["risky_lines"], lines, "{repo:?}");
            assert_eq!(config["docs_bots"], "docs-reviewer", "{repo:?}");
        }
    }
}
