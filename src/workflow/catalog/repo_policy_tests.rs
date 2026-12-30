//! The repository policy shown is the one new factories use, or why none is.

use super::*;
use crate::config::load_config;
use crate::factory::recipe::{default_recipe, recipe_for_new_factory};

const GOOD: &str = "return { select_worker = function() return nil end }";
const OTHER: &str = "return { after_review = function() return nil end }";
const DEFAULT: &str = ".claudette/workflow.lua";
const JSON: &str = ".claudette.json";

/// What is shown for a repository with these files, after checking that it is
/// what a new factory gets.
fn shown(files: &[(&str, &str)]) -> Option<RepoLuaWorkflowInfo> {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".claudette")).unwrap();
    for (path, text) in files {
        fs::write(dir.path().join(path), text).unwrap();
    }
    let info = inspect_repo_lua_workflow(dir.path());
    let config = load_config(dir.path()).ok().flatten();
    let used = recipe_for_new_factory(config.as_ref(), &[]).workflow_lua;
    let in_effect = info.as_ref().filter(|i| i.error.is_none());
    assert_eq!(in_effect.map(|i| &i.source), used.as_ref(), "{files:?}");
    info
}

#[test]
fn shows_the_policy_in_effect_and_where_it_is_from() {
    let inline = serde_json::json!({ "factory": { "workflow_lua": GOOD } }).to_string();
    let both =
        serde_json::json!({ "factory": { "workflow_lua": GOOD, "workflow": "a.lua" } }).to_string();
    let named = r#"{ "factory": { "workflow": "a.lua" } }"#;
    for (files, origin, path) in [
        (vec![(DEFAULT, GOOD)], DEFAULT, Some(DEFAULT)),
        (vec![(DEFAULT, GOOD), (JSON, "{}")], DEFAULT, Some(DEFAULT)),
        // Each of these wins over a default file, broken or not.
        (
            vec![(DEFAULT, OTHER), (JSON, &inline)],
            "factory.workflow_lua",
            None,
        ),
        (
            vec![(DEFAULT, "?"), ("a.lua", OTHER), (JSON, &both)],
            "factory.workflow_lua",
            None,
        ),
        (
            vec![(DEFAULT, OTHER), ("a.lua", GOOD), (JSON, named)],
            "factory.workflow",
            Some("a.lua"),
        ),
    ] {
        let info = shown(&files).unwrap();
        assert_eq!(info.origin, origin, "{files:?}");
        assert_eq!(info.path.as_deref(), path, "{files:?}");
        assert_eq!(info.source, GOOD, "{files:?}");
        assert!(info.summary.is_some() && info.error.is_none(), "{info:?}");
    }
}

#[test]
fn a_broken_policy_is_shown_as_broken_and_never_replaced_by_an_ignored_file() {
    let json = |factory: serde_json::Value| serde_json::json!({ "factory": factory }).to_string();
    let named = json(serde_json::json!({ "workflow": "a.lua" }));
    let bad_inline = json(serde_json::json!({ "workflow_lua": "return { bogus = 1 }" }));
    let bad_section = json(serde_json::json!({ "max_workers": "many" }));
    let big = format!("{GOOD}{}", " ".repeat(256 * 1024));
    let big_inline = json(serde_json::json!({ "workflow_lua": big }));
    for (files, origin, error) in [
        (vec![(DEFAULT, "return {")], DEFAULT, "Expected identifier"),
        (
            vec![(DEFAULT, big.as_str())],
            DEFAULT,
            "larger than 256 KiB",
        ),
        // The default file is fine in all of these, and not used.
        (
            vec![(DEFAULT, GOOD), (JSON, &named)],
            "factory.workflow",
            "a.lua",
        ),
        (
            vec![(DEFAULT, GOOD), ("a.lua", &big), (JSON, &named)],
            "factory.workflow",
            "larger than 256 KiB",
        ),
        (
            vec![(DEFAULT, GOOD), (JSON, &bad_inline)],
            "factory.workflow_lua",
            "bogus",
        ),
        (
            vec![(DEFAULT, GOOD), (JSON, &big_inline)],
            "factory.workflow_lua",
            "larger than 256 KiB",
        ),
        (
            vec![(DEFAULT, GOOD), (JSON, &bad_section)],
            JSON,
            "expected i64",
        ),
        (
            vec![(DEFAULT, GOOD), (JSON, "{ nope")],
            JSON,
            "Failed to parse",
        ),
    ] {
        let info = shown(&files).unwrap();
        let message = info.error.unwrap_or_default();
        assert_eq!(info.origin, origin, "{message}");
        assert!(message.contains(error), "{origin}: {message}");
    }
}

#[test]
fn shows_nothing_when_no_policy_was_chosen() {
    assert_eq!(shown(&[]), None);
    assert_eq!(
        shown(&[(JSON, r#"{ "factory": { "max_workers": 0 } }"#)]),
        None
    );
    // An explicit recipe leaves the default file out.
    let recipe = serde_json::json!({ "factory": { "recipe": default_recipe() } }).to_string();
    assert_eq!(shown(&[(DEFAULT, GOOD), (JSON, &recipe)]), None);
}

#[cfg(unix)]
#[test]
fn a_default_policy_linked_from_outside_the_repository_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(repo.join(".claudette")).unwrap();
    fs::write(dir.path().join("outside.lua"), GOOD).unwrap();
    std::os::unix::fs::symlink(dir.path().join("outside.lua"), repo.join(DEFAULT)).unwrap();
    let info = inspect_repo_lua_workflow(&repo).unwrap();
    assert!(info.error.unwrap().contains("escapes repository root"));
    assert_eq!(info.source, "");
    let config = load_config(&repo).unwrap();
    assert_eq!(
        recipe_for_new_factory(config.as_ref(), &[]).workflow_lua,
        None
    );
}
