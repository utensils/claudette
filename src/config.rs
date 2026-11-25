use std::path::Path;

use serde::Deserialize;

use crate::model::Recipe;

const CONFIG_FILE_NAME: &str = ".claudette.json";

/// Top-level structure of a `.claudette.json` file.
///
/// `scripts` and `instructions` are deserialized exactly as they always
/// were, with every other key ignored. `factory` is read in a separate,
/// lenient pass by [`load_config`], so nothing inside it can fail the file.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct ClaudetteConfig {
    #[serde(default)]
    pub scripts: Option<Scripts>,
    /// Custom instructions appended to the agent's system prompt.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Repository defaults for new factories. Filled by [`load_config`].
    #[serde(skip)]
    pub factory: Option<FactoryConfig>,
    /// Problems found in `factory` that were ignored so the rest of the file
    /// could load. `load_config` logs each at warn level, once per file and
    /// message.
    #[serde(skip)]
    pub warnings: Vec<String>,
}

/// The `factory` section of `.claudette.json`: what a new factory in this
/// repository starts with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct FactoryConfig {
    /// The default recipe. Dropped, with a warning, if it fails validation.
    #[serde(default)]
    pub recipe: Option<Recipe>,
    /// The default worker limit, the same type as `Factory::max_workers`.
    /// Dropped, with a warning, if it is less than 1.
    #[serde(default)]
    pub max_workers: Option<i64>,
}

/// The second pass over the file: only `factory`, every other key skipped
/// the same way the main pass skips unknown keys. It fails only on a problem
/// inside `factory` itself (or a duplicated `factory` key).
#[derive(Deserialize)]
struct FactoryProbe {
    #[serde(default)]
    factory: Option<serde_json::Value>,
}

/// Read the `factory` section from the file's text. A missing or `null`
/// key is `None` with no warning. A value that cannot be read, or has the
/// wrong shape, is ignored as a whole; an invalid recipe or a worker limit
/// below 1 drops just that field. Every problem is pushed to `warnings`.
fn read_factory(contents: &str, warnings: &mut Vec<String>) -> Option<FactoryConfig> {
    let ignore = |e: &dyn std::fmt::Display| {
        format!("Ignoring \"factory\" in {CONFIG_FILE_NAME}: it is not valid: {e}")
    };
    let value = match serde_json::from_str::<FactoryProbe>(contents) {
        Ok(probe) => probe.factory?,
        Err(e) => {
            warnings.push(ignore(&e));
            return None;
        }
    };
    let mut factory: FactoryConfig = match serde_json::from_value(value) {
        Ok(f) => f,
        Err(e) => {
            warnings.push(ignore(&e));
            return None;
        }
    };
    if let Some(recipe) = &factory.recipe {
        let issues = crate::factory::recipe::validate_recipe(recipe);
        if !issues.is_empty() {
            let list = issues
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            warnings.push(format!(
                "Ignoring \"factory.recipe\" in {CONFIG_FILE_NAME}: {list}"
            ));
            factory.recipe = None;
        }
    }
    if factory.max_workers.is_some_and(|n| n < 1) {
        warnings.push(format!(
            "Ignoring \"factory.max_workers\" in {CONFIG_FILE_NAME}: it must be at least 1"
        ));
        factory.max_workers = None;
    }
    Some(factory)
}

/// Script definitions within `.claudette.json`.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct Scripts {
    #[serde(default)]
    pub setup: Option<String>,
    #[serde(default)]
    pub archive: Option<String>,
}

/// Load and parse `.claudette.json` from the given directory.
///
/// Returns `Ok(None)` if the file doesn't exist (not an error).
/// Returns `Err` with a user-visible message if the file exists but is malformed.
pub fn load_config(repo_path: &Path) -> Result<Option<ClaudetteConfig>, String> {
    let config_path = repo_path.join(CONFIG_FILE_NAME);

    let contents = match std::fs::read_to_string(&config_path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Failed to read {CONFIG_FILE_NAME}: {e}")),
    };

    let mut config: ClaudetteConfig = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse {CONFIG_FILE_NAME}: {e}"))?;
    config.factory = read_factory(&contents, &mut config.warnings);

    for warning in unlogged_warnings(&config_path, &config.warnings) {
        tracing::warn!(target: "claudette::config", path = %config_path.display(), "{warning}");
        #[cfg(test)]
        tests::LOGGED.with(|l| l.borrow_mut().push(warning.to_string()));
    }

    Ok(Some(config))
}

/// The warnings for this file not yet logged in this process, marking them
/// logged. The config is re-read on every chat turn, so without this a bad
/// `factory` key would log once per turn.
fn unlogged_warnings<'a>(path: &Path, warnings: &'a [String]) -> Vec<&'a str> {
    warnings
        .iter()
        .filter(|w| first_time_seen(path, w))
        .map(String::as_str)
        .collect()
}

