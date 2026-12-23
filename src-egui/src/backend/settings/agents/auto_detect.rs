//! Local provider discovery at the first successful hydration. Never read
//! credentials, spawn a login, or hold a database lock across a probe.
use std::time::Duration;

use claudette::agent_backend::{
    AgentBackendConfig as Config, AgentBackendKind as Kind, AgentBackendModel as Model,
};
use claudette::db::Database;
use tokio::time::timeout;

use super::{backends, discovery};
use crate::backend::{Worker, with_db};

const PROBE: Duration = Duration::from_millis(900);

fn candidates(db: &Database) -> Result<Vec<Config>, String> {
    let list = backends::load(db, &|_| false)?;
    // Tolerant reads keep unknown rows. A broken document must remain
    // recoverable instead of being replaced by detected defaults.
    if !list.warnings.is_empty() {
        return Ok(vec![]);
    }
    let gates = backends::gates(db);
    let mut out = vec![];
    for backend in list.backends {
        if !matches!(
            (backend.id.as_str(), backend.kind),
            ("codex", Kind::CodexNative)
                | ("ollama", Kind::Ollama)
                | ("antigravity", Kind::Antigravity)
        ) || !gates.allows(&backend)
        {
            continue;
        }
        if db
            .get_app_setting(&backends::auto_detect_disabled_key(&backend.id))
            .map_err(|e| e.to_string())?
            .as_deref()
            != Some("true")
        {
            out.push(backend);
        }
    }
    Ok(out)
}

fn local_tags(base: &str) -> Option<reqwest::Url> {
    let url = reqwest::Url::parse(&format!("{}/api/tags", base.trim_end_matches('/'))).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match url.host_str()? {
        "localhost" | "127.0.0.1" | "[::1]" => Some(url),
        _ => None,
    }
}

async fn ollama(b: &Config) -> Option<Vec<Model>> {
    let url = local_tags(b.base_url.as_deref().unwrap_or("http://localhost:11434"))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(PROBE)
        .build()
        .ok()?;
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let payload: serde_json::Value = response.json().await.ok()?;
    payload.get("models")?.as_array()?;
    Some(discovery::models_from_ollama_tags(
        &payload,
        b.context_window_default,
    ))
}

async fn installed(kind: Kind) -> bool {
    let mut cmd = match kind {
        Kind::CodexNative => discovery::codex_command().await,
        Kind::Antigravity => discovery::agy_cli_command(claudette::agent::resolve_agy_path().await),
        _ => return false,
    };
    cmd.kill_on_drop(true)
        .arg("--version")
        .output()
        .await
        .is_ok_and(|out| out.status.success())
}

fn fallback(b: &Config) -> Vec<Model> {
    if !b.discovered_models.is_empty() {
        return vec![];
    }
    let mut models = if !b.manual_models.is_empty() {
        b.manual_models.clone()
    } else {
        match b.kind {
            Kind::CodexNative => Config::builtin_codex_native().manual_models,
            Kind::Antigravity => Config::builtin_antigravity().manual_models,
            _ => vec![],
        }
    };
    for m in &mut models {
        m.discovered = true;
        if m.label.trim().is_empty() {
            m.label = m.id.clone();
        }
        if m.context_window_tokens == 0 {
            m.context_window_tokens = b.context_window_default;
        }
    }
    models
}

struct Detection {
    before: Config,
    found: Vec<Model>,
}

async fn probe(b: Config) -> Option<Detection> {
    let found = if b.kind == Kind::Ollama {
        timeout(PROBE, ollama(&b)).await.ok()??
    } else {
        if !timeout(PROBE, installed(b.kind)).await.unwrap_or(false) {
            return None;
        }
        let live = if b.kind == Kind::CodexNative {
            timeout(PROBE, discovery::discover_codex_models()).await
        } else {
            timeout(
                Duration::from_secs(5),
                discovery::discover_antigravity_models(&b),
            )
            .await
        };
        match live {
            Ok(Ok(models)) if !models.is_empty() => models,
            _ => fallback(&b),
        }
    };
    Some(Detection { before: b, found })
}

