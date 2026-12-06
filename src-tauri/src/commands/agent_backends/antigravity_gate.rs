//! The Antigravity gate: its own Settings → Models switch
//! (`antigravity_enabled`), separate from the Agent providers switch
//! (`alternative_backends_enabled`), the same way Codex has
//! `codex_enabled`.
//!
//! Upgrade contract: before this gate existed, Antigravity was visible
//! whenever Agent providers was on. [`seed_antigravity_gate`] writes an
//! explicit value the first time the key is missing, copied from the
//! Agent providers switch, so nobody loses Antigravity on upgrade.
//! Startup detection of `agy` then turns the switch on unless the user
//! opted out (see [`apply_detected_first_class_gates`]).

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};
use claudette::db::Database;

use super::auto_detect::{BackendAutoDetection, backend_auto_detect_disabled};
use super::codex_gate::{
    ALTERNATIVE_BACKENDS_SETTING_KEY, LEGACY_NATIVE_CODEX_SETTING_KEY, NATIVE_CODEX_BACKEND_ID,
    NATIVE_CODEX_SETTING_KEY, promote_first_class_backend_gates,
};
use super::config::canonical_backend_id;

pub(super) const ANTIGRAVITY_BACKEND_ID: &str = "antigravity";
pub(super) const ANTIGRAVITY_SETTING_KEY: &str = "antigravity_enabled";

/// Write `antigravity_enabled` once, when it has never been set, from the
/// Agent providers switch: on unless that switch is explicitly off.
/// Writing an explicit value keeps a later Agent providers toggle from
/// re-seeding it. It never writes the auto-detect opt-out, so detecting
/// `agy` can still turn the switch on for users who had Agent providers off.
pub(super) fn seed_antigravity_gate(db: &Database) -> Result<(), String> {
    if db
        .get_app_setting(ANTIGRAVITY_SETTING_KEY)
        .map_err(|e| e.to_string())?
        .is_some()
    {
        return Ok(());
    }
    let alternative_backends_on = db
        .get_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY)
        .map_err(|e| e.to_string())?
        .as_deref()
        != Some("false");
    db.set_app_setting(
        ANTIGRAVITY_SETTING_KEY,
        if alternative_backends_on {
            "true"
        } else {
            "false"
        },
    )
    .map_err(|e| e.to_string())
}

pub(super) fn antigravity_enabled(db: &Database) -> Result<bool, String> {
    promote_first_class_backend_gates(db)?;
    db.get_app_setting(ANTIGRAVITY_SETTING_KEY)
        .map_err(|e| e.to_string())
        .map(|value| value.as_deref() != Some("false"))
}

pub(super) fn ensure_antigravity_enabled(db: &Database) -> Result<(), String> {
    if antigravity_enabled(db)? {
        Ok(())
    } else {
        Err(
            "Antigravity is disabled. Enable Settings → Models → Antigravity to use Antigravity."
                .to_string(),
        )
    }
}

pub(super) fn is_antigravity_gate_backend_id(id: &str) -> bool {
    id == ANTIGRAVITY_BACKEND_ID
}

pub(super) fn is_antigravity_gate_backend(backend: &AgentBackendConfig) -> bool {
    backend.kind == AgentBackendKind::Antigravity || is_antigravity_gate_backend_id(&backend.id)
}

/// The backends a request may pick from. Antigravity stays in the stored
/// list while its switch is off (so its card config survives saves), but
/// it must not be chosen by model inference: a gated-off Antigravity is
/// left out, the way the Codex gate removes Codex from the list.
pub(super) fn backends_for_request(
    db: &Database,
    backends: Vec<AgentBackendConfig>,
) -> Result<Vec<AgentBackendConfig>, String> {
    if antigravity_enabled(db)? {
        return Ok(backends);
    }
    Ok(backends
        .into_iter()
        .filter(|backend| !is_antigravity_gate_backend(backend))
        .collect())
}

/// [`super::config::resolve_backend_list_default`], except that an
/// Antigravity default resolves to Claude Code while its switch is off.
pub(super) fn resolve_gated_backend_list_default(
    db: &Database,
    backends: &[AgentBackendConfig],
    warnings: &mut Vec<String>,
    stored_default: String,
) -> Result<String, String> {
    if is_antigravity_gate_backend_id(&stored_default) && !antigravity_enabled(db)? {
        return Ok("anthropic".to_string());
    }
    Ok(super::config::resolve_backend_list_default(
        backends,
        warnings,
        stored_default,
    ))
}

fn detected(detections: &[BackendAutoDetection], backend_id: &str) -> bool {
    detections.iter().any(|detection| {
        canonical_backend_id(&detection.backend_id) == backend_id && detection.detected
    })
}

