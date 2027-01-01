//! Per-backend model-list discovery + connectivity checks. Talks to:
//!
//! - Ollama's /api/tags
//! - Cloud OpenAI's /v1/models (and OpenAI-compatible endpoints' model lists)
//! - Custom Anthropic gateways' /v1/models
//! - The Codex CLI (`codex debug models` + `codex login status`) for the
//!   subscription-auth catalog
//! - The Codex app-server's `list_models` for native-Codex picker rows
//!
//! Also owns the small Codex-CLI command builder that suppresses the
//! Windows console window for every probe and the OpenAI URL builder
//! shared with the gateway translation layer.

use std::collections::{HashMap, HashSet};

use claudette::agent::cyber_access::ModelCyberAccess;
use claudette::agent::{
    AcpSession, AcpSessionOptions, AntigravityAcpOptions, AntigravityAcpSession,
    CodexAppServerOptions, CodexAppServerSession, apply_antigravity_acp_env,
    parse_agy_model_listing, resolve_agy_path, resolve_codex_path, stop_agent_graceful,
};
use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind, AgentBackendModel};
use claudette::plugin::load_secure_secret;
use serde_json::Value;

use super::config::{BackendStatus, SECRET_BUCKET};

pub(super) async fn discover_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let client = reqwest::Client::new();
    match backend.kind {
        AgentBackendKind::Ollama => {
            let base = backend
                .base_url
                .as_deref()
                .unwrap_or("http://localhost:11434")
                .trim_end_matches('/');
            let value = client
                .get(format!("{base}/api/tags"))
                .send()
                .await
                .map_err(|e| format!("Failed to query Ollama: {e}"))?
                .error_for_status()
                .map_err(|e| format!("Ollama model discovery failed: {e}"))?
                .json::<Value>()
                .await
                .map_err(|e| format!("Invalid Ollama model response: {e}"))?;
            Ok(value
                .get("models")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|model| {
                    let id = model
                        .get("model")
                        .or_else(|| model.get("name"))
                        .and_then(Value::as_str)?;
                    Some(AgentBackendModel {
                        id: id.to_string(),
                        label: id.to_string(),
                        context_window_tokens: backend.context_window_default,
                        discovered: true,
                        cyber_access: None,
                    })
                })
                .collect())
        }
        AgentBackendKind::CustomAnthropic => {
            let base = backend
                .base_url
                .as_deref()
                .ok_or("Custom Anthropic backend needs a base URL")?
                .trim_end_matches('/');
            let mut request = client.get(format!("{base}/v1/models"));
            if let Some(secret) = load_secure_secret(SECRET_BUCKET, &backend.id)? {
                request = request
                    .header("x-api-key", secret)
                    .header("anthropic-version", "2023-06-01");
            }
            let value = request
                .send()
                .await
                .map_err(|e| format!("Failed to query gateway: {e}"))?
                .error_for_status()
                .map_err(|e| format!("Gateway model discovery failed: {e}"))?
                .json::<Value>()
                .await
                .map_err(|e| format!("Invalid gateway model response: {e}"))?;
            Ok(models_from_openai_shape(
                &value,
                backend.context_window_default,
            ))
        }
        AgentBackendKind::OpenAiApi => discover_openai_api_models(backend).await,
        AgentBackendKind::CodexSubscription => discover_codex_models().await,
        AgentBackendKind::CodexNative => discover_codex_native_models(backend).await,
        AgentBackendKind::Antigravity => discover_antigravity_models(backend).await,
        AgentBackendKind::Grok | AgentBackendKind::CustomAcp => discover_acp_models(backend).await,
        _ => Ok(backend.manual_models.clone()),
    }
}

