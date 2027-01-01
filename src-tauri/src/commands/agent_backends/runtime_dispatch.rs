//! Runtime resolution + harness dispatch:
//!
//! - `resolve_backend_runtime` is the chat/send path's main entry point;
//!   it picks the right backend, enforces gates, picks the active
//!   harness, and produces the env / hash / model rewrite the spawn site
//!   needs.
//! - `resolve_backend_request_defaults` fills in the default backend +
//!   model when the caller didn't pass either, applying the alt-backend
//!   gate so the Anthropic fast path keeps working.
//! - `build_codex_app_server_runtime` and the `build_claude_code_*`
//!   family produce the actual runtimes per harness.

use claudette::agent::{NamingTarget, resolve_naming_model, workspace_naming_model_setting_key};
use claudette::agent_backend::{
    AgentBackendConfig, AgentBackendKind, AgentBackendRuntime, AgentBackendRuntimeHarness,
};
use claudette::db::Database;
use claudette::plugin::load_secure_secret;

use crate::state::AppState;

use super::antigravity_gate::{
    antigravity_enabled, backends_for_request, is_antigravity_gate_backend,
};
use super::api_protocol::{
    build_anthropic_messages_runtime, detect_api_protocol_if_unknown, uses_anthropic_messages,
};
use super::codex_auth::load_codex_auth_material;
use super::codex_gate::{
    alternative_backends_enabled, ensure_backend_allowed_by_gate,
    ensure_backend_id_allowed_by_gate, is_always_on_alt_backend,
};
use super::config::{
    SECRET_BUCKET, backend_models_contain, backend_models_signature, backend_request_alias,
    discovery_replaces_manual_models, load_backend_configs, runtime_hash, save_backend_configs,
    select_backend_for_request,
};
use super::discovery::discover_models;

pub(super) fn select_runtime_backend(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<AgentBackendConfig, String> {
    // An explicit request for a gated backend gets the gate's error, not
    // "Unknown backend", before the gated-off entries are filtered out.
    if let Some(backend_id) = backend_id.map(str::trim).filter(|id| !id.is_empty()) {
        ensure_backend_id_allowed_by_gate(db, backend_id)?;
    }
    let backends = backends_for_request(db, load_backend_configs(db)?)?;
    let default_backend_id = db
        .get_app_setting("default_agent_backend")
        .map_err(|e| e.to_string())?;
    let backend =
        select_backend_for_request(&backends, backend_id, model, default_backend_id.as_deref())?;
    ensure_backend_allowed_by_gate(db, &backend)?;
    Ok(backend)
}

pub async fn resolve_backend_runtime(
    state: &AppState,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<AgentBackendRuntime, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let alternative_backends_enabled = alternative_backends_enabled(&db)?;
    let mut backend = select_runtime_backend(&db, backend_id, model)?;
    if !alternative_backends_enabled && !is_always_on_alt_backend(backend.kind) {
        return Ok(AgentBackendRuntime::default());
    }
    // Anthropic stays a fast-path: no enabled-flag check, no env, no hash.
    // The Claude CLI inherits the parent process's auth state.
    if backend.kind == AgentBackendKind::Anthropic {
        return Ok(AgentBackendRuntime {
            backend_id: Some(backend.id),
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            env: Vec::new(),
            hash: String::new(),
            ..Default::default()
        });
    }
    if !backend.enabled {
        return Err(format!("Backend `{}` is disabled", backend.label));
    }

    let dispatch_harness = backend.effective_harness();

    // Drop the borrowed Database before any `.await` so the resulting
    // future stays `Send` for the Tauri command handler. The Claude-CLI
    // path re-opens it inside the sync block when it needs to persist a
    // hydration.
    drop(db);

    match dispatch_harness {
        AgentBackendRuntimeHarness::CodexAppServer => {
            Ok(build_codex_app_server_runtime(&backend, model))
        }
        AgentBackendRuntimeHarness::AntigravityAcp => {
            Ok(build_antigravity_acp_runtime(&backend, model))
        }
        AgentBackendRuntimeHarness::Acp => build_acp_runtime(&backend, model),
        AgentBackendRuntimeHarness::ClaudeCode => {
            build_claude_code_runtime(state, &mut backend, model).await
        }
    }
}

pub(super) fn build_codex_app_server_runtime(
    backend: &AgentBackendConfig,
    model: Option<&str>,
) -> AgentBackendRuntime {
    AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::CodexAppServer,
        env: Vec::new(),
        hash: runtime_hash(backend, None, model),
        cyber_access: model.and_then(|id| {
            backend
                .discovered_models
                .iter()
                .chain(&backend.manual_models)
                .find(|candidate| candidate.id == id)?
                .cyber_access
                .clone()
        }),
        ..Default::default()
    }
}