/// Re-read the opt-outs and compare each probed card in one short
/// transaction. A manual edit that raced a slow CLI takes precedence.
fn apply(db: &Database, results: Vec<Detection>) -> Result<bool, String> {
    db.in_transaction(|db| -> Result<bool, Box<dyn std::error::Error>> {
        let allowed = candidates(db)?;
        let mut list = backends::load(db, &|_| false)?.backends;
        let mut changed = false;
        for Detection { before, found } in results {
            if !allowed.iter().any(|b| b.id == before.id) {
                continue;
            }
            let Some(b) = list.iter_mut().find(|b| b.id == before.id) else {
                continue;
            };
            let original = serde_json::to_vec(&before)?;
            if serde_json::to_vec(b)? != original {
                continue;
            }
            b.enabled = true;
            if !found.is_empty() {
                discovery::apply_discovered_models(b, found);
            }
            changed |= serde_json::to_vec(b)? != original;
        }
        if changed {
            backends::save_all(db, &list)?;
        }
        Ok(changed)
    })
    .map_err(|e| e.to_string())
}

/// The switches an installed CLI may turn back on, with the settings to write
/// (`apply_detected_first_class_gates`). Turning one off by hand records the
/// opt-out, which keeps it off.
const SWITCHES: [(Kind, &str, &[&str]); 2] = [
    (
        Kind::CodexNative,
        "codex",
        &["codex_enabled", "experimental_codex_enabled"],
    ),
    (Kind::Antigravity, "antigravity", &["antigravity_enabled"]),
];

type Switch = (Kind, &'static [&'static str]);

fn switched_off(db: &Database) -> Result<Vec<Switch>, String> {
    let mut out = Vec::new();
    for (kind, id, keys) in SWITCHES {
        let get = |k: &str| db.get_app_setting(k).map_err(|e| e.to_string());
        let gates = backends::gates(db);
        let on = if kind == Kind::CodexNative {
            gates.codex
        } else {
            gates.antigravity
        };
        let opted_out = get(&backends::auto_detect_disabled_key(id))?.as_deref() == Some("true");
        if !on && !opted_out {
            out.push((kind, keys));
        }
    }
    Ok(out)
}

/// Returns the keys written, for the shell's copy of the settings.
fn switch_on(db: &Database, found: &[Kind]) -> Result<Vec<&'static str>, String> {
    let mut written = Vec::new();
    // Read the opt-outs again: the user may have acted during the probe.
    for (kind, keys) in switched_off(db)? {
        if found.contains(&kind) {
            for key in keys {
                db.set_app_setting(key, "true").map_err(|e| e.to_string())?;
                written.push(*key);
            }
        }
    }
    Ok(written)
}