pub(super) async fn test_backend_connectivity(
    backend: &AgentBackendConfig,
) -> Result<(BackendStatus, Option<Vec<AgentBackendModel>>), String> {
    // Testing Grok already opens an authenticated session. Keep its catalog
    // so the Test button doesn't create another conversation to refresh it.
    if backend.kind == AgentBackendKind::Grok {
        let models = discover_acp_models(backend).await?;
        let status = BackendStatus::new(
            true,
            format!("Grok Build ACP connected. Found {} model(s).", models.len()),
        );
        return Ok((status, Some(models)));
    }
    let status = match backend.kind {
        AgentBackendKind::Anthropic => Ok(BackendStatus::new(
            true,
            "Using Claude Code's default authentication",
        )),
        AgentBackendKind::CodexSubscription => {
            let status = codex_login_status().await?;
            let models = discover_codex_models().await.unwrap_or_default();
            Ok(BackendStatus::new(
                true,
                format!("{status}. Found {} model(s).", models.len()),
            ))
        }
        AgentBackendKind::CodexNative => test_codex_native_connectivity(backend).await,
        AgentBackendKind::Antigravity => test_antigravity_connectivity(backend).await,
        AgentBackendKind::CustomAcp => test_custom_acp_connectivity(backend).await,
        AgentBackendKind::OpenAiApi => discover_openai_api_models(backend).await.map(|models| {
            BackendStatus::new(
                true,
                format!("API key works. Found {} model(s).", models.len()),
            )
        }),
        _ => discover_models(backend).await.map(|models| {
            BackendStatus::new(true, format!("Connected. Found {} model(s).", models.len()))
        }),
    }?;
    Ok((status, None))
}

async fn test_codex_native_connectivity(
    backend: &AgentBackendConfig,
) -> Result<BackendStatus, String> {
    let session = start_codex_native_control_session().await?;
    let pid = session.pid();
    let result = async {
        let account = session.read_account(true).await?;
        ensure_codex_native_authenticated(&account)?;
        let catalog_models = discover_codex_models().await.unwrap_or_default();
        let models = codex_native_models_from_app_server(
            backend,
            session.list_models().await?,
            &catalog_models,
        );
        let account_label = account
            .email
            .as_deref()
            .or(account.account_type.as_deref())
            .unwrap_or("Codex");
        Ok(BackendStatus::new(
            true,
            format!(
                "Codex app-server authenticated as {account_label}. Found {} model(s).",
                models.len()
            ),
        ))
    }
    .await;
    let _ = stop_agent_graceful(pid).await;
    result
}

async fn discover_openai_api_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let secret = load_secure_secret(SECRET_BUCKET, &backend.id)?
        .ok_or("OpenAI API backend requires an API key in Settings -> Models")?;
    let base = backend
        .base_url
        .as_deref()
        .unwrap_or("https://api.openai.com")
        .trim_end_matches('/');
    let value = reqwest::Client::new()
        .get(openai_api_url(base, "models"))
        .bearer_auth(secret)
        .send()
        .await
        .map_err(|e| format!("Failed to query OpenAI models: {e}"))?
        .error_for_status()
        .map_err(|e| format!("OpenAI model discovery failed: {e}"))?
        .json::<Value>()
        .await
        .map_err(|e| format!("Invalid OpenAI model response: {e}"))?;
    Ok(filter_openai_models(
        models_from_openai_shape(&value, backend.context_window_default),
        is_official_openai_base(backend.base_url.as_deref()),
    ))
}

pub(super) async fn discover_codex_models() -> Result<Vec<AgentBackendModel>, String> {
    codex_login_status().await?;
    // Codex does not currently expose a stable model-list API for ChatGPT
    // subscription auth. This native backend depends on the CLI debug
    // catalog until Codex publishes a supported discovery surface.
    let codex_path = resolve_codex_path().await;
    let mut command = codex_cli_command(codex_path);
    let output = command
        .args(["debug", "models"])
        .output()
        .await
        .map_err(|e| format!("Failed to run `codex debug models`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "`codex debug models` failed".to_string()
        } else {
            format!("`codex debug models` failed: {stderr}")
        });
    }
    let value = serde_json::from_slice::<Value>(&output.stdout)
        .map_err(|e| format!("Invalid Codex model catalog: {e}"))?;
    codex_models_from_debug_catalog(&value)
}

