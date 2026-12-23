//! One-shot rewrites of settings an earlier release stored, run before the
//! shell reads them. Ports of `codex_gate.rs`, `config.rs`
//! (`purge_retired_backend_settings`), `antigravity_gate.rs` and `main.rs`
//! (`migrate_legacy_env_provider_trust`) from the desktop app. Every step is
//! idempotent.

use std::collections::HashSet;
use std::path::Path;

use claudette::db::Database;
use serde_json::Value;

use super::settings::agents::backends::{SETTINGS_KEY, auto_detect_disabled_key, is_retired_entry};

const DEFAULT_BACKEND: &str = "default_agent_backend";
const PROMOTED: &str = "agent_backends_first_class_promoted";
const RETIRED_IDS: &[&str] = &["pi", "lm-studio"];

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(db_path: &Path) {
    let db = match Database::open(db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(target: "claudette::migration", error = %e, "cannot open db");
            return;
        }
    };
    for (step, result) in [
        ("retired backends", purge_retired_backends(&db)),
        ("provider switches", promote_backend_gates(&db)),
        ("env provider trust", migrate_env_trust(&db)),
    ] {
        if let Err(e) = result {
            tracing::warn!(target: "claudette::migration", step, error = %e, "will retry next launch");
        }
    }
}

/// Drop the Pi and LM Studio cards and the settings that still name them. An
/// unreadable blob is left alone: it may hold a custom backend with that id.
fn purge_retired_backends(db: &Database) -> Result {
    let mut live = HashSet::new();
    if let Some(raw) = db.get_app_setting(SETTINGS_KEY)? {
        let Ok(mut stored) = serde_json::from_str::<Vec<Value>>(&raw) else {
            return Ok(());
        };
        let before = stored.len();
        stored.retain(|e| !is_retired_entry(e));
        if stored.len() != before {
            db.set_app_setting(SETTINGS_KEY, &serde_json::to_string(&stored)?)?;
        }
        live = stored
            .iter()
            .filter_map(|e| e.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();
    }
    let default = db.get_app_setting(DEFAULT_BACKEND)?;
    for id in RETIRED_IDS.iter().filter(|id| !live.contains(**id)) {
        if default.as_deref() == Some(id) {
            db.delete_app_setting(DEFAULT_BACKEND)?;
        }
        db.delete_app_setting(&auto_detect_disabled_key(id))?;
    }
    Ok(())
}

fn is_legacy_codex(id: &str) -> bool {
    matches!(id, "experimental-codex" | "codex-subscription")
}

/// Legacy Codex ids become `codex`; the first launch turns the Codex and
/// Agent providers switches on; `antigravity_enabled` is seeded once.
fn promote_backend_gates(db: &Database) -> Result {
    if db
        .get_app_setting(DEFAULT_BACKEND)?
        .is_some_and(|v| is_legacy_codex(&v))
    {
        db.set_app_setting(DEFAULT_BACKEND, "codex")?;
    }
    for (key, value) in db.list_app_settings_with_prefix("model_provider:")? {
        if is_legacy_codex(&value) {
            db.set_app_setting(&key, "codex")?;
        }
    }
    if db.get_app_setting(PROMOTED)?.as_deref() != Some("true") {
        for key in [
            "alternative_backends_enabled",
            "codex_enabled",
            "experimental_codex_enabled",
            PROMOTED,
        ] {
            db.set_app_setting(key, "true")?;
        }
    }
    if db.get_app_setting("antigravity_enabled")?.is_none() {
        let providers = db.get_app_setting("alternative_backends_enabled")?;
        let on = providers.as_deref() != Some("false");
        db.set_app_setting("antigravity_enabled", if on { "true" } else { "false" })?;
    }
    Ok(())
}

/// The global direnv / mise trust toggles are gone. A mise opt-in becomes
/// per-repository trust; direnv trust is per `.envrc` digest, so its key is
/// only deleted.
fn migrate_env_trust(db: &Database) -> Result {
    const MISE: &str = "plugin:env-mise:setting:auto_trust";
    if let Some(value) = db.get_app_setting(MISE)? {
        if value.trim() == "true" {
            for repo in db.list_repositories()? {
                let key = format!("repo:{}:plugin:env-mise:setting:repo_trust", repo.id);
                db.set_app_setting(&key, "\"allow\"")?;
            }
        }
        db.delete_app_setting(MISE)?;
    }
    db.delete_app_setting("plugin:env-direnv:setting:auto_allow")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("claudette.db")).unwrap();
        (dir, db)
    }

    fn get(db: &Database, key: &str) -> Option<String> {
        db.get_app_setting(key).unwrap()
    }

    fn launch(dir: &tempfile::TempDir) {
        run(&dir.path().join("claudette.db"));
    }

    #[test]
    fn legacy_and_retired_backend_ids_are_rewritten() {
        let (dir, db) = fixture();
        db.set_app_setting(DEFAULT_BACKEND, "pi").unwrap();
        db.set_app_setting("model_provider:a", "codex-subscription")
            .unwrap();
        db.set_app_setting("model_provider:b", "experimental-codex")
            .unwrap();
        let raw = r#"[{"id":"pi","kind":"pi_sdk"},{"id":"later","kind":"from_the_future"}]"#;
        db.set_app_setting(SETTINGS_KEY, raw).unwrap();
        launch(&dir);
        assert_eq!(get(&db, DEFAULT_BACKEND), None);
        assert_eq!(get(&db, "model_provider:a").as_deref(), Some("codex"));
        assert_eq!(get(&db, "model_provider:b").as_deref(), Some("codex"));
        let kept = get(&db, SETTINGS_KEY).unwrap();
        assert!(kept.contains("from_the_future") && !kept.contains("pi_sdk"));
    }

    #[test]
    fn an_unreadable_blob_and_a_custom_backend_keep_their_default() {
        let (dir, db) = fixture();
        db.set_app_setting(DEFAULT_BACKEND, "pi").unwrap();
        for raw in ["{bad", r#"[{"id":"pi","kind":"openai_api"}]"#] {
            db.set_app_setting(SETTINGS_KEY, raw).unwrap();
            launch(&dir);
            assert_eq!(get(&db, DEFAULT_BACKEND).as_deref(), Some("pi"));
        }
    }

    #[test]
    fn switches_are_promoted_once() {
        let (dir, db) = fixture();
        db.set_app_setting("codex_enabled", "false").unwrap();
        launch(&dir);
        assert_eq!(get(&db, "codex_enabled").as_deref(), Some("true"));
        assert_eq!(get(&db, "antigravity_enabled").as_deref(), Some("true"));
        db.set_app_setting("codex_enabled", "false").unwrap();
        launch(&dir);
        assert_eq!(get(&db, "codex_enabled").as_deref(), Some("false"));
    }

    #[test]
    fn antigravity_follows_an_off_providers_switch() {
        let (dir, db) = fixture();
        db.set_app_setting(PROMOTED, "true").unwrap();
        db.set_app_setting("alternative_backends_enabled", "false")
            .unwrap();
        launch(&dir);
        assert_eq!(get(&db, "antigravity_enabled").as_deref(), Some("false"));
    }

    #[test]
    fn a_global_mise_opt_in_becomes_per_repository_trust() {
        let (dir, db) = fixture();
        db.insert_repository(&crate::state::tests_support::repository("r"))
            .unwrap();
        db.set_app_setting("plugin:env-mise:setting:auto_trust", "true")
            .unwrap();
        db.set_app_setting("plugin:env-direnv:setting:auto_allow", "true")
            .unwrap();
        launch(&dir);
        let trust = get(&db, "repo:r:plugin:env-mise:setting:repo_trust");
        assert_eq!(trust.as_deref(), Some("\"allow\""));
        assert_eq!(get(&db, "plugin:env-mise:setting:auto_trust"), None);
        assert_eq!(get(&db, "plugin:env-direnv:setting:auto_allow"), None);
        assert_eq!(
            get(&db, "repo:r:plugin:env-direnv:setting:repo_trust"),
            None
        );
    }
}