pub(super) fn build_antigravity_acp_runtime(
    backend: &AgentBackendConfig,
    _model: Option<&str>,
) -> AgentBackendRuntime {
    // Model and effort changes are applied live via ACP `session/set_config_option`,
    // so omit the model from the respawn hash to avoid tearing down `agy acp`.
    AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::AntigravityAcp,
        env: Vec::new(),
        hash: runtime_hash(backend, None, None),
        ..Default::default()
    }
}

pub(super) fn build_acp_runtime(
    backend: &AgentBackendConfig,
    _model: Option<&str>,
) -> Result<AgentBackendRuntime, String> {
    use claudette::agent::AcpDialect;
    let (command, args, dialect) = if backend.kind == AgentBackendKind::Grok {
        // The built-in provider never executes user-supplied command fields.
        (
            "grok",
            vec!["--no-auto-update".into(), "agent".into(), "stdio".into()],
            AcpDialect::Grok,
        )
    } else {
        let command = backend
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                format!(
                    "ACP backend `{}` is missing a command in Settings → Models",
                    backend.label
                )
            })?;
        (command, backend.args.clone(), AcpDialect::Generic)
    };
    Ok(AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::Acp,
        env: Vec::new(),
        hash: runtime_hash(backend, None, None),
        acp_command: Some(command.to_string()),
        acp_args: args,
        acp_dialect: dialect,
        acp_label: Some(backend.label.clone()),
        ..Default::default()
    })
}

async fn build_claude_code_runtime(
    state: &AppState,
    backend: &mut AgentBackendConfig,
    model: Option<&str>,
) -> Result<AgentBackendRuntime, String> {
    let secret = if backend.kind == AgentBackendKind::CodexSubscription {
        Some(serde_json::to_string(&load_codex_auth_material()?).map_err(|e| e.to_string())?)
    } else {
        load_secure_secret(SECRET_BUCKET, &backend.id)?
    };
    if backend.kind == AgentBackendKind::OpenAiApi {
        // The card's endpoint may speak Anthropic Messages, which Claude
        // Code uses natively: then there is nothing to translate and the
        // gateway is skipped. See `api_protocol`.
        if let Some(secret) = secret.as_deref()
            && detect_api_protocol_if_unknown(backend, secret).await
            && let Ok(db) = Database::open(&state.db_path)
            && let Ok(mut all) = load_backend_configs(&db)
            && let Some(slot) = all.iter_mut().find(|item| item.id == backend.id)
        {
            slot.detected_api_protocol = backend.detected_api_protocol;
            let _ = save_backend_configs(&db, &all);
        }
        if uses_anthropic_messages(backend) {
            return build_anthropic_messages_runtime(backend, model, secret);
        }
    }
    if backend.kind.needs_gateway() {
        return build_claude_code_gateway_runtime(state, backend, model, secret).await;
    }
    Ok(build_claude_code_direct_runtime(backend, model, secret))
}

