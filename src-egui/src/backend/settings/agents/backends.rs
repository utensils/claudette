//! Agent backend cards (Settings › Models and providers): load, save and
//! delete the `agent_backends_config` blob.
//!
//! The persistence rules the settings page needs live here: the
//! tolerant loader (unknown kinds kept as passthrough), `normalize_backend`,
//! the gate checks, the auto-detect opt-out key, the automatic endpoint
//! label, and `save_backend_configs` (which splices unknown and gated-off
//! Codex entries back in so an older build never destroys them).
//!
//! Keychain access (`has_secret`, secret deletion) is injected by the
//! caller so tests never touch the user's secure storage.

use std::collections::HashSet;

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};
use claudette::db::Database;
use serde_json::Value;

use crate::backend::BackendGates;

/// `config::SETTINGS_KEY`.
pub const SETTINGS_KEY: &str = "agent_backends_config";
/// `config::SECRET_BUCKET`.
pub const SECRET_BUCKET: &str = "agentBackendSecrets";
/// `auto_detect::AUTO_DETECT_DISABLED_PREFIX`.
pub const AUTO_DETECT_DISABLED_PREFIX: &str = "agent_backend_auto_detect_disabled:";
/// `endpoint_label::DEFAULT_OPENAI_API_LABEL`.
pub const DEFAULT_OPENAI_API_LABEL: &str = "OpenAI API";

const NATIVE_CODEX: &str = "codex";
const LEGACY_NATIVE_CODEX: &str = "experimental-codex";
const LEGACY_CODEX_SUBSCRIPTION: &str = "codex-subscription";
const RETIRED_KINDS: &[&str] = &["pi_sdk", "lm_studio"];

/// Built-ins that can be switched off but never deleted (`delete_agent_backend`).
pub const BUILTIN_IDS: &[&str] = &[
    "anthropic",
    "ollama",
    "openai-api",
    "codex-subscription",
    "codex",
    "experimental-codex",
    "antigravity",
];

#[derive(Debug, Clone, Default)]
pub struct BackendList {
    pub backends: Vec<AgentBackendConfig>,
    pub warnings: Vec<String>,
}

/// `auto_detect_disabled_key`.
pub fn auto_detect_disabled_key(backend_id: &str) -> String {
    let id = match backend_id {
        LEGACY_NATIVE_CODEX | LEGACY_CODEX_SUBSCRIPTION => NATIVE_CODEX,
        other => other,
    };
    format!("{AUTO_DETECT_DISABLED_PREFIX}{id}")
}

fn is_codex_gate_id(id: &str) -> bool {
    matches!(
        id,
        LEGACY_CODEX_SUBSCRIPTION | LEGACY_NATIVE_CODEX | NATIVE_CODEX
    )
}

pub(crate) fn is_retired_entry(entry: &Value) -> bool {
    entry
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|k| RETIRED_KINDS.contains(&k))
}

pub(super) fn gates(db: &Database) -> BackendGates {
    BackendGates::from_settings(|k| db.get_app_setting(k).ok().flatten())
}

pub(in crate::backend) fn hidden_by_gate(native_codex: bool, id: &str) -> bool {
    id == LEGACY_CODEX_SUBSCRIPTION
        || (!native_codex && matches!(id, LEGACY_NATIVE_CODEX | NATIVE_CODEX))
}

pub(in crate::backend) fn defaults(native_codex: bool) -> Vec<AgentBackendConfig> {
    let mut backends = vec![
        AgentBackendConfig::builtin_anthropic(),
        AgentBackendConfig::builtin_ollama(),
        AgentBackendConfig::builtin_openai_api(),
    ];
    if native_codex {
        backends.push(AgentBackendConfig::builtin_codex_native());
    }
    backends.push(AgentBackendConfig::builtin_antigravity());
    backends
}