pub(super) fn codex_models_from_debug_catalog(
    value: &Value,
) -> Result<Vec<AgentBackendModel>, String> {
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .ok_or("Codex model catalog did not include `models`")?;
    Ok(models
        .iter()
        .filter(|model| model.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter_map(|model| {
            let id = model.get("slug").and_then(Value::as_str)?;
            let label = model
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(id);
            let context = model
                .get("context_window")
                .or_else(|| model.get("max_context_window"))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(272_000);
            Some(AgentBackendModel {
                id: id.to_string(),
                label: label.to_string(),
                context_window_tokens: context,
                discovered: true,
                cyber_access: ModelCyberAccess::from_codex_model(model),
            })
        })
        .collect())
}

async fn discover_codex_native_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let session = start_codex_native_control_session().await?;
    let pid = session.pid();
    let result = async {
        let account = session.read_account(false).await?;
        ensure_codex_native_authenticated(&account)?;
        let catalog_models = discover_codex_models().await.unwrap_or_default();
        Ok(codex_native_models_from_app_server(
            backend,
            session.list_models().await?,
            &catalog_models,
        ))
    }
    .await;
    let _ = stop_agent_graceful(pid).await;
    result
}

pub(super) fn codex_native_models_from_app_server(
    backend: &AgentBackendConfig,
    models: Vec<claudette::agent::codex_app_server::CodexAppServerModel>,
    catalog_models: &[AgentBackendModel],
) -> Vec<AgentBackendModel> {
    let mut seen = HashSet::new();
    let context_by_id: HashMap<&str, u32> = catalog_models
        .iter()
        .map(|model| (model.id.as_str(), model.context_window_tokens))
        .collect();
    let mut converted: Vec<_> = models
        .into_iter()
        .filter(|model| !model.hidden)
        .filter(|model| seen.insert(model.id.clone()))
        .map(|model| {
            let context_window_tokens = context_by_id
                .get(model.id.as_str())
                .copied()
                .unwrap_or(backend.context_window_default);
            (
                AgentBackendModel {
                    id: model.id,
                    label: model.label,
                    context_window_tokens,
                    discovered: true,
                    cyber_access: model.cyber_access,
                },
                model.is_default,
            )
        })
        .collect();
    converted.sort_by(|a, b| {
        let a_default = models_backend_default_rank(backend, &a.0.id, a.1);
        let b_default = models_backend_default_rank(backend, &b.0.id, b.1);
        a_default.cmp(&b_default).then_with(|| a.0.id.cmp(&b.0.id))
    });
    converted.into_iter().map(|(model, _)| model).collect()
}

fn models_backend_default_rank(
    backend: &AgentBackendConfig,
    model_id: &str,
    is_default: bool,
) -> u8 {
    if backend.default_model.as_deref() == Some(model_id) || is_default {
        0
    } else {
        1
    }
}

pub(super) fn ensure_codex_native_authenticated(
    account: &claudette::agent::codex_app_server::CodexAppServerAccountStatus,
) -> Result<(), String> {
    if account.authenticated {
        Ok(())
    } else if account.requires_openai_auth {
        Err("Codex is not authenticated. Click Login for Codex or run `codex login`.".to_string())
    } else {
        Err(
            "Codex account status is unavailable. Click Login for Codex or run `codex login`."
                .to_string(),
        )
    }
}

async fn start_codex_native_control_session() -> Result<CodexAppServerSession, String> {
    let cwd = std::env::current_dir()
        .ok()
        .filter(|path| path.exists())
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    CodexAppServerSession::start_with_options(
        &cwd,
        env!("CARGO_PKG_VERSION"),
        CodexAppServerOptions {
            probe_mode: true,
            ..Default::default()
        },
    )
    .await
}

pub(super) async fn codex_login_status() -> Result<String, String> {
    let codex_path = resolve_codex_path().await;
    let mut command = codex_cli_command(codex_path);
    let output = command
        .args(["login", "status"])
        .output()
        .await
        .map_err(|e| format!("Failed to run `codex login status`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "Codex is not authenticated. Run codex login.".to_string()
        } else {
            format!("Codex is not authenticated: {stderr}")
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if stdout.is_empty() {
        Ok("Codex authenticated".to_string())
    } else {
        Ok(stdout)
    }
}

pub(super) fn codex_cli_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut command = claudette::process::command(program);
    claudette::process::sanitize_codex_subprocess_env(&mut command);
    command.env("PATH", claudette::env::enriched_path());
    command
}

pub(super) fn agy_cli_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    let mut command = claudette::process::command(program);
    command.env("PATH", claudette::env::enriched_path());
    apply_antigravity_acp_env(
        &mut command,
        claudette::agent::antigravity_acp::agy_uses_api_key(dirs::home_dir().as_deref()),
    );
    command
}