async fn detect_switches(w: &Worker) -> Result<(), String> {
    let mut found = Vec::new();
    for (kind, _) in with_db(w, switched_off).await? {
        if timeout(PROBE, installed(kind)).await.unwrap_or(false) {
            found.push(kind);
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    let written = with_db(w, move |db| switch_on(db, &found)).await?;
    if !written.is_empty() {
        super::refresh_backends(w).await;
        super::emit(w, super::Update::SwitchedOn(written));
    }
    Ok(())
}

async fn detect(w: &Worker) -> Result<bool, String> {
    detect_switches(w).await?;
    let requests = with_db(w, candidates).await?;
    let mut tasks = tokio::task::JoinSet::new();
    for b in requests {
        tasks.spawn(probe(b));
    }
    let mut results = Vec::new();
    while let Some(next) = tasks.join_next().await {
        if let Ok(Some(result)) = next {
            results.push(result);
        }
    }
    if results.is_empty() {
        return Ok(false);
    }
    with_db(w, move |db| apply(db, results)).await
}

pub async fn refresh(w: &Worker) {
    match detect(w).await {
        Ok(true) => {
            super::refresh_backends(w).await;
            super::emit(w, super::Update::Detected);
        }
        Ok(false) => {}
        Err(e) => {
            tracing::warn!(target:"claudette::egui", error=%e,"local provider detection failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::fake_http::{json, serve};
    fn fixture() -> (tempfile::TempDir, Database) {
        let d = tempfile::tempdir().unwrap();
        let db = Database::open(&d.path().join("scratch.sqlite")).unwrap();
        (d, db)
    }

    #[tokio::test]
    async fn auto_detection_restores_local_models_without_overwriting_later_user_changes() {
        let (_d, db) = fixture();
        let srv = serve(vec![(
            "GET /api/tags",
            json(200, r#"{"models":[{"name":"quartz:mini"}]}"#),
        )])
        .await;
        let mut b = Config::builtin_ollama();
        b.base_url = Some(srv.base);
        backends::save_all(&db, &[b.clone()]).unwrap();
        let detection = probe(b).await.unwrap();
        assert!(apply(&db, vec![detection]).unwrap());
        let selected = candidates(&db)
            .unwrap()
            .into_iter()
            .find(|b| b.id == "ollama")
            .unwrap();
        assert!(selected.enabled);
        assert_eq!(selected.default_model.as_deref(), Some("quartz:mini"));
        assert_eq!(selected.discovered_models.len(), 1);
        let again = || Detection {
            before: selected.clone(),
            found: selected.discovered_models.clone(),
        };
        assert!(!apply(&db, vec![again()]).unwrap());

        let mut edited = selected.clone();
        edited.base_url = Some("http://example.invalid".into());
        backends::save(&db, edited.clone(), &|_| false).unwrap();
        let late = || Detection {
            before: selected.clone(),
            found: Config::builtin_codex_native().manual_models,
        };
        assert!(!apply(&db, vec![late()]).unwrap());
        let saved = candidates(&db)
            .unwrap()
            .into_iter()
            .find(|b| b.id == "ollama")
            .unwrap();
        assert_eq!(saved.base_url, edited.base_url);
        assert_eq!(saved.discovered_models[0].id, "quartz:mini");
        assert!(probe(edited).await.is_none());
    }

    #[test]
    fn auto_detection_obeys_gates_opt_out_and_preserves_bad_json() {
        let (_d, db) = fixture();
        let all = candidates(&db).unwrap();
        assert_eq!(all.len(), 3);
        db.set_app_setting("codex_enabled", "false").unwrap();
        db.set_app_setting("antigravity_enabled", "false").unwrap();
        db.set_app_setting(&backends::auto_detect_disabled_key("ollama"), "true")
            .unwrap();
        assert!(candidates(&db).unwrap().is_empty());
        let results = all
            .into_iter()
            .map(|before| Detection {
                before,
                found: vec![],
            })
            .collect();
        assert!(!apply(&db, results).unwrap());
        assert!(
            db.get_app_setting(backends::SETTINGS_KEY)
                .unwrap()
                .is_none()
        );
        db.delete_app_setting("codex_enabled").unwrap();
        db.set_app_setting(backends::SETTINGS_KEY, "{bad").unwrap();
        assert!(candidates(&db).unwrap().is_empty());
        assert!(
            !apply(
                &db,
                vec![Detection {
                    before: Config::builtin_codex_native(),
                    found: vec![]
                }]
            )
            .unwrap()
        );
        assert_eq!(
            db.get_app_setting(backends::SETTINGS_KEY)
                .unwrap()
                .as_deref(),
            Some("{bad")
        );
    }

    #[test]
    fn a_detected_cli_turns_its_switch_on_unless_opted_out() {
        let (_d, db) = fixture();
        db.set_app_setting("codex_enabled", "false").unwrap();
        db.set_app_setting("antigravity_enabled", "false").unwrap();
        db.set_app_setting(&backends::auto_detect_disabled_key("codex"), "true")
            .unwrap();
        let written = switch_on(&db, &[Kind::CodexNative, Kind::Antigravity]).unwrap();
        assert_eq!(written, ["antigravity_enabled"]);
        let gates = backends::gates(&db);
        assert!(gates.antigravity && !gates.codex);
    }

    #[test]
    fn auto_detection_only_uses_loopback_and_keeps_offline_cli_catalogs() {
        for url in [
            "http://localhost:11434",
            "http://127.0.0.1:7744/",
            "http://[::1]",
        ] {
            assert_eq!(local_tags(url).unwrap().path(), "/api/tags");
        }
        for url in [
            "http://localhost.example",
            "http://localhost@example.org",
            "http://192.168.0.1",
            "http://user@localhost",
            "file:///tmp/data",
            "http://localhost#1",
        ] {
            assert!(local_tags(url).is_none(), "{url}");
        }
        for mut b in [
            Config::builtin_codex_native(),
            Config::builtin_antigravity(),
        ] {
            let models = fallback(&b);
            assert!(!models.is_empty());
            assert!(
                models
                    .iter()
                    .all(|m| m.discovered && m.context_window_tokens > 0)
            );
            b.discovered_models = models;
            assert!(fallback(&b).is_empty());
        }
    }
}