/// Host and port of an absolute URL (`scheme://[user@]host[:port]/…`);
/// `None` when it has no scheme or host, as `reqwest::Url::parse` fails.
pub fn url_host_port(url: &str) -> Option<(String, Option<u16>)> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || p.is_empty() => {
            (h, p.parse::<u16>().ok().filter(|_| !p.is_empty()))
        }
        _ => (authority, None),
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    (!host.is_empty()).then_some((host, port))
}

/// `discovery::is_official_openai_base`.
pub fn is_official_openai_base(base_url: Option<&str>) -> bool {
    let Some(base) = base_url.map(str::trim).filter(|b| !b.is_empty()) else {
        return true;
    };
    url_host_port(base).is_some_and(|(host, _)| host == "api.openai.com")
}

/// `endpoint_label::endpoint_label`: the name an endpoint gets from its host.
pub fn endpoint_label(base_url: Option<&str>) -> String {
    if is_official_openai_base(base_url) {
        return DEFAULT_OPENAI_API_LABEL.to_string();
    }
    let Some((host, port)) = base_url.and_then(url_host_port) else {
        return DEFAULT_OPENAI_API_LABEL.to_string();
    };
    let name = host
        .strip_prefix("api.")
        .or_else(|| host.strip_prefix("www."))
        .filter(|rest| rest.contains('.'))
        .unwrap_or(&host)
        .to_string();
    match port {
        Some(p) => format!("{name}:{p}"),
        None => name,
    }
}