pub(super) async fn discover_antigravity_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let agy_path = resolve_agy_path().await;
    let mut command = agy_cli_command(agy_path);
    let output = command.arg("models").output().await.map_err(|e| {
        claudette::missing_cli::map_spawn_err(&e, "agy", || {
            format!("Failed to run `agy models`: {e}")
        })
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "`agy models` failed".to_string()
        } else {
            format!("`agy models` failed: {stderr}")
        });
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut models = parse_agy_model_listing(&stdout);
    if backend.context_window_default > 0 {
        for model in &mut models {
            if model.context_window_tokens == 0 {
                model.context_window_tokens = backend.context_window_default;
            }
        }
    }
    if models.is_empty() {
        return Err("`agy models` returned no models".to_string());
    }
    Ok(models)
}

async fn test_antigravity_connectivity(
    backend: &AgentBackendConfig,
) -> Result<BackendStatus, String> {
    let cwd = std::env::current_dir()
        .ok()
        .filter(|path| path.exists())
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir);
    let session = AntigravityAcpSession::start_with_options(
        &cwd,
        env!("CARGO_PKG_VERSION"),
        AntigravityAcpOptions {
            probe_mode: true,
            ..Default::default()
        },
    )
    .await?;
    let pid = session.pid();
    let result = async {
        session.list_sessions_probe().await?;
        let models = discover_antigravity_models(backend)
            .await
            .unwrap_or_default();
        Ok(BackendStatus::new(
            true,
            format!(
                "Antigravity ACP authenticated. Found {} model(s).",
                models.len()
            ),
        ))
    }
    .await;
    let _ = stop_agent_graceful(pid).await;
    result
}

fn acp_probe_cwd() -> std::path::PathBuf {
    std::env::current_dir()
        .ok()
        .filter(|path| path.exists())
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
}

fn acp_probe_options(backend: &AgentBackendConfig) -> Result<AcpSessionOptions, String> {
    let runtime = super::runtime_dispatch::build_acp_runtime(backend, None)?;
    Ok(AcpSessionOptions {
        program: runtime.acp_command.map(std::path::PathBuf::from),
        args: runtime.acp_args,
        dialect: runtime.acp_dialect,
        agent_label: runtime.acp_label,
        harness_name: Some("acp".to_string()),
        probe_mode: true,
        ..Default::default()
    })
}

pub(super) async fn discover_acp_models(
    backend: &AgentBackendConfig,
) -> Result<Vec<AgentBackendModel>, String> {
    let cwd = acp_probe_cwd();
    let options = acp_probe_options(backend)?;
    let session = AcpSession::start_with_options(&cwd, env!("CARGO_PKG_VERSION"), options).await?;
    let pid = session.pid();
    let default_ctx = if backend.context_window_default > 0 {
        backend.context_window_default
    } else {
        200_000
    };
    let result = session.discover_models(default_ctx).await;
    let _ = stop_agent_graceful(pid).await;
    match result {
        Ok(models) if !models.is_empty() => Ok(models),
        Ok(_) => Ok(backend.manual_models.clone()),
        Err(err)
            if backend.kind == AgentBackendKind::CustomAcp && !backend.manual_models.is_empty() =>
        {
            tracing::debug!(
                target: "claudette::agent",
                backend_id = %backend.id,
                error = %err,
                "custom ACP model discovery failed; falling back to manual models"
            );
            Ok(backend.manual_models.clone())
        }
        Err(err) => Err(err),
    }
}