/// Turn on the Codex and Antigravity switches for CLIs found at startup,
/// unless the user opted out of auto-detection for that backend (turning
/// the switch off by hand records the opt-out). Returns whether any
/// switch was written, so the caller can reload the backend list.
pub(super) fn apply_detected_first_class_gates(
    db: &Database,
    detections: &[BackendAutoDetection],
) -> Result<bool, String> {
    let mut changed = false;
    if detected(detections, NATIVE_CODEX_BACKEND_ID)
        && !backend_auto_detect_disabled(db, NATIVE_CODEX_BACKEND_ID)?
    {
        db.set_app_setting(NATIVE_CODEX_SETTING_KEY, "true")
            .map_err(|e| e.to_string())?;
        db.set_app_setting(LEGACY_NATIVE_CODEX_SETTING_KEY, "true")
            .map_err(|e| e.to_string())?;
        changed = true;
    }
    if detected(detections, ANTIGRAVITY_BACKEND_ID)
        && !backend_auto_detect_disabled(db, ANTIGRAVITY_BACKEND_ID)?
    {
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .map_err(|e| e.to_string())?;
        changed = true;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::super::auto_detect::{
        auto_detect_disabled_key, persist_backend_auto_detect_opt_out,
    };
    use super::super::codex_gate::{
        FIRST_CLASS_BACKENDS_PROMOTION_KEY, alternative_backends_enabled,
        ensure_backend_allowed_by_gate, ensure_backend_id_allowed_by_gate,
    };
    use super::super::config::{load_backend_configs, save_backend_configs};
    use super::super::runtime_dispatch::{
        resolve_backend_request_defaults, select_runtime_backend,
    };
    use super::*;

    fn promoted_db() -> Database {
        let db = Database::open_in_memory().expect("test db should open");
        db.set_app_setting(FIRST_CLASS_BACKENDS_PROMOTION_KEY, "true")
            .expect("promotion marker should save");
        db
    }

    fn agy_detected() -> BackendAutoDetection {
        BackendAutoDetection {
            backend_id: ANTIGRAVITY_BACKEND_ID.to_string(),
            detected: true,
            discovered_models: Vec::new(),
            warning: None,
        }
    }

    fn setting(db: &Database, key: &str) -> Option<String> {
        db.get_app_setting(key).expect("setting should read")
    }

    #[test]
    fn upgrade_seeds_antigravity_on_when_agent_providers_was_on() {
        let db = promoted_db();
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "true")
            .expect("setting should save");

        assert!(antigravity_enabled(&db).expect("gate should read"));
        assert_eq!(
            setting(&db, ANTIGRAVITY_SETTING_KEY).as_deref(),
            Some("true")
        );
    }

    #[test]
    fn upgrade_seeds_antigravity_on_when_agent_providers_was_never_written() {
        let db = promoted_db();

        assert!(antigravity_enabled(&db).expect("gate should read"));
        assert_eq!(
            setting(&db, ANTIGRAVITY_SETTING_KEY).as_deref(),
            Some("true")
        );
    }

    #[test]
    fn upgrade_seeds_antigravity_off_when_agent_providers_was_off() {
        let db = promoted_db();
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "false")
            .expect("setting should save");

        assert!(!antigravity_enabled(&db).expect("gate should read"));
        assert_eq!(
            setting(&db, ANTIGRAVITY_SETTING_KEY).as_deref(),
            Some("false")
        );
        // Seeding must not record an opt-out, or detection could never
        // turn Antigravity on for these users.
        assert_eq!(
            setting(&db, &auto_detect_disabled_key(ANTIGRAVITY_BACKEND_ID)),
            None
        );
    }

    #[test]
    fn fresh_install_promotion_seeds_antigravity_on() {
        let db = Database::open_in_memory().expect("test db should open");

        assert!(antigravity_enabled(&db).expect("gate should read"));
        assert_eq!(
            setting(&db, ANTIGRAVITY_SETTING_KEY).as_deref(),
            Some("true")
        );
    }

    #[test]
    fn seeding_never_overwrites_an_existing_choice() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "true")
            .expect("setting should save");

        assert!(!antigravity_enabled(&db).expect("gate should read"));

        // Turning Agent providers off later does not touch Antigravity.
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "false")
            .expect("setting should save");
        assert!(!alternative_backends_enabled(&db).expect("gate should read"));
        assert!(antigravity_enabled(&db).expect("gate should read"));
    }

    #[test]
    fn detection_auto_enables_antigravity() {
        let db = promoted_db();
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "false")
            .expect("setting should save");
        assert!(!antigravity_enabled(&db).expect("gate should read"));

        let changed =
            apply_detected_first_class_gates(&db, &[agy_detected()]).expect("detection applies");

        assert!(changed);
        assert!(antigravity_enabled(&db).expect("gate should read"));
        // Agent providers stays off: Antigravity no longer depends on it.
        assert!(!alternative_backends_enabled(&db).expect("gate should read"));
    }

    #[test]
    fn detection_respects_antigravity_opt_out() {
        let db = promoted_db();
        // Turning the card off by hand records the opt-out, exactly like
        // Codex; the Settings switch writes the same key.
        let mut backend = AgentBackendConfig::builtin_antigravity();
        backend.enabled = false;
        persist_backend_auto_detect_opt_out(&db, &backend).expect("opt-out should save");
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");

        let changed =
            apply_detected_first_class_gates(&db, &[agy_detected()]).expect("detection applies");

        assert!(!changed);
        assert!(!antigravity_enabled(&db).expect("gate should read"));
    }

    #[test]
    fn undetected_agy_leaves_the_switch_alone() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        let mut detection = agy_detected();
        detection.detected = false;

        let changed =
            apply_detected_first_class_gates(&db, &[detection]).expect("detection applies");

        assert!(!changed);
        assert!(!antigravity_enabled(&db).expect("gate should read"));
    }

    #[test]
    fn antigravity_gate_blocks_running_and_saving_when_off() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        let backend = AgentBackendConfig::builtin_antigravity();

        let err = ensure_backend_allowed_by_gate(&db, &backend)
            .expect_err("antigravity should be blocked while its gate is off");
        assert!(err.contains("Antigravity is disabled"));
        assert!(err.contains("Settings → Models → Antigravity"));
        ensure_backend_id_allowed_by_gate(&db, ANTIGRAVITY_BACKEND_ID)
            .expect_err("antigravity id should be blocked while its gate is off");

        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");
        ensure_backend_allowed_by_gate(&db, &backend).expect("gate should allow antigravity");
        ensure_backend_id_allowed_by_gate(&db, ANTIGRAVITY_BACKEND_ID)
            .expect("gate should allow antigravity id");
    }

    #[test]
    fn antigravity_default_resolves_with_agent_providers_off() {
        let db = promoted_db();
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "false")
            .expect("setting should save");
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");
        db.set_app_setting("default_agent_backend", ANTIGRAVITY_BACKEND_ID)
            .expect("default should save");

        let (backend, model) =
            resolve_backend_request_defaults(&db, None, None).expect("defaults should resolve");

        assert_eq!(backend.as_deref(), Some(ANTIGRAVITY_BACKEND_ID));
        assert_eq!(model.as_deref(), Some("gemini-4-neon"));
    }

    #[test]
    fn antigravity_default_falls_back_when_its_switch_is_off() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        db.set_app_setting("default_agent_backend", ANTIGRAVITY_BACKEND_ID)
            .expect("default should save");
        db.set_app_setting("default_model", "gemini-4-neon")
            .expect("default model should save");

        let (backend, model) =
            resolve_backend_request_defaults(&db, None, None).expect("defaults should resolve");

        // The Antigravity model must not leak into the fallback, or model
        // inference would route the run straight back to Antigravity.
        assert_eq!(backend, None);
        assert_eq!(model, None);

        // The send path then resolves the runtime from what it got back.
        let selected = select_runtime_backend(&db, backend.as_deref(), model.as_deref())
            .expect("runtime backend should resolve to Claude");
        assert_eq!(selected.kind, AgentBackendKind::Anthropic);
    }

    #[test]
    fn model_inference_skips_a_switched_off_antigravity() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        let mut backends = load_backend_configs(&db).expect("backends should load");
        backends
            .iter_mut()
            .find(|backend| backend.id == ANTIGRAVITY_BACKEND_ID)
            .expect("antigravity stays listed")
            .enabled = true;
        save_backend_configs(&db, &backends).expect("backends should save");

        for requested in [None, Some("anthropic")] {
            let selected = select_runtime_backend(&db, requested, Some("gemini-4-neon"))
                .expect("runtime backend should resolve");
            assert_eq!(selected.kind, AgentBackendKind::Anthropic);
        }
        let err = select_runtime_backend(&db, Some(ANTIGRAVITY_BACKEND_ID), Some("gemini-4-neon"))
            .expect_err("an explicit Antigravity request is blocked");
        assert!(err.contains("Antigravity is disabled"));

        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");
        let selected = select_runtime_backend(&db, None, Some("gemini-4-neon"))
            .expect("runtime backend should resolve");
        assert_eq!(selected.id, ANTIGRAVITY_BACKEND_ID);
    }

    #[test]
    fn list_default_is_claude_while_antigravity_is_off() {
        let db = promoted_db();
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "false")
            .expect("setting should save");
        let backends = load_backend_configs(&db).expect("backends should load");
        let mut warnings = Vec::new();

        let resolved = resolve_gated_backend_list_default(
            &db,
            &backends,
            &mut warnings,
            ANTIGRAVITY_BACKEND_ID.to_string(),
        )
        .expect("default should resolve");
        assert_eq!(resolved, "anthropic");
        assert!(warnings.is_empty());

        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");
        let resolved = resolve_gated_backend_list_default(
            &db,
            &backends,
            &mut warnings,
            ANTIGRAVITY_BACKEND_ID.to_string(),
        )
        .expect("default should resolve");
        assert_eq!(resolved, ANTIGRAVITY_BACKEND_ID);
    }

    #[test]
    fn antigravity_runs_with_agent_providers_off() {
        let db = promoted_db();
        db.set_app_setting(ALTERNATIVE_BACKENDS_SETTING_KEY, "false")
            .expect("setting should save");
        db.set_app_setting(ANTIGRAVITY_SETTING_KEY, "true")
            .expect("setting should save");

        ensure_backend_allowed_by_gate(&db, &AgentBackendConfig::builtin_antigravity())
            .expect("antigravity follows its own switch");
        assert!(super::super::codex_gate::is_always_on_alt_backend(
            AgentBackendKind::Antigravity
        ));
    }
}