/// `config::normalize_backend` (with `endpoint_label::apply_automatic_label`).
pub fn normalize_backend(mut b: AgentBackendConfig) -> AgentBackendConfig {
    let original = b.id.clone();
    if b.id == LEGACY_NATIVE_CODEX {
        b.id = NATIVE_CODEX.to_string();
    }
    if b.id == NATIVE_CODEX && (original != b.id || b.label == "Experimental Codex") {
        b.label = "Codex".to_string();
    }
    if b.label.trim().is_empty() {
        b.label = b.id.clone();
    }
    if b.kind == AgentBackendKind::OpenAiApi && b.label == DEFAULT_OPENAI_API_LABEL {
        b.label = endpoint_label(b.base_url.as_deref());
    }
    if b.context_window_default == 0 {
        b.context_window_default = 64_000;
    }
    if matches!(
        b.kind,
        AgentBackendKind::Ollama
            | AgentBackendKind::OpenAiApi
            | AgentBackendKind::CodexSubscription
            | AgentBackendKind::CodexNative
            | AgentBackendKind::Antigravity
            | AgentBackendKind::CustomAcp
    ) {
        b.model_discovery = true;
    }
    if let Some(cmd) = b.command.as_deref() {
        let trimmed = cmd.trim();
        b.command = (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    b.args.retain(|a| !a.trim().is_empty());
    let ctx = b.context_window_default;
    for m in b
        .manual_models
        .iter_mut()
        .chain(b.discovered_models.iter_mut())
    {
        if m.label.trim().is_empty() {
            m.label = m.id.clone();
        }
        if m.context_window_tokens == 0 {
            m.context_window_tokens = ctx;
        }
    }
    if b.kind == AgentBackendKind::CodexSubscription {
        b.manual_models.clear();
    }
    b
}

/// Read-only load: gate promotion is not run; missing gate keys read as on,
/// the post-promotion state, like [`BackendGates::from_settings`].
pub fn load(db: &Database, has_secret: &dyn Fn(&str) -> bool) -> Result<BackendList, String> {
    let native_codex = gates(db).codex;
    let mut backends = defaults(native_codex);
    let mut warnings = Vec::new();
    if let Some(raw) = db
        .get_app_setting(SETTINGS_KEY)
        .map_err(|e| e.to_string())?
    {
        match serde_json::from_str::<Vec<Value>>(&raw) {
            Ok(entries) => {
                for entry in entries {
                    match serde_json::from_value::<AgentBackendConfig>(entry.clone()) {
                        Ok(saved) => {
                            let saved = normalize_backend(saved);
                            if hidden_by_gate(native_codex, &saved.id) {
                                continue;
                            }
                            match backends.iter_mut().find(|b| b.id == saved.id) {
                                Some(slot) => *slot = saved,
                                None => backends.push(saved),
                            }
                        }
                        Err(err) => {
                            if is_retired_entry(&entry) {
                                continue;
                            }
                            let id = entry.get("id").and_then(Value::as_str).unwrap_or("<no id>");
                            let kind = entry
                                .get("kind")
                                .and_then(Value::as_str)
                                .unwrap_or("<no kind>");
                            warnings.push(format!(
                                "Skipped backend entry id=`{id}` kind=`{kind}`: {err}. \
                                 Entry preserved and will be reapplied on a build that supports it."
                            ));
                        }
                    }
                }
            }
            Err(err) => warnings.push(format!(
                "Backend settings JSON is unreadable; using built-in defaults this session. \
                 Stored value left untouched for recovery on this read. ({err})"
            )),
        }
    }
    for b in &mut backends {
        b.has_secret = has_secret(&b.id);
    }
    Ok(BackendList { backends, warnings })
}

/// Entries this build can't parse, kept on write (`read_unknown_passthrough`).
fn unknown_passthrough(db: &Database) -> Result<Vec<Value>, String> {
    let Some(raw) = db
        .get_app_setting(SETTINGS_KEY)
        .map_err(|e| e.to_string())?
    else {
        return Ok(Vec::new());
    };
    let Ok(entries) = serde_json::from_str::<Vec<Value>>(&raw) else {
        return Ok(Vec::new());
    };
    Ok(entries
        .into_iter()
        .filter(|e| {
            !is_retired_entry(e) && serde_json::from_value::<AgentBackendConfig>(e.clone()).is_err()
        })
        .collect())
}

/// Codex entries hidden by a switched-off gate (`read_hidden_codex_passthrough`).
fn hidden_codex_passthrough(db: &Database, active: &HashSet<String>) -> Result<Vec<Value>, String> {
    let Some(raw) = db
        .get_app_setting(SETTINGS_KEY)
        .map_err(|e| e.to_string())?
    else {
        return Ok(Vec::new());
    };
    let Ok(entries) = serde_json::from_str::<Vec<Value>>(&raw) else {
        return Ok(Vec::new());
    };
    Ok(entries
        .into_iter()
        .filter(|e| {
            let Ok(saved) = serde_json::from_value::<AgentBackendConfig>(e.clone()) else {
                return false;
            };
            let id = if saved.id == LEGACY_NATIVE_CODEX {
                NATIVE_CODEX.to_string()
            } else {
                saved.id.clone()
            };
            is_codex_gate_id(&saved.id) && !active.contains(&id)
        })
        .collect())
}

/// `save_backend_configs`.
pub fn save_all(db: &Database, backends: &[AgentBackendConfig]) -> Result<(), String> {
    let active: HashSet<String> = backends.iter().map(|b| b.id.clone()).collect();
    let mut persisted: Vec<Value> = backends
        .iter()
        .filter(|b| b.id != "anthropic")
        .map(|b| {
            let mut b = b.clone();
            b.has_secret = false;
            serde_json::to_value(b).map_err(|e| e.to_string())
        })
        .collect::<Result<_, _>>()?;
    persisted.extend(hidden_codex_passthrough(db, &active)?);
    persisted.extend(unknown_passthrough(db)?);
    let raw = serde_json::to_string(&persisted).map_err(|e| e.to_string())?;
    db.set_app_setting(SETTINGS_KEY, &raw)
        .map_err(|e| e.to_string())
}

/// `ensure_backend_allowed_by_gate`.
pub fn ensure_allowed(db: &Database, b: &AgentBackendConfig) -> Result<(), String> {
    ensure_gates(
        db,
        b.kind == AgentBackendKind::CodexNative || is_codex_gate_id(&b.id),
        b.kind == AgentBackendKind::Antigravity || b.id == "antigravity",
    )
}

/// `ensure_backend_id_allowed_by_gate`, for one that is only named: a
/// switched-off backend is missing from the list.
pub(in crate::backend) fn ensure_id_allowed(db: &Database, id: &str) -> Result<(), String> {
    ensure_gates(db, is_codex_gate_id(id), id == "antigravity")
}

fn ensure_gates(db: &Database, codex: bool, antigravity: bool) -> Result<(), String> {
    let g = gates(db);
    if codex && !g.codex {
        return Err(
            "Codex is disabled. Enable Settings → Models → Codex to use native Codex.".to_string(),
        );
    }
    if antigravity && !g.antigravity {
        return Err(
            "Antigravity is disabled. Enable Settings → Models → Antigravity to use it."
                .to_string(),
        );
    }
    Ok(())
}

/// `save_agent_backend`: normalize, gate-check, record the auto-detect
/// opt-out, keep the detected protocol and the host-derived label in step
/// with the Base URL, then write the whole list.
pub fn save(
    db: &Database,
    backend: AgentBackendConfig,
    has_secret: &dyn Fn(&str) -> bool,
) -> Result<Vec<AgentBackendConfig>, String> {
    if backend.id == "anthropic" {
        return Err("The built-in Claude Code backend cannot be overwritten".to_string());
    }
    let mut backend = normalize_backend(backend);
    ensure_allowed(db, &backend)?;
    if let Some(harness) = backend.runtime_harness
        && !backend.kind.available_harnesses().contains(&harness)
    {
        return Err(format!(
            "Backend {} does not support {harness:?}",
            backend.id
        ));
    }
    if matches!(
        backend.kind,
        AgentBackendKind::Ollama | AgentBackendKind::CodexNative | AgentBackendKind::Antigravity
    ) {
        let key = auto_detect_disabled_key(&backend.id);
        if backend.enabled {
            db.delete_app_setting(&key).map_err(|e| e.to_string())?;
        } else {
            db.set_app_setting(&key, "true")
                .map_err(|e| e.to_string())?;
        }
    }
    let mut backends = load(db, has_secret)?.backends;
    let existing = backends.iter().find(|b| b.id == backend.id).cloned();
    // `api_protocol::carry_detected_api_protocol`.
    let detects = backend.kind == AgentBackendKind::OpenAiApi
        && !is_official_openai_base(backend.base_url.as_deref());
    backend.detected_api_protocol = existing
        .as_ref()
        .filter(|s| s.base_url == backend.base_url && detects)
        .and_then(|s| s.detected_api_protocol);
    // `endpoint_label::follow_base_url`.
    if backend.kind == AgentBackendKind::OpenAiApi
        && let Some(existing) = &existing
        && backend.label == endpoint_label(existing.base_url.as_deref())
    {
        backend.label = endpoint_label(backend.base_url.as_deref());
    }
    match backends.iter_mut().find(|b| b.id == backend.id) {
        Some(slot) => *slot = backend,
        None => backends.push(backend),
    }
    save_all(db, &backends)?;
    Ok(load(db, has_secret)?.backends)
}

/// `delete_agent_backend` (minus the keychain, which the caller clears).
pub fn delete(
    db: &Database,
    backend_id: &str,
    has_secret: &dyn Fn(&str) -> bool,
) -> Result<Vec<AgentBackendConfig>, String> {
    if BUILTIN_IDS.contains(&backend_id) {
        return Err("Built-in backends can be disabled but not deleted".to_string());
    }
    let mut backends = load(db, has_secret)?.backends;
    backends.retain(|b| b.id != backend_id);
    save_all(db, &backends)?;
    let _ = db.delete_app_setting(&claudette::agent::workspace_naming_model_setting_key(
        backend_id,
    ));
    Ok(load(db, has_secret)?.backends)
}
