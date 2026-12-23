//! Locale parity, as the vitest locale tests hold it: the factory namespaces
//! carry exactly the English keys and placeholders in every language. No
//! namespace may use a placeholder English doesn't fill.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn locales() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    root.join("assets/ui/locales")
}

fn flatten(value: &Value, prefix: &str, out: &mut BTreeMap<String, String>) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                flatten(value, &format!("{prefix}{key}."), out);
            }
        }
        value => {
            let text = value.as_str().unwrap_or_default();
            out.insert(prefix.trim_end_matches('.').to_owned(), text.to_owned());
        }
    }
}

/// `namespace -> key -> text` for one language.
fn load(dir: &Path) -> BTreeMap<String, BTreeMap<String, String>> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .map(|path| {
            let json = std::fs::read_to_string(&path).unwrap();
            let json: Value =
                serde_json::from_str(&json).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mut keys = BTreeMap::new();
            flatten(&json, "", &mut keys);
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, keys)
        })
        .collect()
}

/// The `{{name}}` slots, sorted, repeats kept.
fn placeholders(text: &str) -> Vec<&str> {
    let mut slots: Vec<_> = text
        .split("{{")
        .skip(1)
        .filter_map(|rest| rest.split_once("}}"))
        .map(|(name, _)| name.trim())
        .collect();
    slots.sort_unstable();
    slots
}

#[test]
fn every_language_matches_the_english_keys_and_placeholders() {
    let root = locales();
    let english = load(&root.join("en"));
    let mut problems = Vec::new();
    let mut languages = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() || dir.ends_with("en") {
            continue;
        }
        languages += 1;
        let other = load(&dir);
        let language = dir.file_name().unwrap().to_string_lossy();
        for (namespace, base) in &english {
            // The factory namespaces are complete; elsewhere a missing key
            // falls back to English.
            let complete = namespace.starts_with("factory");
            let Some(theirs) = other.get(namespace) else {
                if complete {
                    problems.push(format!("{language}/{namespace}: missing"));
                }
                continue;
            };
            for (key, text) in base {
                let at = format!("{language}/{namespace} {key}");
                match theirs.get(key) {
                    None if complete => problems.push(format!("{at}: missing")),
                    None => {}
                    Some(t) if complete && t.trim().is_empty() => {
                        problems.push(format!("{at}: empty"));
                    }
                    Some(t) if placeholders(t) != placeholders(text) => {
                        problems.push(format!("{at}: placeholders differ"));
                    }
                    Some(_) => {}
                }
            }
            if complete {
                for key in theirs.keys().filter(|k| !base.contains_key(*k)) {
                    problems.push(format!("{language}/{namespace} {key}: not in English"));
                }
            }
        }
    }
    assert!(languages >= 6, "found {languages} languages");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn factory_counted_strings_have_both_plural_forms() {
    let root = locales();
    for (namespace, keys) in load(&root.join("en")) {
        if !namespace.starts_with("factory") {
            continue;
        }
        for key in keys.keys() {
            for (form, pair) in [("_one", "_other"), ("_other", "_one")] {
                if let Some(stem) = key.strip_suffix(form) {
                    assert!(
                        keys.contains_key(&format!("{stem}{pair}")),
                        "{namespace} {key} has no {pair}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_oversight_namespaces_have_an_english_title() {
    let english = load(&locales().join("en"));
    for name in ["Overview", "Detail", "Portfolio", "Start", "Loop"] {
        let file = format!("factory{name}.json");
        let title = english[&file].get("title").expect("title");
        assert!(!title.trim().is_empty(), "{file}");
    }
}

/// The recipe editor has no counted strings, so no plural forms to check.
#[test]
fn the_recipe_namespace_has_no_counted_strings() {
    let english = load(&locales().join("en"));
    let counted: Vec<_> = english["factoryRecipe.json"]
        .iter()
        .filter(|(key, text)| {
            key.ends_with("_one") || key.ends_with("_other") || text.contains("{{count}}")
        })
        .collect();
    assert!(counted.is_empty(), "{counted:?}");
}

#[test]
fn french_documents_and_settings_doc_keys_are_complete() {
    let root = locales();
    let en = load(&root.join("en"));
    let fr = load(&root.join("fr"));

    let en_docs = &en["documents.json"];
    let fr_docs = fr
        .get("documents.json")
        .expect("fr/documents.json must exist");
    let mut problems = Vec::new();
    for (key, text) in en_docs {
        match fr_docs.get(key) {
            None => problems.push(format!("fr/documents.json {key}: missing")),
            Some(t) if t.trim().is_empty() => {
                problems.push(format!("fr/documents.json {key}: empty"))
            }
            Some(t) if placeholders(t) != placeholders(text) => {
                problems.push(format!("fr/documents.json {key}: placeholders differ"))
            }
            Some(_) => {}
        }
    }
    for key in fr_docs.keys() {
        // French CLDR defines `_many` alongside `_one`/`_other`; allow those
        // when the matching `_other` stem exists in English.
        let allowed_many = key
            .strip_suffix("_many")
            .is_some_and(|stem| en_docs.contains_key(&format!("{stem}_other")));
        if !en_docs.contains_key(key) && !allowed_many {
            problems.push(format!("fr/documents.json {key}: not in English"));
        }
    }

    let en_set = &en["settings.json"];
    let fr_set = &fr["settings.json"];
    for (key, text) in en_set {
        if key != "nav_documents" && !key.starts_with("documents_") {
            continue;
        }
        match fr_set.get(key) {
            None => problems.push(format!("fr/settings.json {key}: missing")),
            Some(t) if t.trim().is_empty() => {
                problems.push(format!("fr/settings.json {key}: empty"))
            }
            Some(t) if placeholders(t) != placeholders(text) => {
                problems.push(format!("fr/settings.json {key}: placeholders differ"))
            }
            Some(_) => {}
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn dashboard_metric_detail_keys_are_complete_in_every_language() {
    let root = locales();
    let en = load(&root.join("en"));
    let en_dash = &en["dashboard.json"];
    let required: Vec<_> = en_dash
        .iter()
        .filter(|(k, _)| *k == "range_all" || k.starts_with("detail_") || k.starts_with("metric_"))
        .collect();
    assert!(!required.is_empty());

    let mut problems = Vec::new();
    for entry in std::fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.is_dir() || dir.ends_with("en") {
            continue;
        }
        let lang = dir.file_name().unwrap().to_string_lossy();
        let other = load(&dir);
        let Some(dash) = other.get("dashboard.json") else {
            problems.push(format!("{lang}/dashboard.json: missing"));
            continue;
        };
        for (key, text) in &required {
            match dash.get(*key) {
                None => problems.push(format!("{lang}/dashboard.json {key}: missing")),
                Some(t) if t.trim().is_empty() => {
                    problems.push(format!("{lang}/dashboard.json {key}: empty"))
                }
                Some(t) if placeholders(t) != placeholders(text) => {
                    problems.push(format!("{lang}/dashboard.json {key}: placeholders differ"))
                }
                Some(_) => {}
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