async fn build_claude_code_gateway_runtime(
    state: &AppState,
    backend: &mut AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
) -> Result<AgentBackendRuntime, String> {
    if backend.kind == AgentBackendKind::OpenAiApi && secret.is_none() {
        return Err("OpenAI API backend requires an API key in Settings → Models".to_string());
    }
    let pre_hydrate = backend.clone();
    hydrate_gateway_models_for_runtime(backend, model).await?;
    // Persist fresh discoveries (new model list, new context windows)
    // so the UI's token-capacity indicator and the next list_agent_backends
    // call see the live values — without requiring a manual Settings →
    // Models refresh. Limited to a real change to keep the chat-send
    // hot path off the DB writer when nothing has actually moved.
    //
    // Opens a fresh `Database` inside this sync block so the connection
    // (which is `!Sync`) never has to cross an `.await` and the future
    // stays `Send` for Tauri's command dispatcher.
    if backend_models_signature(backend) != backend_models_signature(&pre_hydrate)
        && let Ok(db) = Database::open(&state.db_path)
        && let Ok(mut all) = load_backend_configs(&db)
        && let Some(slot) = all.iter_mut().find(|item| item.id == backend.id)
    {
        *slot = backend.clone();
        let _ = save_backend_configs(&db, &all);
    }
    if let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) {
        backend.default_model = Some(model.to_string());
    }
    let (gateway_url, gateway_token, hash) = state
        .backend_gateway
        .ensure(backend.clone(), secret, model.map(String::from))
        .await?;
    let mut env = vec![
        ("ANTHROPIC_BASE_URL".to_string(), gateway_url),
        ("ANTHROPIC_AUTH_TOKEN".to_string(), gateway_token),
        (
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".to_string(),
            "1".to_string(),
        ),
    ];
    append_custom_model_env(&mut env, backend, model);
    Ok(AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::ClaudeCode,
        env,
        hash,
        ..Default::default()
    })
}

pub(super) fn build_claude_code_direct_runtime(
    backend: &AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
) -> AgentBackendRuntime {
    let base_url = backend
        .base_url
        .clone()
        .unwrap_or_else(|| "http://localhost:11434".to_string());
    let mut env = vec![
        ("ANTHROPIC_BASE_URL".to_string(), base_url),
        (
            "ANTHROPIC_AUTH_TOKEN".to_string(),
            secret.clone().unwrap_or_else(|| "ollama".to_string()),
        ),
    ];
    if backend.kind == AgentBackendKind::Ollama {
        env.push(("ANTHROPIC_API_KEY".to_string(), String::new()));
        // Disable the per-request user-attribution header. Claude Code
        // adds it for usage attribution against api.anthropic.com, but
        // its rotating value invalidates every local KV-cache prefix
        // and causes a documented ~90 % perf regression on local
        // backends (see github.com/anthropics/claude-code/issues/29230,
        // roborhythms.com/stop-claude-code-slowing-local-llm-by-90).
        // Ollama doesn't bill anything, so the header is pure overhead.
        env.push((
            "CLAUDE_CODE_ATTRIBUTION_HEADER".to_string(),
            "0".to_string(),
        ));
    } else if let Some(secret) = secret.clone() {
        env.push(("ANTHROPIC_API_KEY".to_string(), secret));
    }
    if backend.model_discovery {
        env.push((
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".to_string(),
            "1".to_string(),
        ));
    }
    append_custom_model_env(&mut env, backend, model);
    AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::ClaudeCode,
        env,
        hash: runtime_hash(backend, secret.as_deref(), model),
        ..Default::default()
    }
}

/// The kind of the configured backend `backend_id` (as carried on a resolved
/// [`AgentBackendRuntime`]), for usage attribution. `None` when it is not
/// configured or the settings cannot be read.
pub fn backend_kind_for_id(db: &Database, backend_id: &str) -> Option<AgentBackendKind> {
    load_backend_configs(db)
        .ok()?
        .into_iter()
        .find(|backend| backend.id == backend_id)
        .map(|backend| backend.kind)
}

