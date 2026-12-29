use std::path::Path;

use serde::Deserialize;

use crate::model::{DeliveryMode, Recipe};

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
    /// Problems found in `factory` or `review` that were ignored so the rest
    /// of the file could load. `load_config` logs each at warn level, once per file and
    /// message.
    #[serde(skip)]
    pub warnings: Vec<String>,
    /// `factory.review` when the file sets no `factory.recipe`: the change to
    /// the review role of whichever recipe a new factory starts from (the
    /// first app template, else the default). Applied by
    /// `recipe::recipe_for_new_factory`. When the file sets a recipe, the
    /// section is folded into it instead and this is `None`.
    #[serde(skip)]
    pub factory_review: Option<crate::factory::review_loop::ReviewPatch>,
    /// The repository's bots, read leniently one by one. Filled by
    /// [`load_config`].
    #[serde(skip)]
    pub bots: crate::bots::RepoBots,
    /// Defaults for pull request reviews. Filled by [`load_config`].
    #[serde(skip)]
    pub review: Option<crate::pr_review::config::ReviewConfig>,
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
    /// The default delivery mode for new factories in this repository.
    #[serde(default)]
    pub delivery_mode: Option<DeliveryMode>,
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
fn read_factory(
    contents: &str,
    warnings: &mut Vec<String>,
    review_patch: &mut Option<crate::factory::review_loop::ReviewPatch>,
) -> Option<FactoryConfig> {
    let ignore = |e: &dyn std::fmt::Display| {
        format!("Ignoring \"factory\" in {CONFIG_FILE_NAME}: it is not valid: {e}")
    };
    let mut value = match serde_json::from_str::<FactoryProbe>(contents) {
        Ok(probe) => probe.factory?,
        Err(e) => {
            warnings.push(ignore(&e));
            return None;
        }
    };
    // `review` is read on its own, so a bad one never costs the rest.
    let review = value
        .as_object_mut()
        .and_then(|o| o.remove("review"))
        .filter(|v| !v.is_null());
    let mut factory: FactoryConfig = match serde_json::from_value(value) {
        Ok(f) => f,
        Err(e) => {
            warnings.push(ignore(&e));
            return None;
        }
    };
    if let Some(review) = review {
        *review_patch = fold_review(&mut factory, review, warnings);
    }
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

/// Read the `factory.review` shorthand. When the file sets a recipe, the
/// section is folded into its review role here (and validated with it
/// afterwards, as before). Otherwise the patch is returned, to be applied
/// to whichever recipe a new factory starts from; it is checked against
/// the default recipe so an unusable one is reported now. A section that
/// cannot be read, or has errors, is ignored with a warning; its warnings
/// (unknown keys, `fix` without `loop`, `review` replacing what `recipe`
/// set) are pushed but do not stop it.
fn fold_review(
    factory: &mut FactoryConfig,
    review: serde_json::Value,
    warnings: &mut Vec<String>,
) -> Option<crate::factory::review_loop::ReviewPatch> {
    use crate::factory::recipe::RecipeIssue;
    use crate::factory::review_loop::{self, ReviewInput};

    let list = |issues: &[RecipeIssue]| {
        issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    };
    let input: ReviewInput = match serde_json::from_value(review) {
        Ok(input) => input,
        Err(e) => {
            warnings.push(format!(
                "Ignoring \"factory.review\" in {CONFIG_FILE_NAME}: it is not valid: {e}"
            ));
            return None;
        }
    };
    let normalized = match review_loop::normalize(&input) {
        Ok(n) => n,
        Err(issues) => {
            warnings.push(format!(
                "Ignoring \"factory.review\" in {CONFIG_FILE_NAME}: {}",
                list(&issues)
            ));
            return None;
        }
    };
    if !normalized.warnings.is_empty() {
        warnings.push(format!(
            "In \"factory.review\" in {CONFIG_FILE_NAME}: {}",
            list(&normalized.warnings)
        ));
    }
    let Some(recipe) = factory.recipe.as_mut() else {
        let mut probe = crate::factory::recipe::default_recipe();
        review_loop::apply_patch(&mut probe, &normalized.patch);
        let issues = crate::factory::recipe::validate_recipe(&probe);
        if !issues.is_empty() {
            warnings.push(format!(
                "Ignoring \"factory.review\" in {CONFIG_FILE_NAME}: {}",
                list(&issues)
            ));
            return None;
        }
        return Some(normalized.patch);
    };
    let replaced = review_loop::apply_patch(recipe, &normalized.patch);
    if !replaced.is_empty() {
        let role = recipe
            .roles
            .iter()
            .find(|r| r.kind == crate::model::RoleKind::Review)
            .map(|r| r.id.clone())
            .unwrap_or_default();
        warnings.push(format!(
            "In {CONFIG_FILE_NAME}: {}",
            RecipeIssue::ReviewOverridesRecipe {
                role,
                fields: replaced
            }
        ));
    }
    None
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
    config.factory = read_factory(&contents, &mut config.warnings, &mut config.factory_review);
    config.bots =
        crate::bots::entry::read_repo_bots(&contents, CONFIG_FILE_NAME, &mut config.warnings);
    config.review = crate::pr_review::config::read_review(&contents);
    if let Some(review) = &config.review {
        config.warnings.extend(review.problems.iter().cloned());
    }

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
                max_workers: Some(2),
                delivery_mode: None,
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
    fn test_factory_delivery_mode_parses_and_rejects_unknown() {
        let config = load(r#"{"factory": {"delivery_mode": "integration_branch"}}"#);
        assert!(config.warnings.is_empty());
        assert_eq!(
            config.factory.unwrap().delivery_mode,
            Some(DeliveryMode::IntegrationBranch)
        );

        let config = load(r#"{"factory": {"delivery_mode": "per_task_pr"}}"#);
        assert!(config.warnings.is_empty());
        assert_eq!(
            config.factory.unwrap().delivery_mode,
            Some(DeliveryMode::PerTaskPr)
        );

        let config = load(&format!(
            r#"{{{OTHER_KEYS}, "factory": {{"delivery_mode": "unknown"}}}}"#
        ));
        assert_other_keys_loaded(&config);
        assert_eq!(config.factory, None);
        assert_eq!(config.warnings.len(), 1);
    }

    // --- `factory.review` shorthand ---

    /// The review role of the recipe a new factory would start from.
    fn review_role(config: &ClaudetteConfig) -> crate::model::RecipeRole {
        crate::factory::recipe::recipe_for_new_factory(Some(config), &[])
            .roles
            .iter()
            .find(|r| r.kind == crate::model::RoleKind::Review)
            .unwrap()
            .clone()
    }

    #[test]
    fn test_review_shorthand_alone_is_kept_for_the_recipe_a_new_factory_starts_from() {
        let config = load(
            r#"{"factory": {"max_workers": 2, "review": {
                "reviewers": [{"agent": "codex"}, {"agent": "claude-code"}],
                "merge": {"agent": "claude"},
                "loop": {"auto_rounds": 2}}}}"#,
        );
        assert_eq!(config.warnings, Vec::<String>::new());
        assert_eq!(config.factory.as_ref().unwrap().max_workers, Some(2));
        // No recipe is made up: the patch waits for the recipe a new
        // factory starts from (a template, else the default).
        assert_eq!(config.factory.as_ref().unwrap().recipe, None);
        assert!(config.factory_review.is_some());
        let recipe = crate::factory::recipe::recipe_for_new_factory(Some(&config), &[]);
        let default = crate::factory::recipe::default_recipe();
        assert_eq!(recipe.roles.len(), default.roles.len());
        let review = recipe
            .roles
            .iter()
            .find(|r| r.kind == crate::model::RoleKind::Review)
            .unwrap()
            .clone();
        let backends: Vec<_> = review
            .agents
            .iter()
            .map(|a| a.backend_id.as_deref().unwrap())
            .collect();
        assert_eq!(backends, ["codex", "anthropic"]);
        assert_eq!(review.review_loop.unwrap().auto_rounds, 2);
    }

    #[test]
    fn test_review_shorthand_wins_over_the_recipe_role_with_a_warning() {
        let config = load(
            r#"{"factory": {
                "recipe": {"roles": [
                    {"id": "lead", "kind": "lead", "agents": [{}]},
                    {"id": "checks", "kind": "review", "agents": [{"backend": "antigravity"}],
                     "timeout_minutes": 30}
                ]},
                "review": {"reviewers": [{"agent": "codex"}], "loop": {"auto_rounds": 2}}}}"#,
        );
        assert_eq!(config.warnings.len(), 1, "{:?}", config.warnings);
        assert!(
            config.warnings[0].contains("replaced the reviewers, loop of recipe role \"checks\""),
            "{}",
            config.warnings[0]
        );
        let review = review_role(&config);
        assert_eq!(review.id, "checks");
        assert_eq!(review.agents[0].backend_id.as_deref(), Some("codex"));
        // Fields `review` does not set are the recipe's.
        assert_eq!(review.timeout_minutes, Some(30));
    }

    #[test]
    fn test_review_shorthand_with_errors_is_ignored_and_the_recipe_kept() {
        for bad in [
            r#"{"loop": {"then": "sometimes"}}"#,
            r#"{"loop": {"auto_rounds": 0}}"#,
            r#"{"reviewers": "codex"}"#,
            r#"5"#,
        ] {
            let config = load(&format!(
                r#"{{{OTHER_KEYS}, "factory": {{"max_workers": 3,
                    "recipe": {{"roles": [{{"id": "lead", "kind": "lead", "agents": [{{}}]}}]}},
                    "review": {bad}}}}}"#
            ));
            assert_other_keys_loaded(&config);
            assert_eq!(config.warnings.len(), 1, "{bad}: {:?}", config.warnings);
            assert!(
                config.warnings[0].starts_with("Ignoring \"factory.review\""),
                "{bad}: {}",
                config.warnings[0]
            );
            let factory = config.factory.unwrap();
            assert_eq!(factory.max_workers, Some(3));
            assert_eq!(factory.recipe.unwrap().roles.len(), 1, "{bad}");
        }
    }

    #[test]
    fn test_review_shorthand_unknown_keys_warn_and_still_apply() {
        let config =
            load(r#"{"factory": {"review": {"reviewers": [{"agent": "codex", "modle": "x"}]}}}"#);
        assert_eq!(config.warnings.len(), 1);
        assert!(
            config.warnings[0].contains("unknown key \"modle\" in review.reviewers[0]"),
            "{}",
            config.warnings[0]
        );
        assert_eq!(
            review_role(&config).agents[0].backend_id.as_deref(),
            Some("codex")
        );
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