async fn test_custom_acp_connectivity(
    backend: &AgentBackendConfig,
) -> Result<BackendStatus, String> {
    let cwd = acp_probe_cwd();
    let options = acp_probe_options(backend)?;
    let session = AcpSession::start_with_options(&cwd, env!("CARGO_PKG_VERSION"), options).await?;
    let pid = session.pid();
    let name = session
        .agent_name()
        .await
        .unwrap_or_else(|| backend.label.clone());
    let version = session
        .agent_version()
        .await
        .map(|v| format!(" v{v}"))
        .unwrap_or_default();
    let default_ctx = if backend.context_window_default > 0 {
        backend.context_window_default
    } else {
        200_000
    };
    let models = session
        .discover_models(default_ctx)
        .await
        .unwrap_or_default();
    let _ = stop_agent_graceful(pid).await;
    let model_note = if models.is_empty() {
        String::new()
    } else {
        format!(" Found {} model(s).", models.len())
    };
    Ok(BackendStatus::new(
        true,
        format!("{name}{version} ACP connected.{model_note}"),
    ))
}

pub(super) fn filter_openai_models(
    models: Vec<AgentBackendModel>,
    official_openai: bool,
) -> Vec<AgentBackendModel> {
    // api.openai.com lists every modality under one catalog, so only its
    // text families are kept. Any other base URL is an OpenAI-compatible
    // endpoint (LiteLLM, OpenRouter, a company proxy, ...) whose ids follow
    // no naming scheme we can allowlist: keep everything except ids that
    // name a non-chat modality.
    let mut seen = HashSet::new();
    let mut filtered: Vec<_> = models
        .into_iter()
        .filter(|model| {
            if official_openai {
                is_openai_text_model(&model.id)
            } else {
                is_compatible_endpoint_chat_model(&model.id)
            }
        })
        .filter(|model| seen.insert(model.id.clone()))
        .collect();
    filtered.sort_by(|a, b| a.id.cmp(&b.id));
    filtered
}

/// True when `base_url` is OpenAI's own API (or unset, which defaults to
/// it). Anything else, including an unparseable URL, is treated as an
/// OpenAI-compatible endpoint that may serve other vendors' models.
pub(super) fn is_official_openai_base(base_url: Option<&str>) -> bool {
    let Some(base) = base_url.map(str::trim).filter(|base| !base.is_empty()) else {
        return true;
    };
    reqwest::Url::parse(base)
        .ok()
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "api.openai.com")
}

fn is_openai_text_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let excluded = [
        "audio",
        "dall-e",
        "embedding",
        "image",
        "moderation",
        "realtime",
        "search",
        "speech",
        "transcribe",
        "tts",
        "whisper",
    ];
    if excluded.iter().any(|needle| id.contains(needle)) {
        return false;
    }
    id.starts_with("gpt-")
        || id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("o4")
        || id.starts_with("codex")
}

/// Modality filter for OpenAI-compatible endpoints. Deliberately narrower
/// than [`is_openai_text_model`]'s exclusions: no vendor prefix allowlist,
/// and no `search` needle, which would also drop every `*-deep-research`
/// chat model. A wrongly hidden id can still be added as a custom model id.
fn is_compatible_endpoint_chat_model(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    let excluded = [
        "audio",
        "dall-e",
        "embed",
        "image",
        "moderation",
        "realtime",
        "rerank",
        "speech",
        "transcribe",
        "tts",
        "whisper",
    ];
    !excluded.iter().any(|needle| id.contains(needle))
}

pub(super) fn models_from_openai_shape(
    value: &Value,
    default_context: u32,
) -> Vec<AgentBackendModel> {
    value
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            Some(AgentBackendModel {
                id: id.to_string(),
                label: id.to_string(),
                context_window_tokens: reported_context_window(model).unwrap_or(default_context),
                discovered: true,
                cyber_access: None,
            })
        })
        .collect()
}

/// Context window a compatible endpoint reports alongside the model id.
/// OpenAI's own `/v1/models` carries none, but aggregators do, under
/// different names: OpenRouter `context_length`, Groq `context_window`,
/// vLLM `max_model_len`. Using it keeps the context meter and the gateway's
/// pre-flight size check honest for models far smaller than the card's
/// default window.
fn reported_context_window(model: &Value) -> Option<u32> {
    ["context_length", "context_window", "max_model_len"]
        .iter()
        .find_map(|key| model.get(key).and_then(Value::as_u64))
        .and_then(|tokens| u32::try_from(tokens).ok())
        .filter(|tokens| *tokens > 0)
}

pub(super) fn openai_api_url(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    let path = path.trim_start_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/{path}")
    } else {
        format!("{base}/v1/{path}")
    }
}