/// Resolve the [`NamingTarget`] (runtime harness + model) used for background
/// workspace/branch and chat-session naming for a turn running on
/// `backend_runtime`.
///
/// Reads the per-model-group `workspace_naming_model:<backend_id>` override
/// from `app_settings` when present; otherwise picks an automatic small model
/// belonging to that backend so Codex, Antigravity, and other backends never
/// depend on Claude Haiku.
pub fn resolve_naming_target(
    db: &Database,
    backend_runtime: &AgentBackendRuntime,
    session_model: Option<&str>,
) -> NamingTarget {
    let backend_id = backend_runtime.backend_id.as_deref().unwrap_or("anthropic");
    let configured = db
        .get_app_setting(&workspace_naming_model_setting_key(backend_id))
        .ok()
        .flatten();
    let backend = load_backend_configs(db)
        .ok()
        .and_then(|backends| backends.into_iter().find(|b| b.id == backend_id))
        .unwrap_or_else(|| {
            if backend_id == "anthropic" {
                AgentBackendConfig::builtin_anthropic()
            } else {
                // Unknown/deleted backend id while runtime is still in hand:
                // honor the explicit override or session model without falling
                // back to Claude Haiku.
                AgentBackendConfig {
                    id: backend_id.to_string(),
                    ..AgentBackendConfig::builtin_ollama()
                }
            }
        });
    let model = resolve_naming_model(&backend, configured.as_deref(), session_model);
    NamingTarget {
        runtime: backend_runtime.clone(),
        model,
    }
}