/// Whether this warning for this file has not been seen yet in this
/// process, recording it as seen.
fn first_time_seen(path: &Path, warning: &str) -> bool {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashSet<(std::path::PathBuf, String)>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    seen.insert((path.to_path_buf(), warning.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_valid_config_with_setup() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"scripts": {"setup": "mise trust && mise install"}}"#,
        )
        .unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert_eq!(
            config.scripts.unwrap().setup.unwrap(),
            "mise trust && mise install"
        );
    }

    #[test]
    fn test_valid_config_with_archive() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"scripts": {"archive": "git stash && rm -rf node_modules"}}"#,
        )
        .unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert_eq!(
            config.scripts.unwrap().archive.unwrap(),
            "git stash && rm -rf node_modules"
        );
    }

    #[test]
    fn test_valid_config_without_scripts_key() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE_NAME), r#"{}"#).unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert!(config.scripts.is_none());
    }

    #[test]
    fn test_valid_config_scripts_without_setup() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE_NAME), r#"{"scripts": {}}"#).unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert!(config.scripts.unwrap().setup.is_none());
    }

    #[test]
    fn test_unknown_keys_ignored() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"scripts": {"setup": "echo hi", "deploy": "echo deploy"}, "version": 2, "extra": true}"#,
        )
        .unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert_eq!(config.scripts.unwrap().setup.unwrap(), "echo hi");
    }

    #[test]
    fn test_valid_config_with_instructions() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"instructions": "Always use TypeScript"}"#,
        )
        .unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert_eq!(config.instructions.unwrap(), "Always use TypeScript");
        assert!(config.scripts.is_none());
    }

    #[test]
    fn test_valid_config_with_instructions_and_scripts() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"instructions": "Use Rust", "scripts": {"setup": "cargo build"}}"#,
        )
        .unwrap();

        let config = load_config(dir.path()).unwrap().unwrap();
        assert_eq!(config.instructions.unwrap(), "Use Rust");
        assert_eq!(config.scripts.unwrap().setup.unwrap(), "cargo build");
    }

    #[test]
    fn test_malformed_json() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE_NAME), "not valid json {{{").unwrap();

        let err = load_config(dir.path()).unwrap_err();
        assert!(err.contains("Failed to parse .claudette.json"));
    }

    #[test]
    fn test_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let result = load_config(dir.path()).unwrap();
        assert!(result.is_none());
    }

    // --- `factory` key ---

    fn load(json: &str) -> ClaudetteConfig {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE_NAME), json).unwrap();
        load_config(dir.path()).unwrap().unwrap()
    }

    const OTHER_KEYS: &str =
        r#""scripts": {"setup": "echo hi", "archive": "echo bye"}, "instructions": "Use Rust""#;

    fn assert_other_keys_loaded(config: &ClaudetteConfig) {
        let scripts = config.scripts.as_ref().unwrap();
        assert_eq!(scripts.setup.as_deref(), Some("echo hi"));
        assert_eq!(scripts.archive.as_deref(), Some("echo bye"));
        assert_eq!(config.instructions.as_deref(), Some("Use Rust"));
    }

    #[test]
    fn test_config_without_factory_key_has_no_factory_and_no_warnings() {
        let config = load(&format!("{{{OTHER_KEYS}}}"));
        assert_other_keys_loaded(&config);
        assert_eq!(config.factory, None);
        assert_eq!(config.warnings, Vec::<String>::new());

        let config = load(&format!("{{{OTHER_KEYS}, \"factory\": null}}"));
        assert_eq!(config.factory, None);
        assert_eq!(config.warnings, Vec::<String>::new());
    }

    #[test]
    fn test_valid_factory_key_parses() {
        let config = load(&format!(
            r#"{{{OTHER_KEYS}, "factory": {{
                "max_workers": 3,
                "future_key": true,
                "recipe": {{
                    "guidance": "Review everything twice.",
                    "roles": [
                        {{"id": "lead", "kind": "lead", "agents": [{{}}]}},
                        {{"id": "review", "kind": "review", "permission": "review",
                          "agents": [{{"backend": "codex_native"}}, {{"backend_id": "antigravity"}}],
                          "merge": {{"agent": {{"backend": "anthropic"}}, "prompt": {{"builtin": "merge-reviews"}}}},
                          "prompt": {{"skill": "pr-review", "append": "builtin:reviewer-brief"}},
                          "timeout_minutes": 20}}
                    ]
                }}
            }}}}"#
        ));
        assert_other_keys_loaded(&config);
        assert_eq!(config.warnings, Vec::<String>::new());
        let factory = config.factory.unwrap();
        assert_eq!(factory.max_workers, Some(3));
        let recipe = factory.recipe.unwrap();
        assert_eq!(recipe.guidance, "Review everything twice.");
        let review = &recipe.roles[1];
        assert_eq!(review.agents[0].backend_id.as_deref(), Some("codex_native"));
        assert_eq!(review.agents[1].backend_id.as_deref(), Some("antigravity"));
        assert_eq!(
            review.merge.as_ref().unwrap().agent.backend_id.as_deref(),
            Some("anthropic")
        );
    }

    #[test]
    fn test_malformed_factory_key_is_ignored_with_a_warning_and_the_rest_loads() {
        for bad in [
            r#""factory": "fast""#,
            r#""factory": {"max_workers": "five"}"#,
            r#""factory": {"recipe": {"roles": 5}}"#,
            r#""factory": {"recipe": {"roles": [{"kind": "wizard"}]}}"#,
        ] {
            let config = load(&format!("{{{OTHER_KEYS}, {bad}}}"));
            assert_other_keys_loaded(&config);
            assert_eq!(config.factory, None, "{bad}");
            assert_eq!(config.warnings.len(), 1, "{bad}");
            assert!(
                config.warnings[0].starts_with("Ignoring \"factory\" in .claudette.json"),
                "{bad}: {}",
                config.warnings[0]
            );
        }
    }

    #[test]
    fn test_invalid_factory_recipe_is_dropped_with_a_warning_and_max_workers_kept() {
        // Parses, but has no lead role.
        let config = load(&format!(
            r#"{{{OTHER_KEYS}, "factory": {{"max_workers": 2,
                "recipe": {{"roles": [{{"id": "impl", "kind": "implement", "agents": [{{}}]}}]}}}}}}"#
        ));
        assert_other_keys_loaded(&config);
        assert_eq!(
            config.factory,
            Some(FactoryConfig {
                recipe: None,
                max_workers: Some(2)
            })
        );
        assert_eq!(config.warnings.len(), 1);
        assert!(
            config.warnings[0].starts_with("Ignoring \"factory.recipe\""),
            "{}",
            config.warnings[0]
        );
        assert!(config.warnings[0].contains("no role has kind \"lead\""));
    }

    thread_local! {
        /// Warnings `load_config` logged on this thread.
        pub(super) static LOGGED: std::cell::RefCell<Vec<String>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    fn logged_while(f: impl FnOnce()) -> Vec<String> {
        LOGGED.with(|l| l.borrow_mut().clear());
        f();
        LOGGED.with(|l| l.borrow_mut().drain(..).collect())
    }

    #[test]
    fn test_each_warning_is_logged_once_per_file() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let bad = r#"{"instructions": "Use Rust", "factory": {"max_workers": "five"}}"#;
        fs::write(a.path().join(CONFIG_FILE_NAME), bad).unwrap();
        fs::write(b.path().join(CONFIG_FILE_NAME), bad).unwrap();

        let logs = logged_while(|| {
            for _ in 0..3 {
                let config = load_config(a.path()).unwrap().unwrap();
                // The warning stays on every load; only the log is deduplicated.
                assert_eq!(config.warnings.len(), 1);
            }
            load_config(b.path()).unwrap().unwrap();
        });
        assert_eq!(logs.len(), 2, "one line per file: {logs:?}");
        assert!(logs.iter().all(|l| l.starts_with("Ignoring \"factory\"")));
    }

    #[test]
    fn test_unreadable_factory_values_never_fail_the_file() {
        // Each of these loaded before `factory` existed (the key was skipped
        // as unknown). They must keep loading, with only `factory` ignored.
        for bad in [
            r#""factory": {"max_workers": 1}, "factory": {"max_workers": 2}"#,
            r#""factory": {"max_workers": 1e999}"#,
            r#""factory": {"recipe": {"guidance": "\ud800"}}"#,
        ] {
            let config = load(&format!("{{{OTHER_KEYS}, {bad}}}"));
            assert_other_keys_loaded(&config);
            assert_eq!(config.factory, None, "{bad}");
            assert_eq!(config.warnings.len(), 1, "{bad}");
            assert!(
                config.warnings[0].starts_with("Ignoring \"factory\" in .claudette.json"),
                "{bad}: {}",
                config.warnings[0]
            );
        }
    }

    #[test]
    fn test_worker_limit_below_one_is_dropped_with_a_warning() {
        for n in ["0", "-1"] {
            let config = load(&format!(r#"{{"factory": {{"max_workers": {n}}}}}"#));
            assert_eq!(config.factory, Some(FactoryConfig::default()), "{n}");
            assert_eq!(config.warnings.len(), 1, "{n}");
            assert!(config.warnings[0].contains("factory.max_workers"), "{n}");
        }
        let config = load(r#"{"factory": {"max_workers": 1}}"#);
        assert_eq!(config.factory.unwrap().max_workers, Some(1));
        assert!(config.warnings.is_empty());
    }

    #[test]
    fn test_malformed_file_is_still_an_error_when_factory_is_valid() {
        // The lenient handling is for the `factory` value only; a broken
        // known key still fails the file as before.
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            r#"{"scripts": "not an object", "factory": {"max_workers": 2}}"#,
        )
        .unwrap();
        let err = load_config(dir.path()).unwrap_err();
        assert!(err.contains("Failed to parse .claudette.json"));
    }
}