pub fn resolve_backend_request_defaults(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<(Option<String>, Option<String>), String> {
    let requested_model = model
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(ToString::to_string);
    let requested_backend = backend_id
        .map(str::trim)
        .filter(|backend| !backend.is_empty())
        .map(ToString::to_string);
    let backends = load_backend_configs(db)?;
    if requested_model.is_some() {
        return Ok((requested_backend, requested_model));
    }
    let alternative_backends_enabled = alternative_backends_enabled(db)?;

    if let Some(backend_id) = requested_backend.as_deref() {
        ensure_backend_id_allowed_by_gate(db, backend_id)?;
        let backend_id = backend_request_alias(&backends, backend_id);
        let backend = backends
            .iter()
            .find(|backend| backend.id == backend_id.as_str())
            .ok_or_else(|| format!("Unknown backend `{backend_id}`"))?;
        if !alternative_backends_enabled && !is_always_on_alt_backend(backend.kind) {
            return Ok((requested_backend, requested_model));
        }
        let model = if backend.kind == AgentBackendKind::Anthropic {
            None
        } else {
            backend.default_model.clone().or_else(|| {
                backend
                    .discovered_models
                    .first()
                    .or_else(|| backend.manual_models.first())
                    .map(|model| model.id.clone())
            })
        };
        return Ok((Some(backend.id.clone()), model));
    }

    let default_backend_id = db
        .get_app_setting("default_agent_backend")
        .map_err(|e| e.to_string())?
        .filter(|backend| !backend.trim().is_empty())
        .unwrap_or_else(|| "anthropic".to_string());
    let default_model = db
        .get_app_setting("default_model")
        .map_err(|e| e.to_string())?
        .filter(|model| !model.trim().is_empty());
    let default_backend_id = backend_request_alias(&backends, &default_backend_id);
    let Some(backend) = backends
        .iter()
        .find(|backend| backend.id == default_backend_id)
    else {
        return Ok((None, default_model));
    };
    if backend.kind == AgentBackendKind::Anthropic {
        return Ok((Some(backend.id.clone()), default_model));
    }
    if !alternative_backends_enabled && !is_always_on_alt_backend(backend.kind) {
        return Ok((None, default_model));
    }
    // A stored Antigravity default with its switch off falls back to
    // Claude Code instead of failing the run. Its model is dropped too, or
    // model inference would route the run straight back to Antigravity.
    if is_antigravity_gate_backend(backend) && !antigravity_enabled(db)? {
        let default_model = default_model.filter(|model| {
            !backend_models_contain(backend, model)
                && backend.default_model.as_deref() != Some(model.as_str())
        });
        return Ok((None, default_model));
    }

    let model = default_model
        .filter(|model| backend_models_contain(backend, model))
        .or_else(|| backend.default_model.clone())
        .or_else(|| {
            backend
                .discovered_models
                .first()
                .or_else(|| backend.manual_models.first())
                .map(|model| model.id.clone())
        });
    Ok((Some(backend.id.clone()), model))
}

pub(super) fn append_custom_model_env(
    env: &mut Vec<(String, String)>,
    backend: &AgentBackendConfig,
    model: Option<&str>,
) {
    let Some(model) = model.filter(|model| !model.trim().is_empty()) else {
        return;
    };
    if backend.kind == AgentBackendKind::Anthropic {
        return;
    }
    env.push((
        "ANTHROPIC_CUSTOM_MODEL_OPTION".to_string(),
        model.to_string(),
    ));
    env.push((
        "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME".to_string(),
        model.to_string(),
    ));
    env.push((
        "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION".to_string(),
        format!("{} via Claudette", backend.label),
    ));
    env.push(("CLAUDE_CODE_SUBAGENT_MODEL".to_string(), model.to_string()));
}

async fn hydrate_gateway_models_for_runtime(
    backend: &mut AgentBackendConfig,
    model: Option<&str>,
) -> Result<(), String> {
    if !matches!(
        backend.kind,
        AgentBackendKind::OpenAiApi | AgentBackendKind::CodexSubscription
    ) {
        return Ok(());
    }
    let has_models = !backend.manual_models.is_empty() || !backend.discovered_models.is_empty();
    let selected_is_known = model
        .map(|model| backend_models_contain(backend, model))
        .unwrap_or(true);
    if has_models && selected_is_known {
        return Ok(());
    }

    let discovered = discover_models(backend).await?;
    if !discovered.is_empty() {
        // OpenAI API manual entries are user-entered custom model ids and
        // must outlive a re-discovery, or selecting one would fail the
        // "not reported by the backend" check below.
        if discovery_replaces_manual_models(backend.kind) {
            backend.manual_models.clear();
        }
        backend.discovered_models = discovered;
    }

    if let Some(model) = model
        && !backend_models_contain(backend, model)
    {
        return Err(format!(
            "Selected model `{model}` was not reported by the {} backend. Refresh models or pick an available model.",
            backend.label
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::agent_backend::AgentBackendModel;

    #[test]
    fn grok_is_opt_in_and_uses_the_same_fixed_launch_after_reload() {
        use claudette::agent::AcpDialect;
        let db = Database::open_in_memory().unwrap();
        let mut backend = select_runtime_backend(&db, Some("grok"), None).unwrap();
        assert!(!backend.enabled);
        assert_eq!(backend.effective_harness(), AgentBackendRuntimeHarness::Acp);
        assert!(!claudette::pr_review::model::harness_allowed(
            backend.effective_harness()
        ));
        backend.enabled = true;
        backend.command = Some("other".into());
        backend.args = vec!["--always-approve".into()];
        backend.runtime_harness = Some(AgentBackendRuntimeHarness::ClaudeCode);
        save_backend_configs(&db, &[backend]).unwrap();
        let (id, model) = resolve_backend_request_defaults(&db, Some("grok"), None).unwrap();
        assert_eq!(model.as_deref(), Some("default"));
        let backend = select_runtime_backend(&db, id.as_deref(), model.as_deref()).unwrap();
        assert!(backend.enabled);
        assert_eq!(backend.effective_harness(), AgentBackendRuntimeHarness::Acp);
        let runtime = build_acp_runtime(&backend, model.as_deref()).unwrap();
        assert_eq!(runtime.acp_command.as_deref(), Some("grok"));
        assert_eq!(runtime.acp_args, ["--no-auto-update", "agent", "stdio"]);
        assert_eq!(runtime.acp_dialect, AcpDialect::Grok);
        assert!(runtime.env.is_empty());
        let target = resolve_naming_target(&db, &runtime, model.as_deref());
        assert_eq!(target.runtime.acp_dialect, AcpDialect::Grok);
        assert_eq!(target.model, model);
        let default = select_runtime_backend(&db, Some("anthropic"), Some("default")).unwrap();
        assert_eq!(default.kind, AgentBackendKind::Anthropic);
    }

    #[test]
    fn resolve_naming_target_uses_group_defaults_without_requiring_haiku() {
        let db = Database::open_in_memory().expect("in-memory db");

        // Claude Code defaults to haiku.
        let claude_rt = AgentBackendRuntime {
            backend_id: Some("anthropic".to_string()),
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            ..Default::default()
        };
        let claude_target = resolve_naming_target(&db, &claude_rt, Some("opus"));
        assert_eq!(
            claude_target.runtime.harness,
            AgentBackendRuntimeHarness::ClaudeCode
        );
        assert_eq!(claude_target.model.as_deref(), Some("haiku"));

        // Codex defaults to its own small model (gpt-6-luna), keeping Codex harness.
        let codex_rt = AgentBackendRuntime {
            backend_id: Some("codex".to_string()),
            harness: AgentBackendRuntimeHarness::CodexAppServer,
            ..Default::default()
        };
        let codex_target = resolve_naming_target(&db, &codex_rt, Some("gpt-6.2-sol"));
        assert_eq!(
            codex_target.runtime.harness,
            AgentBackendRuntimeHarness::CodexAppServer
        );
        assert_eq!(codex_target.model.as_deref(), Some("gpt-6-luna"));

        // Antigravity defaults to its own small model (gemini-3.8-flash on seeded,
        // or gemini-4-carbon once live models are discovered), keeping Antigravity harness.
        let mut agy = AgentBackendConfig::builtin_antigravity();
        agy.enabled = true;
        agy.discovered_models = vec![
            AgentBackendModel {
                id: "gemini-4-neon".to_string(),
                label: "Gemini 4 Neon".to_string(),
                context_window_tokens: 1_048_576,
                discovered: true,
                cyber_access: None,
            },
            AgentBackendModel {
                id: "gemini-4-carbon".to_string(),
                label: "Gemini 4 Carbon".to_string(),
                context_window_tokens: 1_048_576,
                discovered: true,
                cyber_access: None,
            },
        ];
        save_backend_configs(&db, &[agy]).expect("save antigravity");

        let agy_rt = AgentBackendRuntime {
            backend_id: Some("antigravity".to_string()),
            harness: AgentBackendRuntimeHarness::AntigravityAcp,
            ..Default::default()
        };
        let agy_target = resolve_naming_target(&db, &agy_rt, Some("gemini-4-neon"));
        assert_eq!(
            agy_target.runtime.harness,
            AgentBackendRuntimeHarness::AntigravityAcp
        );
        assert_eq!(agy_target.model.as_deref(), Some("gemini-4-carbon"));
    }

    #[test]
    fn resolve_naming_target_honors_per_group_app_setting_override() {
        let db = Database::open_in_memory().expect("in-memory db");
        db.set_app_setting("workspace_naming_model:anthropic", "sonnet")
            .unwrap();
        db.set_app_setting("workspace_naming_model:codex", "gpt-6.2-sol")
            .unwrap();
        db.set_app_setting("workspace_naming_model:antigravity", "gemini-4-hydrogen")
            .unwrap();

        let claude_rt = AgentBackendRuntime {
            backend_id: Some("anthropic".to_string()),
            harness: AgentBackendRuntimeHarness::ClaudeCode,
            ..Default::default()
        };
        assert_eq!(
            resolve_naming_target(&db, &claude_rt, Some("opus"))
                .model
                .as_deref(),
            Some("sonnet")
        );

        let codex_rt = AgentBackendRuntime {
            backend_id: Some("codex".to_string()),
            harness: AgentBackendRuntimeHarness::CodexAppServer,
            ..Default::default()
        };
        assert_eq!(
            resolve_naming_target(&db, &codex_rt, Some("gpt-6.3-astra"))
                .model
                .as_deref(),
            Some("gpt-6.2-sol")
        );

        let agy_rt = AgentBackendRuntime {
            backend_id: Some("antigravity".to_string()),
            harness: AgentBackendRuntimeHarness::AntigravityAcp,
            ..Default::default()
        };
        assert_eq!(
            resolve_naming_target(&db, &agy_rt, Some("gemini-4-neon"))
                .model
                .as_deref(),
            Some("gemini-4-hydrogen")
        );
    }
}
